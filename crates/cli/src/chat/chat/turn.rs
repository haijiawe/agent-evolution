//! One streamed turn: budgets, heartbeats and rendering.

use super::*;

pub(super) struct DeltaState {
    pub(super) buffer: Vec<u8>,
    pub(super) wrote: bool,
    pub(super) last_step: u32,
}

/// The JSON shape the chat surface has always reported. The fold itself lives
/// in `agent_evolution_agent`; this type only names its fields for the wire.
#[derive(serde::Serialize)]
pub(super) struct ChatApproval {
    #[serde(rename = "callId")]
    pub(super) call_id: String,
    pub(super) tool: String,
    pub(super) decision: String,
    pub(super) target: String,
    pub(super) reason: String,
}

impl From<agent_evolution_agent::TurnApproval> for ChatApproval {
    fn from(value: agent_evolution_agent::TurnApproval) -> Self {
        Self {
            call_id: value.call_id,
            tool: value.tool,
            decision: value.decision,
            target: value.target,
            reason: value.reason,
        }
    }
}

/// How often a long turn says it is still alive, when it asks the operator to
/// land the work, and when it says the turn already counts as long. All three
/// are advisory: nothing here cancels a call, because a budget that silently
/// kills a write is worse than a turn that runs long.
pub(super) const TURN_HEARTBEAT_MS: u64 = 15_000;
pub(super) const TURN_CHECKPOINT_MS: u64 = 60_000;
/// The same two minutes `agent-evolution habit` counts as a long turn. The checkpoint
/// asks for a decision; this one says the review will see the turn as long, so
/// the operator hears the threshold during the turn instead of in the next
/// habit brief.
pub(super) const TURN_LANDING_MS: u64 = 120_000;

/// The visible half of one turn's time budget. It is a pure state machine so a
/// test can drive it without sleeping for a minute.
pub(super) struct TurnBudget {
    pub(super) turn: u32,
    pub(super) step: u32,
    pub(super) tool: String,
    pub(super) next_ms: u64,
    pub(super) checkpointed: bool,
    pub(super) landed: bool,
}

pub(super) enum BudgetNotice {
    Heartbeat,
    Checkpoint,
    Landing,
}

impl TurnBudget {
    pub(super) fn new() -> Self {
        Self {
            turn: 0,
            step: 0,
            tool: String::new(),
            next_ms: TURN_HEARTBEAT_MS,
            checkpointed: false,
            landed: false,
        }
    }

    pub(super) fn observe(&mut self, view: &agent_evolution_agent::EventView<'_>) {
        if view.turn > 0 {
            self.turn = view.turn;
        }
        if view.step > 0 {
            self.step = view.step;
        }
        if view.is(&EventType::TOOL_CALL) {
            if let Some(tool) = view
                .payload
                .and_then(|payload| payload.get("tool"))
                .and_then(|value| value.as_str())
            {
                self.tool = tool.to_string();
            }
        } else if view.is(&EventType::TOOL_RESULT) {
            // The next step has not started yet; do not claim a tool is still
            // running when its result has already landed.
            self.tool.clear();
        }
    }

