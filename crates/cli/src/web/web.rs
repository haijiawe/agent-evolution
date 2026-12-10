//! `agent-evolution web` — serve the browser UI on loopback.
//!
//! Layer L3. Ported from `forge-go/cmd/forge/web.go`. The server owns every log
//! append; this runner owns only the model loop and answering approvals by
//! polling the log through a DecisionWatcher. Prompt events are written by the
//! HTTP layer, so the agent adopts the open turn (`prompt_recorded = true`).

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use agent_evolution_agent::{Agent, EventLog, Options as AgentOptions, ProviderSummarizer};
use agent_evolution_config::Config;
use agent_evolution_core::{event::parse_log, Event, EventType, Result};
use agent_evolution_llm::Provider;
use agent_evolution_protocol::decision;
use agent_evolution_protocol::{CreateSessionRequest, CreateSessionResponse};
use agent_evolution_sandbox::{mode_from_str, Mode as SandboxMode, Spec as SandboxSpec};
use agent_evolution_server::{CancelToken, Options as ServerOptions, TurnContext, TurnRunner};
use agent_evolution_session::{DecisionWatcher, Projection};

use agent_evolution_tool::truncate::DefaultLimits;
use agent_evolution_tool::{ApprovalRequest, Approver};
use serde_json::json;

use crate::chat::{AlwaysApprover, RecordingApprover, ToolRunnerAdapter};
use crate::reorder_flags;
use crate::resident::SessionLease;
use crate::VERSION;

const EXIT_OK: i32 = 0;
const EXIT_FAILURE: i32 = 1;
const EXIT_USAGE: i32 = 2;

const WEB_USAGE: &str = "usage: agent-evolution web [flags]\n\n\
Serve the browser UI on loopback (default 127.0.0.1:8420).\n\n\
  --addr <host:port>  listen address (loopback only)\n\
  --model <name>      model to use (otherwise config.json's \"model\")\n\
  --workspace <dir>   workspace root (default current directory)\n\
  --no-browser        do not open the browser\n\
  --sandbox <mode>    read-only, workspace-write or full-access\n\
  --ssh <target>      run shell commands on an OpenSSH host (requires --sandbox full-access and --ssh-workspace)\n\
  --ssh-workspace <dir> absolute remote directory commands run in\n\
  --ssh-fs            make the browser files, editor, diff, search and terminal use --ssh-workspace\n\
  --ssh-sandbox       confine remote shell commands with bubblewrap on the SSH host (workspace-write only)\n\
  --ssh-port <n>      non-default OpenSSH port (with --ssh; otherwise uses ~/.ssh/config)\n\
  --ssh-identity <path> identity file passed to OpenSSH as -i (with --ssh)\n\
  --approve <mode>    web, never or always (default web)\n\
  --workbench <slug>  capability pack to start in (default general)\n\n\
exit: 0 clean shutdown, 1 error, 2 usage error, 130 interrupted\n";

const WEB_VALUE_FLAGS: &[&str] = &[
    "addr",
    "model",
    "workspace",
    "sandbox",
    "ssh",
    "ssh-workspace",
    "ssh-port",
    "ssh-identity",
    "approve",
    "workbench",
];
const DEFAULT_ADDR: &str = "127.0.0.1:8420";
/// Below this many log records the web surface does not attempt compaction: a
/// short session would lose a turn or two while paying for a provider call and
/// appending a record that can never be removed.
const WEB_COMPACT_MESSAGE_EVENTS: u64 = 200;
const READY_TIMEOUT: Duration = Duration::from_secs(5);
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(600);
const APPROVAL_POLL: Duration = Duration::from_millis(150);

#[derive(Debug, Default)]
struct WebOptions {
    addr: String,
    model: String,
    workspace: String,
    no_browser: bool,
    sandbox: String,
    ssh: String,
    ssh_workspace: String,
    ssh_fs: bool,
    ssh_sandbox: bool,
    ssh_port: Option<u16>,
    ssh_identity: String,
    approve: String,
    workbench: String,
    positionals: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WebApproveMode {
    Web,
    Never,
    Always,
}

impl WebApproveMode {
    fn as_str(self) -> &'static str {
        match self {
            WebApproveMode::Web => "web",
            WebApproveMode::Never => "never",
            WebApproveMode::Always => "always",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "web" => Some(WebApproveMode::Web),
            "never" => Some(WebApproveMode::Never),
            "always" => Some(WebApproveMode::Always),
            _ => None,
        }
    }

    /// Strictness order: `never` is the narrowest, `always` the widest. A
    /// session may only choose at or below the process's startup cap.
    fn rank(self) -> u8 {
        match self {
            WebApproveMode::Never => 0,
            WebApproveMode::Web => 1,
            WebApproveMode::Always => 2,
        }
    }

    /// Modes a new session may choose under this process cap, narrowest first.
    fn allowed(self) -> Vec<String> {
        ["never", "web", "always"]
            .into_iter()
            .filter(|mode| {
                WebApproveMode::parse(mode)
                    .map(|candidate| candidate.rank() <= self.rank())
                    .unwrap_or(false)
            })
            .map(str::to_string)
            .collect()
    }
}

fn parse_web_flags(
    args: &[String],
    stderr: &mut dyn Write,
) -> std::result::Result<WebOptions, i32> {
    let reordered = reorder_flags(args, WEB_VALUE_FLAGS);
    let mut opts = WebOptions {
        addr: DEFAULT_ADDR.to_string(),
        ..WebOptions::default()
    };
    let mut i = 0;
    let mut end_flags = false;
    while i < reordered.len() {
        let arg = &reordered[i];
        if end_flags {
            opts.positionals.push(arg.clone());
            i += 1;
            continue;
        }
        if arg == "--" {
            end_flags = true;
            i += 1;
            continue;
        }
        if arg == "-h" || arg == "--help" {
            let _ = write!(stderr, "{WEB_USAGE}");
            return Err(EXIT_OK);
        }
        if !arg.starts_with('-') || arg == "-" {
            opts.positionals.push(arg.clone());
            i += 1;
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) => (n.trim_start_matches('-'), Some(v.to_string())),
            None => (arg.trim_start_matches('-'), None),
        };
        let value = if let Some(v) = inline {
            Some(v)
        } else if WEB_VALUE_FLAGS.contains(&name) && i + 1 < reordered.len() {
            i += 1;
            Some(reordered[i].clone())
        } else {
            None
        };
        match name {
            "addr" | "model" | "workspace" | "sandbox" | "ssh" | "ssh-workspace" | "ssh-port"
            | "ssh-identity" | "approve" | "workbench" => {
                let val = value.ok_or_else(|| {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution web: flag needs an argument: -{name}"
                    );
                    EXIT_USAGE
                })?;
                match name {
                    "addr" => opts.addr = val,
                    "model" => opts.model = val,
                    "workspace" => opts.workspace = val,
                    "sandbox" => opts.sandbox = val,
                    "ssh" => opts.ssh = val,
                    "ssh-workspace" => opts.ssh_workspace = val,
                    "ssh-port" => {
                        opts.ssh_port = Some(crate::remote::parse_port(&val).map_err(|err| {
                            let _ = writeln!(stderr, "agent-evolution web: {err}");
                            EXIT_USAGE
                        })?)
                    }
                    "ssh-identity" => opts.ssh_identity = val,
                    "approve" => opts.approve = val,
                    "workbench" => opts.workbench = val,
                    _ => unreachable!(),
                }
            }
            "no-browser" => opts.no_browser = true,
            "ssh-fs" => opts.ssh_fs = true,
            "ssh-sandbox" => opts.ssh_sandbox = true,
            _ => {
                let _ = writeln!(stderr, "agent-evolution web: unknown flag -{name}");
                let _ = write!(stderr, "{WEB_USAGE}");
                return Err(EXIT_USAGE);
            }
        }
        i += 1;
    }
    Ok(opts)
}

fn usage_error(stderr: &mut dyn Write, message: &str) -> i32 {
    let _ = writeln!(stderr, "agent-evolution web: {message}");
    let _ = write!(stderr, "{WEB_USAGE}");
    EXIT_USAGE
}

fn runtime_error(stderr: &mut dyn Write, message: &str) -> i32 {
    let _ = writeln!(stderr, "agent-evolution web: {message}");
    EXIT_FAILURE
}

fn web_approve_mode(raw: &str, stderr: &mut dyn Write) -> std::result::Result<WebApproveMode, i32> {
    match raw {
        "" | "web" => Ok(WebApproveMode::Web),
        "never" => Ok(WebApproveMode::Never),
        "always" => Ok(WebApproveMode::Always),
        "prompt" => Err(usage_error(
            stderr,
            "--approve=prompt reads stdin, which `agent-evolution web` does not ask on: use --approve=web to answer in the browser",
        )),
        other => Err(usage_error(
            stderr,
            &format!("unknown --approve value {other:?}: use web, never or always"),
        )),
    }
}

fn load_config(stderr: &mut dyn Write) -> std::result::Result<(Config, std::path::PathBuf), i32> {
    let path = agent_evolution_config::default_path()
        .map_err(|e| runtime_error(stderr, &format!("config: {e}")))?;
    let cfg = Config::load(&path).map_err(|e| runtime_error(stderr, &format!("config: {e}")))?;
    if let Err(err) = cfg.validate() {
        if !err.message().contains("mcp") {
            return Err(runtime_error(stderr, &format!("config: {err}")));
        }
        let _ = writeln!(
            stderr,
            "agent-evolution web: {err} (continuing without those servers)"
        );
    }
    crate::adopt_store_policy(&cfg);
    Ok((cfg, path))
}

/// An `EventLog` that routes every append through the server, so the HTTP and
/// WebSocket layers see the same lines the agent writes. `read_all` is a plain
/// file read: the log is append-only and the server is the only writer.
struct ServerLog {
    server: Arc<agent_evolution_server::Server>,
    session: String,
    /// Kept with the log so the host cannot outlive its claim accidentally:
    /// dropping this handle releases the OS lock, and `ResidentHost::turn`
    /// checks the epoch before letting a model call start.
    _lease: Arc<SessionLease>,
}

impl EventLog for ServerLog {
    fn append(&self, event: &Event) -> Result<u64> {
        self.server.append_event(&self.session, event)
    }

    fn last_seq(&self) -> u64 {
        self.server.last_seq(&self.session)
    }

    fn read_all(&self) -> Result<Vec<Event>> {
        let path = self.server.path(&self.session);
        match std::fs::read_to_string(path) {
            Ok(text) => parse_log(&text),
            // A brand-new session has no log yet; that is an empty projection.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(agent_evolution_core::Error::new(
                agent_evolution_core::ErrorKind::Io,
                format!("web: read log: {e}"),
            )),
        }
    }
}

/// The newest turn of one session, but only while it still has no ending row.
///
/// Folding is not a claim about ownership, so every caller must call this
/// again after it takes the lease. A turn can finish between the first look and
/// the lock, and appending a second `turn/end` would make the log lie.
fn newest_open_turn(
    server: &agent_evolution_server::Server,
    session_id: &str,
) -> Result<Option<(u32, usize)>> {
    let path = server.path(session_id);
    let store =
        agent_evolution_session::Store::open(&path, agent_evolution_session::store::configured())?;
    let snapshot = Projection::from_store(&store)?;
    Ok(snapshot
        .turns
        .last()
        .filter(|turn| turn.end_seq == 0)
        .map(|turn| (turn.number, turn.steps)))
}

/// Close a turn a dead process left open, but only when no live host owns it.
///
/// `agent-evolution chat --resume` already does this for its own log. `agent-evolution web`
/// starts a server that reuses an existing `running` session after a crash, so
/// the same recovery has to happen before the browser can send another turn:
/// otherwise the projection says a turn is running forever and every later
/// append looks like a second turn inside it.
///
/// The lease is what makes this safe. A live host holds the OS lock, so this
/// returns `Err(Conflict)`; the workspace-conflict path reports that as a
/// start-up failure, while the all-session sweep skips it. A dead host's lock
/// is gone, so the recovery can append. The appended row says
/// `reason="interrupted"`: nobody cancelled this turn, the host died. It is a
/// different word from `cancelled`, because a reader that offers "retry the last
/// failed turn" needs to know a person is not the one who stopped it.
fn recover_open_turn(
    server: &agent_evolution_server::Server,
    data_dir: &Path,
    session_id: &str,
) -> Result<Option<(u32, usize)>> {
    let Some((expected, _)) = newest_open_turn(server, session_id)? else {
        return Ok(None);
    };

    let lease = SessionLease::acquire(data_dir, session_id)?;
    let Some((turn, steps)) = newest_open_turn(server, session_id)? else {
        drop(lease);
        return Ok(None);
    };
    if turn != expected {
        drop(lease);
        return Ok(None);
    }

    let mut end = Event::new(
        session_id,
        EventType::TURN_END,
        Some(json!({
            "reason": agent_evolution_agent::TURN_INTERRUPTED,
            "steps": steps,
        })),
    );
    end.turn = turn;
    let result = server
        .append_event(session_id, &end)
        .map(|_| Some((turn, steps)));
    drop(lease);
    result
}

