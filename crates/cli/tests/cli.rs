//! CLI surface tests: no process spawning, because `run` takes its streams.
//! Env-mutating tests share one lock; the config path is the only global state
//! doctor reads, and leaking a test's `HEARTH_HOME` into another would make the
//! suite lie about what it exercised.

use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hearth_cli::{reorder_flags, run, USAGE};

const EXPECTED_USAGE: &str = "hearth — an agent harness\n\nusage:\n  hearth --version              print version (fast path, no config)\n  hearth chat [flags] [prompt]  run one turn and stream the answer to stdout\n  hearth \"<prompt>\"             shorthand for hearth chat\n  hearth web [flags]            serve the browser UI on loopback\n  hearth session <command>      operate on a session log without running a turn\n  hearth trace <sessionId>      summarize one session log for debugging\n  hearth eval [flags]           run the deterministic agent-loop eval\n  hearth verify [flags]         run the repository's declared verify commands\n  hearth pr [flags]             render a PR draft from a session log\n  hearth import <old-dir>       import a session tree from the old harness\n  hearth index [flags]          rebuild or query the search index\n  hearth goal <command>         record, inspect or close a goal\n  hearth schedule <command>     record recurring prompts and run the ones due\n  hearth plugin <command>       inspect the installed plugin set\n  hearth expert <command>       list or show the expert roster\n  hearth skill <command>        list or show the skills the model was offered\n  hearth subagent <command>     list, walk, resume, stop, or run a child\n  hearth team <command>         list teams, or run one over a shared board\n  hearth market <command>       install or remove plugin bundles\n  hearth doctor [flags]         check the environment\n  hearth help                   this message\n\ndocs: docs/README.md\n";

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "hearth-cli-test-{}-{tag}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        TempDir { path }
    }

    fn write(&self, name: &str, contents: &str) {
        fs::write(self.path.join(name), contents).expect("write fixture");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct HearthHome {
    old: Option<OsString>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl HearthHome {
    fn set(dir: &TempDir) -> Self {
        let lock = env_lock()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let old = std::env::var_os("HEARTH_HOME");
        std::env::set_var("HEARTH_HOME", &dir.path);
        HearthHome { old, _lock: lock }
    }
}

impl Drop for HearthHome {
    fn drop(&mut self) {
        match &self.old {
            Some(value) => std::env::set_var("HEARTH_HOME", value),
            None => std::env::remove_var("HEARTH_HOME"),
        }
    }
}

struct EnvVars {
    saved: Vec<(String, Option<OsString>)>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl EnvVars {
    fn set(pairs: &[(&str, Option<&str>)]) -> Self {
        let lock = env_lock()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let saved = pairs
            .iter()
            .map(|(name, _)| (name.to_string(), std::env::var_os(name)))
            .collect();
        for (name, value) in pairs {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
        EnvVars { saved, _lock: lock }
    }
}

impl Drop for EnvVars {
    fn drop(&mut self) {
        for (name, value) in &self.saved {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

fn token_env(token: Option<&str>) -> EnvVars {
    EnvVars::set(&[
        ("GITHUB_PAT", token),
        ("GITHUB_TOKEN", None),
        ("GH_TOKEN", None),
        ("HEARTH_CREDENTIALS", None),
    ])
}

struct MockApi {
    url: String,
    request: mpsc::Receiver<String>,
    handle: thread::JoinHandle<()>,
}

impl MockApi {
    fn respond(status: u16, body: &str) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock GitHub");
        let port = listener.local_addr().expect("mock address").port();
        let reason = match status {
            200 => "OK",
            201 => "Created",
            422 => "Unprocessable Entity",
            _ => "Mock",
        };
        let response_body = body.to_string();
        let (tx, request) = mpsc::channel();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept mock request");
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("mock read timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("mock stream clone"));
            let mut head = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("read mock header");
                if line == "\r\n" || line == "\n" {
                    break;
                }
                head.push_str(&line);
            }
            let content_length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let mut body = vec![0u8; content_length];
            reader.read_exact(&mut body).expect("read mock body");
            let request = format!("{head}\r\n{}", String::from_utf8_lossy(&body));
            tx.send(request).expect("send mock request");
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            stream
                .write_all(response.as_bytes())
                .expect("write mock response");
        });
        MockApi {
            url: format!("http://127.0.0.1:{port}"),
            request,
            handle,
        }
    }

    fn request(&self) -> String {
        self.request
            .recv_timeout(Duration::from_secs(5))
            .expect("mock request")
    }

    fn finish(self) {
        self.handle.join().expect("mock server thread");
    }
}

fn git_dir(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("--git-dir")
        .arg(repo)
        .args(args)
        .output()
        .expect("spawn git --git-dir");
    assert!(
        output.status.success(),
        "git --git-dir {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn init_publish_repo(dir: &TempDir, bare: &TempDir) {
    git(&bare.path, &["init", "--bare"]);
    git(&dir.path, &["init"]);
    git(&dir.path, &["config", "user.email", "test@example.com"]);
    git(&dir.path, &["config", "user.name", "Hearth Test"]);
    fs::write(dir.path.join("file.txt"), "before\n").expect("initial file");
    git(&dir.path, &["add", "file.txt"]);
    git(&dir.path, &["commit", "-m", "initial"]);
    git(&dir.path, &["branch", "-M", "main"]);
    let bare_url = bare.path.to_string_lossy().to_string();
    git(&dir.path, &["remote", "add", "origin", &bare_url]);
    git(&dir.path, &["push", "-u", "origin", "main"]);
    git(&dir.path, &["checkout", "-b", "feature"]);
    fs::write(dir.path.join("file.txt"), "after\n").expect("feature file");
    git(&dir.path, &["add", "file.txt"]);
    git(&dir.path, &["commit", "-m", "feature"]);
}

fn run_cli(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = run(&args, &mut stdout, &mut stderr);
    (
        code,
        String::from_utf8(stdout).expect("stdout is UTF-8"),
        String::from_utf8(stderr).expect("stderr is UTF-8"),
    )
}

fn git(cwd: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn init_dirty_repo(dir: &TempDir) {
    git(&dir.path, &["init"]);
    git(&dir.path, &["config", "user.email", "test@example.com"]);
    git(&dir.path, &["config", "user.name", "Hearth Test"]);
    fs::write(dir.path.join("file.txt"), "before\n").expect("initial file");
    git(&dir.path, &["add", "file.txt"]);
    git(&dir.path, &["commit", "-m", "initial"]);
    git(&dir.path, &["branch", "-M", "master"]);
    fs::write(dir.path.join("file.txt"), "after\n").expect("modified file");
    fs::write(dir.path.join("new.txt"), "new\n").expect("untracked file");
}

fn write_session(dir: &TempDir, id: &str, workspace: &Path) -> PathBuf {
    let sessions = dir.path.join("sessions");
    fs::create_dir_all(&sessions).expect("sessions dir");
    let workspace = workspace.to_string_lossy().to_string();
    let rows = vec![
        (
            "session/start",
            0,
            0,
            serde_json::json!({"workspace": workspace, "model": "test-model"}),
        ),
        ("turn/start", 1, 0, serde_json::json!({"number": 1})),
        (
            "user/message",
            1,
            0,
            serde_json::json!({"text": "Add a greeting"}),
        ),
        (
            "assistant/message",
            1,
            1,
            serde_json::json!({"text": "Implemented it."}),
        ),
        (
            "goal/created",
            1,
            1,
            serde_json::json!({"goalId": "g1", "text": "ship the greeting", "maxRounds": 3}),
        ),
        (
            "turn/end",
            1,
            1,
            serde_json::json!({"reason": "completed", "steps": 1}),
        ),
        (
            "session/end",
            0,
            0,
            serde_json::json!({"reason": "completed"}),
        ),
    ];
    let mut text = String::new();
    for (index, (typ, turn, step, payload)) in rows.into_iter().enumerate() {
        let seq = index as u64 + 1;
        let mut event = serde_json::json!({
            "v": 1,
            "seq": seq,
            "id": format!("e{seq}"),
            "ts": seq,
            "session": id,
            "type": typ,
            "payload": payload,
        });
        if turn > 0 {
            event["turn"] = serde_json::json!(turn);
        }
        if step > 0 {
            event["step"] = serde_json::json!(step);
        }
        text.push_str(&event.to_string());
        text.push('\n');
    }
    let path = sessions.join(format!("{id}.jsonl"));
    fs::write(&path, text).expect("session log");
    path
}

#[test]
fn usage_is_byte_equal_to_the_frozen_contract() {
    assert_eq!(USAGE, EXPECTED_USAGE);
}

#[test]
fn ssh_usage_errors_precede_a_missing_model() {
    let dir = TempDir::new("ssh-flags-no-model");
    let _home = HearthHome::set(&dir);

    let (code, _stdout, stderr) = run_cli(&["chat", "--ssh", "deploy@host", "hi"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("--ssh and --ssh-workspace must be given together"),
        "{stderr}"
    );
}

#[test]
fn ssh_flags_that_cannot_be_honored_are_usage_errors() {
    let dir = TempDir::new("ssh-flags");
    let _home = HearthHome::set(&dir);
    dir.write("config.json", r#"{"model":"ssh-test"}"#);

    let (code, _stdout, stderr) = run_cli(&["chat", "--ssh", "deploy@host", "hi"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("--ssh and --ssh-workspace must be given together"),
        "{stderr}"
    );

    let (code, _stdout, stderr) = run_cli(&["chat", "--ssh-port", "2222", "hi"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("--ssh-port requires --ssh"), "{stderr}");

    let (code, _stdout, stderr) = run_cli(&["chat", "--ssh-port", "0", "hi"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("--ssh-port"), "{stderr}");

    let (code, _stdout, stderr) = run_cli(&[
        "chat",
        "--ssh",
        "deploy@host",
        "--ssh-workspace",
        "/srv/repo",
        "hi",
    ]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("full-access"), "{stderr}");
}

#[test]
fn trace_reads_one_log_and_refuses_a_missing_one() {
    let dir = TempDir::new("trace");
    fs::create_dir_all(dir.path.join("sessions")).expect("sessions dir");
    let log = dir.path.join("sessions").join("s1.jsonl");
    fs::write(
        &log,
        [
            r#"{"v":1,"seq":1,"id":"e1","ts":1,"session":"s1","type":"session/start","payload":{"workspace":".","model":"m"}}"#,
            r#"{"v":1,"seq":2,"id":"e2","ts":2,"session":"s1","type":"tool/call","payload":{"callId":"c1","tool":"shell","args":{}}}"#,
            r#"{"v":1,"seq":3,"id":"e3","ts":3,"session":"s1","type":"tool/result","payload":{"callId":"c1","tool":"shell","ok":false,"code":"exit_1"}}"#,
        ]
        .join("\n")
            + "\n",
    )
    .expect("write log");

    let (code, stdout, stderr) = run_cli(&[
        "trace",
        "s1",
        "--json",
        "--data-dir",
        dir.path.to_str().expect("utf8 temp path"),
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("json report");
    assert_eq!(value["session"], "s1");
    assert_eq!(value["summary"]["toolCalls"], 1);
    assert_eq!(value["summary"]["toolErrors"], 1);
    assert_eq!(value["events"].as_array().expect("events").len(), 3);

    let (code, stdout, stderr) = run_cli(&[
        "trace",
        "nope",
        "--data-dir",
        dir.path.to_str().expect("utf8 temp path"),
    ]);
    assert_eq!(code, 1);
    assert!(stdout.is_empty());
    assert!(stderr.contains("no such session log"), "{stderr}");
}

#[test]
fn eval_json_runs_the_scripted_tasks_through_the_real_loop() {
    let (code, stdout, stderr) = run_cli(&["eval", "--json"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("json report");
    assert_eq!(value["passed"], 4);
    assert_eq!(value["total"], 4);
    let tasks = value["tasks"].as_array().expect("task reports");
    assert_eq!(tasks.len(), 4);
    assert_eq!(tasks[0]["task"], "read_one_file");
    assert_eq!(tasks[0]["toolCalls"], 1);
}

#[test]
fn verify_reads_the_manifest_and_dry_run_executes_nothing() {
    let home = TempDir::new("verify-home");
    let _home = HearthHome::set(&home);
    let workspace = TempDir::new("verify-workspace");
    fs::create_dir_all(workspace.path.join(".hearth")).expect("manifest dir");
    fs::write(
        workspace.path.join(".hearth/environment.json"),
        r#"{"version":1,"verify":{"test":["echo test"],"lint":["echo lint"]}}"#,
    )
    .expect("manifest");
    let (code, stdout, stderr) = run_cli(&[
        "verify",
        "--workspace",
        workspace.path.to_str().expect("utf8 path"),
        "--sandbox",
        "full-access",
        "--dry-run",
        "--json",
    ]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("json report");
    assert_eq!(value["total"], 2);
    assert_eq!(value["passed"], 0);
    assert_eq!(value["dryRun"], true);
    assert_eq!(value["commands"][0]["status"], "planned");
    assert_eq!(value["commands"][1]["status"], "planned");
}

#[test]
fn pr_renders_a_read_only_draft_from_a_session_and_a_git_diff() {
    let data = TempDir::new("pr-data");
    let repo = TempDir::new("pr-repo");
    init_dirty_repo(&repo);
    let log = write_session(&data, "pr-session", &repo.path);
    let before = fs::read(&log).expect("read session before");

    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "pr-session",
        "--data-dir",
        data.path.to_str().expect("utf8 data path"),
        "--workspace",
        repo.path.to_str().expect("utf8 workspace"),
        "--diff",
        "--json",
    ]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    assert_eq!(
        fs::read(&log).expect("read session after"),
        before,
        "pr must not repair or rewrite the session log"
    );
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("pr JSON");
    assert_eq!(value["session"]["id"], "pr-session");
    assert_eq!(value["session"]["title"], "Add a greeting");
    assert_eq!(value["session"]["goal"]["text"], "ship the greeting");
    assert_eq!(value["session"]["status"], "ended");
    assert_eq!(value["session"]["turns"], 1);
    assert_eq!(value["git"]["clean"], false);
    assert_eq!(value["git"]["changedFiles"], 2);
    assert!(value["git"]["stat"]
        .as_str()
        .expect("stat")
        .contains("file.txt"));
    assert!(value["git"]["diff"]
        .as_str()
        .expect("diff")
        .contains("-before"));
    assert!(value["verify"].is_null());
    assert!(value["publish"].is_null());
    let markdown = value["markdown"].as_str().expect("markdown");
    assert!(markdown.contains("# Add a greeting"));
    assert!(markdown.contains("## Verification"));
    assert!(markdown.contains("Verification was not run"));
    assert!(!markdown.contains("PASS"));
}

#[test]
fn pr_verify_runs_commands_and_reports_a_pass() {
    let home = TempDir::new("pr-verify-home");
    let _home = HearthHome::set(&home);
    let data = TempDir::new("pr-verify-data");
    let repo = TempDir::new("pr-verify-repo");
    init_dirty_repo(&repo);
    fs::create_dir_all(repo.path.join(".hearth")).expect("manifest dir");
    fs::write(
        repo.path.join(".hearth/environment.json"),
        r#"{"version":1,"verify":{"test":["echo test-ok"],"lint":["echo lint-ok"]}}"#,
    )
    .expect("manifest");
    write_session(&data, "pr-verify", &repo.path);

    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "pr-verify",
        "--data-dir",
        data.path.to_str().expect("utf8 data path"),
        "--workspace",
        repo.path.to_str().expect("utf8 workspace"),
        "--verify",
        "--sandbox",
        "full-access",
        "--json",
    ]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("pr JSON");
    assert_eq!(value["verify"]["ran"], true);
    assert_eq!(value["verify"]["passed"], 2);
    assert_eq!(value["verify"]["total"], 2);
    assert!(value["markdown"]
        .as_str()
        .expect("markdown")
        .contains("Verification: 2/2 passed"));
}

#[test]
fn pr_verify_exits_one_when_a_command_fails_and_keeps_the_draft() {
    let home = TempDir::new("pr-fail-home");
    let _home = HearthHome::set(&home);
    let data = TempDir::new("pr-fail-data");
    let repo = TempDir::new("pr-fail-repo");
    init_dirty_repo(&repo);
    fs::create_dir_all(repo.path.join(".hearth")).expect("manifest dir");
    fs::write(
        repo.path.join(".hearth/environment.json"),
        r#"{"version":1,"verify":{"test":["echo test-ok"],"lint":["exit 3"]}}"#,
    )
    .expect("manifest");
    write_session(&data, "pr-fail", &repo.path);

    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "pr-fail",
        "--data-dir",
        data.path.to_str().expect("utf8 data path"),
        "--workspace",
        repo.path.to_str().expect("utf8 workspace"),
        "--verify",
        "--sandbox",
        "full-access",
        "--json",
    ]);
    assert_eq!(code, 1, "{stdout}\n{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("pr JSON");
    assert_eq!(value["verify"]["passed"], 1);
    assert_eq!(value["verify"]["total"], 2);
    let markdown = value["markdown"].as_str().expect("markdown");
    assert!(markdown.contains("Verification: 1/2 passed"));
    assert!(markdown.contains("lint`: FAIL"));
}

#[test]
fn pr_verify_without_a_manifest_fails_closed_but_still_prints_the_draft() {
    let home = TempDir::new("pr-nomanifest-home");
    let _home = HearthHome::set(&home);
    let data = TempDir::new("pr-nomanifest-data");
    let repo = TempDir::new("pr-nomanifest-repo");
    init_dirty_repo(&repo);
    write_session(&data, "pr-nomanifest", &repo.path);

    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "pr-nomanifest",
        "--data-dir",
        data.path.to_str().expect("utf8 data path"),
        "--workspace",
        repo.path.to_str().expect("utf8 workspace"),
        "--verify",
        "--sandbox",
        "full-access",
        "--json",
    ]);
    assert_eq!(code, 1, "{stdout}\n{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("pr JSON");
    assert_eq!(value["verify"]["ran"], true);
    assert_eq!(value["verify"]["passed"], 0);
    assert_eq!(value["verify"]["total"], 0);
    assert!(value["verify"]["error"]
        .as_str()
        .expect("verify error")
        .contains("no environment manifest"));
    assert!(value["markdown"]
        .as_str()
        .expect("markdown")
        .contains("Verification FAILED"));
}

#[test]
fn pr_of_a_missing_session_is_a_failure_not_an_empty_draft() {
    let data = TempDir::new("pr-missing-data");
    let repo = TempDir::new("pr-missing-repo");
    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "nope",
        "--data-dir",
        data.path.to_str().expect("utf8 data path"),
        "--workspace",
        repo.path.to_str().expect("utf8 workspace"),
        "--json",
    ]);
    assert_eq!(code, 1);
    assert!(stderr.is_empty(), "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("pr error JSON");
    assert!(value["session"].is_null());
    assert!(value["git"].is_null());
    assert!(value["error"]
        .as_str()
        .expect("error")
        .contains("no such session log"));
}

#[test]
fn pr_refuses_a_workspace_that_is_not_a_git_repository() {
    let data = TempDir::new("pr-nogit-data");
    let workspace = TempDir::new("pr-nogit-workspace");
    write_session(&data, "pr-nogit", &workspace.path);
    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "pr-nogit",
        "--data-dir",
        data.path.to_str().expect("utf8 data path"),
        "--workspace",
        workspace.path.to_str().expect("utf8 workspace"),
        "--json",
    ]);
    assert_eq!(code, 1);
    assert!(stderr.is_empty(), "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("pr error JSON");
    assert_eq!(value["session"]["id"], "pr-nogit");
    assert!(value["git"].is_null());
    assert!(value["error"]
        .as_str()
        .expect("error")
        .contains("not a git repository"));
}

#[test]
fn pr_help_prints_its_usage() {
    let (code, stdout, stderr) = run_cli(&["pr", "--help"]);
    assert_eq!(code, 0);
    assert!(
        stdout.contains("usage: hearth pr --session <id> [flags]"),
        "{stdout}"
    );
    assert!(stdout.contains("--publish"), "{stdout}");
    assert!(stderr.is_empty(), "{stderr}");
}

#[test]
fn pr_publish_pushes_and_creates_a_pull_request() {
    let _token = token_env(Some("test-token"));
    let data = TempDir::new("pr-publish-data");
    let repo = TempDir::new("pr-publish-repo");
    let bare = TempDir::new("pr-publish-bare");
    init_publish_repo(&repo, &bare);
    write_session(&data, "pr-publish", &repo.path);
    let api = MockApi::respond(
        201,
        r#"{"number":12,"html_url":"https://github.com/test/fixture/pull/12","state":"open","draft":true,"title":"Publish greeting"}"#,
    );

    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "pr-publish",
        "--data-dir",
        data.path.to_str().expect("utf8 data path"),
        "--workspace",
        repo.path.to_str().expect("utf8 workspace"),
        "--base",
        "main",
        "--title",
        "Publish greeting",
        "--publish",
        "--repo",
        "test/fixture",
        "--branch",
        "pr/feature",
        "--api",
        &api.url,
        "--as-draft",
        "--json",
    ]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    assert!(!stdout.contains("test-token"), "token leaked into stdout");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("pr publish JSON");
    assert_eq!(value["publish"]["requested"], true);
    assert_eq!(value["publish"]["attempted"], true);
    assert_eq!(value["publish"]["pushed"], true);
    assert_eq!(value["publish"]["remote"], "origin");
    assert_eq!(value["publish"]["branch"], "pr/feature");
    assert_eq!(value["publish"]["repo"], "test/fixture");
    assert_eq!(value["publish"]["pullRequest"]["number"], 12);
    assert_eq!(value["publish"]["pullRequest"]["draft"], true);
    assert!(value["publish"]["error"].is_null());
    assert!(value["markdown"]
        .as_str()
        .expect("markdown")
        .contains("hearth pr --publish"));

    let request = api.request();
    assert!(
        request.starts_with("POST /repos/test/fixture/pulls HTTP/1.1"),
        "{request}"
    );
    assert!(
        request.contains("Authorization: Bearer test-token"),
        "{request}"
    );
    assert!(
        request.contains("Accept: application/vnd.github+json"),
        "{request}"
    );
    assert!(request.contains("\"head\":\"pr/feature\""), "{request}");
    assert!(request.contains("\"base\":\"main\""), "{request}");
    assert!(request.contains("\"draft\":true"), "{request}");
    assert!(request.contains("Publish greeting"), "{request}");
    api.finish();

    git_dir(
        &bare.path,
        &["rev-parse", "--verify", "refs/heads/pr/feature"],
    );
}

#[test]
fn pr_publish_keeps_stdout_markdown_and_reports_the_url_on_stderr() {
    let _token = token_env(Some("test-token"));
    let data = TempDir::new("pr-publish-human-data");
    let repo = TempDir::new("pr-publish-human-repo");
    let bare = TempDir::new("pr-publish-human-bare");
    init_publish_repo(&repo, &bare);
    write_session(&data, "pr-publish-human", &repo.path);
    let api = MockApi::respond(
        201,
        r#"{"number":13,"html_url":"https://github.com/test/fixture/pull/13","state":"open","draft":false,"title":"Add a greeting"}"#,
    );

    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "pr-publish-human",
        "--data-dir",
        data.path.to_str().expect("utf8 data path"),
        "--workspace",
        repo.path.to_str().expect("utf8 workspace"),
        "--base",
        "main",
        "--publish",
        "--repo",
        "test/fixture",
        "--branch",
        "pr/human",
        "--api",
        &api.url,
    ]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stdout.starts_with("# Add a greeting"), "{stdout}");
    assert!(!stdout.contains("published"), "{stdout}");
    assert!(stderr.contains("published #13"), "{stderr}");
    api.request();
    api.finish();
}

#[test]
fn pr_publish_refuses_a_dirty_working_tree_and_keeps_the_draft() {
    let data = TempDir::new("pr-publish-dirty-data");
    let repo = TempDir::new("pr-publish-dirty-repo");
    init_dirty_repo(&repo);
    write_session(&data, "pr-publish-dirty", &repo.path);

    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "pr-publish-dirty",
        "--data-dir",
        data.path.to_str().expect("utf8 data path"),
        "--workspace",
        repo.path.to_str().expect("utf8 workspace"),
        "--base",
        "master",
        "--publish",
        "--repo",
        "test/fixture",
        "--json",
    ]);
    assert_eq!(code, 1, "{stdout}\n{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("pr dirty JSON");
    assert_eq!(value["publish"]["attempted"], false);
    assert_eq!(value["publish"]["pushed"], false);
    assert!(value["publish"]["error"]
        .as_str()
        .expect("publish error")
        .contains("working tree is not clean"));
    assert!(value["markdown"]
        .as_str()
        .expect("markdown")
        .contains("## Changes"));
}

#[test]
fn pr_publish_requires_a_token_and_does_not_create_a_branch() {
    let _token = token_env(None);
    let data = TempDir::new("pr-publish-token-data");
    let repo = TempDir::new("pr-publish-token-repo");
    let bare = TempDir::new("pr-publish-token-bare");
    init_publish_repo(&repo, &bare);
    write_session(&data, "pr-publish-token", &repo.path);

    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "pr-publish-token",
        "--data-dir",
        data.path.to_str().expect("utf8 data path"),
        "--workspace",
        repo.path.to_str().expect("utf8 workspace"),
        "--base",
        "main",
        "--publish",
        "--repo",
        "test/fixture",
        "--branch",
        "pr/no-token",
        "--api",
        "http://127.0.0.1:9",
        "--json",
    ]);
    assert_eq!(code, 1, "{stdout}\n{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("pr token JSON");
    assert_eq!(value["publish"]["attempted"], false);
    assert_eq!(value["publish"]["pushed"], false);
    assert!(value["publish"]["error"]
        .as_str()
        .expect("publish error")
        .contains("no GitHub token"));
    let status = Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", "refs/heads/pr/no-token"])
        .current_dir(&repo.path)
        .status()
        .expect("check branch");
    assert!(
        !status.success(),
        "publish must not create a branch without a token"
    );
}

#[test]
fn pr_publish_reports_a_github_error_after_the_push() {
    let _token = token_env(Some("test-token"));
    let data = TempDir::new("pr-publish-422-data");
    let repo = TempDir::new("pr-publish-422-repo");
    let bare = TempDir::new("pr-publish-422-bare");
    init_publish_repo(&repo, &bare);
    write_session(&data, "pr-publish-422", &repo.path);
    let api = MockApi::respond(422, r#"{"message":"Validation Failed"}"#);

    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "pr-publish-422",
        "--data-dir",
        data.path.to_str().expect("utf8 data path"),
        "--workspace",
        repo.path.to_str().expect("utf8 workspace"),
        "--base",
        "main",
        "--publish",
        "--repo",
        "test/fixture",
        "--branch",
        "pr/rejected",
        "--api",
        &api.url,
        "--json",
    ]);
    assert_eq!(code, 1, "{stdout}\n{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("pr 422 JSON");
    assert_eq!(value["publish"]["attempted"], true);
    assert_eq!(value["publish"]["pushed"], true);
    assert!(value["publish"]["pullRequest"].is_null());
    let error = value["publish"]["error"].as_str().expect("publish error");
    assert!(error.contains("HTTP 422"), "{error}");
    assert!(error.contains("Validation Failed"), "{error}");
    assert!(value["markdown"]
        .as_str()
        .expect("markdown")
        .contains("This is the body"));

    api.request();
    api.finish();
    git_dir(
        &bare.path,
        &["rev-parse", "--verify", "refs/heads/pr/rejected"],
    );
}

#[test]
fn pr_publish_does_not_push_when_verification_failed() {
    let data = TempDir::new("pr-publish-verify-data");
    let repo = TempDir::new("pr-publish-verify-repo");
    let bare = TempDir::new("pr-publish-verify-bare");
    init_publish_repo(&repo, &bare);
    fs::create_dir_all(repo.path.join(".hearth")).expect("manifest dir");
    fs::write(
        repo.path.join(".hearth/environment.json"),
        r#"{"version":1,"verify":{"test":["exit 3"]}}"#,
    )
    .expect("manifest");
    git(&repo.path, &["add", ".hearth/environment.json"]);
    git(&repo.path, &["commit", "-m", "manifest"]);
    write_session(&data, "pr-publish-verify", &repo.path);

    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "pr-publish-verify",
        "--data-dir",
        data.path.to_str().expect("utf8 data path"),
        "--workspace",
        repo.path.to_str().expect("utf8 workspace"),
        "--base",
        "main",
        "--publish",
        "--verify",
        "--sandbox",
        "full-access",
        "--repo",
        "test/fixture",
        "--branch",
        "pr/gated",
        "--api",
        "http://127.0.0.1:9",
        "--json",
    ]);
    assert_eq!(code, 1, "{stdout}\n{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("pr gated JSON");
    assert_eq!(value["verify"]["passed"], 0);
    assert_eq!(value["verify"]["total"], 1);
    assert_eq!(value["publish"]["attempted"], false);
    assert_eq!(value["publish"]["pushed"], false);
    assert!(value["publish"]["error"]
        .as_str()
        .expect("publish error")
        .contains("verification did not pass"));
    let status = Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", "refs/heads/pr/gated"])
        .current_dir(&repo.path)
        .status()
        .expect("check gated branch");
    assert!(
        !status.success(),
        "verification failure must not create the branch"
    );
}

#[test]
fn pr_publish_flags_are_usage_errors_without_publish() {
    let (code, stdout, stderr) = run_cli(&["pr", "--session", "s", "--as-draft"]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains("require --publish"), "{stderr}");

    let (code, stdout, stderr) = run_cli(&[
        "pr",
        "--session",
        "s",
        "--publish",
        "--repo",
        "test/fixture",
    ]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains("requires --base"), "{stderr}");
}

#[test]
fn version_is_a_fast_path_that_does_not_read_a_broken_config() {
    let dir = TempDir::new("version-fast");
    dir.write("config.json", "{ this is not json at all");
    let _home = HearthHome::set(&dir);
    for flag in ["--version", "-v", "version"] {
        let (code, stdout, stderr) = run_cli(&[flag]);
        assert_eq!(code, 0, "{flag}");
        assert!(stderr.is_empty(), "{flag} wrote stderr: {stderr}");
        assert!(
            stdout.starts_with("hearth 0.0.0-dev (unknown) "),
            "{flag}: {stdout}"
        );
        assert!(stdout.ends_with('\n'));
        assert_eq!(stdout.lines().count(), 1);
    }
}

#[test]
fn help_prints_the_usage_text_without_a_config() {
    let dir = TempDir::new("help");
    let _home = HearthHome::set(&dir);
    for args in [vec![], vec!["help"], vec!["-h"], vec!["--help"]] {
        let (code, stdout, stderr) = run_cli(&args);
        assert_eq!(code, 0);
        assert_eq!(stdout, EXPECTED_USAGE);
        assert!(stderr.is_empty());
    }
}

#[test]
fn unknown_command_is_exit_two_with_usage_on_stderr() {
    let (code, stdout, stderr) = run_cli(&["nope"]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    assert!(stderr.starts_with("hearth: unknown command \"nope\"\n\n"));
    assert!(stderr.ends_with(EXPECTED_USAGE));
}

#[test]
fn doctor_json_has_the_stable_key_set_and_twelve_checks_in_order() {
    let dir = TempDir::new("doctor-json");
    dir.write(
        "config.json",
        r#"{"model": "", "sandbox": "workspace-write", "dataDir": ""}"#,
    );
    let _home = HearthHome::set(&dir);
    let (code, stdout, stderr) = run_cli(&["doctor", "--json"]);
    assert_eq!(code, 0, "unexpected failure: {stdout}\n{stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    let object = value.as_object().expect("report object");
    for key in [
        "version",
        "os",
        "arch",
        "rustVersion",
        "configPath",
        "workspace",
        "durationMs",
        "checks",
    ] {
        assert!(object.contains_key(key), "missing report key {key}");
    }
    assert_eq!(object.len(), 8, "no extra top-level members");
    assert!(object.get("goVersion").is_none());
    let checks = object["checks"].as_array().expect("checks array");
    let names: Vec<&str> = checks
        .iter()
        .map(|check| check["name"].as_str().expect("name"))
        .collect();
    assert_eq!(
        names,
        vec![
            "config",
            "data dir",
            "workspace",
            "git",
            "sandbox",
            "disk",
            "model",
            "mcp",
            "lsp",
            "proxy",
            "pty",
            "office"
        ]
    );
    for check in checks {
        assert!(!check["name"].as_str().unwrap_or("").is_empty());
        assert!(!check["status"].as_str().unwrap_or("").is_empty());
        assert!(!check["detail"].as_str().unwrap_or("").is_empty());
        let status = check["status"].as_str().unwrap();
        assert!(
            ["ok", "warn", "fail", "skip"].contains(&status),
            "unexpected status {status}"
        );
    }
}

#[test]
fn doctor_text_table_names_the_same_checks_in_the_same_order() {
    let dir = TempDir::new("doctor-text");
    dir.write(
        "config.json",
        r#"{"model": "", "sandbox": "workspace-write", "dataDir": ""}"#,
    );
    let _home = HearthHome::set(&dir);
    let (code, stdout, stderr) = run_cli(&["doctor"]);
    assert_eq!(code, 0, "unexpected failure: {stdout}\n{stderr}");
    // The table is the human form of the same report, so a check that only
    // exists in `--json` would be invisible to the operator who runs
    // `hearth doctor`. A row starts with the status label; the name column is
    // padded, so the name is the first run between two spaces.
    let mut names: Vec<&str> = Vec::new();
    for line in stdout.lines() {
        let Some(status) = line.split_whitespace().next() else {
            continue;
        };
        if !["OK", "WARN", "FAIL", "SKIP"].contains(&status) {
            continue;
        }
        let rest = line[status.len()..].trim_start();
        if let Some(name) = rest.split("  ").next() {
            names.push(name.trim());
        }
    }
    assert_eq!(
        names,
        vec![
            "config",
            "data dir",
            "workspace",
            "git",
            "sandbox",
            "disk",
            "model",
            "mcp",
            "lsp",
            "proxy",
            "pty",
            "office",
        ],
        "table: {stdout}"
    );
    // The office row must be honest about a machine without the libraries: it
    // reports SKIP or WARN, never FAIL (the harness is fine, the program is not).
    let office = stdout
        .lines()
        .find(|line| {
            let Some(status) = line.split_whitespace().next() else {
                return false;
            };
            ["OK", "WARN", "FAIL", "SKIP"].contains(&status)
                && line[status.len()..].trim_start().starts_with("office")
        })
        .expect("an office row");
    assert!(
        !office.starts_with("FAIL"),
        "an absent program is not a broken harness: {office}"
    );
}

#[test]
fn doctor_invalid_sandbox_config_is_exit_one_and_shows_fail() {
    let dir = TempDir::new("doctor-bad-sandbox");
    dir.write("config.json", r#"{"sandbox": "yolo"}"#);
    let _home = HearthHome::set(&dir);
    let (code, stdout, _stderr) = run_cli(&["doctor"]);
    assert_eq!(code, 1);
    assert!(
        stdout.contains("FAIL"),
        "report must show a failed check: {stdout}"
    );
    assert!(stdout.contains("invalid sandbox mode"));
}

#[test]
fn doctor_skips_unconfigured_model_mcp_and_lsp_but_reports_pty_on_windows() {
    let dir = TempDir::new("doctor-skips");
    dir.write("config.json", r#"{"model": "", "sandbox": "full-access"}"#);
    let _home = HearthHome::set(&dir);
    let (code, stdout, _stderr) = run_cli(&["doctor", "--json"]);
    assert_eq!(code, 0);
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    let checks = value["checks"].as_array().expect("checks");
    let status = |name: &str| {
        checks
            .iter()
            .find(|check| check["name"] == name)
            .map(|check| check["status"].as_str().unwrap().to_string())
            .expect("check exists")
    };
    assert_eq!(status("model"), "skip");
    assert_eq!(status("mcp"), "skip");
    assert_eq!(status("lsp"), "skip");
    // PTY is a platform check, not a configuration one: on Windows it is wired
    // even when full-access is the only mode that registers the tool.
    if cfg!(windows) {
        assert_eq!(status("pty"), "ok");
    } else {
        assert_eq!(status("pty"), "skip");
    }
}

#[test]
fn doctor_unknown_flag_is_exit_two_with_the_flag_package_message() {
    let (code, stdout, stderr) = run_cli(&["doctor", "--nope"]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    assert_eq!(
        stderr,
        "flag provided but not defined: -nope\nUsage of doctor:\n  -json\n    \tmachine-readable output\n  -prune-profiles\n    \tdelete the Windows sandbox profiles this tool created\n"
    );
}

#[test]
fn doctor_ignores_positional_arguments() {
    let dir = TempDir::new("doctor-positional");
    dir.write("config.json", r#"{"sandbox": "full-access"}"#);
    let _home = HearthHome::set(&dir);
    let (code, stdout, _stderr) = run_cli(&["doctor", "ignored", "--json"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(serde_json::from_str::<serde_json::Value>(&stdout).is_ok());
}

#[test]
fn flags_after_a_positional_are_reordered() {
    let args: Vec<String> = ["chat", "hi", "--model", "x"]
        .iter()
        .map(|arg| arg.to_string())
        .collect();
    assert_eq!(
        reorder_flags(&args, &["model"]),
        vec!["--model", "x", "chat", "hi"]
    );
}

#[test]
fn value_flags_keep_their_value_even_when_it_looks_like_a_flag() {
    let args: Vec<String> = ["chat", "hi", "--system", "be nice", "--model", "x"]
        .iter()
        .map(|arg| arg.to_string())
        .collect();
    assert_eq!(
        reorder_flags(&args, &["system", "model"]),
        vec!["--system", "be nice", "--model", "x", "chat", "hi"]
    );
}

#[test]
fn double_dash_terminator_keeps_the_rest_positional() {
    let args: Vec<String> = ["chat", "hi", "--", "--model", "x"]
        .iter()
        .map(|arg| arg.to_string())
        .collect();
    assert_eq!(
        reorder_flags(&args, &["model"]),
        vec!["--", "chat", "hi", "--model", "x"]
    );
}

#[test]
fn subagent_list_reads_catalog_rows_from_a_session_log() {
    let dir = TempDir::new("subagent-list");
    let sessions = dir.path.join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let log = sessions.join("s1.jsonl");
    let lines = [
        r#"{"v":1,"seq":1,"id":"e1","ts":1700000000000,"session":"s1","type":"session/start","payload":{"workspace":".","model":"m","startedBy":"cli"}}"#,
        r#"{"v":1,"seq":2,"id":"e2","ts":1700000000001,"session":"s1","type":"subagent/catalog","payload":{"version":3,"childId":"child-1","mode":"one-shot","name":"agent-1"}}"#,
    ];
    std::fs::write(&log, lines.join("\n") + "\n").unwrap();

    let (code, stdout, stderr) = run_cli(&[
        "subagent",
        "list",
        "--session",
        "s1",
        "--data-dir",
        dir.path.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("agent-1"), "{stdout}");
    assert!(stdout.contains("child-1"), "{stdout}");
}

#[test]
fn subagent_list_of_a_missing_session_is_a_failure_not_an_empty_table() {
    let dir = TempDir::new("subagent-missing");
    let (code, stdout, stderr) = run_cli(&[
        "subagent",
        "list",
        "--session",
        "nope",
        "--data-dir",
        dir.path.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(stdout.is_empty(), "no table on failure: {stdout}");
    assert!(stderr.contains("no such session log"), "{stderr}");
}
