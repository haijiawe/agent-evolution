//! `verify`: run the repository's declared test/lint/build commands.
//!
//! `environment` tells the model what the repository says its checks are;
//! `verify` is the other half of that loop and actually runs them. It is a
//! separate tool on purpose: a model that has to remember to call `shell` after
//! every edit does not have a verification loop, it has a habit.
//!
//! The commands still go through [`ShellTool`], so the sandbox, timeout,
//! dangerous-command check and output cap are the same ones a manual `shell`
//! call gets. The difference is that `verify` knows which commands are relevant
//! and reports a compact pass/fail table instead of making the model parse three
//! unrelated command outputs.

use std::sync::Arc;

use hearth_exec::{Runner, Sandbox};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::builtin::environment::{
    load_remote_environment, EnvironmentLoad, EnvironmentManifest, VerifyCommands,
};
use crate::builtin::remote_fs::RemoteFs;
use crate::builtin::shell::ShellTool;
use crate::contract::{decode_args, Call, Result, ERR_BAD_ARGS};
use crate::remote::RemoteShell;
use crate::truncate::{truncate, Limits};
use crate::Tool;

pub const VERIFY_FAILED: &str = "verify_failed";
pub const VERIFY_UNAVAILABLE: &str = "verify_unavailable";

#[derive(Debug, Deserialize)]
struct VerifyArgs {
    /// `all` (default), `test`, `lint` or `build`.
    #[serde(default)]
    only: String,
    /// Per-command timeout. Zero uses the shell tool's default.
    #[serde(default, rename = "timeout_ms")]
    timeout_ms: i64,
}

/// A tool that executes the manifest's declared checks.
pub struct VerifyTool {
    limits: Limits,
    runner: Option<Arc<dyn Runner + Send + Sync>>,
    sandbox: Option<Arc<dyn Sandbox>>,
    remote: Option<RemoteShell>,
    remote_fs: Option<RemoteFs>,
}

impl VerifyTool {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            runner: None,
            sandbox: None,
            remote: None,
            remote_fs: None,
        }
    }

    pub fn with_runner(mut self, runner: Arc<dyn Runner + Send + Sync>) -> Self {
        self.runner = Some(runner);
        self
    }

    pub fn with_sandbox(mut self, sandbox: Arc<dyn Sandbox>) -> Self {
        self.sandbox = Some(sandbox);
        self
    }

    pub fn with_remote(mut self, remote: RemoteShell) -> Self {
        self.remote = Some(remote);
        self
    }

    /// Read the manifest from the same SSH workspace the commands run in.
    /// Without this, a remote session would look for a local manifest and
    /// report a false "not declared".
    pub fn with_remote_fs(mut self, fs: RemoteFs) -> Self {
        self.remote_fs = Some(fs);
        self
    }

    fn shell(&self) -> ShellTool {
        let mut shell = ShellTool::new(self.limits);
        if let Some(runner) = &self.runner {
            shell = shell.with_runner(Arc::clone(runner));
        }
        if let Some(sandbox) = &self.sandbox {
            shell = shell.with_sandbox(Arc::clone(sandbox));
        }
        if let Some(remote) = &self.remote {
            shell = shell.with_remote(remote.clone());
        }
        shell
    }
}

impl Tool for VerifyTool {
    fn spec(&self) -> hearth_llm::ToolSpec {
        hearth_llm::ToolSpec {
            name: "verify".into(),
            description: "Run the declared checks in .hearth/environment.json (test, lint, build). Use after editing instead of guessing commands. Missing declarations report unavailable, never a pass.".into(),
            schema: json!({
                "type":"object",
                "properties":{
                    "only":{
                        "type":"string",
                        "enum":["all","test","lint","build"],
                        "description":"Which declared group to run. Defaults to all."
                    },
                    "timeout_ms":{
                        "type":"integer",
                        "description":"Per-command timeout in milliseconds; 0 uses the shell default."
                    }
                },
                "additionalProperties":false
            }),
        }
    }

