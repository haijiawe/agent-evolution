//! `agent-evolution chat` — run one agent turn and stream the answer to stdout.
//!
//! Layer L3. Ported from `forge-go/cmd/forge/chat.go`. The event log is the only
//! truth: every fact is appended before it is reported, so a restart never loses
//! what happened. This module owns argument parsing, session recovery and the
//! approval conversation; the agent crate owns the turn/step event order.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use agent_evolution_agent::{
    Agent, EventLog, Options as AgentOptions, ProviderSummarizer, ToolResult as AgentToolResult,
};
use agent_evolution_config::Config;
use agent_evolution_core::{Event, EventType, Result};
use agent_evolution_sandbox::{mode_from_str, Mode as SandboxMode, Spec as SandboxSpec};
use agent_evolution_session::{Projection, Store};
use agent_evolution_tool::executor::Executor;
use agent_evolution_tool::truncate::DefaultLimits;
use agent_evolution_tool::{ApprovalRequest, Approver, Call as ToolCall};
use serde_json::{json, Value};

use crate::reorder_flags;
use crate::resident::SessionLease;
use crate::{goalcmd, one_line};

const EXIT_OK: i32 = 0;
const EXIT_FAILURE: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_INTERRUPTED: i32 = 130;

/// Below this many log records, compaction is not attempted: the planner keeps the
/// recent turns verbatim, so a short session would lose a turn or two while paying
/// for a provider call and appending a record that can never be removed. The same
/// floor the Go original uses.
const COMPACT_MESSAGE_EVENTS: u64 = 200;

const CHAT_USAGE: &str = "usage: agent-evolution chat [flags] [prompt]\n\n\
Run one agent turn and stream the answer to stdout. With no prompt argument the prompt is read from stdin until EOF, so `echo hi | agent-evolution chat` works.\n\n\
  --model <name>     model to use (otherwise config.json's \"model\")\n\
  --session <id>     session id to use (generated if absent)\n\
  --resume <id>      resume an existing session, adopting its open turn\n\
  --continue         resume the newest session that ran in this workspace\n\
  --retry-last       re-run the last turn if it ended in error or was cancelled; requires --resume or --continue and takes no prompt\n\
  --fork <id>        fork a session at its last completed turn\n\
  --system <text>    override the system prompt\n\
  --workbench <slug> capability pack to run under (default general; the session log wins once it records one)\n\
  --approve <mode>   never, always or prompt (default never)\n\
  --no-tools         run with no tools\n\
  --sandbox <mode>   read-only, workspace-write or full-access\n\
  --ssh <target>     run shell commands on an OpenSSH host (requires --sandbox full-access and --ssh-workspace)\n\
  --ssh-workspace <dir> absolute remote directory commands run in; must be the same writable tree as the local workspace\n\
  --ssh-port <n>     non-default OpenSSH port (with --ssh; otherwise uses ~/.ssh/config)\n\
  --ssh-identity <path> identity file passed to OpenSSH as -i (with --ssh)\n\
  --ssh-fs           run fs_*, read_image, environment, present and worktree against the remote workspace\n\
  --ssh-sandbox      confine remote shell commands with bubblewrap on the SSH host (workspace-write only)\n\
  --json             emit one JSON report instead of the answer\n\
  --no-compact       do not compact the log at 200 events\n\
  --cache-friendly   skip the compaction pass and report whether the system/\n\
                       tool prefix moved before this request is sent\n\
  --goal <text>      pursue a goal: keep opening turns until it ends\n\
  --max-rounds <n>   how many turns a goal may spend (default 10)\n\
  --max-steps <n>    step budget for one turn; 0 means no step cap (default 64)\n\n\
exit: 0 turn completed, 1 error, 2 usage error, 130 cancelled\n";

const CHAT_STDIN_HINT: &str =
    "reading prompt from stdin; end with Ctrl+Z then Enter (Windows) or Ctrl+D\n";
const NO_APPROVER_HINT: &str = "agent-evolution chat: a tool call was denied because --approve=never: rerun with --approve=always to allow every call, or --approve=prompt to answer each one (the turn itself succeeded)\n";

const CHAT_VALUE_FLAGS: &[&str] = &[
    "model",
    "session",
    "resume",
    "fork",
    "system",
    "workbench",
    "approve",
    "sandbox",
    "ssh",
    "ssh-workspace",
    "ssh-port",
    "ssh-identity",
    "goal",
    "max-rounds",
    "max-steps",
];

/// Whether bare `agent-evolution` arguments are a prompt (contract §2.5).
pub fn is_prompt_invocation(args: &[String]) -> bool {
    let Some(first) = args.first() else {
        return false;
    };
    if args.len() > 1 {
        return true;
    }
    if first.starts_with('-') || first.chars().any(|c| c.is_whitespace()) {
        return true;
    }
    !is_ascii_word(first)
}

fn is_ascii_word(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii() && c >= '!' && !c.is_whitespace())
}

#[derive(Debug, Default)]
struct ChatOptions {
    model: String,
    session: String,
    resume: String,
    fork: String,
    system: String,
    workbench: String,
    approve: String,
    sandbox: String,
    ssh: String,
    ssh_workspace: String,
    ssh_port: Option<u16>,
    ssh_identity: String,
    ssh_fs: bool,
    ssh_sandbox: bool,
    goal: String,
    max_rounds: String,
    /// `--max-steps`: absent keeps the agent's 64-step default; `0` is the
    /// explicit no-cap spelling and is widened to `usize::MAX` at the agent
    /// boundary. This is a budget for one turn, not for a whole goal.
    max_steps: String,
    /// Parsed once in `run_inner`, before any session or provider work, so a
    /// typo is a usage error rather than a turn that dies halfway through.
    max_steps_cap: Option<usize>,
    no_tools: bool,
    json: bool,
    no_compact: bool,
    /// `--continue`: resume the newest session whose `session/start` names this
    /// workspace. The log already keys sessions by workspace; this only saves the
    /// operator from copying an id between two invocations.
    continue_latest: bool,
    /// `--retry-last`: re-run the last turn when it ended in error or was
    /// cancelled. The new turn gets a later attempt number and names the turn
    /// it retries; a completed turn is refused rather than duplicated.
    retry_last: bool,
    /// `--cache-friendly`: the cache-preserving bundle — skip the compaction
    /// pass that rewrites history, and print prefix drift instead of leaving it
    /// to the trace. It does not choose a session; pair it with `--continue` or
    /// `--resume` when the same conversation is wanted.
    cache_friendly: bool,
    positionals: Vec<String>,
}

fn usage_error(stderr: &mut dyn Write, message: &str) -> i32 {
    let _ = write!(stderr, "{message}");
    let _ = write!(stderr, "{CHAT_USAGE}");
    EXIT_USAGE
}

fn parse_chat_flags(
    args: &[String],
    stderr: &mut dyn Write,
) -> std::result::Result<ChatOptions, i32> {
    let reordered = reorder_flags(args, CHAT_VALUE_FLAGS);
    let mut opts = ChatOptions::default();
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
            let _ = write!(stderr, "{CHAT_USAGE}");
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
        let value_flag = CHAT_VALUE_FLAGS.contains(&name);
        let value = if let Some(v) = inline {
            Some(v)
        } else if value_flag && i + 1 < reordered.len() {
            i += 1;
            Some(reordered[i].clone())
        } else {
            None
        };
        match name {
            "model" | "session" | "resume" | "fork" | "system" | "workbench" | "approve"
            | "sandbox" | "ssh" | "ssh-workspace" | "ssh-port" | "ssh-identity" | "goal"
            | "max-rounds" | "max-steps" => {
                let val = value.ok_or_else(|| {
                    usage_error(
                        stderr,
                        &format!("agent-evolution chat: flag needs an argument: -{name}\n"),
                    )
                })?;
                match name {
                    "model" => opts.model = val,
                    "session" => opts.session = val,
                    "resume" => opts.resume = val,
                    "fork" => opts.fork = val,
                    "system" => opts.system = val,
                    "workbench" => opts.workbench = val,
                    "approve" => opts.approve = val,
                    "sandbox" => opts.sandbox = val,
                    "ssh" => opts.ssh = val,
                    "ssh-workspace" => opts.ssh_workspace = val,
                    "ssh-port" => {
                        opts.ssh_port = Some(crate::remote::parse_port(&val).map_err(|err| {
                            usage_error(stderr, &format!("agent-evolution chat: {err}\n"))
                        })?)
                    }
                    "ssh-identity" => opts.ssh_identity = val,
                    "goal" => opts.goal = val,
                    "max-rounds" => opts.max_rounds = val,
                    "max-steps" => opts.max_steps = val,
                    _ => unreachable!(),
                }
            }
            "no-tools" => opts.no_tools = true,
            "ssh-fs" => opts.ssh_fs = true,
            "ssh-sandbox" => opts.ssh_sandbox = true,
            "json" => opts.json = true,
            "no-compact" => opts.no_compact = true,
            "continue" => opts.continue_latest = true,
            "retry-last" => opts.retry_last = true,
            "cache-friendly" => opts.cache_friendly = true,
            _ => {
                return Err(usage_error(
                    stderr,
                    &format!("agent-evolution chat: unknown flag -{name}\n"),
                ));
            }
        }
        i += 1;
    }
    Ok(opts)
}

