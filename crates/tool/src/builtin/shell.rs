//! The shell builtin. All process creation goes through `agent-evolution-exec`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use agent_evolution_exec::{
    Command, Pipe, Result as ExecResult, Runner, Sandbox, ERR_SANDBOX, ERR_TIMEOUT,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::builtin::danger::dangerous;
use crate::contract::{decode_args, Call, Result, CODE_CANCELLED, CODE_TIMEOUT};
use crate::receipt::{self, Lookup, Receipts};
use crate::remote::{RemoteSandbox, RemoteShell, ERR_REMOTE_ESCALATION};
use crate::truncate::{truncate, Limits};
use crate::Tool;

pub const SHELL_CODE_EMPTY_COMMAND: &str = "empty_command";
pub const SHELL_CODE_BLOCKED: &str = "blocked";
pub const SHELL_CODE_EXEC_FAILED: &str = "exec_failed";
pub const SHELL_CODE_SANDBOX: &str = "sandbox_refused";
/// The model asked for an unsandboxed run, but no approval proof came with it.
pub const SHELL_CODE_ESCALATION: &str = "escalation_requires_approval";

const DEFAULT_TIMEOUT_MS: i64 = 120_000;
const MAX_TIMEOUT_MS: i64 = 600_000;
const STDERR_MARKER: &str = "[stderr]";

/// One command line in, one bounded result out.
pub struct ShellTool {
    limits: Limits,
    runner: Option<Arc<dyn Runner + Send + Sync>>,
    sandbox: Option<Arc<dyn Sandbox>>,
    cancelled: Option<Arc<AtomicBool>>,
    remote: Option<RemoteShell>,
    receipts: Option<Receipts>,
}

#[derive(Deserialize)]
struct ShellArgs {
    command: String,
    #[serde(default, rename = "timeout_ms")]
    timeout_ms: i64,
    #[serde(default)]
    description: String,
    /// Ask the operator for one unsandboxed run. The tool never honors this
    /// alone; `Call::approved_escalation` is the executor's proof of consent.
    #[serde(default)]
    escalate: bool,
    /// Optional stable token for a side-effecting command. Present only when a
    /// receipt store is configured.
    #[serde(default, rename = "idempotencyKey")]
    idempotency_key: String,
}

impl ShellTool {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            runner: None,
            sandbox: None,
            cancelled: None,
            remote: None,
            receipts: None,
        }
    }

    /// Record keyed calls under `<root>/<session-hash>/<workspace-hash>/<key-hash>.json`.
    ///
    /// The root is chosen by the host (normally `<dataDir>/receipts/shell`).
    /// The session keeps one conversation's keys from replaying another's. A
    /// turn with no session log gets no receipt store: cross-process replay
    /// would otherwise need a scope the tool does not have.
    pub fn with_receipts(mut self, root: std::path::PathBuf, session: &str) -> Self {
        self.receipts = Some(Receipts::for_session(root, session));
        self
    }

    /// Run every command on an SSH host instead of the local machine.
    ///
    /// The caller is responsible for the policy decision. Remote commands are
    /// outside Agent Evolution's local sandbox, so only a mode that already accepts
    /// unsandboxed commands may install this.
    pub fn with_remote(mut self, remote: RemoteShell) -> Self {
        self.remote = Some(remote);
        self
    }

    pub fn with_runner(mut self, runner: Arc<dyn Runner + Send + Sync>) -> Self {
        self.runner = Some(runner);
        self
    }

    pub fn with_sandbox(mut self, sandbox: Arc<dyn Sandbox>) -> Self {
        self.sandbox = Some(sandbox);
        self
    }

    fn effective_limits(&self) -> Limits {
        if self.limits.max_bytes <= 0 && self.limits.max_lines <= 0 {
            Limits::default()
        } else {
            self.limits
        }
    }
}