/// Close every turn a dead host left open, in one pass, at `agent-evolution web` start.
///
/// The 409 retry only sees the session that blocks the workspace the user is
/// opening. Every other crashed session would keep reading `running` in the
/// sidebar forever. The lease is still the gate: a live host answers
/// `Conflict`, that session is skipped, and the next start tries again.
fn recover_dead_turns(
    server: &agent_evolution_server::Server,
    data_dir: &Path,
) -> Result<Vec<agent_evolution_server::OpenTurn>> {
    let mut recovered = Vec::new();
    for open in server.open_turns()? {
        match recover_open_turn(server, data_dir, &open.session_id) {
            Ok(Some(_)) => recovered.push(open),
            // A live host owns it, or it closed while we were looking. Either
            // way this process must not write to it.
            Ok(None) => {}
            Err(error) if error.kind() == agent_evolution_core::ErrorKind::Conflict => {}
            Err(error) => return Err(error),
        }
    }
    Ok(recovered)
}

/// Refuse to start a second web UI over a session another live host owns, even
/// when it was idle between turns and had no open turn for recovery to find.
///
/// This is a probe, not the lifetime claim: `WebRunner::host_for` still takes
/// the lease before building the agent on every turn. The probe makes the
/// common case fail at startup with the lease sentence instead of accepting a
/// URL and failing the first message.
fn ensure_session_available(data_dir: &Path, session_id: &str) -> Result<()> {
    let lease = SessionLease::acquire(data_dir, session_id)?;
    drop(lease);
    Ok(())
}

/// Find the active session that made `POST /sessions` answer `409`, close the
/// turn a dead host left open, and return its id plus that turn.
///
/// A crash leaves the session status `running`, so the next `agent-evolution web`
/// process cannot create a session for the same workspace until this turn is
/// closed. Recovering only the id returned by `create_session` never ran on
/// that path: the create request failed before there was an id to recover.
fn recover_conflicting_session(
    server: &agent_evolution_server::Server,
    data_dir: &Path,
    workspace: &str,
) -> Result<Option<(String, u32, usize)>> {
    let Some(session_id) = server.active_session_for_workspace(workspace)? else {
        return Ok(None);
    };
    match recover_open_turn(server, data_dir, &session_id)? {
        Some((turn, steps)) => Ok(Some((session_id, turn, steps))),
        None => Ok(None),
    }
}

/// Answers one approval by polling the session log for the decision the HTTP
/// handler appended for a browser click (`decidedBy: user`).
struct WebApprover {
    path: PathBuf,
    cancel: agent_evolution_agent::Cancel,
}

impl Approver for WebApprover {
    fn approve(&self, req: ApprovalRequest) -> std::result::Result<bool, String> {
        let mut watcher = DecisionWatcher::new(&self.path);
        let deadline = Instant::now() + APPROVAL_TIMEOUT;
        loop {
            if self.cancel.is_cancelled() {
                return Err("cancelled: web approval interrupted".to_string());
            }
            match watcher.poll(&req.call.id) {
                Ok(Some(decision)) => return Ok(decision == decision::ALLOW),
                Ok(None) => {}
                Err(e) => return Err(format!("error: {e}")),
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "timeout: no decision in {}s",
                    APPROVAL_TIMEOUT.as_secs()
                ));
            }
            thread::sleep(APPROVAL_POLL);
        }
    }

    fn records_own_decision(&self) -> bool {
        // The HTTP handler appends the decision for a browser click. The CLI must
        // not write a second one on a real answer; only the failure path is ours.
        true
    }
}

/// Answers a subagent's approval in the parent session's browser card.
///
/// The parent executor already owns the card-writing `RecordingApprover`; a
/// child call has a different call id and no card of its own, so this approver
/// writes the request itself into the parent log, then waits for the decision
/// the HTTP handler appends. It is intentionally not wrapped in another
/// `RecordingApprover`: that would write the same request twice.
struct WebChildApprover {
    log: Arc<dyn EventLog>,
    session: String,
    path: PathBuf,
    cancel: agent_evolution_agent::Cancel,
}

impl Approver for WebChildApprover {
    fn approve(&self, req: ApprovalRequest) -> std::result::Result<bool, String> {
        let id = crate::chat::approval_id()?;
        let args = if req.call.args.is_null() {
            json!({})
        } else {
            req.call.args.clone()
        };
        let event = crate::chat::step_event(
            &self.session,
            open_turn(&self.log),
            0,
            EventType::APPROVAL_REQUEST,
            json!({
                "approvalId": id,
                "callId": req.call.id,
                "tool": req.call.name,
                "args": args,
                "target": agent_evolution_tool::call_target(&req.call),
                "reason": req.reason,
                "from": "subagent",
                "timeoutMs": APPROVAL_TIMEOUT.as_millis() as u64,
            }),
        );
        // Open the tail before writing the request. A browser click can land as
        // soon as the event is visible, and a watcher created afterwards would
        // start past that decision and wait for a click that already happened.
        let mut watcher = DecisionWatcher::new(&self.path);
        self.log
            .append(&event)
            .map_err(|e| e.message().to_string())?;

        let deadline = Instant::now() + APPROVAL_TIMEOUT;
        loop {
            if self.cancel.is_cancelled() {
                return Err("cancelled: web approval interrupted".to_string());
            }
            match watcher.poll(&req.call.id) {
                Ok(Some(decision)) => return Ok(decision == decision::ALLOW),
                Ok(None) => {}
                Err(e) => return Err(format!("error: {e}")),
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "timeout: no decision in {}s",
                    APPROVAL_TIMEOUT.as_secs()
                ));
            }
            thread::sleep(APPROVAL_POLL);
        }
    }

    fn records_own_decision(&self) -> bool {
        // The HTTP handler writes the decision when the person clicks.
        true
    }
}

/// The turn a child approval belongs to. A child runs inside the parent's open
/// turn; using that number keeps `turn/end` able to retire the pending card.
/// If the log cannot be read, zero is the honest "not located" value.
fn open_turn(log: &Arc<dyn EventLog>) -> u32 {
    let Ok(events) = log.read_all() else {
        return 0;
    };
    let mut open = 0;
    for event in events {
        if event.typ == EventType::TURN_START.as_str() {
            open = event.turn;
        } else if event.typ == EventType::TURN_END.as_str() && event.turn == open {
            open = 0;
        }
    }
    open
}

/// Asks the browser a question and waits for the answer.
///
/// A question travels the same road as an approval: an `approval/request` is
/// appended before anybody is asked, the HTTP layer folds it into the session's
/// pending approval, and the human's answer arrives as `approval/decision` with
/// the text in `note`. Reusing that road is deliberate — a question and a
/// permission request are the same fact from the loop's side (the turn is
/// blocked on a person), and a second event pair just for questions would need
/// its own projection, route, and UI for the same block.
struct WebAsker {
    log: Arc<dyn EventLog>,
    session: String,
    path: PathBuf,
    cancel: agent_evolution_agent::Cancel,
    calls: crate::chat::CallLocator,
}

impl agent_evolution_tool::Asker for WebAsker {
    fn ask(
        &self,
        request: agent_evolution_tool::AskRequest,
    ) -> std::result::Result<String, String> {
        let id = crate::chat::approval_id()?;
        let (turn, step) = self.calls.locate(&request.call.id);
        let args = if request.call.args.is_null() {
            json!({})
        } else {
            request.call.args.clone()
        };
        // "kind": "question" is what tells the browser to render a text answer
        // rather than allow/deny. An approval that is a question and an approval
        // that is a permission differ in what the human is being asked, and that
        // difference has to survive the log.
        let event = crate::chat::step_event(
            &self.session,
            turn,
            step,
            EventType::APPROVAL_REQUEST,
            json!({
                "approvalId": id,
                "callId": request.call.id,
                "tool": request.call.name,
                "args": args,
                "reason": request.question,
                "kind": "question",
            }),
        );
        self.log
            .append(&event)
            .map_err(|e| e.message().to_string())?;

        let mut watcher = DecisionWatcher::new(&self.path);
        let deadline = Instant::now() + APPROVAL_TIMEOUT;
        loop {
            if self.cancel.is_cancelled() {
                return Err("cancelled: the question was not answered".to_string());
            }
            match watcher.poll_full(&request.call.id) {
                Ok(Some(decision)) => {
                    if decision.decision == decision::ALLOW {
                        return Ok(decision.note.unwrap_or_default());
                    }
                    return Err(match decision.note {
                        Some(note) if !note.trim().is_empty() => {
                            format!("the user did not answer: {note}")
                        }
                        _ => "the user did not answer".to_string(),
                    });
                }
                Ok(None) => {}
                Err(e) => return Err(format!("error: {e}")),
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "no answer in {}s; ask again or continue without it",
                    APPROVAL_TIMEOUT.as_secs()
                ));
            }
            thread::sleep(APPROVAL_POLL);
        }
    }
}

/// What every turn needs in order to rebuild its tool set: the config the
/// external bridges read, the data directory a subagent session must land in,
/// the system prompt, and the capability packs a session may run under. Bundled
/// so `WebRunner::new` stays readable and so the values a turn shares cannot
/// drift apart.
struct TurnEnv {
    cfg: Arc<Config>,
    data_dir: PathBuf,
    system: String,
    /// Every pack this process offers, resolved once at startup. Re-scanning per
    /// turn would let an edit on disk change the tools under a running session.
    workbenches: Arc<agent_evolution_workbench::Set>,
    /// The slug a session with nothing recorded starts in. The log wins over this
    /// whenever it says anything (events-v1 §4.0.14).
    selected: String,
}

/// One `WebRunner` per session, in least-recently-used order. The server asks
/// for a runner on every message; this cache is what keeps the resident host
/// (and its frozen system prompt) alive across turn boundaries.
type SessionRunnerCache = Mutex<Vec<(String, Arc<dyn TurnRunner>)>>;

/// One turn runner per session, supplied to the server by the factory closure.
struct WebRunner {
    server: Arc<agent_evolution_server::Server>,
    provider: Arc<dyn Provider>,
    /// The host the provider points at, for `request/context`. Empty when the
    /// base URL did not name one, and then the event omits the field.
    provider_name: String,
    /// Shared with the provider admin. A model switch updates this and bumps
    /// `model_epoch`; the next `host_for` drops hosts built against the old id.
    model: Arc<Mutex<String>>,
    model_epoch: Arc<AtomicU64>,
    /// Shared with the provider admin. The composer's level chip writes it and
    /// bumps `model_epoch`; a host built after that reads the new level.
    effort: Arc<Mutex<String>>,
    workspace: String,
    sandbox: SandboxMode,
    /// Installed on every child process this runner's tool sets start. `None` only
    /// in tests: a runner without an enforcer would start commands unrestricted
    /// while `--sandbox` claimed otherwise.
    exec_sandbox: Option<Arc<dyn agent_evolution_exec::Sandbox>>,
    /// When set, `shell` commands go to this SSH host. File tools remain local
    /// unless `remote_fs` is also set.
    remote: Option<agent_evolution_tool::RemoteShell>,
    /// A probed remote sandbox applied to `remote`; `None` keeps the remote
    /// account as the only boundary.
    remote_sandbox: Option<agent_evolution_tool::RemoteSandbox>,
    /// When set, the model's `fs_*` tools operate on this SSH host too. This is
    /// the same value the server's file backend uses, so the panel and the
    /// agent cannot drift onto different trees.
    remote_fs: Option<agent_evolution_tool::RemoteShell>,
    approve: WebApproveMode,
    env: TurnEnv,
    /// The agent's cancellation flag; `cancel()` flips it without appending.
    agent_cancel: Arc<Mutex<agent_evolution_agent::Cancel>>,
    /// Bridges the server's per-turn token to the agent's flag.
    turn_cancel: Arc<Mutex<Option<CancelToken>>>,
    /// One resident agent per session, built on the first turn and reused after
    /// that. See [`ResidentHost`] for why this is an object and not a loop.
    hosts: Mutex<HostCache<ResidentHost>>,
    /// How many resident hosts were evicted by the capacity policy.
    host_evictions: AtomicUsize,
    /// How many times a resident host was built, not reused.
    ///
    /// The map above cannot answer that question: it is keyed by session, so a
    /// runner that rebuilt the host on every turn would still hold one entry.
    /// This counter is the only honest witness that the tool registry, the MCP
    /// servers and the plugins were dialled once per session rather than once
    /// per message.
    host_builds: std::sync::atomic::AtomicUsize,
}