fn valid_session_id(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 128 {
        return false;
    }
    let first = bytes[0];
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn new_session_id() -> Result<String> {
    crate::new_session_id()
}

fn resolve_model(flag: &str, cfg: &Config) -> std::result::Result<String, i32> {
    let model = if flag.is_empty() {
        cfg.model.trim()
    } else {
        flag.trim()
    };
    if model.is_empty() {
        Err(runtime_error_msg(
            "no model configured: pass --model <name> or set \"model\" in config.json",
        ))
    } else {
        Ok(model.to_string())
    }
}

fn runtime_error_msg(message: &str) -> i32 {
    eprintln!("agent-evolution chat: {message}");
    EXIT_FAILURE
}

fn load_config() -> std::result::Result<Config, i32> {
    let path = agent_evolution_config::default_path()
        .map_err(|e| runtime_error_msg(&format!("config: {e}")))?;
    let cfg = Config::load(&path).map_err(|e| runtime_error_msg(&format!("config: {e}")))?;
    if let Err(err) = cfg.validate() {
        if !err.message().contains("mcp") {
            return Err(runtime_error_msg(&format!("config: {err}")));
        }
        eprintln!("agent-evolution: {err} (continuing without those servers)");
    }
    crate::adopt_store_policy(&cfg);
    Ok(cfg)
}

fn resolve_sandbox(flag: &str, cfg: &Config) -> std::result::Result<SandboxMode, i32> {
    let raw = if flag.is_empty() {
        cfg.sandbox.as_str()
    } else {
        flag
    };
    mode_from_str(raw).ok_or_else(|| {
        usage_error_msg(&format!(
            "invalid --sandbox {raw:?}: use read-only, workspace-write or full-access"
        ))
    })
}

fn usage_error_msg(message: &str) -> i32 {
    eprintln!("agent-evolution chat: {message}");
    let _ = std::io::stderr().write_all(CHAT_USAGE.as_bytes());
    EXIT_USAGE
}

fn workspace_dir() -> std::result::Result<PathBuf, i32> {
    std::env::current_dir().map_err(|e| runtime_error_msg(&format!("workspace: {e}")))
}

fn approval_mode(raw: &str) -> std::result::Result<ApproveMode, i32> {
    match raw {
        "" | "never" => Ok(ApproveMode::Never),
        "always" => Ok(ApproveMode::Always),
        "prompt" => Ok(ApproveMode::Prompt),
        other => Err(usage_error_msg(&format!(
            "invalid --approve {other:?}: use never, always or prompt"
        ))),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ApproveMode {
    Never,
    Always,
    Prompt,
}

/// Run `agent-evolution chat`. Kept as a thin wrapper so the whole surface is testable.
pub fn run(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    match run_inner(args, stdout, stderr) {
        Ok(code) => code,
        Err(code) => code,
    }
}

fn run_inner(
    args: &[String],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> std::result::Result<i32, i32> {
    let mut opts = parse_chat_flags(args, stderr)?;

    if !opts.resume.is_empty() && !opts.fork.is_empty() {
        return Err(runtime_error_str(stderr, "--resume and --fork contradict each other: resume continues a session, fork copies it into a new one"));
    }
    if !opts.resume.is_empty() && !opts.session.is_empty() {
        return Err(runtime_error_str(
            stderr,
            &format!(
                "--resume {} already names the session: drop --session {}",
                opts.resume, opts.session
            ),
        ));
    }
    if !opts.resume.is_empty() && !valid_session_id(&opts.resume) {
        return Err(runtime_error_str(stderr, &format!("invalid --resume {:?}: use 1-128 letters, digits, '.', '_' or '-', starting with a letter or digit", opts.resume)));
    }
    if opts.continue_latest
        && (!opts.resume.is_empty() || !opts.session.is_empty() || !opts.fork.is_empty())
    {
        return Err(runtime_error_str(
            stderr,
            "--continue chooses the session itself: drop --session, --resume or --fork",
        ));
    }
    if !opts.fork.is_empty() && !valid_session_id(&opts.fork) {
        return Err(runtime_error_str(stderr, &format!("invalid --fork {:?}: use 1-128 letters, digits, '.', '_' or '-', starting with a letter or digit", opts.fork)));
    }
    if opts.retry_last {
        if opts.resume.is_empty() && !opts.continue_latest {
            return Err(runtime_error_str(
                stderr,
                "--retry-last needs --resume <id> or --continue: it retries a turn that already exists",
            ));
        }
        if !opts.fork.is_empty() || !opts.session.is_empty() {
            return Err(runtime_error_str(
                stderr,
                "--retry-last continues an existing session: drop --fork and --session",
            ));
        }
        if !opts.goal.is_empty() {
            return Err(runtime_error_str(
                stderr,
                "--retry-last runs exactly one turn: drop --goal",
            ));
        }
        if !opts.positionals.is_empty() {
            return Err(runtime_error_str(
                stderr,
                "--retry-last repeats the last user message: drop the prompt argument",
            ));
        }
    }
    let approve = approval_mode(&opts.approve)?;
    if approve == ApproveMode::Prompt && !std::io::stdin().is_terminal() {
        return Err(runtime_error_str(stderr, "--approve=prompt needs a terminal on stdin: use --approve=always to allow every tool call, or run agent-evolution chat in a terminal"));
    }
    opts.max_steps_cap = parse_max_steps(&opts.max_steps)?;

    let cfg = load_config()?;
    let prompt = if opts.retry_last {
        String::new()
    } else {
        let prompt = chat_prompt(&opts, stderr)?;
        if prompt.is_empty() {
            return Err(usage_error_str(
                stderr,
                "empty prompt: pass it as an argument or pipe it on stdin",
            ));
        }
        prompt
    };
    let sandbox = resolve_sandbox(&opts.sandbox, &cfg)?;
    // SSH flags are usage errors, so they must be judged before a missing model
    // turns the same command into a runtime error. `execute_turn` resolves them
    // again when it actually builds the tool set.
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
    if opts.ssh_fs && remote.is_none() {
        return Err(usage_error_str(
            stderr,
            "--ssh-fs needs --ssh <target> and --ssh-workspace <dir>: it moves the file and reader tools onto that host",
        ));
    }
    if opts.ssh_sandbox && remote.is_none() {
        return Err(usage_error_str(
            stderr,
            "--ssh-sandbox needs --ssh <target> and --ssh-workspace <dir>: it confines the remote shell with bubblewrap there",
        ));
    }
    let model = resolve_model(&opts.model, &cfg)?;
    let workspace = workspace_dir()?;
    let workspace_str = workspace.to_string_lossy().to_string();
    // `--cache-friendly` is a cache-hygiene bundle, not a session selector: it
    // skips compaction and reports prefix drift, but it never appends a new
    // question to a session the operator did not name. Use `--continue` (or
    // `--resume`) when the same session is actually wanted.
    let continue_latest = opts.continue_latest;
    if continue_latest {
        match latest_session_for_workspace(&cfg.data_dir, &workspace_str) {
            Some(id) => {
                opts.resume = id.clone();
                let _ = writeln!(
                    stderr,
                    "agent-evolution chat: cache: continuing session {id} (newest in this workspace)"
                );
            }
            None => {
                return Err(runtime_error_str(
                    stderr,
                    "agent-evolution chat: --continue found no session in this workspace",
                ));
            }
        }
    }
    let session_id = if !opts.resume.is_empty() {
        opts.resume.clone()
    } else if !opts.session.is_empty() {
        if !valid_session_id(&opts.session) {
            return Err(runtime_error_str(stderr, &format!("invalid --session {:?}: use 1-128 letters, digits, '.', '_' or '-', starting with a letter or digit", opts.session)));
        }
        opts.session.clone()
    } else {
        new_session_id().map_err(|e| runtime_error_str(stderr, &format!("{e}")))?
    };
    // `agent-evolution chat` is a resident host too: it can append turns, recover an open
    // one, and pursue a goal. Claim the same lease `agent-evolution web` claims so two
    // processes cannot advance one session at the same time. The guard lives
    // until this command returns, not merely until the first turn ends.
    let _lease = match SessionLease::acquire(std::path::Path::new(&cfg.data_dir), &session_id) {
        Ok(lease) => lease,
        Err(error) => return Err(runtime_error_str(stderr, error.message())),
    };
    if let Some(remote) = &remote {
        let result = if opts.ssh_fs {
            crate::remote::check_remote_workspace(remote)
        } else {
            crate::remote::check_shared_workspace(remote, &workspace)
        };
        if let Err(error) = result {
            return Err(runtime_error_str(
                stderr,
                &format!("remote workspace check: {error}"),
            ));
        }
    }

    let (prompt, turn_attempt, retry_of) = if opts.retry_last {
        retry_last_turn(&cfg, &session_id, stderr)?
    } else {
        (prompt, 0, 0)
    };

    if opts.max_rounds.trim().is_empty() {
        // nothing to validate
    } else if opts.goal.is_empty() {
        return Err(usage_error_str(
            stderr,
            "--max-rounds only means something together with --goal",
        ));
    }

    let goal_rounds = parse_max_rounds(&opts.max_rounds)?;
    if opts.goal.trim().is_empty() {
        return execute_turn(
            &opts,
            &cfg,
            &prompt,
            &model,
            &session_id,
            sandbox,
            &workspace_str,
            approve,
            false,
            agent_evolution_agent::Cancel::default(),
            None,
            turn_attempt,
            retry_of,
            stdout,
            stderr,
        );
    }
    execute_goal(
        &opts,
        &cfg,
        &prompt,
        &model,
        &session_id,
        sandbox,
        &workspace_str,
        approve,
        goal_rounds,
        stdout,
        stderr,
    )
}

/// `--max-rounds` as a budget. Absent means `agent_evolution_goal::DEFAULT_MAX_ROUNDS`;
/// zero would be a goal that can never run a turn, so it is refused rather than
/// silently treated as "one".
fn parse_max_rounds(raw: &str) -> std::result::Result<u32, i32> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(agent_evolution_goal::DEFAULT_MAX_ROUNDS);
    }
    match text.parse::<u32>() {
        Ok(0) => Err(usage_error_msg("--max-rounds must be at least 1")),
        Ok(rounds) => Ok(rounds),
        Err(_) => Err(usage_error_msg(&format!(
            "--max-rounds {text:?} is not a number"
        ))),
    }
}

/// `--max-steps` is deliberately allowed to be zero: the agent's loop treats a
/// finite budget as a guardrail, and an operator who says zero wants that
/// guardrail off for this turn. Absent stays `None`, so the agent keeps its
/// default rather than every ordinary chat becoming unbounded.
fn parse_max_steps(raw: &str) -> std::result::Result<Option<usize>, i32> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<usize>() {
        Ok(steps) => Ok(Some(steps)),
        Err(_) => Err(usage_error_msg(&format!(
            "--max-steps {text:?} is not a number"
        ))),
    }
}

/// Run turns until the goal ends.
///
/// Each round is a complete turn: the store is opened and closed inside
/// `execute_turn`, so there is exactly one writer at a time and a crash between
/// rounds leaves a log that folds correctly (the goal is in it).
#[allow(clippy::too_many_arguments)]
fn execute_goal(
    opts: &ChatOptions,
    cfg: &Config,
    prompt: &str,
    model: &str,
    session_id: &str,
    sandbox: SandboxMode,
    workspace: &str,
    approve: ApproveMode,
    max_rounds: u32,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> std::result::Result<i32, i32> {
    let log = session_log_path(cfg, session_id);
    let existing = goalcmd::open_goal(&log)
        .map_err(|e| runtime_error_str(stderr, &format!("read goal: {}", one_line(e.message()))))?;
    let mut goal = match existing {
        Some(goal) if goal.is_open() => {
            if goal.text != opts.goal.trim() {
                let _ = writeln!(
                    stderr,
                    "agent-evolution chat: session {session_id} already pursues {:?}; end it with `agent-evolution goal end` before starting another",
                    goal.text
                );
                return Ok(EXIT_FAILURE);
            }
            let _ = writeln!(
                stderr,
                "agent-evolution chat: continuing goal {} round {}/{max_rounds}",
                goal.id,
                goal.rounds + 1
            );
            goal
        }
        Some(goal) => {
            let _ = writeln!(
                stderr,
                "agent-evolution chat: session {session_id} already finished its goal ({}); start a new session or `agent-evolution goal start`",
                goal.status.as_str()
            );
            return Ok(EXIT_FAILURE);
        }
        None => {
            let started = goalcmd::start_goal(&log, session_id, opts.goal.trim(), max_rounds)
                .map_err(|e| {
                    runtime_error_str(stderr, &format!("record goal: {}", one_line(e.message())))
                })?;
            let _ = writeln!(
                stderr,
                "agent-evolution chat: goal {} recorded in session {session_id}",
                started.id
            );
            started
        }
    };

    let mut round_prompt = prompt.to_string();
    // A pause is a request to stop, not a crash: the handler only flips a flag,
    // and the loop below turns it into a `goal/ended{reason:"cancelled"}` before
    // the next round starts. `ctrlc` may already be installed by another caller
    // (or a second goal in one process); if so we keep the first handler, which
    // is the one this run's token is not, so a failed install is not fatal.
    let pause = agent_evolution_agent::Cancel::default();
    {
        let pause = pause.clone();
        let _ = ctrlc::set_handler(move || pause.cancel_with(agent_evolution_agent::Cause::User));
    }
    loop {
        // Before a round begins, honour a pause that arrived during the last one.
        // The round in flight has already stopped (execute_turn returned
        // cancelled); starting another would be exactly the "keeps running after
        // being told to stop" the operator is trying to avoid.
        if pause.is_cancelled() {
            goalcmd::cancel_open_goal(&log, session_id, Some("paused by operator")).map_err(
                |e| runtime_error_str(stderr, &format!("record goal: {}", one_line(e.message()))),
            )?;
            let _ = writeln!(
                stderr,
                "agent-evolution chat: goal {} paused; ended as cancelled",
                goal.id
            );
            return Ok(EXIT_INTERRUPTED);
        }
        let before_offset = if log.exists() {
            Store::open(&log, agent_evolution_session::store::configured())
                .and_then(|store| store.tail_offset())
                .unwrap_or(0)
        } else {
            0
        };
        let reservation = agent_evolution_goal::Reservation {
            goal_id: goal.id.clone(),
            revision: goal.revision,
            round: goal.rounds,
        };
        let code = execute_turn(
            opts,
            cfg,
            &round_prompt,
            model,
            session_id,
            sandbox,
            workspace,
            approve,
            true,
            pause.clone(),
            Some(reservation),
            0,
            0,
            stdout,
            stderr,
        )?;
        // A cancelled or failed turn is not a decision about the goal: the
        // operator or the provider stopped, and guessing a verdict would write a
        // conclusion nobody reached. A cancel in particular still ends the goal,
        // so a resumed session does not think it is mid-round.
        if code != EXIT_OK {
            if code == EXIT_INTERRUPTED {
                goalcmd::cancel_open_goal(&log, session_id, Some("paused by operator")).map_err(
                    |e| {
                        runtime_error_str(
                            stderr,
                            &format!("record goal: {}", one_line(e.message())),
                        )
                    },
                )?;
                let _ = writeln!(
                    stderr,
                    "agent-evolution chat: goal {} paused; ended as cancelled",
                    goal.id
                );
            }
            return Ok(code);
        }

        let mut this_round = Vec::new();
        let mut folded = agent_evolution_goal::GoalFold::from_goal(goal.clone());
        if log.exists() {
            let store =
                Store::open(&log, agent_evolution_session::store::configured()).map_err(|e| {
                    runtime_error_str(stderr, &format!("read goal: {}", one_line(e.message())))
                })?;
            // A repaired or truncated log is not the prefix the cursor came
            // from; read it whole once rather than silently skipping events.
            let start = if store.tail_offset().map_err(|e| {
                runtime_error_str(stderr, &format!("read goal: {}", one_line(e.message())))
            })? < before_offset
            {
                0
            } else {
                before_offset
            };
            if start == 0 {
                this_round.clear();
                folded = agent_evolution_goal::GoalFold::new();
            }
            store
                .read_after(start, |event| {
                    this_round.push(event.clone());
                    folded.push(event);
                    Ok(())
                })
                .map_err(|e| {
                    runtime_error_str(stderr, &format!("read goal: {}", one_line(e.message())))
                })?;
        }
        let verdict = goalcmd::round_verdict(&this_round);

        goal = folded.finish().unwrap_or(goal);

        if let Some((reason, note)) = verdict {
            goalcmd::end_goal(&log, session_id, &goal, reason, note.as_deref()).map_err(|e| {
                runtime_error_str(stderr, &format!("record goal: {}", one_line(e.message())))
            })?;
            let _ = writeln!(
                stderr,
                "agent-evolution chat: goal {} ended as {} after {} round(s)",
                goal.id,
                reason.as_str(),
                goal.rounds + 1
            );
            return Ok(EXIT_OK);
        }

        match goal.next_action() {
            agent_evolution_goal::Action::Continue { round } => {
                // Open the round only if no other entry advanced this goal since
                // we folded it. Two `agent-evolution chat --goal` processes on one session
                // both reach here with the same revision; the loser must not run
                // a second turn for work the winner is already doing.
                match goalcmd::append_continued_at(&log, session_id, &goal, round) {
                    Ok(agent_evolution_goal::CasOutcome::Written(revision)) => {
                        goal.revision = revision;
                        goal.rounds = round;
                        let _ = writeln!(
                            stderr,
                            "agent-evolution chat: goal {} round {}/{max_rounds}",
                            goal.id,
                            round + 1
                        );
                        round_prompt = agent_evolution_goal::continuation_prompt(&goal);
                    }
                    Ok(agent_evolution_goal::CasOutcome::Stale { expected, found }) => {
                        // Another entry already opened this round. We stop here
                        // rather than double-run; it owns the goal now.
                        let _ = writeln!(
                            stderr,
                            "agent-evolution chat: goal {} was advanced by another entry (expected revision {expected}, found {found}); not opening round {}",
                            goal.id,
                            round + 1
                        );
                        return Ok(EXIT_OK);
                    }
                    Err(e) => {
                        return Err(runtime_error_str(
                            stderr,
                            &format!("record goal: {}", one_line(e.message())),
                        ));
                    }
                }
            }
            agent_evolution_goal::Action::Stop { reason } => {
                goalcmd::end_goal(&log, session_id, &goal, reason, None).map_err(|e| {
                    runtime_error_str(stderr, &format!("record goal: {}", one_line(e.message())))
                })?;
                let _ = writeln!(
                    stderr,
                    "agent-evolution chat: goal {} ended as {} after {} round(s)",
                    goal.id,
                    reason.as_str(),
                    goal.rounds + 1
                );
                return Ok(EXIT_OK);
            }
        }
    }
}

/// Where a session's log lives, from the config's data directory.
fn session_log_path(cfg: &Config, session_id: &str) -> PathBuf {
    let base = if cfg.data_dir.trim().is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(cfg.data_dir.trim())
    };
    base.join("sessions").join(format!("{session_id}.jsonl"))
}

/// Resolve `--retry-last` into the prompt and retry identity.
///
/// Only a turn that ended in `error`, `cancelled` or `interrupted` is retryable:
/// retrying a completed turn would ask the model to repeat work that already
/// finished, which is how a retry turns into a duplicate side effect. The new
/// turn keeps its own number (numbers stay unique) and records
/// `attempt`/`retryOf` so a reader can see it is the second attempt at the
/// older question.
fn retry_last_turn(
    cfg: &Config,
    session_id: &str,
    stderr: &mut dyn Write,
) -> std::result::Result<(String, u32, u32), i32> {
    let path = session_log_path(cfg, session_id);
    if !path.exists() {
        return Err(runtime_error_str(
            stderr,
            &format!("--retry-last: no session log at {}", path.display()),
        ));
    }
    let store = Store::open(&path, agent_evolution_session::store::configured())
        .map_err(|e| runtime_error_str(stderr, &format!("read session: {}", e.message())))?;
    let snapshot = Projection::from_store(&store)
        .map_err(|e| runtime_error_str(stderr, &format!("read session: {}", e.message())))?;
    let Some(last) = snapshot.turns.last() else {
        return Err(runtime_error_str(
            stderr,
            "--retry-last: the session has no turn to retry",
        ));
    };
    if last.end_seq != 0
        && !matches!(
            last.end_reason.as_str(),
            "error" | "cancelled" | "interrupted"
        )
    {
        return Err(runtime_error_str(
            stderr,
            &format!(
                "--retry-last: turn {} ended as {:?}; only error, cancelled or interrupted turns are retried",
                last.number, last.end_reason
            ),
        ));
    }
    let text = snapshot
        .messages
        .iter()
        .rev()
        .find(|message| message.kind == "user" && message.turn == last.number)
        .map(|message| message.text.trim().to_string())
        .filter(|text| !text.is_empty())
        .ok_or_else(|| {
            runtime_error_str(
                stderr,
                &format!(
                    "--retry-last: turn {} has no user message to repeat",
                    last.number
                ),
            )
        })?;
    let attempt = if last.attempt > 1 {
        last.attempt.saturating_add(1)
    } else {
        2
    };
    let _ = writeln!(
        stderr,
        "agent-evolution chat: retrying turn {} as attempt {} (new turn)",
        last.number, attempt
    );
    Ok((text, attempt, last.number))
}

/// The newest session whose `session/start` names `workspace`.
///
/// `--continue` is a lookup, not a new source of truth: it reads the same
/// `workspace` field the log already records, and only the first line of each
/// candidate. A malformed or foreign log is skipped, never repaired here.
fn latest_session_for_workspace(data_dir: &str, workspace: &str) -> Option<String> {
    let dir = if data_dir.trim().is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(data_dir.trim())
    }
    .join("sessions");
    let entries = std::fs::read_dir(dir).ok()?;
    let mut candidates: Vec<(std::time::SystemTime, String)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(recorded) = session_workspace(&path) else {
            continue;
        };
        if !same_workspace(&recorded, workspace) {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if !valid_session_id(id) {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        candidates.push((modified, id.to_string()));
    }
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.0));
    candidates.into_iter().next().map(|(_, id)| id)
}