impl Default for ShellTool {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

impl Tool for ShellTool {
    fn spec(&self) -> agent_evolution_llm::ToolSpec {
        let remote = self.remote.as_ref();
        let containment = match remote {
            Some(remote) => format!(
                "Remote SSH: commands go through OpenSSH to {:?} in {:?} under the remote account. Agent Evolution installs no local sandbox there, so that host and account are the only boundary — do not claim workspace-write containment. A timeout stops the ssh client, not the remote process tree. The local fs_* tools still write the local workspace, so the remote directory must be the same live tree by some arrangement outside Agent Evolution (a shared mount or a two-way sync); a one-time clone is not enough.",
                remote.target(),
                remote.workspace()
            ),
            None => match &self.sandbox {
                Some(sandbox) => format!(
                    "Sandboxed by {}: the enforcer runs before the process starts, so the sandbox mode decides which paths and endpoints it can reach, and a refusal means nothing ran. Do not claim a limit beyond what the mode promises.",
                    sandbox.name()
                ),
                None => "Not sandboxed: once the policy layer allows the call, the command runs with the user's own privileges and can read, write or delete anything the user can, and reach the network. This tool contains nothing. Do not claim otherwise, and do not run commands you would not run yourself.".to_string(),
            },
        };
        let shell_line = if remote.is_some() {
            "Shell: /bin/sh -lc on the SSH host. Write POSIX sh syntax; do not use cmd.exe syntax or assume a Windows remote."
        } else {
            "Shell: cmd.exe /c on Windows, /bin/sh -c everywhere else. Write sh syntax; it is the lowest common denominator and also runs under bash."
        };
        let escalation_line = if remote.is_some() {
            "Escalation: not available on a remote SSH shell. Commands already run outside Agent Evolution's local sandbox; there is no second boundary to remove. A call with \"escalate\": true is refused."
        } else {
            "Escalation: when the sandbox refuses a command that genuinely needs a path or network outside the workspace, retry once with \"escalate\": true — one operator decision for this exact command, full privileges if approved, nothing if refused. Never use it to skip an ordinary approval, and never claim the sandbox still applies afterwards."
        };
        let idempotency_line = if self.receipts.is_some() {
            "\n\nIdempotency: for a command with a side effect that a crash could replay, pass a stable \"idempotencyKey\". The first run records its result under that key; a later call with the same key, command and scope returns the recorded result instead of running again. If a previous call with the key started but recorded no result, the tool refuses with `idempotency_ambiguous` and nothing runs — inspect the workspace and use a new key only if you mean to run it again. Do not reuse a key for a different command."
        } else {
            ""
        };
        let description = format!(
            "Run a command line in the workspace shell and return its combined output.\n\nWhen to use: builds, tests, package managers, git, or any job that exists only as a CLI. Read and edit files with fs_* instead: structured arguments, workspace containment, an auditable effect.\n\n{shell_line} Windows: quotes work as in a terminal, a line break does not — cmd.exe stops at the first one and runs only that line, so chain with && or use a .cmd file.\n\nExit status is data: a non-zero exit returns normally with the code on the first line and Meta.exitCode set. Only a timeout, a cancellation, or a shell that could not start is an error.\n\n{escalation_line}\n\n{containment}\n\nEnvironment: a minimal set (PATH, HOME, TEMP, SystemRoot, ...), never the harness's credentials; over SSH, OpenSSH also gets SSH_AUTH_SOCK.{idempotency_line}"
        );
        let mut properties = serde_json::Map::new();
        properties.insert(
            "command".into(),
            json!({"type":"string","description":"Command line; sh syntax, cmd.exe on Windows. Empty is rejected."}),
        );
        properties.insert(
            "timeout_ms".into(),
            json!({"type":"integer","description":"Whole-command timeout in ms. Default 120000, clamp 600000; 0 means default."}),
        );
        properties.insert(
            "description".into(),
            json!({"type":"string","description":"5-10 word label for the transcript and approval prompt."}),
        );
        properties.insert(
            "escalate".into(),
            json!({"type":"boolean","description":"Only after a sandbox refusal that needs a path or network outside the workspace. One operator decision; a refusal runs nothing."}),
        );
        if self.receipts.is_some() {
            properties.insert(
                "idempotencyKey".into(),
                json!({"type":"string","description":"Stable token for a side-effecting command. Reusing it after a crash returns the recorded result, or refuses when the outcome is unknown. 1-128 letters, digits, '.', '_', ':' or '-'."}),
            );
        }
        agent_evolution_llm::ToolSpec {
            name: "shell".into(),
            description,
            schema: json!({
                "type":"object",
                "properties":properties,
                "required":["command"],
                "additionalProperties":false
            }),
        }
    }