impl WebRunner {
    // Eight arguments, each a distinct collaborator; a builder would hide the
    // one ordering that matters (the server must exist before a runner can).
    #[allow(clippy::too_many_arguments)]
    fn new(
        server: Arc<agent_evolution_server::Server>,
        provider: Arc<dyn Provider>,
        provider_name: String,
        model: String,
        workspace: String,
        sandbox: SandboxMode,
        approve: WebApproveMode,
        env: TurnEnv,
    ) -> Self {
        Self {
            server,
            provider,
            provider_name,
            model: Arc::new(Mutex::new(model)),
            model_epoch: Arc::new(AtomicU64::new(0)),
            effort: Arc::new(Mutex::new(String::new())),
            workspace,
            sandbox,
            exec_sandbox: None,
            remote: None,
            remote_sandbox: None,
            remote_fs: None,
            approve,
            env,
            agent_cancel: Arc::new(Mutex::new(agent_evolution_agent::Cancel::default())),
            turn_cancel: Arc::new(Mutex::new(None)),
            hosts: Mutex::new(HostCache::default()),
            host_evictions: std::sync::atomic::AtomicUsize::new(0),
            host_builds: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Share the process model with the provider admin. The admin writes the
    /// id and bumps the epoch; this runner reads both when it rebuilds a host.
    fn with_model_state(mut self, model: Arc<Mutex<String>>, model_epoch: Arc<AtomicU64>) -> Self {
        self.model = model;
        self.model_epoch = model_epoch;
        self
    }

    /// Share the live reasoning level with the provider admin, which writes it
    /// from settings or the composer chip.
    fn with_effort_state(mut self, effort: Arc<Mutex<String>>) -> Self {
        self.effort = effort;
        self
    }

    fn current_model(&self) -> String {
        self.model.lock().expect("web: model lock poisoned").clone()
    }

    /// Hand the enforcer to every tool set this runner builds.
    ///
    /// Separate from `new` because only `agent-evolution web` has one to give: the unit
    /// tests build runners that never start a child process.
    fn with_exec_sandbox(
        mut self,
        sandbox: Option<Arc<dyn agent_evolution_exec::Sandbox>>,
    ) -> Self {
        self.exec_sandbox = sandbox;
        self
    }

    /// Hand the SSH execution surface to every tool set this runner builds.
    /// Only `agent-evolution web` calls this; tests keep commands local.
    fn with_remote(mut self, remote: Option<agent_evolution_tool::RemoteShell>) -> Self {
        self.remote = remote;
        self
    }

    /// Apply the probed remote sandbox to the shell surface. The file backend
    /// stays unsandboxed because it already confines every path to the
    /// workspace and has to stage files outside the sandbox.
    fn with_remote_sandbox(mut self, sandbox: Option<agent_evolution_tool::RemoteSandbox>) -> Self {
        self.remote_sandbox = sandbox;
        self
    }

    /// Hand the same SSH destination to the model's file tools. The browser's
    /// file backend is separate (it lives in `ServerOptions`), but both are
    /// built from this one value so they cannot name different hosts.
    fn with_remote_fs(mut self, remote_fs: Option<agent_evolution_tool::RemoteShell>) -> Self {
        self.remote_fs = remote_fs;
        self
    }
}

impl WebRunner {
    /// Fold the oldest complete history into one summary record, when there is
    /// something worth folding. Returns whether a record landed.
    ///
    /// The read goes through a short-lived [`agent_evolution_session::Store`] because the file
    /// is the interface, and the write goes through `Server::append_event` because
    /// the server owns the seq counter: a second writer holding its own counter
    /// would mint duplicate seqs.
    ///
    /// Compaction is best effort. A failure is reported to the caller, which ignores
    /// it: the log is correct whether or not this ran, and the turn should not fail
    /// because a summary could not be produced.
    fn compact(&self, session_id: &str) -> Result<bool> {
        let path = self.server.path(session_id);
        let store = agent_evolution_session::Store::open(
            &path,
            agent_evolution_session::store::configured(),
        )?;
        // Plan from a streaming pass: turn spans and call/result pairs are
        // metadata, so there is no reason to hold every payload just to count
        // rows and decide a range.
        let mut planner = agent_evolution_session::CompactionPlanner::new(0);
        let mut count = 0u64;
        store.read_from(1, |event| {
            count += 1;
            planner.push(event)
        })?;
        let plan = planner.finish();
        if count < WEB_COMPACT_MESSAGE_EVENTS || plan.is_empty() {
            drop(store);
            return Ok(false);
        }
        // A second pass keeps only the range the plan replaces. Release the file
        // handle before asking the server to append: two handles on one log are
        // two seq counters, which is the bug this split exists to avoid.
        let mut covered: Vec<Event> = Vec::new();
        store.read_from(1, |event| {
            if event.seq >= plan.from && event.seq <= plan.to {
                covered.push(event.clone());
            }
            Ok(())
        })?;
        drop(store);
        let summarizer =
            ProviderSummarizer::new(Some(Arc::clone(&self.provider)), self.current_model());
        // No fallback text: a summary that is not the model's words would become the
        // permanent record of what those events said.
        let summary = summarizer.summarize(&covered)?;
        // An empty summary would replace hundreds of records with nothing: the
        // session would lose its history and gain no account of it. The CLI path
        // gets this guard from `compact_log`; the web path writes the event
        // itself, so it has to check here.
        if summary.trim().is_empty() {
            return Ok(false);
        }
        // The plan and the append are separate reads: another turn can plan the
        // same range before this one writes. The server checks the range again
        // under the session write lock, so only the first summary lands and the
        // second caller gets `false` instead of a duplicate record.
        self.server
            .append_compaction_summary(session_id, plan.from, plan.to, &summary)
    }
}

/// One resident host plus the moment it last served a turn.
struct HostEntry<T> {
    host: Arc<T>,
    last_used: Instant,
}

/// A bounded map of resident hosts, with idle-time and count eviction.
///
/// The cache is deliberately lazy: eviction runs when a turn asks for a host,
/// not on a background timer. A timer would be a second thread touching host
/// locks and the diagnostics file for no user-visible benefit, and an idle
/// server with no turns does not need the memory back.
struct HostCache<T> {
    entries: HashMap<String, HostEntry<T>>,
}

impl<T> Default for HostCache<T> {
    fn default() -> Self {
        HostCache {
            entries: HashMap::new(),
        }
    }
}

impl<T> HostCache<T> {
    fn len(&self) -> usize {
        self.entries.len()
    }

    /// Return the host and mark it used now.
    fn get(&mut self, session: &str, now: Instant) -> Option<Arc<T>> {
        let entry = self.entries.get_mut(session)?;
        entry.last_used = now;
        Some(Arc::clone(&entry.host))
    }

    fn remove(&mut self, session: &str) -> Option<Arc<T>> {
        self.entries.remove(session).map(|entry| entry.host)
    }

    fn insert(&mut self, session: String, host: Arc<T>, now: Instant) {
        self.entries.insert(
            session,
            HostEntry {
                host,
                last_used: now,
            },
        );
    }

    /// Drop hosts idle for `idle`, then the least-recently-used hosts until at
    /// most `max` remain. `can_evict` is the caller's liveness test: a host
    /// serving a turn must not be dropped, and may therefore keep the cache
    /// temporarily over `max`.
    ///
    /// Returns the number evicted. Zero `idle` or zero `max` disables that
    /// half of the policy.
    fn evict(
        &mut self,
        now: Instant,
        max: usize,
        idle: Duration,
        can_evict: impl Fn(&T) -> bool,
        before_remove: impl Fn(&T),
    ) -> usize {
        let mut evicted = 0;
        if !idle.is_zero() {
            let stale: Vec<String> = self
                .entries
                .iter()
                .filter(|(_, entry)| now.saturating_duration_since(entry.last_used) >= idle)
                .filter(|(_, entry)| can_evict(&entry.host))
                .map(|(session, _)| session.clone())
                .collect();
            for session in stale {
                if let Some(entry) = self.entries.remove(&session) {
                    before_remove(&entry.host);
                    evicted += 1;
                }
            }
        }
        if max > 0 {
            while self.entries.len() > max {
                let mut candidates: Vec<(String, Instant)> = self
                    .entries
                    .iter()
                    .map(|(session, entry)| (session.clone(), entry.last_used))
                    .collect();
                candidates.sort_by_key(|(_, last_used)| *last_used);
                let mut removed = false;
                for (session, _) in candidates {
                    if self.entries.len() <= max {
                        break;
                    }
                    let evictable = self
                        .entries
                        .get(&session)
                        .is_some_and(|entry| can_evict(&entry.host));
                    if evictable {
                        if let Some(entry) = self.entries.remove(&session) {
                            before_remove(&entry.host);
                            evicted += 1;
                            removed = true;
                        }
                    }
                }
                if !removed {
                    // Every remaining host is serving a turn. Refusing to
                    // exceed the cap here would mean blocking a new session
                    // behind an unbounded one, so the cap is a target rather
                    // than a hard wall.
                    break;
                }
            }
        }
        evicted
    }
}

/// One agent, many turns.
///
/// The loop is a pure function of the log, so a fresh `Agent` per turn is
/// correct — but it is not *resident*: every turn rebuilt the tool registry,
/// re-dialled MCP servers, reloaded plugins, and threw away the object the phase
/// machine lives on. This holds one agent per session for as long as the process
/// serves that session, which is what "resident" has to mean if it is to mean
/// anything.
///
/// Two pieces of the loop are fixed when it is built but differ per turn — the
/// delta sink and the steering source, both of which belong to the HTTP request
/// being answered. They read `slot` instead of capturing a context, so one agent
/// can serve many requests without losing the one that is live.
struct ResidentHost {
    agent: Agent,
    cancel: agent_evolution_agent::Cancel,
    slot: Arc<Mutex<Option<TurnContext>>>,
    /// The cross-process claim on this session. Held for the host's lifetime;
    /// eviction drops the host, which releases the OS lock for the next build.
    lease: Arc<SessionLease>,
    /// Turns are serialised: two runs at once would interleave two turns in one
    /// log, and the second would read a history the first is still writing.
    lock: Mutex<()>,
    /// The pack this host was built under. Compared against the log on every
    /// turn: a switch appends a row, and the row is what tells the next turn that
    /// this object is stale.
    workbench: String,
    /// The approval mode this host was built under. A log can record a mode
    /// narrower than the process cap; the host must match that decision rather
    /// than the cap it was launched with.
    approve: WebApproveMode,
    /// The model id this host was built for, plus the epoch that changed with
    /// it. Both are compared on every turn: a live switch must not keep sending
    /// a host built against the old id merely because its workbench is unchanged.
    model: String,
    model_epoch: u64,
    /// The post-turn extractor, built with the same provider and model as the
    /// turn. `None` means the operator turned automatic extraction off.
    memory_extract: Option<crate::memory_extract::MemoryExtractor>,
    /// Number of turns holding a lease on this host. The cache must not evict
    /// a host between `host_for` returning it and `turn` taking its lock: the
    /// Arc would keep the turn alive while the next turn built a second agent
    /// for the same session, which is two writers on one log.
    in_flight: AtomicUsize,
    /// Dropped with the host. `WiredTools` owns the plugin host and the MCP
    /// children; dropping it unloads the plugins whose tools this agent exposes.
    _wired: crate::wiring::WiredTools,
}

/// A borrowed resident host. Dropping the lease makes the host evictable again.
struct HostLease {
    host: Arc<ResidentHost>,
}

impl std::ops::Deref for HostLease {
    type Target = ResidentHost;

    fn deref(&self) -> &Self::Target {
        &self.host
    }
}

impl Drop for HostLease {
    fn drop(&mut self) {
        self.host.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

impl ResidentHost {
    fn turn(&self, ctx: &TurnContext, data_dir: &Path, text: &str) {
        let _guard = self.lock.lock().expect("web: host lock poisoned");
        *self.slot.lock().expect("web: turn slot poisoned") = Some(ctx.clone());
        // The cancellation flag outlives the turn it stopped. Without this the
        // second turn of a session would begin already cancelled, which is the
        // kind of bug that only shows up after an operator presses stop once.
        self.cancel.reset();
        // The configured prompt was built with this host, including the
        // memory snapshot and tool catalog in force when the session started.
        // It is deliberately frozen for the host's lifetime: rebuilding it per
        // turn lets the post-turn memory extractor rewrite the system prefix,
        // and a provider prefix cache cannot hit once its first bytes moved.
        // New memories stay available through the memory tool and are picked up
        // by the next host build (a new session, or a resumed evicted host).
        let (run, run_error) = self.agent.run(text);
        // A session can accumulate work while this turn ran: a background
        // subagent's answer is a `next-turn` message, another process's steer is
        // a `next-step` one, and a second POST is accepted while the first turn
        // is still going. Nothing consumes those until something asks.
        let drained = crate::resident::drain(&self.agent);
        if let Some(err) = &drained.error {
            note_diagnostics(
                data_dir,
                &[format!(
                    "drained turn stopped: {} ({} turn(s) ran)",
                    err.message(),
                    drained.turns
                )],
            );
        } else if drained.capped {
            note_diagnostics(
                data_dir,
                &[format!(
                    "drain stopped at {} turns with work still queued; the next turn will pick it up",
                    crate::resident::MAX_DRAINED_TURNS
                )],
            );
        }
        // Extraction runs after the turn has been written and drained, on a
        // worker thread: the answer is already streamed and the HTTP turn must
        // not wait for a second model call. A failure is a log line, never a
        // failed turn.
        if run_error.is_none() && run.reason == agent_evolution_agent::TURN_COMPLETED {
            if let Some(extractor) = self.memory_extract.clone() {
                let user = text.to_string();
                let assistant = run
                    .final_answer
                    .clone()
                    .unwrap_or_else(|| run.last_text.clone());
                let log_dir = data_dir.to_path_buf();
                if let Err(error) = std::thread::Builder::new()
                    .name("agent-evolution-memory-extract".to_string())
                    .spawn(
                        move || match extractor.extract_after_turn(&user, &assistant) {
                            Ok(entries) if !entries.is_empty() => note_diagnostics(
                                &log_dir,
                                &[format!(
                                    "memory auto-extract stored {} entr{}",
                                    entries.len(),
                                    if entries.len() == 1 { "y" } else { "ies" }
                                )],
                            ),
                            Ok(_) => {}
                            Err(error) => note_diagnostics(
                                &log_dir,
                                &[format!("memory auto-extract skipped: {}", error.message())],
                            ),
                        },
                    )
                {
                    note_diagnostics(
                        data_dir,
                        &[format!("memory auto-extract could not start: {error}")],
                    );
                }
            }
        }
        *self.slot.lock().expect("web: turn slot poisoned") = None;
    }
}

impl WebRunner {
    /// The approval mode recorded for this session, clamped to the process cap.
    ///
    /// An empty record is an old log: the process default applies. A mode this
    /// build does not know is a refusal. A mode wider than the startup cap runs
    /// at the cap: the restart signature is still the narrowest promise, and
    /// clamping can only make the session stricter, never wider.
    fn approve_for(&self, log: &std::path::Path, session_id: &str) -> Result<WebApproveMode> {
        let recorded = crate::workbenches::approve_in_force(log, self.approve.as_str())?;
        if recorded == self.approve.as_str() {
            return Ok(self.approve);
        }
        let mode = WebApproveMode::parse(&recorded).ok_or_else(|| {
            agent_evolution_core::Error::new(
                agent_evolution_core::ErrorKind::Invalid,
                format!("web: session {session_id} records unknown approval mode {recorded:?}"),
            )
        })?;
        if mode.rank() > self.approve.rank() {
            // The startup cap is the signature; a log that records a wider mode
            // (for example after a restart with a stricter flag) runs at the
            // cap. That is narrower than the log asked for, never wider.
            return Ok(self.approve);
        }
        Ok(mode)
    }

    /// The resident agent for `session_id`, built on first use.
    ///
    /// Everything in the construction is a property of the session — the log, the
    /// approver bound to it, the workspace, the model — so it is safe to keep. The
    /// per-turn parts live in `slot` and in `agent_cancel`.
    fn host_for(&self, session_id: &str) -> Result<HostLease> {
        let log_path = self.server.path(session_id);
        // Which pack is in force is a fact about the log, not about this process:
        // a switch the HTTP route appended must reach the next turn even though
        // the resident host was built before it. Read before taking the hosts
        // lock, because this opens the log and the lock is held across a build.
        let slug = crate::workbenches::slug_in_force(&log_path, &self.env.selected)?;
        let approve = self.approve_for(&log_path, session_id)?;
        let model = self.current_model();
        let model_epoch = self.model_epoch.load(Ordering::SeqCst);
        let pack = self.env.workbenches.get(&slug).ok_or_else(|| {
            agent_evolution_core::Error::new(
                agent_evolution_core::ErrorKind::Invalid,
                format!(
                    "web: session {session_id} runs workbench {slug:?}, which this build does not offer"
                ),
            )
        })?;
        let mut hosts = self.hosts.lock().expect("web: hosts lock poisoned");
        let now = Instant::now();
        let max = self.env.cfg.web.max_resident_sessions as usize;
        let idle = Duration::from_secs(self.env.cfg.web.resident_idle_secs);
        // Evict before lookup: a host idle past its TTL should be rebuilt even
        // when this session is the one asking, not only when another session
        // happens to arrive. Only hosts whose turn lock is free are candidates.
        let evicted = hosts.evict(
            now,
            max,
            idle,
            |host| host.in_flight.load(Ordering::SeqCst) == 0 && host.lock.try_lock().is_ok(),
            |host| host.lease.release(),
        );
        if evicted > 0 {
            self.host_evictions
                .fetch_add(evicted, std::sync::atomic::Ordering::SeqCst);
        }
        if let Some(host) = hosts.get(session_id, now) {
            if host.workbench == slug
                && host.approve == approve
                && host.model == model
                && host.model_epoch == model_epoch
            {
                host.in_flight.fetch_add(1, Ordering::SeqCst);
                *self
                    .agent_cancel
                    .lock()
                    .expect("web: agent_cancel poisoned") = host.cancel.clone();
                return Ok(HostLease { host });
            }
            // The pack, approval mode or model changed. A resident host holds
            // the tool registry, the system prompt and the approver it was
            // built with, so reusing it would answer with the old decision
            // while the log claimed the new one. Dropping it here also closes
            // its MCP clients and plugins, which is what a rebuild means.
            //
            // A switch that arrives while the old host is serving a turn must
            // not open a second writer on the same log. Keep the old host for
            // that turn; the next call after it becomes idle rebuilds against
            // the new model.
            if host.in_flight.load(Ordering::SeqCst) > 0 || host.lock.try_lock().is_err() {
                host.in_flight.fetch_add(1, Ordering::SeqCst);
                *self
                    .agent_cancel
                    .lock()
                    .expect("web: agent_cancel poisoned") = host.cancel.clone();
                return Ok(HostLease { host });
            }
            // The host's `EventLog` also holds this lease, so dropping the
            // cache entry is not enough to release the OS lock while a
            // turn-scoped clone is still alive. Unlock first; the replacement
            // takes the next epoch and the stale host refuses to write.
            host.lease.release();
            hosts.remove(session_id);
        }

        // Claim the session before any host object exists. If another live
        // process owns it, this fails here and no agent, MCP client or plugin
        // is built for a session this process cannot advance.
        let lease = Arc::new(SessionLease::acquire(&self.env.data_dir, session_id)?);
        // Count only after the lease is ours: a refused claim built nothing, and
        // the counter is the witness for "dialled once per session".
        self.host_builds
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        let cancel = agent_evolution_agent::Cancel::default();
        *self
            .agent_cancel
            .lock()
            .expect("web: agent_cancel poisoned") = cancel.clone();

        let log: Arc<dyn EventLog> = Arc::new(ServerLog {
            server: Arc::clone(&self.server),
            session: session_id.to_string(),
            _lease: Arc::clone(&lease),
        });

        let approver: Option<Arc<dyn Approver>> = match approve {
            WebApproveMode::Never => None,
            WebApproveMode::Always => Some(Arc::new(RecordingApprover::new(
                Arc::clone(&log),
                session_id.to_string(),
                Arc::new(AlwaysApprover),
                "flag:--approve=always",
                false,
            ))),
            WebApproveMode::Web => Some(Arc::new(RecordingApprover::new(
                Arc::clone(&log),
                session_id.to_string(),
                Arc::new(WebApprover {
                    path: log_path.clone(),
                    cancel: cancel.clone(),
                }),
                "web",
                true,
            ))),
        };

        // A child approval belongs to the parent's browser card. `Always`
        // reuses the standing grant; `Web` posts a request into the parent
        // session log; `Never` leaves the child fail-closed.
        let child_approver: Option<Arc<dyn Approver>> = match approve {
            WebApproveMode::Never => None,
            WebApproveMode::Always => approver.clone(),
            WebApproveMode::Web => Some(Arc::new(WebChildApprover {
                log: Arc::clone(&log),
                session: session_id.to_string(),
                path: log_path.clone(),
                cancel: cancel.clone(),
            })),
        };

        // A no-tool workbench must not install the executor adapter: its
        // `batch` wrapper would still be advertised as a one-tool schema.
        let tool_less = pack.tools.is_empty();
        let wired = crate::wiring::build(crate::wiring::BuildOptions {
            cfg: self.env.cfg.as_ref(),
            log: Some(log_path.clone()),
            provider: Arc::clone(&self.provider),
            model: model.clone(),
            data_dir: self.env.data_dir.clone(),
            workspace: self.workspace.clone(),
            sandbox: self.sandbox.as_str().to_string(),
            remote: self.remote.clone(),
            remote_sandbox: self.remote_sandbox.clone(),
            remote_fs: self.remote_fs.clone(),
            exec_sandbox: self.exec_sandbox.clone(),
            approver,
            child_approver,
            mcp_auth: Some(Arc::new(crate::runtime_host::HostMcpAuth)),
            memory: Some(Arc::new(crate::memory_tool::MemoryTool::from_config(
                self.env.data_dir.clone(),
                self.env.cfg.as_ref(),
            ))),
            limits: DefaultLimits,
            system: self.env.system.clone(),
            parent_session: session_id.to_string(),
            goal: false,
            workbench: Some(pack),
            asker: Some(Arc::new(WebAsker {
                calls: crate::chat::CallLocator::new(Arc::clone(&log)),
                log: Arc::clone(&log),
                session: session_id.to_string(),
                path: log_path.clone(),
                cancel: cancel.clone(),
            })),
        })
        .map_err(|e| {
            agent_evolution_core::Error::new(
                agent_evolution_core::ErrorKind::Invalid,
                format!("web: wiring: {}", e.message()),
            )
        })?;
        note_diagnostics(&self.env.data_dir, &wired.notes);
        // The catalog must come from the same registry the executor will
        // advertise. A hand-written list would keep naming a tool this platform
        // dropped, and the model would search for something that cannot exist.
        let tool_catalog = wired.catalog();
        let executor = wired.executor();
        let auto_verify = (self.env.cfg.verify.after_edit
            && executor.specs().iter().any(|spec| spec.name == "verify"))
        .then(|| self.env.cfg.verify.only.clone());
        let tools: Option<Arc<dyn agent_evolution_agent::ToolRunner>> = if tool_less {
            None
        } else {
            let base: Arc<dyn agent_evolution_agent::ToolRunner> = Arc::new(ToolRunnerAdapter {
                executor,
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

        let slot: Arc<Mutex<Option<TurnContext>>> = Arc::new(Mutex::new(None));
        let delta_slot = Arc::clone(&slot);
        let on_delta: agent_evolution_agent::DeltaHook = Arc::new(move |turn, step, text| {
            let live = delta_slot.lock().ok().and_then(|guard| guard.clone());
            if let Some(ctx) = live {
                ctx.delta(turn, step, text);
            }
        });
        let reasoning_slot = Arc::clone(&slot);
        let on_reasoning: agent_evolution_agent::ReasoningHook =
            Arc::new(move |turn, step, text| {
                let live = reasoning_slot.lock().ok().and_then(|guard| guard.clone());
                if let Some(ctx) = live {
                    ctx.reasoning(turn, step, text);
                }
            });
        let steer_slot = Arc::clone(&slot);
        let steering: agent_evolution_agent::SteeringHook = Arc::new(move || {
            steer_slot
                .lock()
                .ok()
                .and_then(|guard| guard.clone())
                .map(|ctx| ctx.take_steering())
                .unwrap_or_default()
        });

        let mut opts = AgentOptions::new(
            Arc::clone(&self.provider),
            Arc::clone(&log),
            model.clone(),
            session_id.to_string(),
            self.workspace.clone(),
        );
        opts.prompt_recorded = true; // the HTTP layer wrote turn/start + user/message
        opts.tools = tools;
        opts.attachments = Some(crate::attachments::parts_hook_with_remote(
            &self.env.data_dir,
            Some(PathBuf::from(&self.workspace)),
            self.remote_fs
                .clone()
                .map(agent_evolution_tool::builtin::remote_fs::RemoteFs::new),
        ));
        opts.hidden = Some(Arc::new(crate::context_tools::hidden_hook(&log_path)));
        opts.hooks = wired.hooks().clone();
        opts.on_delta = Some(on_delta);
        opts.on_reasoning = Some(on_reasoning);
        opts.steering = Some(steering);
        opts.cancel = cancel.clone();
        // Same section, same resolution as the CLI turn: a config that turns the
        // trim on must mean the same thing on both surfaces, or it is a lie on
        // one of them. The call also sets `provider_name`, so the label and the
        // policy cannot describe different hosts.
        crate::cachewire::apply(&mut opts, self.env.cfg.as_ref(), &self.provider_name);
        crate::contextwire::apply(&mut opts, self.env.cfg.as_ref());
        // A level picked in the composer wins over the startup snapshot of
        // `config.json`. The chip writes both, but only this copy is live: the
        // file is not re-read until the next restart.
        let effort = self
            .effort
            .lock()
            .expect("web: effort lock poisoned")
            .trim()
            .to_string();
        if !effort.is_empty() {
            opts.reasoning_effort = Some(effort);
        }
        opts.dispatch = crate::telemetry::dispatch(session_id, &model, &self.provider_name);
        // The web surface sent no system prompt at all before workbenches existed;
        // the pack's body is the first one it sends. `system_for` keeps any base
        // prompt below a separator so neither half can be read as the other.
        opts.system = crate::memory_prompt::system_with_memory_query_and_tools(
            Some(pack),
            &self.env.system,
            &self.env.data_dir,
            &self.workspace,
            "",
            &tool_catalog,
        );
        opts.workbench = slug.clone();

        let agent = match Agent::new(opts) {
            Ok(agent) => agent,
            Err(e) => {
                return Err(agent_evolution_core::Error::new(
                    agent_evolution_core::ErrorKind::Invalid,
                    format!("web: agent: {}", e.message()),
                ))
            }
        };
        let host = Arc::new(ResidentHost {
            agent,
            cancel,
            slot,
            lease,
            lock: Mutex::new(()),
            workbench: slug,
            approve,
            model: model.clone(),
            model_epoch,
            memory_extract: crate::memory_extract::MemoryExtractor::from_config(
                Arc::clone(&self.provider),
                model.clone(),
                self.env.data_dir.clone(),
                self.workspace.clone(),
                self.env.cfg.as_ref(),
            ),
            in_flight: AtomicUsize::new(0),
            _wired: wired,
        });
        hosts.insert(session_id.to_string(), Arc::clone(&host), now);
        host.in_flight.fetch_add(1, Ordering::SeqCst);
        let evicted = hosts.evict(
            now,
            max,
            idle,
            |host| host.in_flight.load(Ordering::SeqCst) == 0 && host.lock.try_lock().is_ok(),
            |host| host.lease.release(),
        );
        if evicted > 0 {
            self.host_evictions
                .fetch_add(evicted, std::sync::atomic::Ordering::SeqCst);
        }
        if hosts.len() > max && max > 0 {
            note_diagnostics(
                &self.env.data_dir,
                &[format!(
                    "resident hosts: {} live hosts exceed max {} because every candidate is serving a turn",
                    hosts.len(),
                    max
                )],
            );
        }
        Ok(HostLease { host })
    }
}

impl TurnRunner for WebRunner {
    fn run_turn(&self, ctx: &TurnContext, session_id: &str, text: &str) -> Result<()> {
        // The lease comes before compaction, not after. Compaction appends a
        // summary; a process that does not own the session must not get that
        // far. Building the host is also what fails fast when another live
        // process already owns this session.
        let host = self.host_for(session_id)?;
        host.lease.ensure_current()?;
        // Compaction happens at the top of the turn, before the loop reads the log,
        // which means it can never cut into the prompt the user is waiting on: the
        // HTTP layer already wrote turn/start + user/message, so those records are
        // the open tail the planner keeps. The cost is that this turn still sends
        // the long history once; the next one does not.
        let _ = self.compact(session_id);
        // Bridge the server's cancellation token into the agent's flag. The
        // server calls `cancel()` before flipping ctx.cancel, so this is mostly
        // a belt-and-braces path for in-process callers.
        *self.turn_cancel.lock().expect("web: turn_cancel poisoned") = Some(ctx.cancel.clone());
        // Plan mode is a property of this turn, so it is set from the context on
        // every turn rather than left on the agent: a host is resident across
        // turns, and a flag nobody clears is a session stuck unable to write.
        host.agent.set_plan_mode(ctx.plan);
        host.turn(ctx, &self.env.data_dir, text);
        Ok(())
    }

    fn cancel(&self) -> Result<()> {
        if let Ok(guard) = self.agent_cancel.lock() {
            guard.cancel_with(agent_evolution_agent::Cause::User);
        }
        Ok(())
    }
}

/// Appends the tool-wiring diagnostics to `<data_dir>/web.log`.
///
/// A skipped MCP server, a skills root that does not exist, a child process
/// that complained: all of it is the operator's business, and none of it may
/// cost a turn. Writing that to stderr from the turn thread is a trap — stderr
/// is a pipe whenever a harness, a CI job or `2>file` owns it, and a pipe whose
/// reader has stopped reading blocks the writer, which here is the turn the
/// client is waiting on. A file has no such back-pressure.
fn note_diagnostics(data_dir: &Path, notes: &[String]) {
    if notes.is_empty() {
        return;
    }
    let path = data_dir.join("web.log");
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        // Nowhere to write is not a reason to fail a turn; the notes are
        // diagnostics, not results.
        return;
    };
    for note in notes {
        let _ = writeln!(file, "agent-evolution web: {note}");
    }
}

fn open_browser(url: &str) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

/// Run `agent-evolution web`.
pub fn run(args: &[String], _stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    run_inner(args, stderr)
}

fn run_inner(args: &[String], stderr: &mut dyn Write) -> i32 {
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
fn plain_workspace(path: std::path::PathBuf) -> std::path::PathBuf {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_string()).collect()
    }

    /// The regression that cost a whole evening: a turn stalled forever because
    /// the tool-wiring note was written to stderr, which was a pipe nobody was
    /// draining. The note must land in a file, and an empty note list must not
    /// create one.
    #[test]
    fn diagnostics_go_to_a_file_and_not_to_stderr() {
        let dir =
            std::env::temp_dir().join(format!("agent-evolution-web-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        note_diagnostics(&dir, &[]);
        assert!(
            !dir.join("web.log").exists(),
            "an empty note list must not create a diagnostics file"
        );

        note_diagnostics(&dir, &["skill: root missing".to_string()]);
        note_diagnostics(&dir, &["mcp server skipped: boom".to_string()]);
        let text = std::fs::read_to_string(dir.join("web.log")).expect("diagnostics file");
        assert!(
            text.contains("agent-evolution web: skill: root missing"),
            "{text}"
        );
        assert!(
            text.contains("agent-evolution web: mcp server skipped: boom"),
            "{text}"
        );
        assert_eq!(
            text.lines().count(),
            2,
            "each note is one line and appends: {text}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flags_and_positional_rejection() {
        let mut err = Vec::new();
        assert_eq!(
            run(&args(&["extra"]), &mut Vec::new(), &mut err),
            EXIT_USAGE
        );
        assert!(String::from_utf8_lossy(&err).contains("takes flags only"));
    }

    #[test]
    fn child_approval_writes_one_parent_request_and_waits_for_the_click() {
        use agent_evolution_session::{Options as StoreOptions, Store};
        use agent_evolution_tool::Call;

        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-web-child-approval-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("session.jsonl");
        let store: Arc<Store> =
            Arc::new(Store::open(&path, StoreOptions::default()).expect("store"));
        store
            .append(&crate::chat::step_event(
                "s-child",
                7,
                1,
                EventType::TURN_START,
                json!({}),
            ))
            .expect("turn start");

        let approver = WebChildApprover {
            log: Arc::clone(&store) as Arc<dyn EventLog>,
            session: "s-child".to_string(),
            path: path.clone(),
            cancel: agent_evolution_agent::Cancel::default(),
        };
        let clicker = {
            let store = Arc::clone(&store);
            thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    let events = store.read_all().expect("read");
                    if let Some(request) = events
                        .iter()
                        .find(|event| event.typ == EventType::APPROVAL_REQUEST.as_str())
                    {
                        let id = request
                            .payload
                            .as_ref()
                            .and_then(|payload| payload.get("approvalId"))
                            .and_then(|value| value.as_str())
                            .expect("approval id")
                            .to_string();
                        store
                            .append(&crate::chat::step_event(
                                "s-child",
                                7,
                                1,
                                EventType::APPROVAL_DECISION,
                                json!({
                                    "approvalId": id,
                                    "callId": "child-call-1",
                                    "decision": "allow",
                                    "decidedBy": "user",
                                }),
                            ))
                            .expect("decision");
                        return;
                    }
                    assert!(Instant::now() < deadline, "the child never asked");
                    thread::sleep(Duration::from_millis(10));
                }
            })
        };

        let answer = approver.approve(ApprovalRequest {
            call: Call::new(
                "child-call-1",
                "web_fetch",
                json!({"url": "https://example.com"}),
                "/ws",
            ),
            reason: "network access".to_string(),
        });
        assert_eq!(answer, Ok(true), "the click is the answer");
        clicker.join().expect("clicker");

        let events = store.read_all().expect("read");
        let requests: Vec<_> = events
            .iter()
            .filter(|event| event.typ == EventType::APPROVAL_REQUEST.as_str())
            .collect();
        assert_eq!(requests.len(), 1, "one child call, one parent card");
        assert_eq!(requests[0].turn, 7, "the card belongs to the open turn");
        assert_eq!(
            requests[0]
                .payload
                .as_ref()
                .and_then(|payload| payload.get("from"))
                .and_then(|value| value.as_str()),
            Some("subagent")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_workspace_is_plain_for_child_processes() {
        assert_eq!(
            plain_workspace(std::path::PathBuf::from(r"\\?\E:\work\agent-evolution")),
            std::path::PathBuf::from(r"E:\work\agent-evolution"),
        );
        assert_eq!(
            plain_workspace(std::path::PathBuf::from(r"\\?\UNC\server\share\work")),
            std::path::PathBuf::from(r"\\server\share\work"),
        );
    }

    #[test]
    fn approve_prompt_is_rejected_with_web_hint() {
        let mut err = Vec::new();
        let code = run(&args(&["--approve", "prompt"]), &mut Vec::new(), &mut err);
        assert_eq!(code, EXIT_USAGE);
        let text = String::from_utf8_lossy(&err);
        assert!(text.contains("--approve=prompt"), "{text}");
        assert!(text.contains("--approve=web"), "{text}");
    }

    #[test]
    fn approve_unknown_is_rejected() {
        let mut err = Vec::new();
        assert_eq!(
            run(&args(&["--approve=bogus"]), &mut Vec::new(), &mut err),
            EXIT_USAGE
        );
        assert!(String::from_utf8_lossy(&err).contains("use web, never or always"));
    }

    #[test]
    fn approve_modes() {
        let mut err = Vec::new();
        assert_eq!(web_approve_mode("", &mut err), Ok(WebApproveMode::Web));
        assert_eq!(web_approve_mode("web", &mut err), Ok(WebApproveMode::Web));
        assert_eq!(
            web_approve_mode("never", &mut err),
            Ok(WebApproveMode::Never)
        );
        assert_eq!(
            web_approve_mode("always", &mut err),
            Ok(WebApproveMode::Always)
        );
    }

    #[test]
    fn approval_caps_only_offer_what_the_flag_allows() {
        assert_eq!(WebApproveMode::Never.allowed(), vec!["never"]);
        assert_eq!(WebApproveMode::Web.allowed(), vec!["never", "web"]);
        assert_eq!(
            WebApproveMode::Always.allowed(),
            vec!["never", "web", "always"]
        );
        assert!(WebApproveMode::Never.rank() < WebApproveMode::Web.rank());
        assert!(WebApproveMode::Web.rank() < WebApproveMode::Always.rank());
    }

    #[test]
    fn parse_flags_after_value_and_equals() {
        let parsed = parse_web_flags(
            &args(&["--model", "m1", "--approve=never", "--no-browser"]),
            &mut Vec::new(),
        )
        .expect("flags parse");
        assert_eq!(parsed.model, "m1");
        assert_eq!(parsed.approve, "never");
        assert!(parsed.no_browser);
        assert_eq!(parsed.addr, DEFAULT_ADDR);

        let parsed = parse_web_flags(
            &args(&["--ssh", "deploy@host", "--ssh-workspace=/srv/repo"]),
            &mut Vec::new(),
        )
        .expect("ssh flags parse");
        assert_eq!(parsed.ssh, "deploy@host");
        assert_eq!(parsed.ssh_workspace, "/srv/repo");

        let parsed = parse_web_flags(
            &args(&[
                "--ssh",
                "deploy@host",
                "--ssh-workspace",
                "/srv/repo",
                "--ssh-port",
                "2222",
                "--ssh-identity",
                "/home/me/.ssh/id_ed25519",
                "--ssh-fs",
            ]),
            &mut Vec::new(),
        )
        .expect("extended ssh flags parse");
        assert_eq!(parsed.ssh_port, Some(2222));
        assert_eq!(parsed.ssh_identity, "/home/me/.ssh/id_ed25519");
        assert!(parsed.ssh_fs);
    }

    #[test]
    fn a_bad_ssh_port_is_a_usage_error_at_parse_time() {
        let mut err = Vec::new();
        let code = parse_web_flags(&args(&["--ssh-port", "0"]), &mut err)
            .expect_err("zero is out of range");
        assert_eq!(code, EXIT_USAGE);
        assert!(String::from_utf8_lossy(&err).contains("--ssh-port"));
    }

    // -----------------------------------------------------------------------
    // Compaction on the web surface
    // -----------------------------------------------------------------------

    /// A provider that answers every request with one delta and then closes.
    /// The summarizer never offers tools, so a single text delta is a complete
    /// answer for it.
    struct FixedProvider(String);

    struct FixedStream {
        text: Option<String>,
    }

    impl agent_evolution_llm::Stream for FixedStream {
        fn recv(&mut self) -> Result<Option<agent_evolution_llm::Delta>> {
            Ok(self.text.take().map(|text| agent_evolution_llm::Delta {
                text,
                ..Default::default()
            }))
        }
        fn close(&mut self) {}
    }

    impl Provider for FixedProvider {
        fn stream(
            &self,
            _request: &agent_evolution_llm::Request,
        ) -> Result<Box<dyn agent_evolution_llm::Stream>> {
            Ok(Box::new(FixedStream {
                text: Some(self.0.clone()),
            }))
        }
    }

    /// Records every request so a test can inspect the tools and system prompt
    /// the real wiring produced.
    struct CapturingProvider {
        seen: Arc<Mutex<Vec<agent_evolution_llm::Request>>>,
        text: String,
    }

    impl Provider for CapturingProvider {
        fn stream(
            &self,
            request: &agent_evolution_llm::Request,
        ) -> Result<Box<dyn agent_evolution_llm::Stream>> {
            self.seen.lock().expect("requests").push(request.clone());
            Ok(Box::new(FixedStream {
                text: Some(self.text.clone()),
            }))
        }
    }

    /// Answers the turn with text, and the post-turn extractor with JSON. The
    /// two calls share a provider in production, so the test uses the same
    /// shape and tells them apart by the extractor's own system prompt.
    struct TurnAndMemoryProvider;

    struct TurnAndMemoryStream {
        text: Option<String>,
    }

    impl agent_evolution_llm::Stream for TurnAndMemoryStream {
        fn recv(&mut self) -> Result<Option<agent_evolution_llm::Delta>> {
            Ok(self.text.take().map(|text| agent_evolution_llm::Delta {
                text,
                ..Default::default()
            }))
        }
        fn close(&mut self) {}
    }

    impl Provider for TurnAndMemoryProvider {
        fn stream(
            &self,
            request: &agent_evolution_llm::Request,
        ) -> Result<Box<dyn agent_evolution_llm::Stream>> {
            let system = request
                .messages
                .first()
                .map(|message| message.content.as_str())
                .unwrap_or("");
            let text = if system.contains("extract durable memories") {
                json!({
                    "memories": [{
                        "text": "这个项目的提交信息一律用中文。",
                        "scope": "project",
                        "confidence": 0.95
                    }]
                })
                .to_string()
            } else {
                "answer".to_string()
            };
            Ok(Box::new(TurnAndMemoryStream { text: Some(text) }))
        }
    }

    /// The web surface must fold history the same way the CLI does: one summary
    /// record that replaces a run of complete turns, written through the server
    /// because the server owns the seq counter.
    ///
    /// The claim this test pins is the one the README used to get wrong. The
    /// summary lands *in the current turn*, appended after the HTTP layer's
    /// `turn/start` + `user/message`; the plan's `replaces` stops at the last
    /// closed turn, so the open tail is re-applied after the summary by
    /// projection. Nothing is deferred to the next turn.
    #[test]
    fn web_compaction_folds_closed_turns_into_one_summary() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-web-compact-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        let server = Arc::new(
            agent_evolution_server::Server::new(ServerOptions {
                addr: "127.0.0.1:0".to_string(),
                data_dir: dir.clone(),
                version: "test".to_string(),
                token: "test-token".to_string(),
                ..ServerOptions::default()
            })
            .expect("server"),
        );
        let session = "web_compact_session";
        server
            .append_event(
                session,
                &Event::new(session, EventType::SESSION_START, Some(json!({}))),
            )
            .expect("session/start");

        // 60 complete turns of four events each: comfortably over the 200-record
        // floor and an exact multiple of a turn, so the plan's `to` is the last
        // turn/end and nothing has to be guessed.
        for turn in 1..=60u32 {
            for typ in [
                EventType::TURN_START,
                EventType::USER_MESSAGE,
                EventType::ASSISTANT_MESSAGE,
                EventType::TURN_END,
            ] {
                // The summarizer projects `text`, so a fixture that only carries
                // `turn` projects to zero messages and the summarizer answers an
                // empty string without an error. Seed what the product writes.
                let text = format!("turn {turn} of the fold");
                let payload = match typ {
                    EventType::USER_MESSAGE => json!({ "text": text }),
                    EventType::ASSISTANT_MESSAGE => json!({ "text": text }),
                    _ => json!({ "turn": turn }),
                };
                let mut event = Event::new(session, typ, Some(payload));
                event.turn = turn;
                server.append_event(session, &event).expect("seed event");
            }
        }
        // The HTTP layer writes these two before the runner runs, which is what
        // makes "the summary lands one turn late" false.
        for typ in [EventType::TURN_START, EventType::USER_MESSAGE] {
            let mut event = Event::new(session, typ, Some(json!({ "text": "open" })));
            event.turn = 61;
            server.append_event(session, &event).expect("open tail");
        }

        let runner = WebRunner::new(
            Arc::clone(&server),
            Arc::new(FixedProvider("the fold, in the model's words".to_string())),
            String::new(),
            "fixed-model".to_string(),
            dir.to_string_lossy().to_string(),
            SandboxMode::ReadOnly,
            WebApproveMode::Never,
            TurnEnv {
                cfg: Arc::new(Config::default()),
                data_dir: dir.clone(),
                system: String::new(),
                workbenches: Arc::new(
                    agent_evolution_workbench::builtin().expect("built-in packs parse"),
                ),
                selected: crate::workbenches::DEFAULT_SLUG.to_string(),
            },
        );
        assert!(
            runner.compact(session).expect("compaction runs"),
            "241 records must produce a summary"
        );

        let log = std::fs::read_to_string(server.path(session)).expect("log");
        let events = parse_log(&log).expect("log parses");
        let summary = events.last().expect("a summary is the last record");
        assert_eq!(
            summary.typ,
            EventType::COMPACTION_SUMMARY.as_str(),
            "tail was {:?}",
            events
                .iter()
                .rev()
                .take(3)
                .map(|event| event.typ.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            summary.payload.as_ref().expect("payload")["summary"],
            json!("the fold, in the model's words")
        );
        // The replacement stops at the last closed turn: turn 61 is still open,
        // so its turn/start and user/message stay outside the folded range.
        let replaces = &summary.payload.as_ref().expect("payload")["replaces"];
        assert_eq!(replaces["from"], json!(1));
        let to = replaces["to"].as_u64().expect("to is a seq");
        let folded = events
            .iter()
            .find(|event| event.seq == to)
            .expect("the folded range ends on a real record");
        assert_eq!(
            folded.typ,
            EventType::TURN_END.as_str(),
            "a plan may only cut at a turn boundary"
        );
        assert!(
            events
                .iter()
                .any(|event| event.seq > to && event.typ == EventType::USER_MESSAGE.as_str()),
            "the open prompt must survive the fold"
        );

        // A second call must not mint a second summary of the same range.
        assert!(
            !runner.compact(session).expect("second compaction runs"),
            "an already-folded range must not be folded twice"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A log can hold hundreds of records that project to no messages at all:
    /// turns that only called tools, or messages written without text. The
    /// summarizer answers those with an empty string and no error, so the fold
    /// has to refuse them itself — otherwise the session loses its history and
    /// gains no account of it.
    #[test]
    fn web_compaction_refuses_an_empty_summary() {
        let dir =
            std::env::temp_dir().join(format!("agent-evolution-web-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        let server = Arc::new(
            agent_evolution_server::Server::new(ServerOptions {
                addr: "127.0.0.1:0".to_string(),
                data_dir: dir.clone(),
                version: "test".to_string(),
                token: "test-token".to_string(),
                ..ServerOptions::default()
            })
            .expect("server"),
        );
        let session = "web_empty_summary";
        server
            .append_event(
                session,
                &Event::new(session, EventType::SESSION_START, Some(json!({}))),
            )
            .expect("session/start");
        for turn in 1..=60u32 {
            for typ in [
                EventType::TURN_START,
                EventType::USER_MESSAGE,
                EventType::ASSISTANT_MESSAGE,
                EventType::TURN_END,
            ] {
                let mut event = Event::new(session, typ, Some(json!({ "turn": turn })));
                event.turn = turn;
                server.append_event(session, &event).expect("seed event");
            }
        }
        let before = std::fs::read(server.path(session)).expect("log before");

        let runner = WebRunner::new(
            Arc::clone(&server),
            Arc::new(FixedProvider(String::new())),
            String::new(),
            "fixed-model".to_string(),
            dir.to_string_lossy().to_string(),
            SandboxMode::ReadOnly,
            WebApproveMode::Never,
            TurnEnv {
                cfg: Arc::new(Config::default()),
                data_dir: dir.clone(),
                system: String::new(),
                workbenches: Arc::new(
                    agent_evolution_workbench::builtin().expect("built-in packs parse"),
                ),
                selected: crate::workbenches::DEFAULT_SLUG.to_string(),
            },
        );

        assert!(
            !runner.compact(session).expect("compaction answers"),
            "an empty summary is refused rather than appended"
        );
        let after = std::fs::read(server.path(session)).expect("log after");
        assert_eq!(before, after, "a refused fold must not touch the log");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The point of H4: work queued by somebody else is consumed by the turn that
    /// is already running, without the operator sending anything else.
    ///
    /// The queue lives in the log, so "another process" is simulated by appending
    /// the same record that process would write. Nothing about this involves a
    /// timer or a background thread: `run_turn` simply asks after it is done.
    #[test]
    fn a_message_queued_by_another_process_is_drained_after_the_turn() {
        let dir =
            std::env::temp_dir().join(format!("agent-evolution-web-drain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        let server = Arc::new(
            agent_evolution_server::Server::new(ServerOptions {
                addr: "127.0.0.1:0".to_string(),
                data_dir: dir.clone(),
                version: "test".to_string(),
                token: "test-token".to_string(),
                ..ServerOptions::default()
            })
            .expect("server"),
        );
        let session = "web_drain_session";
        server
            .append_event(
                session,
                &Event::new(session, EventType::SESSION_START, Some(json!({}))),
            )
            .expect("session/start");
        // What the HTTP layer writes before it calls the runner.
        for typ in [EventType::TURN_START, EventType::USER_MESSAGE] {
            let mut event = Event::new(session, typ, Some(json!({ "text": "first question" })));
            event.turn = 1;
            server.append_event(session, &event).expect("open turn");
        }
        // Somebody else asks for work to happen after this turn.
        let queued = agent_evolution_agent::inbox::Msg::new("work from another process")
            .expect("message id")
            .with_source("cli");
        let empty = agent_evolution_agent::inbox::fold(&[]);
        let enqueue = agent_evolution_agent::inbox::enqueue(
            session,
            agent_evolution_agent::inbox::Target::NextTurn,
            &empty,
            &queued,
        );
        server.append_event(session, &enqueue).expect("queued");

        let runner = WebRunner::new(
            Arc::clone(&server),
            Arc::new(FixedProvider("answer".to_string())),
            String::new(),
            "fixed-model".to_string(),
            dir.to_string_lossy().to_string(),
            SandboxMode::ReadOnly,
            WebApproveMode::Never,
            TurnEnv {
                cfg: Arc::new(Config::default()),
                data_dir: dir.clone(),
                system: String::new(),
                workbenches: Arc::new(
                    agent_evolution_workbench::builtin().expect("built-in packs parse"),
                ),
                selected: crate::workbenches::DEFAULT_SLUG.to_string(),
            },
        );
        runner
            .run_turn(&TurnContext::default(), session, "first question")
            .expect("turn runs");

        let events = parse_log(&std::fs::read_to_string(server.path(session)).expect("log"))
            .expect("log parses");
        let ends = events
            .iter()
            .filter(|event| event.typ == EventType::TURN_END.as_str())
            .count();
        assert_eq!(ends, 2, "the queued message must run as its own turn");
        let asked: Vec<&str> = events
            .iter()
            .filter(|event| event.typ == EventType::USER_MESSAGE.as_str())
            .filter_map(|event| event.payload.as_ref()?.get("text")?.as_str())
            .collect();
        assert!(
            asked.contains(&"work from another process"),
            "the drained prompt must reach the model, saw {asked:?}"
        );
        let left = agent_evolution_agent::inbox::fold(&events);
        assert!(
            left.is_empty(),
            "a drained queue must be empty afterwards, saw {left:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat workbench must reach the provider with no tools and without the
    /// repository's standing instructions. The unit test covers the prompt
    /// function; this one covers the wiring a real web turn goes through.
    #[test]
    fn a_chat_session_sends_no_tools_and_no_repository_instructions() {
        let dir =
            std::env::temp_dir().join(format!("agent-evolution-web-chat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let workspace = dir.join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace");
        std::fs::write(
            workspace.join("AGENTS.md"),
            "# AGENTS.md\n\nchat-must-not-see-this-project-rule",
        )
        .expect("agents file");

        let server = Arc::new(
            agent_evolution_server::Server::new(ServerOptions {
                addr: "127.0.0.1:0".to_string(),
                data_dir: dir.clone(),
                version: "test".to_string(),
                token: "test-token".to_string(),
                ..ServerOptions::default()
            })
            .expect("server"),
        );
        let session = "web_chat_session";
        server
            .append_event(
                session,
                &Event::new(
                    session,
                    EventType::SESSION_START,
                    Some(json!({ "workbench": "chat" })),
                ),
            )
            .expect("session/start");
        for typ in [EventType::TURN_START, EventType::USER_MESSAGE] {
            let mut event = Event::new(session, typ, Some(json!({ "text": "解释一下质数" })));
            event.turn = 1;
            server.append_event(session, &event).expect("open turn");
        }

        let seen = Arc::new(Mutex::new(Vec::new()));
        let provider = CapturingProvider {
            seen: Arc::clone(&seen),
            text: "答案".to_string(),
        };
        let runner = WebRunner::new(
            Arc::clone(&server),
            Arc::new(provider),
            String::new(),
            "fixed-model".to_string(),
            workspace.to_string_lossy().to_string(),
            SandboxMode::ReadOnly,
            WebApproveMode::Never,
            TurnEnv {
                cfg: Arc::new(Config::default()),
                data_dir: dir.clone(),
                system: String::new(),
                workbenches: Arc::new(
                    agent_evolution_workbench::builtin().expect("built-in packs parse"),
                ),
                selected: crate::workbenches::DEFAULT_SLUG.to_string(),
            },
        );
        runner
            .run_turn(&TurnContext::default(), session, "解释一下质数")
            .expect("turn runs");

        let requests = seen.lock().expect("requests");
        let first = requests.first().expect("the turn called the provider");
        let names: Vec<&str> = first.tools.iter().map(|tool| tool.name.as_str()).collect();
        assert!(
            first.tools.is_empty(),
            "chat must not send tools: {names:?}"
        );
        let system = first
            .messages
            .first()
            .map(|message| message.content.as_str())
            .unwrap_or("");
        assert!(
            !system.contains("chat-must-not-see-this-project-rule"),
            "chat must not receive AGENTS.md: {system}"
        );
        assert!(
            system.contains("对话工作台"),
            "chat prompt missing: {system}"
        );
        drop(requests);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A coding session must start with the stable core plus `tool_search`,
    /// not with every schema the build owns.
    #[test]
    fn a_coding_session_starts_with_core_tools_and_tool_search() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-web-coding-search-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let workspace = dir.join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace");

        let server = Arc::new(
            agent_evolution_server::Server::new(ServerOptions {
                addr: "127.0.0.1:0".to_string(),
                data_dir: dir.clone(),
                version: "test".to_string(),
                token: "test-token".to_string(),
                ..ServerOptions::default()
            })
            .expect("server"),
        );
        let session = "web_coding_search";
        server
            .append_event(
                session,
                &Event::new(
                    session,
                    EventType::SESSION_START,
                    Some(json!({ "workbench": "coding" })),
                ),
            )
            .expect("session/start");
        for typ in [EventType::TURN_START, EventType::USER_MESSAGE] {
            let mut event = Event::new(session, typ, Some(json!({ "text": "看一下仓库结构" })));
            event.turn = 1;
            server.append_event(session, &event).expect("open turn");
        }

        let seen = Arc::new(Mutex::new(Vec::new()));
        let provider = CapturingProvider {
            seen: Arc::clone(&seen),
            text: "答案".to_string(),
        };
        let runner = WebRunner::new(
            Arc::clone(&server),
            Arc::new(provider),
            String::new(),
            "fixed-model".to_string(),
            workspace.to_string_lossy().to_string(),
            SandboxMode::ReadOnly,
            WebApproveMode::Never,
            TurnEnv {
                cfg: Arc::new(Config::default()),
                data_dir: dir.clone(),
                system: String::new(),
                workbenches: Arc::new(
                    agent_evolution_workbench::builtin().expect("built-in packs parse"),
                ),
                selected: crate::workbenches::DEFAULT_SLUG.to_string(),
            },
        );
        runner
            .run_turn(&TurnContext::default(), session, "看一下仓库结构")
            .expect("turn runs");

        let requests = seen.lock().expect("requests");
        let first = requests.first().expect("the turn called the provider");
        let names: Vec<&str> = first.tools.iter().map(|tool| tool.name.as_str()).collect();
        assert!(names.contains(&"fs_read"), "{names:?}");
        assert!(names.contains(&"shell"), "{names:?}");
        assert!(names.contains(&"tool_search"), "{names:?}");
        assert!(!names.contains(&"repo_map"), "{names:?}");
        assert!(!names.contains(&"web_search"), "{names:?}");
        assert!(!names.contains(&"batch"), "{names:?}");
        assert!(
            names.len() < 15,
            "coding must not advertise the whole registry: {names:?}"
        );
        let system = first
            .messages
            .first()
            .map(|message| message.content.as_str())
            .unwrap_or("");
        assert!(system.contains("工具分两层"), "{system}");
        assert!(system.contains("## 原生工具目录"), "{system}");
        assert!(
            system.contains("`repo_map` —"),
            "the catalog must come from the registry: {system}"
        );
        assert!(
            !system.contains("`fs_read` —"),
            "core tools are already advertised and must not be repeated: {system}"
        );
        drop(requests);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A completed web turn must leave a durable preference in the notebook
    /// even when the model never calls the `memory` tool. The extractor runs on
    /// a worker thread, so the test polls for the file instead of joining it.
    #[test]
    fn a_web_turn_extracts_memory_after_the_answer() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-web-memory-extract-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        let server = Arc::new(
            agent_evolution_server::Server::new(ServerOptions {
                addr: "127.0.0.1:0".to_string(),
                data_dir: dir.clone(),
                version: "test".to_string(),
                token: "test-token".to_string(),
                ..ServerOptions::default()
            })
            .expect("server"),
        );
        let session = "web_memory_extract";
        server
            .append_event(
                session,
                &Event::new(session, EventType::SESSION_START, Some(json!({}))),
            )
            .expect("session/start");
        for typ in [EventType::TURN_START, EventType::USER_MESSAGE] {
            let mut event = Event::new(
                session,
                typ,
                Some(json!({ "text": "请记住：这个项目的提交信息一律用中文。" })),
            );
            event.turn = 1;
            server.append_event(session, &event).expect("open turn");
        }

        let runner = WebRunner::new(
            Arc::clone(&server),
            Arc::new(TurnAndMemoryProvider),
            String::new(),
            "fixed-model".to_string(),
            dir.to_string_lossy().to_string(),
            SandboxMode::ReadOnly,
            WebApproveMode::Never,
            TurnEnv {
                cfg: Arc::new(Config::default()),
                data_dir: dir.clone(),
                system: String::new(),
                workbenches: Arc::new(
                    agent_evolution_workbench::builtin().expect("built-in packs parse"),
                ),
                selected: crate::workbenches::DEFAULT_SLUG.to_string(),
            },
        );
        runner
            .run_turn(
                &TurnContext::default(),
                session,
                "请记住：这个项目的提交信息一律用中文。",
            )
            .expect("turn runs");

        let path = dir.join("memory").join("memory.jsonl");
        for _ in 0..100 {
            if path.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let log = std::fs::read_to_string(&path).expect("auto-extracted memory file");
        assert!(log.contains("提交信息一律用中文"), "{log}");
        let list = agent_evolution_server::memory_route::report(
            &dir,
            agent_evolution_protocol::memory_scope::PROJECT,
            &dir.to_string_lossy(),
        )
        .expect("memory report");
        assert_eq!(list.entries.len(), 1);
        assert_eq!(
            list.entries[0].scope,
            agent_evolution_protocol::memory_scope::PROJECT
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Idle eviction is a function of an injected clock, not of a sleep.
    #[test]
    fn host_cache_evicts_by_idle_time() {
        let now = Instant::now();
        let mut cache: HostCache<u32> = HostCache::default();
        cache.insert(
            "old".to_string(),
            Arc::new(1),
            now - Duration::from_secs(10),
        );
        cache.insert("fresh".to_string(), Arc::new(2), now);

        assert_eq!(
            cache.evict(now, 0, Duration::from_secs(5), |_| true, |_| {}),
            1,
            "only the host idle past the TTL may go"
        );
        assert_eq!(cache.len(), 1);
        assert!(cache.get("fresh", now).is_some());
        assert!(cache.get("old", now).is_none());
    }

    /// The count limit is LRU, not insertion order: a host used later survives
    /// even though it was inserted first.
    #[test]
    fn host_cache_evicts_the_least_recently_used() {
        let now = Instant::now();
        let mut cache: HostCache<u32> = HostCache::default();
        cache.insert(
            "first".to_string(),
            Arc::new(1),
            now - Duration::from_secs(2),
        );
        cache.insert(
            "second".to_string(),
            Arc::new(2),
            now - Duration::from_secs(1),
        );
        // Touch `first` so `second` is now the oldest.
        assert!(cache.get("first", now).is_some());

        assert_eq!(cache.evict(now, 1, Duration::ZERO, |_| true, |_| {}), 1);
        assert!(
            cache.get("first", now).is_some(),
            "recently used host stays"
        );
        assert!(cache.get("second", now).is_none(), "LRU host is evicted");
    }

    /// A host serving a turn must not be dropped, even when it is over both
    /// limits. The cap may temporarily yield to correctness.
    #[test]
    fn host_cache_never_evicts_a_busy_host() {
        let now = Instant::now();
        let mut cache: HostCache<u32> = HostCache::default();
        cache.insert(
            "busy".to_string(),
            Arc::new(1),
            now - Duration::from_secs(60),
        );
        assert_eq!(
            cache.evict(now, 0, Duration::from_secs(5), |_| false, |_| {}),
            0,
            "a busy host is not an eviction candidate"
        );
        assert_eq!(cache.len(), 1);
        assert_eq!(
            cache.evict(now, 1, Duration::ZERO, |_| false, |_| {}),
            0,
            "the count cap also yields while every host is busy"
        );
    }

    /// One agent per session, not one per turn.
    ///
    /// The observable part is `hosts`: two turns of the same session must leave
    /// exactly one entry, and both turns must have produced an answer. The point
    /// of caching is not the map — it is that the tool registry, MCP servers and
    /// plugins are dialled once per session instead of once per message.
    #[test]
    fn a_session_keeps_one_agent_across_turns() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-web-resident-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        let server = Arc::new(
            agent_evolution_server::Server::new(ServerOptions {
                addr: "127.0.0.1:0".to_string(),
                data_dir: dir.clone(),
                version: "test".to_string(),
                token: "test-token".to_string(),
                ..ServerOptions::default()
            })
            .expect("server"),
        );
        let session = "web_resident_session";
        server
            .append_event(
                session,
                &Event::new(session, EventType::SESSION_START, Some(json!({}))),
            )
            .expect("session/start");

        let runner = WebRunner::new(
            Arc::clone(&server),
            Arc::new(FixedProvider("answer".to_string())),
            String::new(),
            "fixed-model".to_string(),
            dir.to_string_lossy().to_string(),
            SandboxMode::ReadOnly,
            WebApproveMode::Never,
            TurnEnv {
                cfg: Arc::new(Config::default()),
                data_dir: dir.clone(),
                system: String::new(),
                workbenches: Arc::new(
                    agent_evolution_workbench::builtin().expect("built-in packs parse"),
                ),
                selected: crate::workbenches::DEFAULT_SLUG.to_string(),
            },
        );

        for (index, text) in ["first", "second"].iter().enumerate() {
            let turn = index as u32 + 1;
            for typ in [EventType::TURN_START, EventType::USER_MESSAGE] {
                let mut event = Event::new(session, typ, Some(json!({ "text": text })));
                event.turn = turn;
                server.append_event(session, &event).expect("open turn");
            }
            runner
                .run_turn(&TurnContext::default(), session, text)
                .expect("turn runs");
        }

        assert_eq!(
            runner.host_builds.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "two turns of one session must build one resident agent, not one each"
        );
        let hosts = runner.hosts.lock().expect("hosts lock");
        assert_eq!(hosts.len(), 1, "one session, one entry");
        drop(hosts);

        let events = parse_log(&std::fs::read_to_string(server.path(session)).expect("log"))
            .expect("log parses");
        let ends = events
            .iter()
            .filter(|event| event.typ == EventType::TURN_END.as_str())
            .count();
        assert_eq!(ends, 2, "both turns must close");
        let answers = events
            .iter()
            .filter(|event| event.typ == EventType::ASSISTANT_MESSAGE.as_str())
            .count();
        assert_eq!(answers, 2, "both turns must produce an answer");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A restart must close the turn a dead process left open, once, and must
    /// not touch a turn that a live host still owns.
    #[test]
    fn a_dead_turns_open_turn_is_recovered_once() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-web-recover-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let server = agent_evolution_server::Server::new(ServerOptions {
            addr: "127.0.0.1:0".to_string(),
            data_dir: dir.clone(),
            version: "test".to_string(),
            token: "test-token".to_string(),
            ..ServerOptions::default()
        })
        .expect("server");
        let session = "web_recover_session";
        server
            .append_event(
                session,
                &Event::new(session, EventType::SESSION_START, Some(json!({}))),
            )
            .expect("session/start");
        for (typ, payload) in [
            (EventType::TURN_START, json!({ "number": 1 })),
            (
                EventType::USER_MESSAGE,
                json!({ "text": "before the crash" }),
            ),
        ] {
            let mut event = Event::new(session, typ, Some(payload));
            event.turn = 1;
            server.append_event(session, &event).expect("open turn");
        }

        assert_eq!(
            recover_open_turn(&server, &dir, session).expect("recovery runs"),
            Some((1, 0)),
            "an open turn must be closed"
        );
        assert!(
            recover_open_turn(&server, &dir, session)
                .expect("second recovery runs")
                .is_none(),
            "a closed turn must not be closed twice"
        );

        let events =
            parse_log(&std::fs::read_to_string(server.path(session)).expect("log")).expect("parse");
        let end = events
            .iter()
            .find(|event| event.typ == EventType::TURN_END.as_str())
            .expect("turn/end landed");
        assert_eq!(end.turn, 1);
        let payload = end.payload.as_ref().expect("payload");
        assert_eq!(payload["reason"], "interrupted");
        assert!(
            payload.get("cancelledBy").is_none(),
            "nobody cancelled a turn the host abandoned"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Startup used to repair only the session that blocked `POST /sessions`.
    /// Every other crashed session stayed `running` in the sidebar forever.
    #[test]
    fn startup_sweep_closes_every_dead_open_turn_but_not_a_live_one() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-web-sweep-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let server = agent_evolution_server::Server::new(ServerOptions {
            addr: "127.0.0.1:0".to_string(),
            data_dir: dir.clone(),
            version: "test".to_string(),
            token: "test-token".to_string(),
            ..ServerOptions::default()
        })
        .expect("server");

        let open_turn = |session: &str| {
            server
                .append_event(
                    session,
                    &Event::new(
                        session,
                        EventType::SESSION_START,
                        Some(json!({ "workspace": "/w" })),
                    ),
                )
                .expect("session/start");
            for (typ, payload) in [
                (EventType::TURN_START, json!({ "number": 1 })),
                (
                    EventType::USER_MESSAGE,
                    json!({ "text": "before the crash" }),
                ),
            ] {
                let mut event = Event::new(session, typ, Some(payload));
                event.turn = 1;
                server.append_event(session, &event).expect("open turn");
            }
        };
        for session in ["sweep_a", "sweep_b", "sweep_live"] {
            open_turn(session);
        }
        let live = SessionLease::acquire(&dir, "sweep_live").expect("live host lease");

        let mut recovered = recover_dead_turns(&server, &dir).expect("sweep runs");
        recovered.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        assert_eq!(
            recovered
                .iter()
                .map(|open| open.session_id.as_str())
                .collect::<Vec<_>>(),
            ["sweep_a", "sweep_b"],
            "only the two dead sessions may be closed"
        );
        assert!(recovered
            .iter()
            .all(|open| open.turn == 1 && open.steps == 0));

        let ends = |session: &str| {
            parse_log(&std::fs::read_to_string(server.path(session)).expect("log"))
                .expect("parse")
                .into_iter()
                .filter(|event| event.typ == EventType::TURN_END.as_str())
                .count()
        };
        assert_eq!(ends("sweep_a"), 1);
        assert_eq!(ends("sweep_b"), 1);
        assert_eq!(ends("sweep_live"), 0, "a live host's turn must stay open");

        drop(live);
        assert_eq!(
            recover_dead_turns(&server, &dir)
                .expect("second sweep runs")
                .len(),
            1,
            "the released session is recovered on the next start"
        );
        assert_eq!(ends("sweep_live"), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A crashed turn makes `POST /sessions` answer `409` for its workspace.
    /// Recovery has to find that session before a new one can be created; this
    /// covers the lookup the start-up retry uses.
    #[test]
    fn a_crashed_session_is_found_by_workspace_and_recovered() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-web-conflict-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let server = agent_evolution_server::Server::new(ServerOptions {
            addr: "127.0.0.1:0".to_string(),
            data_dir: dir.clone(),
            version: "test".to_string(),
            token: "test-token".to_string(),
            ..ServerOptions::default()
        })
        .expect("server");
        let session = "crashed_workspace";
        let workspace_path = dir.join("workspace");
        std::fs::create_dir_all(&workspace_path).expect("workspace");
        let workspace = workspace_path.to_string_lossy().to_string();
        server
            .append_event(
                session,
                &Event::new(
                    session,
                    EventType::SESSION_START,
                    Some(json!({ "workspace": workspace, "cwd": workspace })),
                ),
            )
            .expect("session/start");
        for (typ, payload) in [
            (EventType::TURN_START, json!({ "number": 1 })),
            (EventType::USER_MESSAGE, json!({ "text": "left open" })),
        ] {
            let mut event = Event::new(session, typ, Some(payload));
            event.turn = 1;
            server.append_event(session, &event).expect("open turn");
        }

        assert_eq!(
            server
                .active_session_for_workspace(&workspace)
                .expect("lookup"),
            Some(session.to_string())
        );
        assert!(
            server
                .active_session_for_workspace(&dir.join("other").to_string_lossy())
                .expect("lookup")
                .is_none(),
            "another workspace must not match"
        );
        assert_eq!(
            recover_conflicting_session(&server, &dir, &workspace).expect("conflict recovery"),
            Some((session.to_string(), 1, 0))
        );
        assert!(
            server
                .active_session_for_workspace(&workspace)
                .expect("lookup after recovery")
                .is_none(),
            "the session is idle after its open turn is closed"
        );
        let request = CreateSessionRequest {
            workspace: workspace.clone(),
            model: None,
            profile: None,
            workbench: None,
            approve: None,
        };
        let created = server
            .create_session(&request)
            .expect("a new session can start after the crashed one is closed");
        assert_ne!(created.session.id, session);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_refuses_a_live_hosts_turn() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-web-recover-live-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let server = agent_evolution_server::Server::new(ServerOptions {
            addr: "127.0.0.1:0".to_string(),
            data_dir: dir.clone(),
            version: "test".to_string(),
            token: "test-token".to_string(),
            ..ServerOptions::default()
        })
        .expect("server");
        let session = "web_recover_live";
        server
            .append_event(
                session,
                &Event::new(session, EventType::SESSION_START, Some(json!({}))),
            )
            .expect("session/start");
        for (typ, payload) in [
            (EventType::TURN_START, json!({ "number": 1 })),
            (EventType::USER_MESSAGE, json!({ "text": "still running" })),
        ] {
            let mut event = Event::new(session, typ, Some(payload));
            event.turn = 1;
            server.append_event(session, &event).expect("open turn");
        }
        let live = SessionLease::acquire(&dir, session).expect("live host lease");
        let conflict =
            recover_open_turn(&server, &dir, session).expect_err("live host must refuse");
        assert_eq!(conflict.kind(), agent_evolution_core::ErrorKind::Conflict);
        assert!(
            ensure_session_available(&dir, session).is_err(),
            "starting a second web UI over a live host must fail"
        );
        let events =
            parse_log(&std::fs::read_to_string(server.path(session)).expect("log")).expect("parse");
        assert!(
            !events
                .iter()
                .any(|event| event.typ == EventType::TURN_END.as_str()),
            "nothing may close a live turn"
        );
        drop(live);
        assert!(
            ensure_session_available(&dir, session).is_ok(),
            "the session is available after the live host releases it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A second host must not be able to claim a session while the first holds
    /// it, and must be able to take over only after the first host releases the
    /// lease. This is the cross-process half of the resident-host contract; the
    /// unit tests in `resident` cover the lease itself.
    #[test]
    fn a_second_host_cannot_claim_a_live_session() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-web-lease-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");

        let server = Arc::new(
            agent_evolution_server::Server::new(ServerOptions {
                addr: "127.0.0.1:0".to_string(),
                data_dir: dir.clone(),
                version: "test".to_string(),
                token: "test-token".to_string(),
                ..ServerOptions::default()
            })
            .expect("server"),
        );
        let session = "web_lease_session";
        server
            .append_event(
                session,
                &Event::new(session, EventType::SESSION_START, Some(json!({}))),
            )
            .expect("session/start");
        for typ in [EventType::TURN_START, EventType::USER_MESSAGE] {
            let mut event = Event::new(session, typ, Some(json!({ "text": "first" })));
            event.turn = 1;
            server.append_event(session, &event).expect("open turn");
        }

        let new_runner = || {
            WebRunner::new(
                Arc::clone(&server),
                Arc::new(FixedProvider("answer".to_string())),
                String::new(),
                "fixed-model".to_string(),
                dir.to_string_lossy().to_string(),
                SandboxMode::ReadOnly,
                WebApproveMode::Never,
                TurnEnv {
                    cfg: Arc::new(Config::default()),
                    data_dir: dir.clone(),
                    system: String::new(),
                    workbenches: Arc::new(
                        agent_evolution_workbench::builtin().expect("built-in packs parse"),
                    ),
                    selected: crate::workbenches::DEFAULT_SLUG.to_string(),
                },
            )
        };
        let first = new_runner();
        let second = new_runner();

        first
            .run_turn(&TurnContext::default(), session, "first")
            .expect("the first host runs the turn");
        let refused = match second.host_for(session) {
            Ok(_) => panic!("a live lease must refuse a second host"),
            Err(error) => error,
        };
        assert_eq!(refused.kind(), agent_evolution_core::ErrorKind::Conflict);
        assert_eq!(
            second.host_builds.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a refused host must not build an agent"
        );

        // Evicting the first host drops its `SessionLease`; only then may the
        // second claim the session, and the epoch must advance.
        first.hosts.lock().expect("hosts lock").remove(session);
        let takeover = second
            .host_for(session)
            .expect("the released lease is free");
        assert_eq!(takeover.lease.epoch(), 2);
        drop(takeover);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A bounded cache must evict and rebuild without losing the log.
    ///
    /// The second session pushes the first over `maxResidentSessions`; the
    /// first session then asks again and must get a new agent. Its earlier
    /// events are still on disk, contiguous, and a third turn appends after
    /// them rather than starting a second history.
    #[test]
    fn a_capacity_limit_evicts_and_rebuilds_a_session() {
        let dir =
            std::env::temp_dir().join(format!("agent-evolution-web-evict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        let server = Arc::new(
            agent_evolution_server::Server::new(ServerOptions {
                addr: "127.0.0.1:0".to_string(),
                data_dir: dir.clone(),
                version: "test".to_string(),
                token: "test-token".to_string(),
                ..ServerOptions::default()
            })
            .expect("server"),
        );
        let sessions = ["web_evict_a", "web_evict_b"];
        for session in sessions {
            server
                .append_event(
                    session,
                    &Event::new(session, EventType::SESSION_START, Some(json!({}))),
                )
                .expect("session/start");
        }

        let mut cfg = Config::defaults();
        cfg.web.max_resident_sessions = 1;
        cfg.web.resident_idle_secs = 0;
        let runner = WebRunner::new(
            Arc::clone(&server),
            Arc::new(FixedProvider("answer".to_string())),
            String::new(),
            "fixed-model".to_string(),
            dir.to_string_lossy().to_string(),
            SandboxMode::ReadOnly,
            WebApproveMode::Never,
            TurnEnv {
                cfg: Arc::new(cfg),
                data_dir: dir.clone(),
                system: String::new(),
                workbenches: Arc::new(
                    agent_evolution_workbench::builtin().expect("built-in packs parse"),
                ),
                selected: crate::workbenches::DEFAULT_SLUG.to_string(),
            },
        );

        let open_turn = |session: &str, turn: u32, text: &str| {
            for typ in [EventType::TURN_START, EventType::USER_MESSAGE] {
                let mut event = Event::new(session, typ, Some(json!({ "text": text })));
                event.turn = turn;
                server.append_event(session, &event).expect("open turn");
            }
        };

        open_turn(sessions[0], 1, "a1");
        runner
            .run_turn(&TurnContext::default(), sessions[0], "a1")
            .expect("a1 runs");
        open_turn(sessions[1], 1, "b1");
        runner
            .run_turn(&TurnContext::default(), sessions[1], "b1")
            .expect("b1 runs");

        assert_eq!(
            runner.host_evictions.load(Ordering::SeqCst),
            1,
            "the second session must evict the first"
        );
        {
            let hosts = runner.hosts.lock().expect("hosts lock");
            assert_eq!(hosts.len(), 1, "the cap is one resident host");
            assert!(hosts.entries.contains_key(sessions[1]));
        }

        open_turn(sessions[0], 2, "a2");
        runner
            .run_turn(&TurnContext::default(), sessions[0], "a2")
            .expect("a2 runs after rebuild");

        assert_eq!(
            runner.host_builds.load(Ordering::SeqCst),
            3,
            "a, b, then a rebuilt: the third build is the eviction witness"
        );
        assert_eq!(
            runner.host_evictions.load(Ordering::SeqCst),
            2,
            "the rebuilt a evicts b"
        );

        let events = parse_log(&std::fs::read_to_string(server.path(sessions[0])).expect("log"))
            .expect("log parses");
        assert!(
            events.windows(2).all(|pair| pair[1].seq == pair[0].seq + 1),
            "the rebuilt host must append after the old history, not fork it"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| event.typ == EventType::TURN_END.as_str())
                .count(),
            2,
            "both a turns must remain readable"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The token is reset between turns.
    ///
    /// Without the reset this is the bug that only appears after an operator
    /// presses stop once: every later turn of that session begins cancelled and
    /// answers nothing, and the log says the operator stopped it.
    #[test]
    fn a_cancelled_turn_does_not_cancel_the_next_one() {
        let dir =
            std::env::temp_dir().join(format!("agent-evolution-web-reset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");

        let server = Arc::new(
            agent_evolution_server::Server::new(ServerOptions {
                addr: "127.0.0.1:0".to_string(),
                data_dir: dir.clone(),
                version: "test".to_string(),
                token: "test-token".to_string(),
                ..ServerOptions::default()
            })
            .expect("server"),
        );
        let session = "web_reset_session";
        server
            .append_event(
                session,
                &Event::new(session, EventType::SESSION_START, Some(json!({}))),
            )
            .expect("session/start");

        let runner = WebRunner::new(
            Arc::clone(&server),
            Arc::new(FixedProvider("answer".to_string())),
            String::new(),
            "fixed-model".to_string(),
            dir.to_string_lossy().to_string(),
            SandboxMode::ReadOnly,
            WebApproveMode::Never,
            TurnEnv {
                cfg: Arc::new(Config::default()),
                data_dir: dir.clone(),
                system: String::new(),
                workbenches: Arc::new(
                    agent_evolution_workbench::builtin().expect("built-in packs parse"),
                ),
                selected: crate::workbenches::DEFAULT_SLUG.to_string(),
            },
        );

        for (index, text) in ["first", "second"].iter().enumerate() {
            let turn = index as u32 + 1;
            for typ in [EventType::TURN_START, EventType::USER_MESSAGE] {
                let mut event = Event::new(session, typ, Some(json!({ "text": text })));
                event.turn = turn;
                server.append_event(session, &event).expect("open turn");
            }
            runner
                .run_turn(&TurnContext::default(), session, text)
                .expect("turn runs");
            if index == 0 {
                // The operator stops after the first turn has already finished,
                // which is exactly how a token left set would leak forward.
                runner.cancel().expect("cancel");
            }
        }

        let events = parse_log(&std::fs::read_to_string(server.path(session)).expect("log"))
            .expect("log parses");
        let reasons: Vec<String> = events
            .iter()
            .filter(|event| event.typ == EventType::TURN_END.as_str())
            .filter_map(|event| {
                event
                    .payload
                    .as_ref()?
                    .get("reason")?
                    .as_str()
                    .map(str::to_string)
            })
            .collect();
        assert_eq!(
            reasons,
            vec!["completed".to_string(), "completed".to_string()],
            "the second turn inherited a cancellation"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