/// Read the workspace from a session's first record. The first line is bounded:
/// a session start carries the system prompt, but no valid one is a megabyte.
fn session_workspace(path: &std::path::Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut line = String::new();
    std::io::BufReader::new(file)
        .take(1024 * 1024)
        .read_line(&mut line)
        .ok()?;
    let value: Value = serde_json::from_str(line.trim()).ok()?;
    if value.get("type").and_then(Value::as_str) != Some("session/start") {
        return None;
    }
    let payload = value.get("payload")?;
    payload
        .get("workspace")
        .or_else(|| payload.get("cwd"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Compare workspace strings the way the host does: case-insensitively on
/// Windows, and after resolving symlinks and `..` when the path exists.
fn same_workspace(left: &str, right: &str) -> bool {
    fn normalized(raw: &str) -> String {
        let path = std::path::Path::new(raw);
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let mut text = resolved
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_string();
        if cfg!(windows) {
            text.make_ascii_lowercase();
        }
        text
    }
    normalized(left) == normalized(right)
}

/// The fingerprints from the newest `request/context` row, read backwards from
/// a bounded tail. `None` means this session has never sent a request.
fn last_request_context(path: &std::path::Path) -> Option<(String, String)> {
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let start = length.saturating_sub(8 * 1024 * 1024);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut data = Vec::new();
    file.read_to_end(&mut data).ok()?;
    let tail = data.as_slice();
    for line in tail.split(|byte| *byte == b'\n').rev() {
        if line.iter().all(|byte| byte.is_ascii_whitespace()) {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if value.get("type").and_then(Value::as_str) != Some("request/context") {
            continue;
        }
        let Some(payload) = value.get("payload") else {
            continue;
        };
        let system = payload
            .get("systemFingerprint")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let tools = payload
            .get("toolsFingerprint")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        return Some((system, tools));
    }
    None
}

/// Say whether this request's prefix still matches the last one. This is the
/// operator-facing half of the ADR's "drift must be readable": `trace` can show
/// it after the fact, but a `--cache-friendly` turn should say it before the
/// provider charges to rebuild a prefix.
fn report_cache_prefix(
    log_path: &std::path::Path,
    system: &str,
    specs: &[agent_evolution_llm::ToolSpec],
    stderr: &mut dyn Write,
) {
    let system_fingerprint = agent_evolution_core::fingerprint(system.as_bytes());
    let tools_fingerprint = if specs.is_empty() {
        String::new()
    } else {
        agent_evolution_llm::tools_fingerprint(specs)
    };
    let Some((previous_system, previous_tools)) = last_request_context(log_path) else {
        let _ = writeln!(
            stderr,
            "agent-evolution chat: cache: no prior request in this session; this request builds the prefix"
        );
        return;
    };
    let mut moved = Vec::new();
    if previous_system != system_fingerprint {
        moved.push(format!("system {previous_system} -> {system_fingerprint}"));
    }
    if previous_tools != tools_fingerprint {
        let before = if previous_tools.is_empty() {
            "(none)"
        } else {
            previous_tools.as_str()
        };
        let after = if tools_fingerprint.is_empty() {
            "(none)"
        } else {
            tools_fingerprint.as_str()
        };
        moved.push(format!("tools {before} -> {after}"));
    }
    if moved.is_empty() {
        let tools = if tools_fingerprint.is_empty() {
            "(none)"
        } else {
            tools_fingerprint.as_str()
        };
        let _ = writeln!(
            stderr,
            "agent-evolution chat: cache: prefix unchanged (system {system_fingerprint}, tools {tools})"
        );
    } else {
        let _ = writeln!(
            stderr,
            "agent-evolution chat: cache: prefix drift: {}; the next request rebuilds from the first moved byte",
            moved.join("; ")
        );
    }
}

fn runtime_error_str(stderr: &mut dyn Write, message: &str) -> i32 {
    let _ = writeln!(stderr, "agent-evolution chat: {message}");
    EXIT_FAILURE
}

fn usage_error_str(stderr: &mut dyn Write, message: &str) -> i32 {
    let _ = writeln!(stderr, "agent-evolution chat: {message}");
    let _ = stderr.write_all(CHAT_USAGE.as_bytes());
    EXIT_USAGE
}

fn chat_prompt(opts: &ChatOptions, stderr: &mut dyn Write) -> std::result::Result<String, i32> {
    if !opts.positionals.is_empty() {
        return Ok(opts.positionals.join(" "));
    }
    if !std::io::stdin().is_terminal() {
        let _ = stderr.write_all(CHAT_STDIN_HINT.as_bytes());
    }
    let mut buf = String::new();
    std::io::stdin()
        .read_to_string(&mut buf)
        .map_err(|e| runtime_error_str(stderr, &format!("read stdin: {e}")))?;
    while buf.ends_with('\n') || buf.ends_with('\r') {
        buf.pop();
    }
    Ok(buf)
}

// ---- approval recording ----------------------------------------------------
//
// The Rust agent writes the turn/step/tool events but no approval events, and
// the tool executor writes no events at all. This adapter supplies the missing
// half of the consent conversation: approval/request is durable before the
// question is shown, and approval/decision is written after the answer (or
// after the answer failed), mirroring Go's `recordingApprover`.

/// An approver that writes the approval conversation around an inner approver.
pub(crate) struct RecordingApprover {
    log: Arc<dyn EventLog>,
    session: String,
    inner: Arc<dyn Approver>,
    name: String,
    /// When true a successful answer is recorded by somebody else (the HTTP
    /// handler in `agent-evolution web`), so only the failure path is written here.
    inner_records_decision: bool,
    calls: CallLocator,
}

impl RecordingApprover {
    pub(crate) fn new(
        log: Arc<dyn EventLog>,
        session: String,
        inner: Arc<dyn Approver>,
        name: impl Into<String>,
        inner_records_decision: bool,
    ) -> Self {
        let calls = CallLocator::new(Arc::clone(&log));
        Self {
            log,
            session,
            inner,
            name: name.into(),
            inner_records_decision,
            calls,
        }
    }
}

/// `agent_evolution_core::new_id` is 16 random bytes (32 hex); the contract asks for a
/// fresh opaque id with exactly that shape.
pub(crate) fn approval_id() -> std::result::Result<String, String> {
    agent_evolution_core::new_id().map_err(|e| e.message().to_string())
}

/// Classify a failed ask. The three values are different audit facts and must
/// never collapse to the approver's name.
fn decided_by_for_error(err: &str) -> &'static str {
    let lower = err.to_ascii_lowercase();
    if lower.contains("cancel") {
        "cancelled"
    } else if lower.contains("timeout")
        || lower.contains("deadline")
        || lower.contains("no decision in")
    {
        "timeout"
    } else {
        "error"
    }
}

pub(crate) fn step_event(
    session: &str,
    turn: u32,
    step: u32,
    typ: EventType,
    payload: Value,
) -> Event {
    let mut event = Event::new(session, typ, Some(payload));
    event.turn = turn;
    event.step = step;
    event
}

/// Locate the tool/call event that belongs to a call so the approval events
/// carry the same turn and step.
///
/// The approval for a call arrives just after its `tool/call` row, so the
/// locator starts at the file's tail and folds only what has been appended
/// since its last answer. It keeps a `callId -> (turn, step)` map so a batch of
/// approvals for calls in the same step does not read those rows again. If the
/// tail no longer contains the id (a resumed session, a truncation), it falls
/// back to one full scan; an unreadable log still means `(0, 0)`.
pub(crate) struct CallLocator {
    log: Arc<dyn EventLog>,
    state: Mutex<CallLocatorState>,
}

#[derive(Default)]
struct CallLocatorState {
    offset: Option<u64>,
    calls: HashMap<String, (u32, u32)>,
}

impl CallLocator {
    pub(crate) fn new(log: Arc<dyn EventLog>) -> Self {
        let offset = log.tail_offset().ok().flatten();
        Self {
            log,
            state: Mutex::new(CallLocatorState {
                offset,
                calls: HashMap::new(),
            }),
        }
    }

    pub(crate) fn locate(&self, call_id: &str) -> (u32, u32) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());

        // Advance before answering from the cache: a later step can reuse a
        // call id, and the latest `tool/call` row is the one that belongs to
        // the approval being asked now. With no new row this is one empty
        // tail read, not a replay.
        let tail = self.log.tail_offset().ok().flatten();
        if let (Some(offset), Some(tail)) = (state.offset, tail) {
            if tail < offset {
                // The log was truncated under us; the map describes rows that
                // no longer exist.
                state.calls.clear();
                state.offset = Some(0);
            } else if tail > offset {
                let mut found = None;
                let read = {
                    let calls = &mut state.calls;
                    self.log.read_after(offset, &mut |event| {
                        if event.typ == EventType::TOOL_CALL.as_str() {
                            if let Some(id) = event
                                .payload
                                .as_ref()
                                .and_then(|payload| payload.get("callId"))
                                .and_then(Value::as_str)
                            {
                                let at = (event.turn, event.step);
                                calls.insert(id.to_string(), at);
                                if id == call_id {
                                    found = Some(at);
                                }
                            }
                        }
                        Ok(())
                    })
                };
                if let Ok(Some(next)) = read {
                    state.offset = Some(next);
                }
                if let Some(found) = found {
                    return found;
                }
            }
        }

        if let Some(found) = state.calls.get(call_id) {
            return *found;
        }

        // The call predates the cursor or lives in a log without byte
        // positions. One full scan rebuilds the map; later calls in this turn
        // use the cache again. Keep the offset the scan itself ended at, not a
        // fresh tail: a concurrent append must stay visible to the next call.
        let mut found = (0, 0);
        let next = self.log.read_after(0, &mut |event| {
            if event.typ == EventType::TOOL_CALL.as_str() {
                if let Some(id) = event
                    .payload
                    .as_ref()
                    .and_then(|payload| payload.get("callId"))
                    .and_then(Value::as_str)
                {
                    let at = (event.turn, event.step);
                    state.calls.insert(id.to_string(), at);
                    if id == call_id {
                        found = at;
                    }
                }
            }
            Ok(())
        });
        state.offset = next.ok().flatten();
        found
    }
}

impl Approver for RecordingApprover {
    fn approve(&self, req: ApprovalRequest) -> std::result::Result<bool, String> {
        let id = approval_id()?;
        let (turn, step) = self.calls.locate(&req.call.id);
        let args = if req.call.args.is_null() {
            json!({})
        } else {
            req.call.args.clone()
        };
        let request = step_event(
            &self.session,
            turn,
            step,
            EventType::APPROVAL_REQUEST,
            json!({
                "approvalId": id,
                "callId": req.call.id,
                "tool": req.call.name,
                "args": args,
                "target": agent_evolution_tool::call_target(&req.call),
                "reason": req.reason,
            }),
        );
        self.log
            .append(&request)
            .map_err(|e| e.message().to_string())?;

        let answer = self.inner.approve(req.clone());
        // A self-recording inner approver writes its own decision on a real
        // answer; only its failure path needs the wrapper's audit line.
        if self.inner_records_decision && answer.is_ok() {
            return answer;
        }

        let (decision, decided_by, note) = match &answer {
            Ok(yes) => (
                if *yes { "allow" } else { "deny" },
                self.name.as_str(),
                None,
            ),
            Err(err) => (
                "deny",
                decided_by_for_error(err),
                Some(format!("no answer: {err}")),
            ),
        };
        let mut payload = json!({
            "approvalId": id,
            "callId": req.call.id,
            "decision": decision,
            "decidedBy": decided_by,
        });
        if let Some(note) = note {
            payload["note"] = json!(note);
        }
        let decision_event = step_event(
            &self.session,
            turn,
            step,
            EventType::APPROVAL_DECISION,
            payload,
        );
        match self.log.append(&decision_event) {
            Ok(_) => answer,
            Err(_) if answer.is_err() => answer,
            Err(e) => Err(e.message().to_string()),
        }
    }

    fn records_own_decision(&self) -> bool {
        true
    }
}

/// Asks a question on stderr and reads one line from stdin.
///
/// The same shape as the browser asker: an approval/request with
/// kind=question is appended first, then the answer comes back as
/// approval/decision with the text in the note. A terminal answer is also
/// written durably, so a resumed session still shows what was asked and what
/// the person typed.
pub(crate) struct StdinAsker {
    log: Arc<dyn EventLog>,
    session: String,
    calls: CallLocator,
}

impl StdinAsker {
    pub(crate) fn new(log: Arc<dyn EventLog>, session: String) -> Self {
        let calls = CallLocator::new(Arc::clone(&log));
        Self {
            log,
            session,
            calls,
        }
    }

    fn record(&self, turn: u32, step: u32, payload: Value) {
        let event = step_event(
            &self.session,
            turn,
            step,
            EventType::APPROVAL_DECISION,
            payload,
        );
        // A failed write must not pretend the answer was recorded. The
        // question has already been answered by the time this runs, so the
        // honest thing is to keep going and let the missing line be visible
        // in the log rather than turning a real answer into a tool error.
        let _ = self.log.append(&event);
    }
}

impl agent_evolution_tool::Asker for StdinAsker {
    fn ask(
        &self,
        request: agent_evolution_tool::AskRequest,
    ) -> std::result::Result<String, String> {
        let id = approval_id()?;
        let (turn, step) = self.calls.locate(&request.call.id);
        let args = if request.call.args.is_null() {
            json!({})
        } else {
            request.call.args.clone()
        };
        let event = step_event(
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

        {
            let mut stderr = std::io::stderr().lock();
            let _ = write!(
                stderr,
                "agent-evolution chat: the agent asks: {}\nanswer (empty line skips): ",
                request.question
            );
        }
        let mut line = String::new();
        let read = std::io::stdin().read_line(&mut line);
        let answer = line.trim_end().to_string();
        let (word, note) = match (&read, answer.is_empty()) {
            (Ok(0), _) => ("deny", "no input: stdin closed".to_string()),
            (Err(e), _) => ("deny", format!("no input: {e}")),
            (Ok(_), true) => ("deny", "the question was skipped".to_string()),
            (Ok(_), false) => ("allow", answer.clone()),
        };
        self.record(
            turn,
            step,
            json!({
                "approvalId": id,
                "callId": request.call.id,
                "decision": word,
                "decidedBy": "user",
                "note": note,
            }),
        );
        if word == "allow" {
            return Ok(answer);
        }
        Err(note)
    }
}

/// Unattended consent: answer yes without a human. Used by --approve=always.
pub(crate) struct AlwaysApprover;

impl Approver for AlwaysApprover {
    fn approve(&self, _request: ApprovalRequest) -> std::result::Result<bool, String> {
        Ok(true)
    }
}

/// Ask on stderr and read one line from stdin. Used by --approve=prompt.
struct PromptApprover {
    /// Each entry is `tool\0target`. A session consent is deliberately narrower
    /// than "allow every call": the next edit to a different file asks again.
    allowed: Mutex<HashSet<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ApprovalAnswer {
    Once,
    Session,
    Deny,
}

fn parse_approval_answer(raw: &str) -> ApprovalAnswer {
    match raw.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => ApprovalAnswer::Once,
        "a" | "allow" | "session" => ApprovalAnswer::Session,
        _ => ApprovalAnswer::Deny,
    }
}

impl PromptApprover {
    fn new() -> Self {
        Self {
            allowed: Mutex::new(HashSet::new()),
        }
    }

    fn key(request: &ApprovalRequest) -> String {
        format!(
            "{}\u{0}{}",
            request.call.name,
            agent_evolution_tool::call_target(&request.call)
        )
    }

    fn remembered(&self, key: &str) -> bool {
        self.allowed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(key)
    }

    fn remember(&self, key: &str) {
        self.allowed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.to_string());
    }
}

fn denial_substitute(request: &ApprovalRequest, target: &str) -> String {
    if request.reason.contains("outside the workspace") {
        format!(
            "use a workspace-relative path under {} instead of {target}, or rerun with --approve=always if this one call must cross the boundary",
            request.call.workspace
        )
    } else {
        format!(
            "the call to {} on {target} was not run; narrow the target, fix the argument, or rerun with --approve=always",
            request.call.name
        )
    }
}

impl Approver for PromptApprover {
    fn approve(&self, request: ApprovalRequest) -> std::result::Result<bool, String> {
        let target = agent_evolution_tool::call_target(&request.call);
        let key = Self::key(&request);
        let mut stderr = std::io::stderr().lock();
        if self.remembered(&key) {
            let _ = writeln!(
                stderr,
                "agent-evolution chat: approval: allow (session) {} {}",
                request.call.name, target
            );
            return Ok(true);
        }
        let _ = writeln!(stderr, "agent-evolution chat: approval needed");
        let _ = writeln!(stderr, "  tool: {}", request.call.name);
        let _ = writeln!(stderr, "  target: {target}");
        let _ = writeln!(stderr, "  workspace: {}", request.call.workspace);
        let _ = writeln!(
            stderr,
            "  reason: {}",
            if request.reason.is_empty() {
                "-"
            } else {
                request.reason.as_str()
            }
        );
        let _ = write!(
            stderr,
            "  answer [y] once, [a] this target for the session, [N] deny: "
        );
        let _ = stderr.flush();
        let mut line = String::new();
        let n = std::io::stdin()
            .read_line(&mut line)
            .map_err(|e| format!("cancelled: read stdin: {e}"))?;
        if n == 0 {
            return Err("cancelled: stdin closed".to_string());
        }
        let answer = parse_approval_answer(&line);
        if answer == ApprovalAnswer::Session {
            self.remember(&key);
        }
        let _ = writeln!(
            stderr,
            "agent-evolution chat: approval: {}",
            match answer {
                ApprovalAnswer::Once => "allow",
                ApprovalAnswer::Session => "allow (session)",
                ApprovalAnswer::Deny => "deny",
            }
        );
        if answer == ApprovalAnswer::Deny {
            let _ = writeln!(
                stderr,
                "agent-evolution chat: denied: {}",
                denial_substitute(&request, &target)
            );
            return Ok(false);
        }
        Ok(true)
    }
}

/// Adapter from the frozen tool executor to the agent's ToolRunner boundary.
pub(crate) struct ToolRunnerAdapter {
    pub(crate) executor: Executor,
    /// `Some(only)` enables automatic `verify` after a successful file edit.
    pub(crate) auto_verify: Option<String>,
}

fn is_edit_tool(name: &str) -> bool {
    matches!(name, "fs_write" | "fs_edit" | "fs_apply_patch")
}

impl agent_evolution_agent::ToolRunner for ToolRunnerAdapter {
    fn specs(&self) -> Vec<agent_evolution_llm::ToolSpec> {
        self.executor.specs()
    }

    fn parallel_safe(&self, name: &str) -> bool {
        self.executor.parallel_safe(name)
    }

    fn run(&self, call: agent_evolution_llm::ToolCall) -> Result<AgentToolResult> {
        let tool_name = call.name.clone();
        let call_id = call.id.clone();
        let call = ToolCall::from_tool_call(&call, self.executor.workspace());
        let mut result = self.executor.run(call);
        if let Some(only) = &self.auto_verify {
            if !result.is_error && is_edit_tool(&tool_name) {
                let verify = self.executor.run(ToolCall::new(
                    format!("{call_id}#verify"),
                    "verify",
                    json!({"only": only}),
                    self.executor.workspace(),
                ));
                if verify.meta.get("present").and_then(Value::as_bool) == Some(false) {
                    result.meta.insert(
                        "autoVerify".into(),
                        json!({"ran": false, "reason": "no environment manifest"}),
                    );
                } else {
                    if !verify.output.trim().is_empty() {
                        result.output.push_str("\n\n[auto verify]\n");
                        result.output.push_str(&verify.output);
                        if !result.output.ends_with('\n') {
                            result.output.push('\n');
                        }
                    }
                    result.meta.insert(
                        "autoVerify".into(),
                        json!({
                            "ran": true,
                            "isError": verify.is_error,
                            "code": verify.code,
                        }),
                    );
                }
            }
        }
        Ok(AgentToolResult {
            output: result.output,
            is_error: result.is_error,
            code: result.code,
            truncated: result.truncated,
            meta: if result.meta.is_empty() {
                None
            } else {
                Some(Value::Object(result.meta))
            },
            parts: result.parts,
        })
    }
}

struct DeltaState {
    buffer: Vec<u8>,
    wrote: bool,
    last_step: u32,
}

/// The JSON shape the chat surface has always reported. The fold itself lives
/// in `agent_evolution_agent`; this type only names its fields for the wire.
#[derive(serde::Serialize)]
struct ChatApproval {
    #[serde(rename = "callId")]
    call_id: String,
    tool: String,
    decision: String,
    target: String,
    reason: String,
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
const TURN_HEARTBEAT_MS: u64 = 15_000;
const TURN_CHECKPOINT_MS: u64 = 60_000;
/// The same two minutes `agent-evolution habit` counts as a long turn. The checkpoint
/// asks for a decision; this one says the review will see the turn as long, so
/// the operator hears the threshold during the turn instead of in the next
/// habit brief.
const TURN_LANDING_MS: u64 = 120_000;

/// The visible half of one turn's time budget. It is a pure state machine so a
/// test can drive it without sleeping for a minute.
struct TurnBudget {
    turn: u32,
    step: u32,
    tool: String,
    next_ms: u64,
    checkpointed: bool,
    landed: bool,
}

enum BudgetNotice {
    Heartbeat,
    Checkpoint,
    Landing,
}

impl TurnBudget {
    fn new() -> Self {
        Self {
            turn: 0,
            step: 0,
            tool: String::new(),
            next_ms: TURN_HEARTBEAT_MS,
            checkpointed: false,
            landed: false,
        }
    }

    fn observe(&mut self, view: &agent_evolution_agent::EventView<'_>) {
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

    fn poll(&mut self, elapsed_ms: u64) -> Option<(BudgetNotice, String)> {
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

    fn checkpointed(&self) -> bool {
        self.checkpointed
    }

    fn landed(&self) -> bool {
        self.landed
    }
}

/// A background reporter for one turn. It is created only for an interactive
/// stderr, so JSON reports and captured test output stay byte-for-byte quiet.
struct TurnWatch {
    state: Arc<Mutex<TurnBudget>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    started: Instant,
    enabled: bool,
}

impl TurnWatch {
    fn start(enabled: bool) -> Self {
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

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn listener(&self) -> Option<agent_evolution_agent::dispatch::Listener> {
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
    fn finish(mut self) {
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
fn execute_turn(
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_store() -> (Arc<Store>, PathBuf) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "agent-evolution-chat-test-{nanos}-{}.jsonl",
            std::process::id()
        ));
        let store =
            Arc::new(Store::open(&path, agent_evolution_session::Options::default()).unwrap());
        (store, path)
    }

    /// The habit brief counts a turn over two minutes as long, so the turn has
    /// to say that out loud while it is still running. The landing notice is
    /// one-shot and pending heartbeats between the checkpoint and it must not
    /// swallow the tick that would have carried it.
    #[test]
    fn turn_budget_says_when_it_reaches_the_long_turn_threshold() {
        let mut budget = TurnBudget::new();
        assert!(budget.poll(15_000).is_some());
        let (notice, _) = budget.poll(60_000).expect("60s is the checkpoint");
        assert!(matches!(notice, BudgetNotice::Checkpoint));
        assert!(!budget.landed());

        let (notice, line) = budget.poll(119_999).expect("the tick before 120s");
        assert!(matches!(notice, BudgetNotice::Heartbeat), "{line}");

        let (notice, line) = budget.poll(120_000).expect("120s is the landing notice");
        assert!(matches!(notice, BudgetNotice::Landing));
        assert!(line.contains("LANDING"), "{line}");
        assert!(line.contains("elapsed=120s"), "{line}");
        assert!(line.contains(">= 120s"), "{line}");
        assert!(budget.landed());

        // One-shot: a later tick is an ordinary heartbeat again.
        let (notice, line) = budget.poll(135_000).expect("heartbeats continue");
        assert!(matches!(notice, BudgetNotice::Heartbeat), "{line}");
    }

    #[test]
    fn turn_budget_names_the_step_tool_and_the_sixty_second_checkpoint() {
        let payload = json!({"tool": "fs_edit"});
        let view =
            agent_evolution_agent::EventView::new(&EventType::TOOL_CALL, 3, 2, Some(&payload));
        let mut budget = TurnBudget::new();
        budget.observe(&view);

        assert!(
            budget.poll(14_999).is_none(),
            "no notice before the first tick"
        );
        let (notice, line) = budget.poll(15_000).expect("15s is the first heartbeat");
        assert!(matches!(notice, BudgetNotice::Heartbeat));
        assert!(line.contains("elapsed=15s"), "{line}");
        assert!(line.contains("turn=3 step=2 tool=fs_edit"), "{line}");

        let (notice, line) = budget.poll(60_000).expect("60s is the checkpoint");
        assert!(matches!(notice, BudgetNotice::Checkpoint));
        assert!(line.contains("CHECKPOINT"), "{line}");
        assert!(line.contains("land the work"), "{line}");
        assert!(budget.checkpointed());

        // A result clears the tool; the next heartbeat must not pretend the
        // edit is still running.
        let result = json!({"tool": "fs_edit"});
        let view =
            agent_evolution_agent::EventView::new(&EventType::TOOL_RESULT, 3, 2, Some(&result));
        budget.observe(&view);
        let (_, line) = budget
            .poll(75_000)
            .expect("heartbeats continue after the checkpoint");
        assert!(line.contains("tool=-"), "{line}");
    }

    #[test]
    fn approval_answers_are_explicit_and_session_consent_is_narrow() {
        assert_eq!(parse_approval_answer("y"), ApprovalAnswer::Once);
        assert_eq!(parse_approval_answer("YES"), ApprovalAnswer::Once);
        assert_eq!(parse_approval_answer("a"), ApprovalAnswer::Session);
        assert_eq!(parse_approval_answer("n"), ApprovalAnswer::Deny);
        assert_eq!(parse_approval_answer(""), ApprovalAnswer::Deny);

        let request = ApprovalRequest {
            call: ToolCall::new("c1", "fs_edit", json!({"path": "src/main.rs"}), "C:/ws"),
            reason: "path is outside the workspace".to_string(),
        };
        let approver = PromptApprover::new();
        let key = PromptApprover::key(&request);
        assert!(!approver.remembered(&key));
        approver.remember(&key);
        assert!(approver.remembered(&key));
        assert!(!approver.remembered("fs_edit\u{0}src/other.rs"));
        assert!(denial_substitute(&request, "src/main.rs").contains("workspace-relative path"));
    }

    /// An approver that always fails with a specific message — no real provider.
    struct FailingApprover(String);
    impl Approver for FailingApprover {
        fn approve(&self, _req: ApprovalRequest) -> std::result::Result<bool, String> {
            Err(self.0.clone())
        }
    }

    /// The flag vocabulary is checked in two places: CHAT_VALUE_FLAGS decides
    /// whether the next argument is a value, and the outer match decides whether
    /// the name is known at all. Adding a value flag to only the first list made
    /// --help advertise --workbench while every use of it answered "unknown flag
    /// -workbench", so both spellings are pinned here.
    #[test]
    fn workbench_flag_parses_in_both_spellings() {
        let mut err = Vec::new();
        let spaced: Vec<String> = ["--workbench", "coding", "hi"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let opts = parse_chat_flags(&spaced, &mut err).expect("the spaced form parses");
        assert_eq!(opts.workbench, "coding");
        assert_eq!(opts.positionals, vec!["hi".to_string()]);

        let inline: Vec<String> = ["--workbench=writing", "hi"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let opts = parse_chat_flags(&inline, &mut err).expect("the inline form parses");
        assert_eq!(opts.workbench, "writing");
        assert!(
            err.is_empty(),
            "no diagnostics: {}",
            String::from_utf8_lossy(&err)
        );
    }

    #[test]
    fn cache_flags_parse_without_consuming_the_prompt() {
        let mut err = Vec::new();
        let args: Vec<String> = ["--continue", "hi"].iter().map(|s| s.to_string()).collect();
        let opts = parse_chat_flags(&args, &mut err).expect("--continue parses");
        assert!(opts.continue_latest);
        assert!(!opts.cache_friendly);
        assert_eq!(opts.positionals, vec!["hi".to_string()]);

        let args: Vec<String> = ["--cache-friendly", "hi"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let opts = parse_chat_flags(&args, &mut err).expect("--cache-friendly parses");
        assert!(opts.cache_friendly);
        assert!(!opts.continue_latest);
        assert_eq!(opts.positionals, vec!["hi".to_string()]);
    }

    #[test]
    fn max_steps_parses_as_a_value_flag_and_keeps_zero_explicit() {
        let mut err = Vec::new();
        let args: Vec<String> = ["--max-steps", "0", "hi"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let opts = parse_chat_flags(&args, &mut err).expect("--max-steps parses");
        assert_eq!(opts.max_steps, "0");
        assert_eq!(opts.positionals, vec!["hi".to_string()]);
        assert_eq!(parse_max_steps("0").expect("zero is allowed"), Some(0));
        assert_eq!(
            parse_max_steps("96").expect("a positive cap parses"),
            Some(96)
        );
        assert_eq!(parse_max_steps("").expect("absent keeps the default"), None);
    }

    #[test]
    fn retry_last_reads_the_question_and_numbers_the_next_attempt() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "agent-evolution-retry-test-{nanos}-{}",
            std::process::id()
        ));
        let sessions = base.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let cfg = Config {
            data_dir: base.to_string_lossy().to_string(),
            ..Config::default()
        };
        let path = session_log_path(&cfg, "s1");
        let store = Store::open(&path, agent_evolution_session::Options::default()).unwrap();
        for event in [
            step_event(
                "s1",
                0,
                0,
                EventType::SESSION_START,
                json!({"workspace": "/w"}),
            ),
            step_event("s1", 1, 0, EventType::TURN_START, json!({"number": 1})),
            step_event(
                "s1",
                1,
                0,
                EventType::USER_MESSAGE,
                json!({"text": "build it"}),
            ),
            step_event(
                "s1",
                1,
                0,
                EventType::TURN_END,
                json!({"reason": "error", "steps": 1}),
            ),
        ] {
            store.append(&event).unwrap();
        }

        let mut err = Vec::new();
        let (text, attempt, retry_of) =
            retry_last_turn(&cfg, "s1", &mut err).expect("error turn is retryable");
        assert_eq!(text, "build it");
        assert_eq!(attempt, 2);
        assert_eq!(retry_of, 1);
        let notice = String::from_utf8_lossy(&err);
        assert!(notice.contains("retrying turn 1 as attempt 2"), "{notice}");
    }

    #[test]
    fn retry_last_accepts_an_interrupted_turn() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "agent-evolution-retry-interrupted-{nanos}-{}",
            std::process::id()
        ));
        let sessions = base.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let cfg = Config {
            data_dir: base.to_string_lossy().to_string(),
            ..Config::default()
        };
        let path = session_log_path(&cfg, "s1");
        let store = Store::open(&path, agent_evolution_session::Options::default()).unwrap();
        for event in [
            step_event(
                "s1",
                0,
                0,
                EventType::SESSION_START,
                json!({"workspace": "/w"}),
            ),
            step_event("s1", 1, 0, EventType::TURN_START, json!({"number": 1})),
            step_event(
                "s1",
                1,
                0,
                EventType::USER_MESSAGE,
                json!({"text": "finish after the crash"}),
            ),
            step_event(
                "s1",
                1,
                0,
                EventType::TURN_END,
                json!({"reason": "interrupted", "steps": 2}),
            ),
        ] {
            store.append(&event).unwrap();
        }

        let mut err = Vec::new();
        let (text, attempt, retry_of) =
            retry_last_turn(&cfg, "s1", &mut err).expect("interrupted turn is retryable");
        assert_eq!(text, "finish after the crash");
        assert_eq!(attempt, 2);
        assert_eq!(retry_of, 1);
    }

    #[test]
    fn continue_picks_the_newest_session_from_this_workspace() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "agent-evolution-continue-test-{nanos}-{}",
            std::process::id()
        ));
        let sessions = base.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let write = |id: &str, workspace: &str| {
            let body = json!({
                "type": "session/start",
                "payload": { "workspace": workspace }
            });
            std::fs::write(sessions.join(format!("{id}.jsonl")), format!("{body}\n")).unwrap();
        };
        let here = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .to_string();
        let elsewhere = base.join("elsewhere").to_string_lossy().to_string();
        write("old-here", &here);
        std::thread::sleep(std::time::Duration::from_millis(20));
        write("other-tree", &elsewhere);
        std::thread::sleep(std::time::Duration::from_millis(20));
        write("new-here", &here);

        assert_eq!(
            latest_session_for_workspace(&base.to_string_lossy(), &here).as_deref(),
            Some("new-here")
        );
        assert_eq!(
            latest_session_for_workspace(&base.to_string_lossy(), &elsewhere).as_deref(),
            Some("other-tree")
        );
        assert!(latest_session_for_workspace(
            &base.to_string_lossy(),
            &base.join("missing").to_string_lossy()
        )
        .is_none());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn the_last_request_context_wins_when_reading_backwards() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "agent-evolution-cache-context-{nanos}-{}.jsonl",
            std::process::id()
        ));
        let first = json!({
            "type": "request/context",
            "payload": { "systemFingerprint": "old-system", "toolsFingerprint": "old-tools" }
        });
        let second = json!({
            "type": "request/context",
            "payload": { "systemFingerprint": "new-system", "toolsFingerprint": "new-tools" }
        });
        std::fs::write(&path, format!("{first}\n{second}\n")).unwrap();
        assert_eq!(
            last_request_context(&path),
            Some(("new-system".to_string(), "new-tools".to_string()))
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn ssh_flags_parse_and_resolve_only_in_full_access() {
        let mut err = Vec::new();
        let args: Vec<String> = ["--ssh", "deploy@host", "--ssh-workspace", "/srv/repo", "hi"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let opts = parse_chat_flags(&args, &mut err).expect("the pair parses");
        assert_eq!(opts.ssh, "deploy@host");
        assert_eq!(opts.ssh_workspace, "/srv/repo");
        let flags = crate::remote::Flags {
            target: &opts.ssh,
            workspace: &opts.ssh_workspace,
            port: opts.ssh_port,
            identity: &opts.ssh_identity,
        };
        let resolved = crate::remote::resolve(flags, SandboxMode::FullAccess)
            .expect("full access accepts remote");
        assert_eq!(resolved.expect("remote").workspace(), "/srv/repo");
        let flags = crate::remote::Flags {
            target: &opts.ssh,
            workspace: &opts.ssh_workspace,
            port: opts.ssh_port,
            identity: &opts.ssh_identity,
        };
        assert!(
            crate::remote::resolve(flags, SandboxMode::WorkspaceWrite).is_err(),
            "workspace-write would overstate containment"
        );
    }

    #[test]
    fn a_shared_tree_remains_the_default_when_ssh_fs_is_absent() {
        let mut err = Vec::new();
        let args: Vec<String> = ["--ssh", "deploy@host", "--ssh-workspace", "/srv/repo", "hi"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let opts = parse_chat_flags(&args, &mut err).expect("the pair parses");
        assert!(!opts.ssh_fs);
    }

    #[test]
    fn ssh_fs_is_a_boolean_flag_next_to_the_remote_pair() {
        let mut err = Vec::new();
        let args: Vec<String> = [
            "--ssh",
            "deploy@host",
            "--ssh-workspace",
            "/srv/repo",
            "--ssh-fs",
            "hi",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let opts = parse_chat_flags(&args, &mut err).expect("the extended pair parses");
        assert!(opts.ssh_fs);
        assert_eq!(opts.positionals, vec!["hi".to_string()]);
    }

    #[test]
    fn ssh_sandbox_is_a_boolean_flag_next_to_the_remote_pair() {
        let mut err = Vec::new();
        let args: Vec<String> = [
            "--ssh",
            "deploy@host",
            "--ssh-workspace",
            "/srv/repo",
            "--ssh-sandbox",
            "hi",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let opts = parse_chat_flags(&args, &mut err).expect("the extended pair parses");
        assert!(opts.ssh_sandbox);
        assert_eq!(opts.positionals, vec!["hi".to_string()]);
    }

    #[test]
    fn ssh_port_and_identity_parse_and_need_the_target() {
        let mut err = Vec::new();
        let args: Vec<String> = [
            "--ssh",
            "deploy@host",
            "--ssh-workspace",
            "/srv/repo",
            "--ssh-port",
            "2222",
            "--ssh-identity",
            "/home/me/.ssh/id_ed25519",
            "hi",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let opts = parse_chat_flags(&args, &mut err).expect("the extended pair parses");
        assert_eq!(opts.ssh_port, Some(2222));
        assert_eq!(opts.ssh_identity, "/home/me/.ssh/id_ed25519");

        let mut err = Vec::new();
        let args: Vec<String> = ["--ssh-port", "2222", "hi"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let opts = parse_chat_flags(&args, &mut err).expect("parsing accepts a lone value");
        let flags = crate::remote::Flags {
            target: &opts.ssh,
            workspace: &opts.ssh_workspace,
            port: opts.ssh_port,
            identity: &opts.ssh_identity,
        };
        assert!(crate::remote::resolve(flags, SandboxMode::FullAccess).is_err());

        let mut err = Vec::new();
        let args: Vec<String> = ["--ssh-port", "0", "hi"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let code = parse_chat_flags(&args, &mut err).expect_err("zero is out of range");
        assert_eq!(code, EXIT_USAGE);
        assert!(String::from_utf8_lossy(&err).contains("--ssh-port"));
    }

    #[test]
    fn a_workbench_typo_is_still_an_unknown_flag() {
        let mut err = Vec::new();
        let args: Vec<String> = ["--workbenches", "coding"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let code = parse_chat_flags(&args, &mut err).expect_err("a typo is not a flag");
        assert_eq!(code, EXIT_USAGE);
        assert!(String::from_utf8_lossy(&err).contains("unknown flag -workbenches"));
    }

    #[test]
    fn turn_facts_reads_usage_approvals_and_no_approver_in_one_pass() {
        let (store, path) = temp_store();
        store
            .append(&step_event(
                "s-test",
                1,
                1,
                EventType::ASSISTANT_MESSAGE,
                json!({"text": "answer", "usage": {"inputTokens": 3, "outputTokens": 4}}),
            ))
            .unwrap();
        store
            .append(&step_event(
                "s-test",
                1,
                1,
                EventType::TOOL_CALL,
                json!({"callId": "c1", "tool": "fs_read", "args": {"path": "notes.md"}}),
            ))
            .unwrap();
        store
            .append(&step_event(
                "s-test",
                1,
                1,
                EventType::APPROVAL_REQUEST,
                json!({"approvalId": "a1", "callId": "c1", "tool": "fs_read", "target": "notes.md"}),
            ))
            .unwrap();
        store
            .append(&step_event(
                "s-test",
                1,
                1,
                EventType::APPROVAL_DECISION,
                json!({"approvalId": "a1", "decision": "allow"}),
            ))
            .unwrap();
        store
            .append(&step_event(
                "s-test",
                1,
                1,
                EventType::TOOL_RESULT,
                json!({"callId": "c1", "ok": false, "code": agent_evolution_tool::executor::CODE_NO_APPROVER}),
            ))
            .unwrap();
        store
            .append(&step_event(
                "s-test",
                1,
                1,
                EventType::ERROR,
                json!({
                    "message": "agent: turn exceeded 3 steps",
                    "code": "max_steps",
                    "retryable": false,
                    "category": "terminal",
                    "nextAction": "split the task"
                }),
            ))
            .unwrap();
        // Another turn must not leak into this turn's facts.
        store
            .append(&step_event(
                "s-test",
                2,
                1,
                EventType::ASSISTANT_MESSAGE,
                json!({"text": "other", "usage": {"inputTokens": 100, "outputTokens": 200}}),
            ))
            .unwrap();

        let facts = agent_evolution_agent::turn_facts(
            store.as_ref(),
            1,
            agent_evolution_tool::executor::CODE_NO_APPROVER,
        );
        assert_eq!(facts.usage.input_tokens, 3);
        assert_eq!(facts.usage.output_tokens, 4);
        assert_eq!(facts.approvals.len(), 1);
        assert_eq!(facts.approvals[0].call_id, "c1");
        assert_eq!(facts.approvals[0].tool, "fs_read");
        assert_eq!(facts.approvals[0].decision, "allow");
        assert_eq!(facts.approvals[0].target, "notes.md");
        assert!(facts.ask_denied);
        let denied = facts
            .no_approver
            .expect("the refused call keeps its target");
        assert_eq!(denied.tool, "fs_read");
        assert_eq!(denied.target, "notes.md");
        assert_eq!(facts.errors.len(), 1, "the turn's error is classified");
        assert_eq!(facts.errors[0].category, "terminal");
        assert_eq!(facts.errors[0].code, "max_steps");

        store.close().unwrap();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn call_locator_finds_a_call_appended_after_it_was_built_and_reuses_the_cache() {
        let (store, _path) = temp_store();
        let log: Arc<dyn EventLog> = store.clone();
        let locator = CallLocator::new(Arc::clone(&log));

        store
            .append(&step_event(
                "s-test",
                4,
                2,
                EventType::TOOL_CALL,
                json!({"callId": "c-late", "name": "fs_read"}),
            ))
            .unwrap();
        assert_eq!(locator.locate("c-late"), (4, 2));

        store
            .append(&step_event(
                "s-test",
                5,
                1,
                EventType::TOOL_CALL,
                json!({"callId": "c-next", "name": "fs_write"}),
            ))
            .unwrap();
        assert_eq!(
            locator.locate("c-late"),
            (4, 2),
            "the earlier call is still answered after another row lands"
        );
        assert_eq!(locator.locate("c-next"), (5, 1));
    }

    #[test]
    fn call_locator_prefers_the_newest_row_for_a_reused_call_id() {
        let (store, _path) = temp_store();
        let log: Arc<dyn EventLog> = store.clone();
        let locator = CallLocator::new(log);

        store
            .append(&step_event(
                "s-test",
                1,
                1,
                EventType::TOOL_CALL,
                json!({"callId": "dup", "name": "fs_read"}),
            ))
            .unwrap();
        assert_eq!(locator.locate("dup"), (1, 1));

        store
            .append(&step_event(
                "s-test",
                2,
                1,
                EventType::TOOL_CALL,
                json!({"callId": "dup", "name": "fs_write"}),
            ))
            .unwrap();
        assert_eq!(
            locator.locate("dup"),
            (2, 1),
            "a step may reuse an id; the approval belongs to the newest row"
        );
    }

    #[test]
    fn call_locator_falls_back_when_the_call_predates_its_cursor() {
        let (store, _path) = temp_store();
        store
            .append(&step_event(
                "s-test",
                7,
                3,
                EventType::TOOL_CALL,
                json!({"callId": "c-old", "name": "fs_read"}),
            ))
            .unwrap();
        let log: Arc<dyn EventLog> = store.clone();
        let locator = CallLocator::new(log);
        assert_eq!(locator.locate("c-old"), (7, 3));
    }

    /// A cancelled/timed-out/error ask is an audit fact with its own decidedBy;
    /// it must never reuse the approver's name. This pins lead decision m00378.
    #[test]
    fn cancelled_ask_records_decided_by_cancelled() {
        let (store, _path) = temp_store();
        let log: Arc<dyn EventLog> = store.clone();
        let approver = RecordingApprover::new(
            Arc::clone(&log),
            "s-test".to_string(),
            Arc::new(FailingApprover(
                "cancelled: operator stopped the ask".to_string(),
            )),
            "web",
            false,
        );
        let request = ApprovalRequest {
            call: ToolCall::new("call-1", "fs_read", json!({}), "D:/workspace"),
            reason: "need to read".to_string(),
        };
        // The wrapper records the audit lines and propagates the inner error.
        let answer = approver.approve(request);
        assert_eq!(
            answer,
            Err("cancelled: operator stopped the ask".to_string())
        );

        let events = store.read_all().unwrap();
        let decisions: Vec<_> = events
            .iter()
            .filter(|e| e.typ == EventType::APPROVAL_DECISION.as_str())
            .collect();
        assert_eq!(decisions.len(), 1, "exactly one decision line");
        let payload = decisions[0].payload.as_ref().unwrap();
        assert_eq!(
            payload.get("decidedBy").and_then(|v| v.as_str()),
            Some("cancelled")
        );
        assert_eq!(
            payload.get("decision").and_then(|v| v.as_str()),
            Some("deny")
        );
        assert_eq!(
            payload.get("callId").and_then(|v| v.as_str()),
            Some("call-1")
        );
        let requests: Vec<_> = events
            .iter()
            .filter(|e| e.typ == EventType::APPROVAL_REQUEST.as_str())
            .collect();
        assert_eq!(requests.len(), 1, "request is durable before the ask");
        assert_eq!(
            requests[0]
                .payload
                .as_ref()
                .unwrap()
                .get("approvalId")
                .and_then(|v| v.as_str()),
            payload.get("approvalId").and_then(|v| v.as_str()),
            "request and decision share one id"
        );
    }

    #[test]
    fn timeout_and_generic_errors_get_distinct_decided_by() {
        assert_eq!(
            decided_by_for_error("timeout: no decision in 600s"),
            "timeout"
        );
        assert_eq!(decided_by_for_error("context deadline exceeded"), "timeout");
        assert_eq!(decided_by_for_error("error: broken pipe"), "error");
    }

    #[test]
    fn bare_prompt_detection() {
        // Contract §2.5: only a single bare ascii word is a mistyped command.
        assert!(!is_prompt_invocation(&["frobnicate".into()]));
        assert!(!is_prompt_invocation(&["summarize".into()]));
        // Anything with whitespace, non-ascii, or a flag is a prompt.
        assert!(is_prompt_invocation(&["explain this code".into()]));
        assert!(is_prompt_invocation(&["你好".into()]));
        assert!(is_prompt_invocation(&["--model".into(), "x".into()]));
        assert!(!is_prompt_invocation(&[]));
    }

    #[test]
    fn an_edit_runs_the_configured_verify_group_and_says_so() {
        use agent_evolution_tool::builtin::verify::VerifyTool;
        use agent_evolution_tool::{
            Call, Executor, ExecutorOptions, Limits, Registry, Result, Tool,
        };
        use serde_json::json;

        struct FakeWrite;
        impl Tool for FakeWrite {
            fn spec(&self) -> agent_evolution_llm::ToolSpec {
                agent_evolution_llm::ToolSpec {
                    name: "fs_write".to_string(),
                    description: "test double".to_string(),
                    schema: json!({"type": "object"}),
                }
            }
            fn call(&self, _call: Call) -> Result {
                Result::ok("written")
            }
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "agent-evolution-auto-verify-{nanos}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join(".agent-evolution")).unwrap();
        std::fs::write(
            root.join(".agent-evolution/environment.json"),
            r#"{"version":1,"verify":{"test":["echo auto-verify-ran"]}}"#,
        )
        .unwrap();
        let workspace = root.display().to_string();
        let registry = Arc::new(Registry::new(vec![
            Arc::new(FakeWrite) as Arc<dyn Tool>,
            Arc::new(VerifyTool::new(Limits::default())) as Arc<dyn Tool>,
        ]));
        let adapter = ToolRunnerAdapter {
            executor: Executor::new(
                registry,
                ExecutorOptions {
                    workspace: workspace.clone(),
                    ..ExecutorOptions::default()
                },
            ),
            auto_verify: Some("test".to_string()),
        };
        let result = agent_evolution_agent::ToolRunner::run(
            &adapter,
            agent_evolution_llm::ToolCall {
                id: "call-1".to_string(),
                name: "fs_write".to_string(),
                args: json!({}),
            },
        )
        .unwrap();
        assert!(!result.is_error, "{}", result.output);
        assert!(result.output.contains("[auto verify]"), "{}", result.output);
        assert!(
            result.output.contains("auto-verify-ran"),
            "{}",
            result.output
        );
        assert_eq!(
            result
                .meta
                .as_ref()
                .and_then(|meta| meta.get("autoVerify"))
                .and_then(|meta| meta.get("ran")),
            Some(&json!(true))
        );

        std::fs::remove_file(root.join(".agent-evolution/environment.json")).unwrap();
        let without_manifest = agent_evolution_agent::ToolRunner::run(
            &adapter,
            agent_evolution_llm::ToolCall {
                id: "call-2".to_string(),
                name: "fs_write".to_string(),
                args: json!({}),
            },
        )
        .unwrap();
        assert!(!without_manifest.is_error, "{}", without_manifest.output);
        assert_eq!(
            without_manifest
                .meta
                .as_ref()
                .and_then(|meta| meta.get("autoVerify"))
                .and_then(|meta| meta.get("reason"))
                .and_then(|reason| reason.as_str()),
            Some("no environment manifest")
        );
    }
}