    fn call(&self, call: Call) -> Result {
        let args: VerifyArgs = match decode_args(&call) {
            Ok(args) => args,
            Err(fail) => return fail,
        };
        let only = args.only.trim().to_ascii_lowercase();
        if !only.is_empty() && !matches!(only.as_str(), "all" | "test" | "lint" | "build") {
            return Result::error(
                ERR_BAD_ARGS,
                format!("verify: unknown only={only:?}; want all, test, lint or build"),
            );
        }
        let load = match &self.remote_fs {
            Some(fs) => load_remote_environment(fs),
            None => EnvironmentManifest::load(&call.workspace),
        };
        let manifest = match load {
            Ok(EnvironmentLoad::Present(manifest)) => manifest,
            Ok(EnvironmentLoad::Missing) => {
                return Result::ok(
                    "verify: no .hearth/environment.json; this repository declares no test, lint or build commands. Inspect it before guessing.",
                )
                .with_meta("present", json!(false))
                .with_meta("verified", json!(false))
            }
            Err(error) => {
                return Result::error(
                    error.code(),
                    format!("verify: cannot read the environment declaration: {error}"),
                )
            }
        };

        let groups = select_groups(&manifest.verify, &only);
        let mut rows = Vec::new();
        let mut failed = 0usize;
        let mut ran = 0usize;
        let shell = self.shell();
        for (group, commands) in groups {
            if commands.is_empty() {
                rows.push(json!({"group": group, "command": null, "status": "not_declared"}));
                continue;
            }
            for command in commands {
                ran += 1;
                let mut child = Call::new(
                    format!("{}-{}", call.id, ran),
                    "shell",
                    json!({"command": command, "timeout_ms": args.timeout_ms}),
                    call.workspace.clone(),
                );
                child.deadline = call.deadline;
                let result = shell.call(child);
                let exit = result
                    .meta
                    .get("exitCode")
                    .and_then(Value::as_i64)
                    .unwrap_or(if result.is_error { -1 } else { 0 });
                let ok = !result.is_error && exit == 0;
                if !ok {
                    failed += 1;
                }
                rows.push(json!({
                    "group": group,
                    "command": command,
                    "status": if ok { "ok" } else { "failed" },
                    "exitCode": exit,
                    "code": result.code,
                    "output": result.output,
                }));
            }
        }

        let mut text = format!("verify: {ran} command(s), {} failed\n", failed);
        for row in &rows {
            let group = row.get("group").and_then(Value::as_str).unwrap_or("?");
            let command = row
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("(none)");
            let status = row.get("status").and_then(Value::as_str).unwrap_or("?");
            text.push_str(&format!("\n[{group}] {status}: {command}\n"));
            if let Some(output) = row.get("output").and_then(Value::as_str) {
                text.push_str(output);
                if !text.ends_with('\n') {
                    text.push('\n');
                }
            }
        }
        if ran == 0 {
            text.push_str("\nNo commands were declared for the requested group(s).\n");
        }
        let (text, cut) = truncate(&text, self.limits);
        let mut out = if ran == 0 {
            Result::error(
                VERIFY_UNAVAILABLE,
                "verify: no commands were declared for the requested group(s); this is not a pass",
            )
        } else if failed == 0 {
            Result::ok(text.clone())
        } else {
            Result::error(
                VERIFY_FAILED,
                format!(
                    "verify: {} of {ran} command(s) failed; see the command table",
                    failed
                ),
            )
        };
        // On failure, and when nothing was declared, the table is the useful
        // part, not the one-line error. Keep it in `output` so the model can
        // see which group was empty or act on the first failure.
        if failed > 0 || ran == 0 {
            out.output = text;
        }
        out.truncated = cut;
        out.meta.insert("present".into(), json!(true));
        out.meta
            .insert("verified".into(), json!(failed == 0 && ran > 0));
        out.meta.insert("ran".into(), json!(ran));
        out.meta.insert("failed".into(), json!(failed));
        out.meta.insert("results".into(), Value::Array(rows));
        if let Some(remote) = &self.remote {
            out.meta
                .insert("remoteTarget".into(), json!(remote.target()));
            out.meta
                .insert("remoteWorkspace".into(), json!(remote.workspace()));
        }
        out
    }
}