    fn call(&self, call: Call) -> Result {
        let args: ShellArgs = match decode_args(&call) {
            Ok(args) => args,
            Err(result) => return result,
        };
        let command = args.command.trim().to_string();
        let limits = self.effective_limits();
        if command.is_empty() {
            return Result::error(
                SHELL_CODE_EMPTY_COMMAND,
                "shell: command is empty; pass the command line to run in \"command\", for example {\"command\":\"go test ./...\"}",
            );
        }

        let idempotency_key = args.idempotency_key.trim().to_string();
        if !idempotency_key.is_empty() {
            if self.receipts.is_none() {
                return Result::error(
                    receipt::CODE_UNAVAILABLE,
                    "shell: idempotencyKey is not available in this turn: no receipt store is configured. Run without a key, or use a turn that has a data directory.",
                );
            }
            if !receipt::valid_key(&idempotency_key) {
                return Result::error(
                    crate::contract::ERR_BAD_ARGS,
                    "shell: idempotencyKey must be 1-128 characters from letters, digits, '.', '_', ':' or '-'.",
                );
            }
        }

        // Danger is checked before any process starts and never consults policy
        // or sandbox mode. Nothing above this line can turn the refusal off.
        if let Some(reason) = dangerous(&command) {
            let (output, truncated) = truncate(&format!("blocked: {reason}\n\n{command}"), limits);
            return Result {
                output,
                truncated,
                is_error: true,
                code: SHELL_CODE_BLOCKED.to_string(),
                meta: meta_of([("blocked", json!(reason))]),
                parts: Vec::new(),
            };
        }

        let escalated = args.escalate && call.approved_escalation;
        if args.escalate && !call.approved_escalation {
            return Result::error(
                SHELL_CODE_ESCALATION,
                "shell: this call asks for an unsandboxed run, but no approval proof came with it. The executor must ask the operator first; a model cannot grant this to itself.",
            );
        }

        let (timeout_ms, requested_ms, clamped) = shell_timeout(args.timeout_ms);
        // A deadline stamped on the call is a ceiling over what the model asked
        // for: whichever is smaller wins. The shell tool declares no budget of its
        // own (a long command is the whole point of it), but an outer caller — a
        // subagent with a turn budget, a future scheduler — can still set one, and
        // then the command must not outlive it.
        let (timeout_ms, budget_clamped) = match call.remaining() {
            Some(left) => {
                let left_ms = left.as_millis().max(1) as i64;
                (timeout_ms.min(left_ms), timeout_ms > left_ms)
            }
            None => (timeout_ms, false),
        };
        let workspace = if call.workspace.is_empty() {
            std::env::current_dir()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            call.workspace.clone()
        };
        let mut exec_command = if let Some(remote) = &self.remote {
            if args.escalate {
                return Result::error(
                    ERR_REMOTE_ESCALATION,
                    "remote shell: a remote command is already outside Agent Evolution's local sandbox; escalate has no meaning here",
                );
            }
            if let Some(RemoteSandbox::Unavailable { reason }) = remote.sandbox() {
                return Result::error(
                    "remote_sandbox_unavailable",
                    format!(
                        "remote sandbox was requested but cannot be installed on {}: {reason}; refusing to run without it",
                        remote.target()
                    ),
                );
            }
            remote.command(&command, Duration::from_millis(timeout_ms as u64))
        } else {
            let (path, argv, cmd_line) = shell_invocation(&command);
            let mut local = Command::new(path)
                .args(argv)
                .dir(workspace.clone())
                .timeout(Duration::from_millis(timeout_ms as u64));
            if let Some(line) = cmd_line {
                local = local.cmd_line(line);
            }
            local
        };
        // A remote call must not attach the local enforcer: it would constrain
        // only the `ssh` client process, not the command on the remote host,
        // and its refusals would read as remote failures. The remote account is
        // the boundary, which is why the CLI only accepts full-access here.
        if let Some(sandbox) = &self.sandbox {
            if !escalated && self.remote.is_none() {
                exec_command = exec_command.sandbox(Arc::clone(sandbox));
            }
        }

        // Claim the key before the process starts. A crash from here on leaves
        // `started`, so the next call refuses instead of running the side effect
        // a second time. The claim is finished with the actual result below.
        let mut claim = None;
        if !idempotency_key.is_empty() {
            let receipt_workspace = self
                .remote
                .as_ref()
                .map(|remote| remote.workspace().to_string())
                .unwrap_or_else(|| workspace.clone());
            let scope = match &self.remote {
                Some(remote) => format!(
                    "ssh:{}:{}:{}:{}",
                    remote.target(),
                    remote.workspace(),
                    remote
                        .sandbox()
                        .map(|sandbox| sandbox.name())
                        .unwrap_or("none"),
                    timeout_ms
                ),
                None => format!(
                    "local:{}:{}:{}",
                    if escalated {
                        "escalated"
                    } else {
                        self.sandbox
                            .as_ref()
                            .map(|sandbox| sandbox.name())
                            .unwrap_or("none")
                    },
                    timeout_ms,
                    escalated
                ),
            };
            let receipts = self
                .receipts
                .as_ref()
                .expect("the key was rejected before this when receipts are absent");
            match receipts.begin(&receipt_workspace, &idempotency_key, &scope, &command) {
                Ok(Lookup::Fresh(claimed)) => claim = Some(claimed),
                Ok(Lookup::Finished(mut result)) => {
                    result.meta.insert("idempotentReplay".into(), json!(true));
                    return result;
                }
                Ok(Lookup::Ambiguous) => {
                    return Result::error(
                        receipt::CODE_AMBIGUOUS,
                        "shell: this idempotencyKey was claimed but no result was recorded; the command may have run. Inspect the workspace before doing anything else. Nothing ran now. Use a new key only if you intend to run the command again.",
                    );
                }
                Ok(Lookup::Conflict) => {
                    return Result::error(
                        receipt::CODE_CONFLICT,
                        "shell: this idempotencyKey was already used for a different command or execution scope. Nothing ran. Use a different key for this operation.",
                    );
                }
                Ok(Lookup::Unreadable(reason)) => {
                    return Result::error(
                        receipt::CODE_AMBIGUOUS,
                        format!(
                            "shell: the receipt for this idempotencyKey cannot be read ({reason}); the previous outcome is unknown and nothing ran now. Inspect the workspace instead of guessing."
                        ),
                    );
                }
                Err(err) => {
                    return Result::error(
                        receipt::CODE_FAILED,
                        format!(
                            "shell: the idempotency receipt could not be claimed ({err}); nothing ran."
                        ),
                    );
                }
            }
        }

        let cancelled = self
            .cancelled
            .clone()
            .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        let (executed, run_error) = match &self.runner {
            Some(runner) => match runner.run(exec_command) {
                Ok(result) => (result, None),
                Err(err) => (empty_exec_result(), Some(err)),
            },
            None => match Pipe.run_with_cancel(exec_command, &cancelled) {
                Ok(result) => (result, None),
                Err(err) => (empty_exec_result(), Some(err)),
            },
        };

        let mut meta = vec![
            ("exitCode", json!(executed.exit_code)),
            ("timeoutMs", json!(timeout_ms)),
            ("durationMs", json!(executed.duration.as_millis() as i64)),
            ("stdoutBytes", json!(executed.stdout.len() as i64)),
            ("stderrBytes", json!(executed.stderr.len() as i64)),
        ];
        if escalated {
            meta.push(("escalated", json!(true)));
            meta.push(("sandbox", json!("none")));
        } else if let Some(remote) = &self.remote {
            meta.push(("sandbox", json!("ssh")));
            meta.push(("remoteTarget", json!(remote.target())));
            meta.push(("remoteWorkspace", json!(remote.workspace())));
            if let Some(sandbox) = remote.sandbox() {
                meta.push(("remoteSandbox", json!(sandbox.name())));
                meta.push(("remoteSandboxFilesystem", json!(sandbox.is_available())));
                meta.push(("remoteSandboxProcessTree", json!(sandbox.is_available())));
                if let Some(reason) = sandbox.reason() {
                    meta.push(("remoteSandboxReason", json!(reason)));
                }
            }
        } else if let Some(sandbox) = &self.sandbox {
            meta.push(("sandbox", json!(sandbox.name())));
        }
        if !args.description.is_empty() {
            meta.push(("description", json!(args.description)));
        }
        if clamped {
            meta.push(("timeoutRequestedMs", json!(requested_ms)));
            meta.push(("timeoutClamped", json!(true)));
        }
        if budget_clamped {
            meta.push(("timeoutBudgetMs", json!(timeout_ms)));
        }
        if executed.truncated {
            meta.push(("captureTruncated", json!(true)));
        }
        let mut notes = Vec::new();
        if escalated {
            notes.push(
                "[escalated] this command ran without the sandbox by operator approval; it used the operator's own privileges."
                    .to_string(),
            );
        }
        if let Some(remote) = &self.remote {
            notes.push(format!(
                "[ssh] this command ran on {} at {}.",
                remote.target(),
                remote.workspace()
            ));
        }
        let line_break_note = shell_line_break_warning(&command);
        if !line_break_note.is_empty() {
            notes.push(line_break_note);
            meta.push(("lineBreakTruncated", json!(true)));
        }
        let note = notes.join("\n");
        let meta = meta_of(meta);

        let mut result = match run_error {
            None => {
                let header = with_note(
                    &note,
                    &success_header(&executed, clamped, requested_ms, timeout_ms),
                );
                let (output, cut) = truncate(
                    &compose(&header, &executed.stdout, &executed.stderr),
                    limits,
                );
                Result {
                    output,
                    truncated: cut || executed.truncated,
                    is_error: false,
                    code: String::new(),
                    meta,
                    parts: Vec::new(),
                }
            }
            Some(err) => {
                let message = err.message();
                let (code, header) = if cancelled.load(Ordering::Relaxed) {
                    (
                        CODE_CANCELLED,
                        format!(
                            "[cancelled] the command was stopped after {} ms; it and every process it started were killed",
                            executed.duration.as_millis()
                        ),
                    )
                } else if message.starts_with(ERR_TIMEOUT) {
                    (
                        CODE_TIMEOUT,
                        format!(
                            "[timeout] the command was stopped after {} ms (timeout_ms={})\n[hint] if it was still doing useful work, raise timeout_ms (maximum {}) or run it in the background",
                            executed.duration.as_millis(),
                            timeout_ms,
                            MAX_TIMEOUT_MS
                        ),
                    )
                } else if message.starts_with(ERR_SANDBOX) {
                    (
                        SHELL_CODE_SANDBOX,
                        format!("[sandbox] the command was not run: {message}\n[hint] the sandbox enforcer refused this process, so nothing executed. Fix the enforcer or the command. If the command genuinely needs a path or network outside the workspace, retry once with \"escalate\": true; that asks the operator, and if approved this one command runs without the sandbox. Do not retry expecting a different result without either change."),
                    )
                } else {
                    (
                        SHELL_CODE_EXEC_FAILED,
                        format!("[error] the command could not be run: {message}"),
                    )
                };
                let header = with_note(&note, &header);
                let (output, cut) = truncate(
                    &compose(&header, &executed.stdout, &executed.stderr),
                    limits,
                );
                Result {
                    output,
                    truncated: cut || executed.truncated,
                    is_error: true,
                    code: code.to_string(),
                    meta,
                    parts: Vec::new(),
                }
            }
        };

        if let Some(claim) = claim {
            if let Err(err) = claim.finish(&result) {
                result.output = format!(
                    "{}\n\n[idempotency] the command finished, but its receipt could not be recorded: {err}. Do not retry this key: the effect may have happened and the receipt cannot prove it. Inspect the workspace and use a new key only if you intend to run the command again.",
                    result.output
                );
                result.is_error = true;
                result.code = receipt::CODE_FAILED.to_string();
                result
                    .meta
                    .insert("idempotencyReceiptFailed".into(), json!(true));
            } else {
                result.meta.insert("idempotentReplay".into(), json!(false));
            }
        }
        result
    }
}

fn meta_of<'a>(entries: impl IntoIterator<Item = (&'a str, Value)>) -> crate::contract::Meta {
    let mut meta = crate::contract::Meta::new();
    for (key, value) in entries {
        meta.insert(key.to_string(), value);
    }
    meta
}