    pub(super) fn poll(&mut self, elapsed_ms: u64) -> Option<(BudgetNotice, String)> {
        // The two one-shot thresholds are deadlines, not ticks: a heartbeat that
        // happened to fire just before 120s must not push the landing notice a
        // whole interval past the threshold the habit review counts.
        let checkpoint = !self.checkpointed && elapsed_ms >= TURN_CHECKPOINT_MS;
        if checkpoint {
            self.checkpointed = true;
        }
        let landing = !self.landed && elapsed_ms >= TURN_LANDING_MS;
        if landing {
            self.landed = true;
        }
        if !landing && !checkpoint && elapsed_ms < self.next_ms {
            return None;
        }
        let seconds = elapsed_ms / 1000;
        let tool = if self.tool.is_empty() {
            "-"
        } else {
            self.tool.as_str()
        };
        let (notice, text) = match (landing, checkpoint) {
            (true, _) => (
                BudgetNotice::Landing,
                format!(
                    "agent-evolution chat: LANDING elapsed={seconds}s turn={} step={} tool={tool}: this turn already counts as a long turn (>= {}s); stop starting new steps and report, or end the turn now (no deadline will cancel it)",
                    self.turn,
                    self.step,
                    TURN_LANDING_MS / 1000
                ),
            ),
            (false, true) => (
                BudgetNotice::Checkpoint,
                format!(
                    "agent-evolution chat: CHECKPOINT elapsed={seconds}s turn={} step={} tool={tool}: land the work before starting another step (no deadline will cancel the turn)",
                    self.turn, self.step
                ),
            ),
            (false, false) => (
                BudgetNotice::Heartbeat,
                format!(
                    "agent-evolution chat: elapsed={seconds}s turn={} step={} tool={tool} (checkpoint at {}s)",
                    self.turn,
                    self.step,
                    TURN_CHECKPOINT_MS / 1000
                ),
            ),
        };
        self.next_ms = elapsed_ms.saturating_add(TURN_HEARTBEAT_MS);
        Some((notice, text))
    }

    pub(super) fn checkpointed(&self) -> bool {
        self.checkpointed
    }

    pub(super) fn landed(&self) -> bool {
        self.landed
    }
}

/// A background reporter for one turn. It is created only for an interactive
/// stderr, so JSON reports and captured test output stay byte-for-byte quiet.
pub(super) struct TurnWatch {
    pub(super) state: Arc<Mutex<TurnBudget>>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) handle: Option<thread::JoinHandle<()>>,
    pub(super) started: Instant,
    pub(super) enabled: bool,
}

impl TurnWatch {
    pub(super) fn start(enabled: bool) -> Self {
        let started = Instant::now();
        let state = Arc::new(Mutex::new(TurnBudget::new()));
        let stop = Arc::new(AtomicBool::new(false));
        if !enabled {
            return Self {
                state,
                stop,
                handle: None,
                started,
                enabled,
            };
        }
        let handle = {
            let state = Arc::clone(&state);
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(250));
                    let elapsed = started.elapsed().as_millis() as u64;
                    let notice = {
                        let mut budget = state.lock().unwrap_or_else(|e| e.into_inner());
                        budget.poll(elapsed)
                    };
                    if let Some((_, line)) = notice {
                        let mut stderr = std::io::stderr().lock();
                        let _ = writeln!(stderr, "{line}");
                        let _ = stderr.flush();
                    }
                }
            })
        };
        Self {
            state,
            stop,
            handle: Some(handle),
            started,
            enabled,
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn listener(&self) -> Option<agent_evolution_agent::dispatch::Listener> {
        if !self.enabled {
            return None;
        }
        let state = Arc::clone(&self.state);
        Some(Arc::new(
            move |view: &agent_evolution_agent::EventView<'_>| {
                let mut budget = state.lock().unwrap_or_else(|e| e.into_inner());
                budget.observe(view);
            },
        ))
    }

    /// Stop the reporter and print the final elapsed time. The join is what
    /// guarantees no heartbeat can appear after the turn summary.
    pub(super) fn finish(mut self) {
        if !self.enabled {
            return;
        }
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let (checkpointed, landed) = {
            let budget = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (budget.checkpointed(), budget.landed())
        };
        let _ = writeln!(
            std::io::stderr(),
            "agent-evolution chat: elapsed={}s total checkpoint={} landing={}",
            self.started.elapsed().as_secs(),
            if checkpointed { "yes" } else { "no" },
            if landed { "yes" } else { "no" }
        );
    }
}