fn select_groups<'a>(verify: &'a VerifyCommands, only: &str) -> Vec<(&'static str, &'a [String])> {
    let all = [
        ("test", verify.test.as_slice()),
        ("lint", verify.lint.as_slice()),
        ("build", verify.build.as_slice()),
    ];
    if only.is_empty() || only == "all" {
        return all.to_vec();
    }
    all.into_iter()
        .filter(|(group, _)| *group == only)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::environment::VerifyCommands;
    use crate::contract::Call;

    #[test]
    fn select_groups_honours_the_requested_group() {
        let verify = VerifyCommands {
            test: vec!["cargo test".into()],
            lint: vec!["cargo clippy".into()],
            build: vec!["cargo build".into()],
        };
        let groups = select_groups(&verify, "lint");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].0, "lint");
        assert_eq!(select_groups(&verify, "all").len(), 3);
    }

    #[test]
    fn missing_manifest_is_unavailable_not_a_pass() {
        let tool = VerifyTool::new(Limits::default());
        let result = tool.call(Call::new(
            "c",
            "verify",
            json!({}),
            std::env::temp_dir().to_string_lossy().into_owned(),
        ));
        assert!(!result.is_error);
        assert_eq!(result.meta.get("verified"), Some(&json!(false)));
        assert_eq!(result.meta.get("present"), Some(&json!(false)));
    }

    #[test]
    fn remote_verify_reads_the_remote_manifest_not_a_local_one() {
        use std::collections::VecDeque;
        use std::sync::Mutex;

        use hearth_exec::{Command as ExecCommand, Result as ExecResult, Runner};

        struct ScriptedRunner {
            bodies: Mutex<VecDeque<Vec<u8>>>,
        }
        impl Runner for ScriptedRunner {
            fn run(&self, command: ExecCommand) -> hearth_core::Result<ExecResult> {
                let joined = command.args.join(" ");
                let start = joined
                    .find("__HEARTH_FS_")
                    .expect("script carries a marker");
                let tail = &joined[start..];
                let end = tail
                    .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                    .unwrap_or(tail.len());
                let marker = tail[..end].to_string();
                let body = self
                    .bodies
                    .lock()
                    .expect("body queue")
                    .pop_front()
                    .expect("one reply per remote call");
                let mut stdout = marker.into_bytes();
                stdout.push(b'\n');
                stdout.extend(body);
                Ok(ExecResult {
                    exit_code: 0,
                    stdout,
                    stderr: Vec::new(),
                    duration: std::time::Duration::ZERO,
                    truncated: false,
                    cancelled: false,
                })
            }
        }

        let manifest = r#"{"version":1,"notes":"remote only"}"#;
        let stat = format!("file\t{}\n", manifest.len()).into_bytes();
        let mut read = format!("{}\n", manifest.len()).into_bytes();
        read.extend_from_slice(manifest.as_bytes());
        let runner = Arc::new(ScriptedRunner {
            bodies: Mutex::new(VecDeque::from(vec![stat, read])),
        });
        let shell = RemoteShell::new("host", "/srv/repo").expect("shell");
        let fs = RemoteFs::new(shell.clone()).with_runner(runner);
        let tool = VerifyTool::new(Limits::default())
            .with_remote(shell)
            .with_remote_fs(fs);
        let result = tool.call(Call::new("c", "verify", json!({}), "."));
        assert_eq!(result.meta.get("present"), Some(&json!(true)));
        assert_eq!(result.meta.get("ran"), Some(&json!(0)));
        assert_eq!(result.meta.get("remoteTarget"), Some(&json!("host")));
        assert!(
            result.output.contains("No commands were declared"),
            "{}",
            result.output
        );
    }
}