fn empty_exec_result() -> ExecResult {
    ExecResult {
        exit_code: -1,
        stdout: Vec::new(),
        stderr: Vec::new(),
        duration: Duration::ZERO,
        truncated: false,
        cancelled: false,
    }
}

fn shell_timeout(ms: i64) -> (i64, i64, bool) {
    if ms <= 0 {
        (DEFAULT_TIMEOUT_MS, 0, false)
    } else if ms > MAX_TIMEOUT_MS {
        (MAX_TIMEOUT_MS, ms, true)
    } else {
        (ms, ms, false)
    }
}

/// Returns the executable, argv, and (on Windows only) the raw command line.
///
/// Public because the terminal runs the same line the shell tool would: two
/// parsers for one command line is how a panel and an agent end up disagreeing
/// about what was typed.
pub fn shell_invocation(command: &str) -> (String, Vec<String>, Option<String>) {
    if cfg!(windows) {
        let shell = std::env::var("COMSPEC").unwrap_or_default();
        let shell = if shell.is_empty() {
            "cmd.exe".to_string()
        } else {
            shell
        };
        (shell, Vec::new(), Some(shell_cmd_line(command)))
    } else {
        (
            "/bin/sh".to_string(),
            vec!["-c".to_string(), command.to_string()],
            None,
        )
    }
}