/// Execute one agent turn over the real provider and log, then report it.
/// Ten parameters mirror the ten independent inputs of the Go `runChat` tail;
/// grouping them in a struct would hide that this is the single turn boundary.
#[allow(clippy::too_many_arguments)]
pub(super) fn execute_turn(
    opts: &ChatOptions,
    cfg: &Config,
    prompt: &str,
    model: &str,
    session_id: &str,
    sandbox: SandboxMode,
    workspace: &str,
    approve: ApproveMode,
    goal_open: bool,
    // The operator's pause switch for this turn. The non-goal path has nobody to
    // pause it, so it passes `agent_evolution_agent::Cancel::default()`; a goal run passes
    // the token its Ctrl-C handler flips, so a pause stops the round in flight
    // and the loop can then end the goal before the next one begins.
    cancel: agent_evolution_agent::Cancel,
    // When this turn is a goal round, the reservation the loop opened it with.
    // A `pre-step` hook re-checks it against the log before every model call, so
    // a superseded or ended goal stops the round instead of spending more calls.
    fence: Option<agent_evolution_goal::Reservation>,
    // Retry identity: the attempt this turn records and the earlier turn it
    // retries. Zero on both is a first attempt and leaves both fields out.
    turn_attempt: u32,
    retry_of: u32,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> std::result::Result<i32, i32> {
    // Which pack this turn runs under. The flag is refused here, before the
    // sessions directory exists: a usage error must not leave a log behind
    // (cli.md §2.3, exit 2). The log is folded further down, once its path is
    // known, because a pack recorded there wins over the flag.
    let packs = crate::workbenches::load(cfg);
    for note in &packs.notes {
        let _ = writeln!(stderr, "agent-evolution chat: {note}");
    }
    let asked = opts.workbench.trim();
    if !asked.is_empty() && packs.set.get(asked).is_none() {
        let known: Vec<&str> = packs
            .set
            .workbenches()
            .iter()
            .map(|pack| pack.slug.as_str())
            .collect();
        let _ = writeln!(
            stderr,
            "agent-evolution chat: unknown --workbench {asked:?}: this build offers {}",
            known.join(", ")
        );
        return Err(EXIT_USAGE);
    }
    let fallback = if asked.is_empty() {
        crate::workbenches::DEFAULT_SLUG
    } else {
        asked
    };

    let remote = match crate::remote::resolve(
        crate::remote::Flags {
            target: &opts.ssh,
            workspace: &opts.ssh_workspace,
            port: opts.ssh_port,
            identity: &opts.ssh_identity,
        },
        sandbox,
    ) {
        Ok(remote) => remote,
        Err(err) => {
            let _ = writeln!(stderr, "agent-evolution chat: {err}");
            return Err(EXIT_USAGE);
        }
    };
    if let Some(remote) = &remote {
        let _ = writeln!(
            stderr,
            "agent-evolution chat: remote shell on {} at {}; {}",
            remote.target(),
            remote.workspace(),
            if opts.ssh_fs {
                "fs_* tools operate on that host"
            } else {
                "the fs.* tools still use the local workspace"
            }
        );
    }
    let remote_sandbox = if opts.ssh_sandbox {
        remote.as_ref().map(|remote| {
            let sandbox = remote.probe_sandbox();
            match &sandbox {
                agent_evolution_tool::RemoteSandbox::Bubblewrap { .. } => {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution chat: remote sandbox on {}: bubblewrap, workspace-write",
                        remote.target()
                    );
                }
                agent_evolution_tool::RemoteSandbox::Unavailable { reason } => {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution chat: remote sandbox unavailable on {}: {reason}; shell will refuse to run",
                        remote.target()
                    );
                }
            }
            sandbox
        })
    } else {
        None
    };

    let (provider, provider_name) = crate::build_provider(cfg)
        .map_err(|e| runtime_error_str(stderr, &format!("no LLM provider: {}", e.message())))?;

    let mut spec = SandboxSpec::new(sandbox);
    spec.workspace = workspace.to_string();
    // Tools need their own configuration (`~/.gitconfig`, `%APPDATA%`) and a scratch
    // directory, or a contained process is correct and useless. The list lives in
    // `grants.rs` where it can be read and replaced from `config.json`.
    let grants = crate::grants::effective(cfg);
    spec.extra_read = grants.read;
    spec.extra_write = grants.write;
    spec.allow_net = grants.allow_net;
    // Hold the enforcer for the turn: its Drop closes the sandbox hook. It is
    // handed to the tool set below as well, so every child process the `shell`
    // tool starts is submitted to it — without that, `--sandbox` only decided
    // which calls were asked about.
    let enforcer: Arc<dyn agent_evolution_sandbox::Enforcer> = Arc::from(
        agent_evolution_sandbox::new(spec, None)
            .map_err(|e| runtime_error_str(stderr, &format!("sandbox: {}", e.message())))?,
    );

    // An empty `data_dir` means "here", and every consumer below wants an actual
    // path: the log lives in `<data_dir>/sessions`, and a subagent session has to
    // land in the same tree rather than in whatever the process cwd happens to be.
    let data_dir = if cfg.data_dir.trim().is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(cfg.data_dir.trim())
    };
    let log_dir = data_dir.join("sessions");
    std::fs::create_dir_all(&log_dir)
        .map_err(|e| runtime_error_str(stderr, &format!("create sessions dir: {e}")))?;
    let log_path = log_dir.join(format!("{session_id}.jsonl"));

    if !opts.fork.is_empty() {
        let parent = log_dir.join(format!("{}.jsonl", opts.fork));
        if !parent.exists() {
            return Err(runtime_error_str(
                stderr,
                &format!("no such session {:?}: there is nothing to fork", opts.fork),
            ));
        }
        let fork_opts = agent_evolution_session::fork::ForkOptions {
            parent_path: parent,
            target_path: log_path.clone(),
            target_id: session_id.to_string(),
            at: 0,
        };
        match agent_evolution_session::fork::fork(fork_opts) {
            Ok(result) => {
                let _ = writeln!(
                    stderr,
                    "agent-evolution chat: forked {} at seq {} into session {} ({} events)",
                    opts.fork, result.forked_at_seq, session_id, result.events
                );
            }
            Err(e) => {
                return Err(runtime_error_str(stderr, e.message()));
            }
        }
    }

    if !opts.resume.is_empty() && !log_path.exists() {
        return Err(runtime_error_str(
            stderr,
            &format!(
                "no such session {:?}: {} does not exist",
                opts.resume,
                log_path.display()
            ),
        ));
    }

    let store = Arc::new(
        Store::open(&log_path, agent_evolution_session::store::configured())
            .map_err(|e| runtime_error_str(stderr, &format!("open session: {}", e.message())))?,
    );

    if !opts.resume.is_empty() {
        let snapshot = Projection::from_store(store.as_ref())
            .map_err(|e| runtime_error_str(stderr, &format!("read session: {}", e.message())))?;
        if let Some(pending) = snapshot.pending_approvals.first() {
            return Err(runtime_error_str(
                stderr,
                &format!(
                    "session {:?} is waiting for approval {:?}: answer it in `agent-evolution web`, or continue from a copy with `agent-evolution chat --fork {}`",
                    session_id, pending.id, session_id
                ),
            ));
        }
        if let Some(last) = snapshot.turns.last() {
            if last.end_seq == 0 {
                let event = step_event(
                    session_id,
                    last.number,
                    0,
                    EventType::TURN_END,
                    json!({
                        "reason": agent_evolution_agent::TURN_INTERRUPTED,
                        "steps": last.steps,
                    }),
                );
                store.append(&event).map_err(|e| {
                    runtime_error_str(stderr, &format!("close open turn: {}", e.message()))
                })?;
                let _ = writeln!(
                    stderr,
                    "agent-evolution chat: recovered session {}: closed turn {}, which a dead process left open",
                    session_id, last.number
                );
            }
        }
    }

    // Compaction runs before this turn opens, so the plan never treats the prompt
    // the user is waiting on as an open turn it could cut into. A failure here is
    // reported and the turn continues: the log is already correct either way.
    if !opts.no_compact && !opts.cache_friendly {
        let summarizer = ProviderSummarizer::new(Some(Arc::clone(&provider)), model);
        match agent_evolution_session::compact_log(&store, &summarizer, 0, COMPACT_MESSAGE_EVENTS) {
            Ok(true) => {
                if let Some((from, to)) = agent_evolution_session::last_compacted_span(&store) {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution chat: compacted seq {from}..{to} into a summary"
                    );
                }
            }
            Ok(false) => {}
            Err(e) => {
                let _ = writeln!(
                    stderr,
                    "agent-evolution chat: compaction skipped: {}",
                    e.message()
                );
            }
        }
    }

    let before_seq = store.last_seq();

    let store_log: Arc<dyn EventLog> = store.clone();
    let approver: Option<Arc<dyn Approver>> = match approve {
        ApproveMode::Never => None,
        ApproveMode::Always => Some(Arc::new(RecordingApprover::new(
            Arc::clone(&store_log),
            session_id.to_string(),
            Arc::new(AlwaysApprover),
            "flag:--approve=always",
            false,
        ))),
        ApproveMode::Prompt => Some(Arc::new(RecordingApprover::new(
            Arc::clone(&store_log),
            session_id.to_string(),
            Arc::new(PromptApprover::new()),
            "user",
            false,
        ))),
    };

    // A question needs a person on the other end of stdin. When stdin is a pipe,
    // the ask_user tool is not registered at all: a question nobody can answer
    // must be a missing tool, not a failing one.
    let asker: Option<Arc<dyn agent_evolution_tool::Asker>> = if std::io::stdin().is_terminal() {
        Some(Arc::new(StdinAsker::new(
            Arc::clone(&store_log),
            session_id.to_string(),
        )))
    } else {
        None
    };

    // The log decides; the flag only seeded a session that had recorded nothing
    // yet (events-v1 §4.0.14), so resuming a session that switched to `writing`
    // does not hand it back the shell because the operator forgot the flag.
    let slug = crate::workbenches::slug_in_force(&log_path, fallback)
        .map_err(|e| runtime_error_str(stderr, &format!("workbench: {}", e.message())))?;
    let pack = packs.set.get(&slug).ok_or_else(|| {
        runtime_error_str(
            stderr,
            &format!(
                "workbench: session {session_id} runs {slug:?}, which this build does not offer"
            ),
        )
    })?;
    let system = crate::memory_prompt::system_with_memory_query(
        Some(pack),
        &opts.system,
        &data_dir,
        workspace,
        prompt,
    );

    // The registry, the policy and the external bridges (MCP servers, skills,
    // subagent) are assembled in one place so `agent-evolution chat` and `agent-evolution web` cannot
    // drift about which tools exist or which of them ask first.
    let child_approver = if approve == ApproveMode::Always {
        approver.clone()
    } else {
        None
    };
    let wired = crate::wiring::build(crate::wiring::BuildOptions {
        cfg,
        log: Some(log_path.clone()),
        provider: Arc::clone(&provider),
        model: model.to_string(),
        data_dir: data_dir.clone(),
        workspace: workspace.to_string(),
        sandbox: sandbox.as_str().to_string(),
        remote: remote.clone(),
        remote_sandbox: remote_sandbox.clone(),
        remote_fs: if opts.ssh_fs { remote.clone() } else { None },
        exec_sandbox: Some(crate::exec_sandbox::tool_sandbox(Arc::clone(&enforcer))),
        approver,
        // Only a standing, non-interactive grant travels into children. A
        // prompt-mode child has no terminal, so it must keep failing closed.
        child_approver,
        mcp_auth: Some(Arc::new(crate::runtime_host::HostMcpAuth)),
        memory: Some(Arc::new(crate::memory_tool::MemoryTool::from_config(
            data_dir.clone(),
            cfg,
        ))),
        limits: DefaultLimits,
        system: system.clone(),
        parent_session: session_id.to_string(),
        goal: goal_open,
        workbench: Some(pack),
        asker,
    })
    .map_err(|e| runtime_error_str(stderr, &format!("wiring: {}", e.message())))?;
    for note in &wired.notes {
        let _ = writeln!(stderr, "agent-evolution chat: {note}");
    }
    // The catalog is rendered from the registry this process just built, so
    // the prompt cannot list a tool that the platform dropped. The earlier
    // `system` is still what subagents inherit; the main turn gets the catalog.
    let system = crate::memory_prompt::system_with_memory_query_and_tools(
        Some(pack),
        &opts.system,
        &data_dir,
        workspace,
        prompt,
        &wired.catalog(),
    );
    // A workbench that asks for no tools is a conversation pack. The executor
    // would still advertise its `batch` wrapper, so the adapter must not be
    // installed at all; otherwise a pure chat turn pays for a one-tool schema.
    let tool_less = opts.no_tools || pack.tools.is_empty();
    let auto_verify = (cfg.verify.after_edit
        && wired
            .executor()
            .specs()
            .iter()
            .any(|spec| spec.name == "verify"))
    .then(|| cfg.verify.only.clone());
    let tools: Option<Arc<dyn agent_evolution_agent::ToolRunner>> = if tool_less {
        None
    } else {
        let base: Arc<dyn agent_evolution_agent::ToolRunner> = Arc::new(ToolRunnerAdapter {
            executor: wired.executor(),
            auto_verify,
        });
        if pack.search {
            Some(Arc::new(
                agent_evolution_agent::search::SearchingRunner::new(base, pack.core.clone()),
            ))
        } else {
            Some(base)
        }
    };
    let tool_names: Vec<String> = tools
        .as_ref()
        .map(|runner| runner.specs().into_iter().map(|spec| spec.name).collect())
        .unwrap_or_default();
    if opts.cache_friendly {
        let specs = tools
            .as_ref()
            .map(|runner| runner.specs())
            .unwrap_or_default();
        report_cache_prefix(&log_path, &system, &specs, stderr);
    }

    let _ = writeln!(
        stderr,
        "agent-evolution chat: model={model} sandbox={} tools={} approve={}",
        sandbox.as_str(),
        tool_names.len(),
        match approve {
            ApproveMode::Never => "never",
            ApproveMode::Always => "always",
            ApproveMode::Prompt => "prompt",
        }
    );
    let _ = writeln!(stderr, "agent-evolution chat: session={session_id}");
    let _ = writeln!(stderr, "agent-evolution chat: log={}", log_path.display());

    let watch = TurnWatch::start(!opts.json && std::io::stderr().is_terminal());
    if watch.enabled() {
        let _ = writeln!(
            stderr,
            "agent-evolution chat: budget: elapsed every {}s, checkpoint at {}s, landing at {}s (advisory; nothing is cancelled)",
            TURN_HEARTBEAT_MS / 1000,
            TURN_CHECKPOINT_MS / 1000,
            TURN_LANDING_MS / 1000
        );
    }

    let delta = Arc::new(Mutex::new(DeltaState {
        buffer: Vec::new(),
        wrote: false,
        last_step: 0,
    }));
    let on_delta: agent_evolution_agent::DeltaHook = {
        let delta = Arc::clone(&delta);
        Arc::new(move |_turn, step, text| {
            let mut state = delta.lock().unwrap_or_else(|e| e.into_inner());
            if state.wrote && step != state.last_step {
                state.buffer.push(b'\n');
            }
            state.last_step = step;
            if !text.is_empty() {
                state.wrote = true;
            }
            state.buffer.extend_from_slice(text.as_bytes());
        })
    };

    let log: Arc<dyn EventLog> = store.clone();
    let mut agent_opts = AgentOptions::new(
        Arc::clone(&provider),
        log,
        model.to_string(),
        session_id.to_string(),
        workspace.to_string(),
    );
    agent_opts.system = system;
    agent_opts.workbench = slug.clone();
    agent_opts.tools = tools;
    agent_opts.turn_attempt = turn_attempt;
    agent_opts.retry_of = retry_of;
    // Zero is the operator's explicit "no step cap" spelling. The loop still
    // needs a finite loop bound and a checkpoint offset, so widen it to the
    // largest representable count instead of introducing a second Option in
    // the agent's public options.
    if let Some(steps) = opts.max_steps_cap {
        agent_opts.max_steps = if steps == 0 { usize::MAX } else { steps };
    }
    // The loop checks this between steps; a pause set here stops the round at its
    // next boundary rather than at the next process boundary.
    agent_opts.cancel = cancel;
    // An attachment is stored, not understood, until something reads the blob
    // back for the model. This is that something; without it the bytes are
    // recorded and never seen.
    agent_opts.attachments = Some(crate::attachments::parts_hook_with_remote(
        &data_dir,
        Some(PathBuf::from(workspace)),
        if opts.ssh_fs {
            remote
                .clone()
                .map(agent_evolution_tool::builtin::remote_fs::RemoteFs::new)
        } else {
            None
        },
    ));
    // Blocks written by an earlier turn are addresses into this log, so the
    // window shrinks here and nowhere else. Read once per turn, before the run:
    // what a turn sends is decided at that moment.
    agent_opts.hidden = Some(Arc::new(crate::context_tools::hidden_hook(&log_path)));
    // A loaded plugin may have contributed a `before_turn` hook; the seam is
    // inert (and writes no `hook/rewrite`) when the set is empty.
    agent_opts.hooks = wired.hooks().clone();
    // Where this turn's requests go, as a label for `request/context`, and what
    // that line promises about its prompt cache: one call, because the policy is
    // looked up by that label and splitting the two is how they drift.
    crate::cachewire::apply(&mut agent_opts, cfg, &provider_name);
    crate::contextwire::apply(&mut agent_opts, cfg);
    let mut dispatch = crate::telemetry::dispatch(session_id, model, &provider_name);
    if let Some(listener) = watch.listener() {
        dispatch = dispatch.on_emit(listener);
    }
    agent_opts.dispatch = dispatch;
    // A goal round carries its reservation; the fence re-checks it at each step.
    if let Some(reservation) = fence {
        if goal_open {
            agent_opts
                .hooks
                .push(crate::goalfence::hook(&log_path, reservation));
        }
    }
    if !opts.json {
        agent_opts.on_delta = Some(on_delta);
    }
    let agent = Agent::new(agent_opts)
        .map_err(|e| runtime_error_str(stderr, &format!("agent: {}", e.message())))?;
    let (result, run_err) = agent.run(prompt);
    watch.finish();

    let agent_evolution_agent::TurnFacts {
        usage,
        approvals,
        ask_denied,
        no_approver,
        errors,
    } = agent_evolution_agent::turn_facts(
        store.as_ref(),
        result.turn,
        agent_evolution_tool::executor::CODE_NO_APPROVER,
    );
    let approvals: Vec<ChatApproval> = approvals.into_iter().map(Into::into).collect();
    let appended = store.last_seq().saturating_sub(before_seq);
    let cancelled = run_err
        .as_ref()
        .map(agent_evolution_agent::is_cancelled)
        .unwrap_or(false)
        || result.reason == agent_evolution_agent::TURN_CANCELLED
        || result.reason == agent_evolution_agent::STOP_CANCELLED;

    if opts.json {
        let mut usage_json = json!({
            "inputTokens": usage.input_tokens,
            "outputTokens": usage.output_tokens,
            "cacheReadTokens": usage.cache_read_tokens,
            "cacheWriteTokens": usage.cache_write_tokens,
        });
        // 未命中输入是 §4.0.15 才有的成员：没报就是没有，绝不补 0——0 的含义是
        // 「全部命中」，和「这个 provider 不报」是两件事。
        if let Some(uncached) = usage.uncached_input_tokens {
            usage_json["uncachedInputTokens"] = json!(uncached);
        }
        let errors_json: Vec<Value> = errors
            .iter()
            .map(|error| {
                json!({
                    "code": error.code,
                    "category": error.category,
                    "retryable": error.retryable,
                    "message": error.message,
                    "nextAction": error.next_action,
                })
            })
            .collect();
        let no_approver_json = no_approver.as_ref().map(|denied| {
            json!({
                "callId": denied.call_id,
                "tool": denied.tool,
                "target": denied.target,
            })
        });
        let report = json!({
            "turn": result.turn,
            "reason": result.reason,
            "steps": result.steps,
            "text": result.text,
            "usage": usage_json,
            "events": appended,
            "tools": tool_names,
            "approvals": approvals,
            "noApprover": no_approver_json,
            "errors": errors_json,
        });
        let _ = writeln!(
            stdout,
            "{}",
            serde_json::to_string(&report).unwrap_or_default()
        );
    } else {
        let state = delta.lock().unwrap_or_else(|e| e.into_inner());
        let _ = stdout.write_all(&state.buffer);
        drop(state);
        if !result.text.is_empty() && !result.text.ends_with('\n') {
            let _ = stdout.write_all(b"\n");
        }
    }

    let _ = writeln!(
        stderr,
        "agent-evolution chat: turn={} steps={} reason={} usage in={} out={} total={}",
        result.turn,
        result.steps,
        result.reason,
        usage.input_tokens,
        usage.output_tokens,
        usage.input_tokens + usage.output_tokens
    );
    if approve == ApproveMode::Never && ask_denied {
        match &no_approver {
            Some(denied) => {
                let _ = writeln!(
                    stderr,
                    "agent-evolution chat: {} needed approval for {} but --approve=never refused it: rerun with --approve=prompt to answer it, or --approve=always to allow every call (the turn itself succeeded)",
                    denied.tool, denied.target
                );
            }
            None => {
                let _ = stderr.write_all(NO_APPROVER_HINT.as_bytes());
            }
        }
    }
    for error in &errors {
        let _ = writeln!(
            stderr,
            "agent-evolution chat: error category={} code={} retryable={} next={}",
            error.category,
            if error.code.is_empty() {
                "-"
            } else {
                error.code.as_str()
            },
            error.retryable,
            error.next_action
        );
    }

    // The model may have called the `memory` tool during the turn; it often
    // does not. This second, tool-free call is the safety net that makes
    // memory independent of the model remembering to use memory. It runs only
    // after a completed turn, and a failure is a note, never a failed turn.
    if !cancelled && run_err.is_none() && result.reason == agent_evolution_agent::TURN_COMPLETED {
        if let Some(extractor) = crate::memory_extract::MemoryExtractor::from_config(
            Arc::clone(&provider),
            model.to_string(),
            data_dir.clone(),
            workspace.to_string(),
            cfg,
        ) {
            let assistant = result
                .final_answer
                .as_deref()
                .unwrap_or(result.last_text.as_str());
            match extractor.extract_after_turn(prompt, assistant) {
                Ok(entries) if !entries.is_empty() => {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution chat: memory auto-extract stored {} entr{}",
                        entries.len(),
                        if entries.len() == 1 { "y" } else { "ies" }
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution chat: memory auto-extract skipped: {}",
                        error.message()
                    );
                }
            }
        }
    }

    if cancelled {
        let _ = stderr.write_all(b"\n");
        return Ok(EXIT_INTERRUPTED);
    }
    if let Some(err) = run_err {
        let _ = writeln!(stderr, "agent-evolution chat: {}", err.message());
        return Ok(EXIT_FAILURE);
    }
    Ok(EXIT_OK)
}
