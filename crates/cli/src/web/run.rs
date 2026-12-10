//! `run`: bind loopback, start the server and keep it alive until interrupted.

use super::*;

/// Run `agent-evolution web`.
pub fn run(args: &[String], _stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    run_inner(args, stderr)
}

pub(super) fn run_inner(args: &[String], stderr: &mut dyn Write) -> i32 {
    let opts = match parse_web_flags(args, stderr) {
        Ok(opts) => opts,
        Err(code) => return code,
    };
    if !opts.positionals.is_empty() {
        return usage_error(
            stderr,
            &format!(
                "unexpected argument {:?}: the command takes flags only",
                opts.positionals[0]
            ),
        );
    }
    if opts.addr.trim().is_empty() {
        return runtime_error(stderr, "--addr must not be empty");
    }
    let approve = match web_approve_mode(&opts.approve, stderr) {
        Ok(mode) => mode,
        Err(code) => return code,
    };

    let (cfg, config_path) = match load_config(stderr) {
        Ok(cfg) => cfg,
        Err(code) => return code,
    };

    // Resolved once per process, and the same set the catalog route will report:
    // a panel that offered a pack the runner cannot build would be a lie the
    // operator only discovers after sending a message.
    let packs = crate::workbenches::load(&cfg);
    for note in &packs.notes {
        let _ = writeln!(stderr, "agent-evolution web: {note}");
    }
    let workbench = if opts.workbench.trim().is_empty() {
        crate::workbenches::DEFAULT_SLUG.to_string()
    } else {
        opts.workbench.trim().to_string()
    };
    if packs.set.get(&workbench).is_none() {
        let known: Vec<&str> = packs
            .set
            .workbenches()
            .iter()
            .map(|pack| pack.slug.as_str())
            .collect();
        return usage_error(
            stderr,
            &format!(
                "unknown --workbench {workbench:?}: this build offers {}",
                known.join(", ")
            ),
        );
    }

    let workspace = if opts.workspace.trim().is_empty() {
        match std::env::current_dir() {
            Ok(dir) => dir,
            Err(e) => return runtime_error(stderr, &format!("workspace: {e}")),
        }
    } else {
        PathBuf::from(opts.workspace.trim())
    };
    let workspace = match workspace.canonicalize() {
        Ok(dir) if dir.is_dir() => dir,
        Ok(dir) => {
            return runtime_error(
                stderr,
                &format!("workspace {} is not a directory", dir.display()),
            )
        }
        Err(e) => return runtime_error(stderr, &format!("workspace: {e}")),
    };
    // `canonicalize` on Windows returns an extended-length path (`\\?\E:\...`).
    // `cmd.exe` does not accept that as a working directory: it prints the
    // "UNC paths are not supported" warning and falls back to the Windows
    // directory, so the shell tool would run in the wrong place even though the
    // workspace is correct. Keep the plain spelling in the value every child and
    // every session record receives; path resolution still works without it.
    let workspace = plain_workspace(workspace);
    let workspace_str = workspace.to_string_lossy().to_string();

    let model = if opts.model.trim().is_empty() {
        cfg.model.trim().to_string()
    } else {
        opts.model.trim().to_string()
    };
    if model.is_empty() {
        return runtime_error(
            stderr,
            "no model configured: pass --model <name> or set \"model\" in config.json",
        );
    }
    // The model line is process state. The provider admin writes this pair;
    // every WebRunner reads it before building or reusing a resident host.
    let runtime_model = Arc::new(Mutex::new(model.clone()));
    let model_epoch = Arc::new(AtomicU64::new(0));
    // Seeded from the saved row so a level chosen in settings under a previous
    // process is what the first turn after this start asks for.
    let runtime_effort = Arc::new(Mutex::new(
        cfg.model_defaults_for(&model)
            .map(|row| row.reasoning_effort.trim().to_string())
            .unwrap_or_default(),
    ));

    // The label names the primary endpoint; fallback routes are only visited
    // when it cannot open a stream, and that fact is in the error if they fail.
    let (provider, provider_name): (Arc<dyn Provider>, String) = match crate::build_provider(&cfg) {
        Ok(built) => built,
        Err(e) => return runtime_error(stderr, &format!("no LLM provider: {}", e.message())),
    };

    let sandbox_raw = if opts.sandbox.trim().is_empty() {
        cfg.sandbox.as_str()
    } else {
        opts.sandbox.trim()
    };
    let sandbox = match mode_from_str(sandbox_raw) {
        Some(mode) => mode,
        None => {
            return usage_error(
                stderr,
                &format!(
                "invalid --sandbox {sandbox_raw:?}: use read-only, workspace-write or full-access"
            ),
            )
        }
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
        Err(err) => return usage_error(stderr, &err),
    };
    if opts.ssh_fs && remote.is_none() {
        return usage_error(
            stderr,
            "--ssh-fs requires --ssh <target> and --ssh-workspace <dir>",
        );
    }
    if opts.ssh_sandbox && remote.is_none() {
        return usage_error(
            stderr,
            "--ssh-sandbox requires --ssh <target> and --ssh-workspace <dir>",
        );
    }
    if let Some(remote) = &remote {
        if opts.ssh_fs {
            let _ = writeln!(
                stderr,
                "agent-evolution web: remote workspace on {} at {}; the file panel, editor, diff, search, terminal and fs.* tools use it",
                remote.target(),
                remote.workspace()
            );
            if let Err(error) = crate::remote::check_remote_workspace(remote) {
                return runtime_error(stderr, &format!("remote workspace check: {error}"));
            }
        } else {
            let _ = writeln!(
                stderr,
                "agent-evolution web: remote shell on {} at {}; the fs.* tools and the browser terminal still use the local workspace",
                remote.target(),
                remote.workspace()
            );
            if let Err(error) = crate::remote::check_shared_workspace(remote, &workspace) {
                return runtime_error(stderr, &format!("remote workspace check: {error}"));
            }
        }
    }

    let mut enforcer_spec = SandboxSpec::new(sandbox);
    enforcer_spec.workspace = workspace_str.clone();
    // Same grants as `chat`: a browser session's tools are the same tools.
    let grants = crate::grants::effective(&cfg);
    enforcer_spec.extra_read = grants.read;
    enforcer_spec.extra_write = grants.write;
    enforcer_spec.allow_net = grants.allow_net;
    // Held, not dropped: the terminal installs it on every command it runs. It
    // used to be bound to `_enforcer` and never used, which meant `--sandbox`
    // constrained nothing about a child process — only which tools the policy
    // layer would offer. Keeping the value here is what makes the terminal
    // stricter than the `shell` tool rather than merely equivalent.
    let enforcer: Arc<dyn agent_evolution_sandbox::Enforcer> =
        match agent_evolution_sandbox::new(enforcer_spec, None) {
            Ok(enforcer) => Arc::from(enforcer),
            Err(e) => return runtime_error(stderr, &format!("sandbox: {}", e.message())),
        };

    let data_dir = if cfg.data_dir.trim().is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(cfg.data_dir.trim())
    };
    let ssh_fs = opts.ssh_fs;
    let remote_sandbox = if opts.ssh_sandbox {
        remote.as_ref().map(|remote| {
            let sandbox = remote.probe_sandbox();
            match &sandbox {
                agent_evolution_tool::RemoteSandbox::Bubblewrap { .. } => {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution web: remote sandbox on {}: bubblewrap, workspace-write",
                        remote.target()
                    );
                }
                agent_evolution_tool::RemoteSandbox::Unavailable { reason } => {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution web: remote sandbox unavailable on {}: {reason}; shell will refuse to run",
                        remote.target()
                    );
                }
            }
            sandbox
        })
    } else {
        None
    };
    // The panel, the editor and the model's `fs_*` tools must be the same tree.
    // Both are built from this one value; `None` keeps the ADR-0006 shared-tree
    // behaviour and therefore the local backend.
    let remote_fs = if ssh_fs { remote.clone() } else { None };
    let remote_terminal = remote_fs.clone();
    let workspace_backend = remote_fs
        .as_ref()
        .map(|remote| crate::remote_workspace::remote_backend(remote.clone()));
    // The terminal and every session's tool set already share this enforcer.
    // The maintenance panel uses the same one for git, so a worktree action is
    // constrained exactly like the model's `worktree` call.
    let exec_sandbox: Option<Arc<dyn agent_evolution_exec::Sandbox>> =
        Some(crate::exec_sandbox::tool_sandbox(Arc::clone(&enforcer)));
    let mut server_options = ServerOptions {
        addr: opts.addr.trim().to_string(),
        data_dir: PathBuf::from(cfg.data_dir.trim()),
        version: VERSION.to_string(),
        // Saving a buffer is allowed exactly when the session's own sandbox is
        // allowed to write. A read-only session whose tools cannot change a file
        // must not offer an editor that can: the two surfaces would then disagree
        // about what the session is, and the quieter one would win.
        workspace_write: sandbox != SandboxMode::ReadOnly,
        workspace_backend,
        // The terminal is offered on the same judgement as saving a file, and
        // for the same reason: a read-only session that cannot write through its
        // tools must not offer a shell that can, or the quieter surface wins.
        new_terminal: if sandbox == SandboxMode::ReadOnly {
            None
        } else if let Some(remote) = remote_terminal {
            Some(Arc::new(move |_session: &str| {
                Arc::new(crate::terminal::RemoteTerminal::new(remote.clone()))
                    as Arc<dyn agent_evolution_server::api::TerminalRunner>
            }))
        } else {
            let enforcer = Arc::clone(&enforcer);
            Some(Arc::new(move |_session: &str| {
                Arc::new(crate::terminal::Terminal::new(Arc::clone(&enforcer)))
                    as Arc<dyn agent_evolution_server::api::TerminalRunner>
            }))
        },
        // A snapshot, not a query: plugins are loaded once, so what the model
        // can reach does not change while this process runs. Discovering it here
        // keeps `agent-evolution-server` free of the four crates that would be needed.
        capabilities: crate::capabilities::report(
            &cfg,
            &crate::capabilities::Facts {
                mode: sandbox.as_str(),
                workspace: &workspace_str,
                model: &model,
                data_dir: &data_dir,
            },
        ),
        // The model line is process state, not session state. The snapshot is
        // taken here because this is the layer allowed to read `config.json`
        // and the token file; the server only serialises it.
        providers: crate::providers::report(&cfg, &model),
        // The read-only environment report. It runs the same checks as the CLI,
        // including the configured base URL, and never mutates anything; the
        // server only owns the HTTP response.
        doctor_admin: Some(std::sync::Arc::new(crate::doctoradmin::DoctorAdmin)
            as agent_evolution_server::doctor_route::AdminHandle),
        // The derived index. The CLI resolves the data directory and runs the
        // same commands as `agent-evolution index`; the server never opens SQLite.
        index_admin: Some(
            std::sync::Arc::new(crate::indexadmin::IndexAdmin::default())
                as agent_evolution_server::index_route::AdminHandle,
        ),
        // The write half of the same panel. It owns `config.json` and the token
        // file; the server only sees the trait and never learns either path.
        provider_admin: Some(std::sync::Arc::new(
            crate::provideradmin::ProviderAdmin::with_runtime_state(
                config_path,
                cfg.clone(),
                Arc::clone(&runtime_model),
                Arc::clone(&model_epoch),
                Arc::clone(&runtime_effort),
            ),
        )
            as agent_evolution_server::providers_route::AdminHandle),
        // The same boundary for worktrees and checkpoints: the CLI owns the
        // process runner and snapshot bodies; the server only sees the trait.
        maintenance_admin: Some(std::sync::Arc::new(crate::maintenance::Maintenance::new(
            data_dir.clone(),
            exec_sandbox.clone(),
        ))
            as agent_evolution_server::maintenance_route::AdminHandle),
        // The native folder chooser. This process draws on the same desktop the
        // browser is on, so it is the only side that can hand back an absolute
        // path; the server just starts a job and polls it.
        folder_admin: Some(
            std::sync::Arc::new(crate::folderdialog::FolderDialog::default())
                as agent_evolution_server::folder_route::AdminHandle,
        ),
        // Prompting a child and dispatching a team re-enter this same binary.
        // A process that cannot find itself still serves every read route; the
        // two writes answer 501 rather than guessing another executable.
        control_admin: crate::control::Control::new(data_dir.clone())
            .ok()
            .map(|control| {
                std::sync::Arc::new(control) as agent_evolution_server::control_route::AdminHandle
            }),
        // The packs this process can run, handed over for the same reason as
        // `capabilities`. The catalog carries no prompt body: the prompt belongs
        // to the model, not to a browser that only picks.
        workbenches: crate::workbenches::infos(&packs.set),
        default_workbench: workbench.clone(),
        approvals: approve.allowed(),
        default_approve: approve.as_str().to_string(),
        ..Default::default()
    };

    // The runner factory needs the server, which does not exist until after
    // Server::new; share a slot and fill it immediately after construction.
    // The runner factory cannot see `cfg` closures cheaply, and every turn
    // rebuilds the tool set (the approver is bound to one session log), so hand
    // the shared pieces over as owned values.
    // The same enforcer the terminal installs, handed to each session's tool set.
    // It was built above because the maintenance panel also uses it.
    let cfg = Arc::new(cfg);
    let server_slot: Arc<Mutex<Option<Arc<agent_evolution_server::Server>>>> =
        Arc::new(Mutex::new(None));
    {
        let slot = Arc::clone(&server_slot);
        let provider = Arc::clone(&provider);
        let model = model.clone();
        let workspace_str = workspace_str.clone();
        let cfg = Arc::clone(&cfg);
        let data_dir = data_dir.clone();
        let exec_sandbox = exec_sandbox.clone();
        let remote = remote.clone();
        let remote_fs = remote_fs.clone();
        let workbenches = Arc::clone(&packs.set);
        let selected = workbench.clone();
        // The server asks for a runner on every message. A fresh WebRunner would
        // also mean a fresh HostCache, so the resident agent (and its frozen
        // system prompt) would die at every turn boundary. Keep one runner per
        // session, bounded by the same capacity policy as the hosts; a runner
        // that falls out here drops its hosts and MCP children with it.
        let runners: Arc<SessionRunnerCache> = Arc::new(Mutex::new(Vec::new()));
        let max_runners = cfg.web.max_resident_sessions as usize;
        server_options.new_runner = Some(Arc::new(move |session_id: &str| {
            let mut cache = runners.lock().expect("web: runner cache poisoned");
            if let Some(index) = cache.iter().position(|(id, _)| id == session_id) {
                let entry = cache.remove(index);
                let runner = Arc::clone(&entry.1);
                cache.push(entry);
                return runner;
            }
            drop(cache);

            let server = slot
                .lock()
                .expect("web: server slot poisoned")
                .as_ref()
                .cloned()
                .expect("web: runner created before server was ready");
            let runner: Arc<dyn TurnRunner> = Arc::new(
                WebRunner::new(
                    server,
                    Arc::clone(&provider),
                    provider_name.clone(),
                    model.clone(),
                    workspace_str.clone(),
                    sandbox,
                    approve,
                    TurnEnv {
                        cfg: Arc::clone(&cfg),
                        data_dir: data_dir.clone(),
                        system: String::new(),
                        workbenches: Arc::clone(&workbenches),
                        selected: selected.clone(),
                    },
                )
                .with_model_state(Arc::clone(&runtime_model), Arc::clone(&model_epoch))
                .with_effort_state(Arc::clone(&runtime_effort))
                .with_exec_sandbox(exec_sandbox.clone())
                .with_remote(remote.clone())
                .with_remote_sandbox(remote_sandbox.clone())
                .with_remote_fs(remote_fs.clone()),
            );

            let mut cache = runners.lock().expect("web: runner cache poisoned");
            // Another request may have won the race while this runner was built;
            // the server serialises one session, but the cache must not keep two.
            if let Some((_, existing)) = cache.iter().find(|(id, _)| id == session_id) {
                return Arc::clone(existing);
            }
            if max_runners > 0 && cache.len() >= max_runners {
                cache.remove(0);
            }
            cache.push((session_id.to_string(), Arc::clone(&runner)));
            runner
        }));
    }

    let server = match agent_evolution_server::Server::new(server_options) {
        Ok(server) => Arc::new(server),
        Err(e) => return runtime_error(stderr, &format!("server: {}", e.message())),
    };
    *server_slot.lock().expect("web: server slot poisoned") = Some(Arc::clone(&server));

    let (serve_tx, serve_rx) = std::sync::mpsc::channel::<Result<()>>();
    {
        let server = Arc::clone(&server);
        thread::spawn(move || {
            let result = server.listen_and_serve();
            let _ = serve_tx.send(result);
        });
    }

    // Wait for the listener to bind. A non-loopback address fails fast with the
    // server's exact refusal message; that must reach stderr as a runtime error.
    let deadline = Instant::now() + READY_TIMEOUT;
    let bound_addr = loop {
        if let Ok(result) = serve_rx.try_recv() {
            match result {
                Ok(()) => {
                    return runtime_error(stderr, "server stopped before it was ready");
                }
                Err(e) => return runtime_error(stderr, e.message()),
            }
        }
        if let Some(addr) = server.addr() {
            break addr;
        }
        if Instant::now() >= deadline {
            let _ = server.shutdown();
            return runtime_error(stderr, "server did not start within 5s");
        }
        thread::sleep(Duration::from_millis(25));
    };

    let request = CreateSessionRequest {
        workspace: workspace_str.clone(),
        model: Some(model.clone()),
        profile: None,
        // Written into `session/start` by the server, so the log — not this
        // process — is what says which pack the session began in.
        workbench: Some(workbench.clone()),
        // The startup session begins under the process default; the browser
        // may narrow it when it creates later sessions.
        approve: None,
    };

    // Sweep before creating: a crashed session for this workspace would answer
    // `409`, and every other crashed session would read `running` forever in
    // the sidebar. The lease still decides; a live host is skipped.
    match recover_dead_turns(&server, &data_dir) {
        Ok(recovered) => {
            for open in &recovered {
                let _ = writeln!(
                    stderr,
                    "agent-evolution web: recovered session {}: closed turn {} ({} step(s)) a dead process left open (workspace {})",
                    open.session_id, open.turn, open.steps, open.workspace
                );
            }
            if !recovered.is_empty() {
                let _ = writeln!(
                    stderr,
                    "agent-evolution web: recovered {} unfinished turn(s); each session can retry it from the browser",
                    recovered.len()
                );
            }
        }
        Err(e) => {
            let _ = server.shutdown();
            return runtime_error(
                stderr,
                &format!("recover unfinished turns: {}", e.message()),
            );
        }
    }

    let mut retried = false;
    let session: CreateSessionResponse = loop {
        match server.create_session(&request) {
            Ok(response) => break response,
            Err(e) if e.kind() == agent_evolution_core::ErrorKind::Conflict && !retried => {
                retried = true;
                match recover_conflicting_session(&server, &data_dir, &workspace_str) {
                    Ok(Some((old_id, turn, steps))) => {
                        let _ = writeln!(
                            stderr,
                            "agent-evolution web: recovered session {old_id}: closed turn {turn} ({steps} step(s)) a dead process left open"
                        );
                    }
                    Ok(None) => {
                        let _ = server.shutdown();
                        return runtime_error(
                            stderr,
                            "a session for this workspace is already active but has no open turn to recover",
                        );
                    }
                    Err(recover) => {
                        let _ = server.shutdown();
                        return runtime_error(
                            stderr,
                            &format!("recover session: {}", recover.message()),
                        );
                    }
                }
            }
            Err(e) => {
                let _ = server.shutdown();
                return runtime_error(stderr, e.message());
            }
        }
    };
    let session_id = session.session.id;
    match recover_open_turn(&server, &data_dir, &session_id) {
        Ok(Some((turn, steps))) => {
            let _ = writeln!(
                stderr,
                "agent-evolution web: recovered session {session_id}: closed turn {turn} ({steps} step(s)) a dead process left open"
            );
        }
        Ok(None) => {
            if let Err(e) = ensure_session_available(&data_dir, &session_id) {
                let _ = server.shutdown();
                return runtime_error(stderr, &format!("session unavailable: {}", e.message()));
            }
        }
        Err(e) => {
            let _ = server.shutdown();
            return runtime_error(stderr, &format!("recover session: {}", e.message()));
        }
    }
    let base_url = format!("http://{bound_addr}");
    let open_url = format!("{base_url}/?token={}#/s/{session_id}", server.token());

    let _ = writeln!(stderr, "agent-evolution web: serving {base_url}");
    let _ = writeln!(
        stderr,
        "agent-evolution web: session={session_id} model={model} workspace={workspace_str} sandbox={} approve={} workbench={workbench}",
        sandbox.as_str(),
        approve.as_str()
    );
    let _ = writeln!(stderr, "agent-evolution web: open {open_url}");

    let (shutdown_tx, shutdown_rx) = std::sync::mpsc::channel::<()>();
    let signals = Arc::new(AtomicUsize::new(0));
    {
        let signals = Arc::clone(&signals);
        let shutdown_tx = shutdown_tx.clone();
        // A second install (e.g. in tests) is harmless; keep the first handler.
        let _ = ctrlc::set_handler(move || {
            let count = signals.fetch_add(1, Ordering::SeqCst) + 1;
            if count >= 2 {
                std::process::exit(130);
            }
            let _ = shutdown_tx.send(());
        });
    }

    if !opts.no_browser {
        let url = open_url.clone();
        thread::spawn(move || open_browser(&url));
    }

    // Serve until Ctrl+C or the server thread ends. A second Ctrl+C exits 130.
    let code = loop {
        match shutdown_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(()) => {
                let _ = server.shutdown();
                break EXIT_OK;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if serve_rx.try_recv().is_ok() {
                    break EXIT_OK;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break EXIT_OK,
        }
    };
    // Drain the server thread so the listener is fully closed before return.
    let _ = serve_rx.recv_timeout(READY_TIMEOUT);
    code
}

/// Strip the Windows extended-length prefix that child processes cannot use as
/// a current directory. UNC paths keep their `\\server\share` spelling.
pub(super) fn plain_workspace(path: std::path::PathBuf) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let value = path.to_string_lossy();
        if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
            return std::path::PathBuf::from(format!(r"\\{}", rest));
        }
        if let Some(rest) = value.strip_prefix(r"\\?\") {
            return std::path::PathBuf::from(rest);
        }
    }
    path
}