/// Compose the raw line cmd.exe receives. Quotes are not backslash-escaped.
fn shell_cmd_line(command: &str) -> String {
    if command.starts_with('"') {
        format!("/c \"{command}\"")
    } else {
        format!("/c {command}")
    }
}

fn shell_line_break_warning(command: &str) -> String {
    if !cfg!(windows) {
        return String::new();
    }
    let trimmed = command.trim_end_matches([' ', '\t', '\r', '\n']);
    if !trimmed.contains(['\r', '\n']) {
        return String::new();
    }
    "[note] cmd.exe ends a command line at the first line break, so only the first line of this command ran. Join the steps with && (or &) to run them as one line, or make separate calls, or put the lines in a .cmd file and run that file.".to_string()
}

fn with_note(note: &str, header: &str) -> String {
    if note.is_empty() {
        header.to_string()
    } else {
        format!("{note}\n{header}")
    }
}

fn success_header(
    result: &ExecResult,
    clamped: bool,
    requested_ms: i64,
    timeout_ms: i64,
) -> String {
    let mut lines = Vec::new();
    if clamped {
        lines.push(format!(
            "[note] timeout_ms {requested_ms} is above the {MAX_TIMEOUT_MS} ms maximum; using {timeout_ms} ms"
        ));
    }
    if result.truncated {
        lines.push(format!(
            "[note] the command wrote more than the {} MiB capture cap on a stream; what follows is a prefix",
            agent_evolution_exec::DEFAULT_MAX_OUTPUT_BYTES >> 20
        ));
    }
    lines.push(format!("[exit code {}]", result.exit_code));
    lines.join("\n")
}

fn compose(header: &str, stdout: &[u8], stderr: &[u8]) -> String {
    let mut out = header.to_string();
    let stdout = agent_evolution_exec::decode_console_text(stdout);
    let stdout = stdout.trim_end_matches('\n');
    if !stdout.is_empty() {
        out.push_str("\n\n");
        out.push_str(stdout);
    }
    let stderr = agent_evolution_exec::decode_console_text(stderr);
    let stderr = stderr.trim_end_matches('\n');
    if !stderr.is_empty() {
        out.push_str("\n\n");
        out.push_str(STDERR_MARKER);
        out.push('\n');
        out.push_str(stderr);
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeRunner {
        result: Mutex<Option<agent_evolution_core::Result<ExecResult>>>,
        calls: AtomicBool,
        saw_sandbox: AtomicBool,
        last_path: Mutex<String>,
        last_args: Mutex<Vec<String>>,
    }

    impl Runner for FakeRunner {
        fn run(&self, command: Command) -> agent_evolution_core::Result<ExecResult> {
            self.calls.store(true, Ordering::SeqCst);
            self.saw_sandbox
                .store(command.sandbox.is_some(), Ordering::SeqCst);
            *self.last_path.lock().expect("path lock") = command.path.clone();
            *self.last_args.lock().expect("args lock") = command.args.clone();
            self.result
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .take()
                .unwrap_or_else(|| Ok(empty_exec_result()))
        }
    }

    struct FakeSandbox;

    impl Sandbox for FakeSandbox {
        fn name(&self) -> &str {
            "fake"
        }

        fn apply(&self, _command: &mut std::process::Command) -> agent_evolution_core::Result<()> {
            Ok(())
        }
    }

    fn call(command: &str) -> Call {
        Call {
            id: "c1".into(),
            name: "shell".into(),
            args: json!({ "command": command }),
            workspace: std::path::PathBuf::from(".").to_string_lossy().into_owned(),
            approved_escalation: false,
            deadline: None,
        }
    }

    #[test]
    fn an_escalation_without_approval_never_reaches_exec() {
        let runner = Arc::new(FakeRunner::default());
        let tool = ShellTool::new(Limits::default()).with_runner(runner.clone());
        let mut escalated = call("Get-Content C:\\Windows\\win.ini");
        escalated.args = json!({
            "command": "Get-Content C:\\Windows\\win.ini",
            "escalate": true
        });
        let result = tool.call(escalated);
        assert_eq!(result.code, SHELL_CODE_ESCALATION);
        assert!(result.is_error);
        assert!(!runner.calls.load(Ordering::SeqCst));
    }

    #[test]
    fn an_approved_escalation_removes_the_sandbox_for_this_call_only() {
        let runner = Arc::new(FakeRunner::default());
        let tool = ShellTool::new(Limits::default())
            .with_runner(runner.clone())
            .with_sandbox(Arc::new(FakeSandbox));
        let mut escalated = call("Get-Content C:\\Windows\\win.ini");
        escalated.args = json!({
            "command": "Get-Content C:\\Windows\\win.ini",
            "escalate": true
        });
        escalated.approved_escalation = true;
        let result = tool.call(escalated);
        assert!(result.is_ok(), "{}", result.output);
        assert!(!runner.saw_sandbox.load(Ordering::SeqCst));
        assert_eq!(result.meta.get("escalated"), Some(&json!(true)));
        assert_eq!(result.meta.get("sandbox"), Some(&json!("none")));
        assert!(result.output.contains("[escalated]"), "{}", result.output);

        // A normal call from the same tool still carries the sandbox.
        let result = tool.call(call("go test ./..."));
        assert!(result.is_ok(), "{}", result.output);
        assert!(runner.saw_sandbox.load(Ordering::SeqCst));
        assert_eq!(result.meta.get("escalated"), None);
    }

    #[test]
    fn a_keyed_command_replays_its_receipt_instead_of_running_twice() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-shell-replay-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos()
        ));
        let runner = Arc::new(FakeRunner {
            result: Mutex::new(Some(Ok(ExecResult {
                exit_code: 0,
                stdout: b"built\n".to_vec(),
                stderr: Vec::new(),
                duration: Duration::from_millis(3),
                truncated: false,
                cancelled: false,
            }))),
            ..FakeRunner::default()
        });
        let tool = ShellTool::new(Limits::default())
            .with_runner(runner.clone())
            .with_receipts(dir.join("shell"), "test-session");

        let mut first = call("go build ./...");
        first.args = json!({"command":"go build ./...","idempotencyKey":"build-1"});
        let result = tool.call(first);
        assert!(result.is_ok(), "{}", result.output);
        assert_eq!(result.meta.get("idempotentReplay"), Some(&json!(false)));
        assert!(runner.calls.load(Ordering::SeqCst));

        runner.calls.store(false, Ordering::SeqCst);
        let mut second = call("go build ./...");
        second.args = json!({"command":"go build ./...","idempotencyKey":"build-1"});
        let replay = tool.call(second);
        assert!(replay.is_ok(), "{}", replay.output);
        assert_eq!(replay.meta.get("idempotentReplay"), Some(&json!(true)));
        assert!(replay.output.contains("built"));
        assert!(
            !runner.calls.load(Ordering::SeqCst),
            "a replay must not start the process again"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_started_receipt_refuses_to_run_again() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-shell-ambiguous-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos()
        ));
        let receipts = crate::receipt::Receipts::for_session(dir.join("shell"), "test-session");
        let claim = match receipts
            .begin(".", "deploy-1", "local:none:120000:false", "go build ./...")
            .expect("begin")
        {
            crate::receipt::Lookup::Fresh(claim) => claim,
            _ => panic!("fresh claim"),
        };
        // Dropping without finishing is what a crash leaves behind.
        drop(claim);

        let runner = Arc::new(FakeRunner::default());
        let tool = ShellTool::new(Limits::default())
            .with_runner(runner.clone())
            .with_receipts(dir.join("shell"), "test-session");
        let mut retry = call("go build ./...");
        retry.args = json!({"command":"go build ./...","idempotencyKey":"deploy-1"});
        let result = tool.call(retry);
        assert_eq!(result.code, crate::receipt::CODE_AMBIGUOUS);
        assert!(result.is_error);
        assert!(!runner.calls.load(Ordering::SeqCst));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_key_reused_for_another_command_is_a_conflict() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-shell-conflict-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos()
        ));
        let runner = Arc::new(FakeRunner::default());
        let tool = ShellTool::new(Limits::default())
            .with_runner(runner.clone())
            .with_receipts(dir.join("shell"), "test-session");
        let mut first = call("first");
        first.args = json!({"command":"first","idempotencyKey":"once"});
        assert!(tool.call(first).is_ok());

        runner.calls.store(false, Ordering::SeqCst);
        let mut second = call("second");
        second.args = json!({"command":"second","idempotencyKey":"once"});
        let result = tool.call(second);
        assert_eq!(result.code, crate::receipt::CODE_CONFLICT);
        assert!(result.is_error);
        assert!(!runner.calls.load(Ordering::SeqCst));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_key_without_a_receipt_store_is_refused_before_exec() {
        let runner = Arc::new(FakeRunner::default());
        let tool = ShellTool::new(Limits::default()).with_runner(runner.clone());
        let mut keyed = call("go build ./...");
        keyed.args = json!({"command":"go build ./...","idempotencyKey":"build-1"});
        let result = tool.call(keyed);
        assert_eq!(result.code, crate::receipt::CODE_UNAVAILABLE);
        assert!(!runner.calls.load(Ordering::SeqCst));
    }

    #[test]
    fn the_key_is_advertised_only_when_receipts_exist() {
        let plain = ShellTool::new(Limits::default());
        assert!(plain.spec().schema["properties"]
            .get("idempotencyKey")
            .is_none());
        let keyed = ShellTool::new(Limits::default())
            .with_receipts(std::path::PathBuf::from("r"), "test-session");
        assert!(keyed.spec().schema["properties"]
            .get("idempotencyKey")
            .is_some());
    }

    #[test]
    fn non_zero_exit_is_data() {
        let runner = Arc::new(FakeRunner {
            result: Mutex::new(Some(Ok(ExecResult {
                exit_code: 7,
                stdout: b"doing work\n".to_vec(),
                stderr: Vec::new(),
                duration: Duration::from_millis(12),
                truncated: false,
                cancelled: false,
            }))),
            calls: AtomicBool::new(false),
            saw_sandbox: AtomicBool::new(false),
            ..FakeRunner::default()
        });
        let tool = ShellTool::new(Limits::default()).with_runner(runner.clone());
        let result = tool.call(call("go test ./..."));
        assert!(result.is_ok());
        assert_eq!(result.code, "");
        assert_eq!(result.meta.get("exitCode"), Some(&json!(7)));
        assert!(result.output.contains("[exit code 7]"));
        assert!(result.output.contains("doing work"));
        assert!(runner.calls.load(Ordering::SeqCst));
    }

    #[test]
    fn dangerous_command_never_reaches_exec() {
        let runner = Arc::new(FakeRunner::default());
        let tool = ShellTool::new(Limits::default()).with_runner(runner.clone());
        let result = tool.call(call("rm -rf /"));
        assert_eq!(result.code, SHELL_CODE_BLOCKED);
        assert!(result.is_error);
        assert_eq!(
            result.meta.get("blocked"),
            Some(&json!("recursively deletes a root or home directory"))
        );
        assert!(!runner.calls.load(Ordering::SeqCst));
    }

    #[test]
    fn empty_command_is_rejected_before_exec() {
        let runner = Arc::new(FakeRunner::default());
        let tool = ShellTool::new(Limits::default()).with_runner(runner.clone());
        let result = tool.call(call("   "));
        assert_eq!(result.code, SHELL_CODE_EMPTY_COMMAND);
        assert!(!runner.calls.load(Ordering::SeqCst));
    }

    #[cfg(windows)]
    #[test]
    fn windows_cmd_line_keeps_quotes_verbatim() {
        assert_eq!(shell_cmd_line("echo \"a b\""), "/c echo \"a b\"");
        assert_eq!(
            shell_cmd_line("\"C:\\Program Files\\Go\\bin\\go.exe\" env \"GOROOT\""),
            "/c \"\"C:\\Program Files\\Go\\bin\\go.exe\" env \"GOROOT\"\""
        );
    }
    /// An outer budget (a caller with a turn deadline) is a ceiling over what the
    /// model asked for. Checked through `timeoutMs`, which is what actually goes
    /// into the process command, so this is the number that matters.
    #[test]
    fn an_outer_deadline_caps_the_timeout_the_command_gets() {
        let runner = Arc::new(FakeRunner::default());
        let tool = ShellTool::new(Limits::default()).with_runner(runner);
        let mut bounded = call("go test ./...");
        bounded.args = json!({"command": "go test ./...", "timeout_ms": 60000});
        bounded.deadline = Some(std::time::Instant::now() + Duration::from_millis(50));
        let result = tool.call(bounded);
        let effective = result
            .meta
            .get("timeoutMs")
            .and_then(|value| value.as_i64())
            .expect("timeoutMs");
        assert!(
            (1..=50).contains(&effective),
            "the outer budget must win, got {effective}"
        );
        assert_eq!(
            result.meta.get("timeoutBudgetMs"),
            Some(&json!(effective)),
            "the log should say the budget, not the request, is what capped it"
        );
    }

    /// Without an outer deadline nothing changes: the model still decides.
    #[test]
    fn without_a_deadline_the_model_timeout_is_untouched() {
        let runner = Arc::new(FakeRunner::default());
        let tool = ShellTool::new(Limits::default()).with_runner(runner);
        let mut plain = call("go test ./...");
        plain.args = json!({"command": "go test ./...", "timeout_ms": 45000});
        let result = tool.call(plain);
        assert_eq!(result.meta.get("timeoutMs"), Some(&json!(45000)));
        assert!(result.meta.get("timeoutBudgetMs").is_none());
    }

    #[test]
    fn a_remote_shell_builds_ssh_and_says_so_in_meta() {
        let runner = Arc::new(FakeRunner::default());
        let remote = RemoteShell::new("deploy@example.com", "/srv/repo").expect("remote");
        let tool = ShellTool::new(Limits::default())
            .with_runner(runner.clone())
            .with_remote(remote);
        let result = tool.call(call("printf hello"));
        assert!(result.is_ok(), "{}", result.output);
        assert_eq!(&*runner.last_path.lock().expect("path"), "ssh");
        let args = runner.last_args.lock().expect("args").clone();
        assert!(args.iter().any(|arg| arg == "deploy@example.com"));
        let last = args.last().expect("remote command");
        assert!(
            last.contains("cd '/srv/repo' && exec /bin/sh -lc"),
            "{last}"
        );
        assert_eq!(result.meta.get("sandbox"), Some(&json!("ssh")));
        assert_eq!(
            result.meta.get("remoteWorkspace"),
            Some(&json!("/srv/repo"))
        );
        assert!(result.output.contains("[ssh]"), "{}", result.output);
    }

    #[test]
    fn a_remote_call_does_not_attach_the_local_sandbox() {
        let runner = Arc::new(FakeRunner::default());
        let remote = RemoteShell::new("deploy@example.com", "/srv/repo").expect("remote");
        let tool = ShellTool::new(Limits::default())
            .with_runner(runner.clone())
            .with_sandbox(Arc::new(FakeSandbox))
            .with_remote(remote);
        let result = tool.call(call("printf hello"));
        assert!(result.is_ok(), "{}", result.output);
        assert!(
            !runner.saw_sandbox.load(Ordering::SeqCst),
            "the enforcer would constrain only the local ssh client"
        );
        assert_eq!(result.meta.get("sandbox"), Some(&json!("ssh")));
    }

    #[test]
    fn a_remote_sandbox_is_named_in_meta_after_it_is_installed() {
        let runner = Arc::new(FakeRunner::default());
        let remote = RemoteShell::new("deploy@example.com", "/srv/repo")
            .expect("remote")
            .with_sandbox(RemoteSandbox::Bubblewrap {
                workspace: "/srv/repo".into(),
                home: "/srv/repo/.agent-evolution/sandbox-home".into(),
            });
        let tool = ShellTool::new(Limits::default())
            .with_runner(runner)
            .with_remote(remote);
        let result = tool.call(call("true"));
        assert!(result.is_ok(), "{}", result.output);
        assert_eq!(result.meta.get("remoteSandbox"), Some(&json!("bubblewrap")));
        assert_eq!(
            result.meta.get("remoteSandboxFilesystem"),
            Some(&json!(true))
        );
        assert_eq!(
            result.meta.get("remoteSandboxProcessTree"),
            Some(&json!(true))
        );
    }

    #[test]
    fn an_unavailable_remote_sandbox_refuses_before_spawning() {
        let runner = Arc::new(FakeRunner::default());
        let remote = RemoteShell::new("deploy@example.com", "/srv/repo")
            .expect("remote")
            .with_sandbox(RemoteSandbox::Unavailable {
                reason: "bubblewrap is not installed".into(),
            });
        let tool = ShellTool::new(Limits::default())
            .with_runner(runner.clone())
            .with_remote(remote);
        let result = tool.call(call("true"));
        assert!(result.is_error, "{}", result.output);
        assert_eq!(result.code, "remote_sandbox_unavailable");
        assert!(result.output.contains("bubblewrap is not installed"));
        assert!(runner.last_args.lock().expect("args").is_empty());
    }

    #[test]
    fn escalation_has_no_meaning_on_a_remote_shell() {
        let runner = Arc::new(FakeRunner::default());
        let remote = RemoteShell::new("deploy@example.com", "/srv/repo").expect("remote");
        let tool = ShellTool::new(Limits::default())
            .with_runner(runner.clone())
            .with_remote(remote);
        let mut escalated = call("id");
        escalated.args = json!({"command": "id", "escalate": true});
        escalated.approved_escalation = true;
        let result = tool.call(escalated);
        assert_eq!(result.code, ERR_REMOTE_ESCALATION);
        assert!(result.is_error);
        assert!(!runner.calls.load(Ordering::SeqCst));
    }
}
