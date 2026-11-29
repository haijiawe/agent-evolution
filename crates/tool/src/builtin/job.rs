//! `job`: start a command in the background, then poll its log or stop it.
//!
//! A job is a process, not a second session. It is process-local: the event log
//! records the tool calls that started and observed it, but a harness restart
//! drops the job table. That is stated in every answer rather than hidden, so a
//! model never claims a job survived a restart or that a killed job is gone
//! before the runner observed the cancellation.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use hearth_exec::{Command, Pipe};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::builtin::danger::dangerous;
use crate::builtin::shell::{shell_invocation, SHELL_CODE_BLOCKED};
use crate::contract::{decode_args, Call, Meta, Result as ToolResult, CODE_IO_ERROR, ERR_BAD_ARGS};
use crate::truncate::{effective_limits, Limits};
use crate::Tool;

const MAX_LOG_BYTES: usize = 8 << 20;
const DEFAULT_OUTPUT_BYTES: usize = 64 << 10;
const MAX_OUTPUT_BYTES: usize = 512 << 10;
const MAX_JOBS: usize = 64;
const JOB_SCOPE_NOTE: &str =
    "jobs are process-local: a harness restart loses this table and a running child may continue";
static NEXT_JOB: AtomicU64 = AtomicU64::new(1);

pub struct JobTool {
    limits: Limits,
    manager: Arc<JobManager>,
}

struct JobManager {
    jobs: Mutex<BTreeMap<String, JobRecord>>,
    sandbox: Option<Arc<dyn hearth_exec::Sandbox>>,
}

struct JobRecord {
    id: String,
    command: String,
    description: String,
    started: Instant,
    finished: Option<Instant>,
    status: JobStatus,
    exit_code: Option<i32>,
    error: Option<String>,
    log: PathBuf,
    log_bytes: Arc<AtomicUsize>,
    log_truncated: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    timeout_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JobStatus {
    Running,
    Exited,
    Failed,
    Timeout,
    Killed,
}

impl JobStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Exited => "exited",
            Self::Failed => "failed",
            Self::Timeout => "timeout",
            Self::Killed => "killed",
        }
    }
}

#[derive(Deserialize)]
struct JobArgs {
    action: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    command: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    timeout_ms: u64,
    #[serde(default)]
    from: u64,
    #[serde(default)]
    max_bytes: u64,
}

impl JobManager {
    fn new(sandbox: Option<Arc<dyn hearth_exec::Sandbox>>) -> Self {
        Self {
            jobs: Mutex::new(BTreeMap::new()),
            sandbox,
        }
    }

    fn start(
        self: &Arc<Self>,
        command: &str,
        description: &str,
        timeout_ms: u64,
        workspace: &Path,
    ) -> ToolResult {
        let command = command.trim();
        if command.is_empty() {
            return ToolResult::error(
                ERR_BAD_ARGS,
                "job: command is empty; pass the command line to run in \"command\"",
            );
        }
        if let Some(reason) = dangerous(command) {
            return ToolResult::error(
                SHELL_CODE_BLOCKED,
                format!("job: blocked: {reason}; nothing was started"),
            );
        }
        let limit = MAX_JOBS;
        {
            let mut jobs = match self.jobs.lock() {
                Ok(jobs) => jobs,
                Err(_) => {
                    return ToolResult::error(
                        "job_table_poisoned",
                        "job: the job table is unavailable; nothing was started",
                    )
                }
            };
            if jobs.len() >= limit {
                // Finished jobs are history, not capacity. A table that fills
                // with old exits would make the next start fail forever.
                jobs.retain(|_, job| job.status == JobStatus::Running);
            }
            if jobs.len() >= limit {
                return ToolResult::error(
                    "too_many_jobs",
                    format!(
                        "job: {limit} jobs are still running; stop one with action=kill before starting another"
                    ),
                );
            }
        }

        let id = format!(
            "j{}-{}",
            std::process::id(),
            NEXT_JOB.fetch_add(1, Ordering::Relaxed)
        );
        let dir = workspace.join(".hearth").join("jobs");
        if let Err(err) = fs::create_dir_all(&dir) {
            return ToolResult::error(
                CODE_IO_ERROR,
                format!(
                    "job: could not create {:?}: {err}; nothing was started",
                    dir
                ),
            );
        }
        let log = dir.join(format!("{id}.log"));
        let file = match OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&log)
        {
            Ok(file) => file,
            Err(err) => {
                return ToolResult::error(
                    CODE_IO_ERROR,
                    format!(
                        "job: could not create {:?}: {err}; nothing was started",
                        log
                    ),
                )
            }
        };

        let (path, argv, cmd_line) = shell_invocation(command);
        let mut exec = Command::new(path)
            .args(argv)
            .dir(workspace.to_string_lossy().into_owned())
            .max_output_bytes(MAX_LOG_BYTES);
        if let Some(line) = cmd_line {
            exec = exec.cmd_line(line);
        }
        if timeout_ms > 0 {
            exec = exec.timeout(Duration::from_millis(timeout_ms));
        }
        if let Some(sandbox) = &self.sandbox {
            exec = exec.sandbox(Arc::clone(sandbox));
        }

        let log_bytes = Arc::new(AtomicUsize::new(0));
        let log_truncated = Arc::new(AtomicBool::new(false));
        let log_file = Arc::new(Mutex::new(file));
        let observer_log = Arc::clone(&log_file);
        let observer_bytes = Arc::clone(&log_bytes);
        let observer_truncated = Arc::clone(&log_truncated);
        let observer: hearth_exec::Observer = Arc::new(move |stream, bytes| {
            // There is no second capture: the log *is* the job's output. A
            // command that writes forever must not grow the log forever.
            let _ = stream;
            if bytes.is_empty() {
                return;
            }
            // Two pipe pumps can call this at once. Reserving the range before
            // writing keeps both of them inside one cap instead of each seeing
            // the same remaining room and doubling it.
            let reserved = observer_bytes.fetch_add(bytes.len(), Ordering::AcqRel);
            if reserved >= MAX_LOG_BYTES {
                observer_bytes.fetch_sub(bytes.len(), Ordering::AcqRel);
                observer_truncated.store(true, Ordering::Relaxed);
                return;
            }
            let take = bytes.len().min(MAX_LOG_BYTES - reserved);
            if take < bytes.len() {
                observer_truncated.store(true, Ordering::Relaxed);
            }
            if let Ok(mut file) = observer_log.lock() {
                let _ = file.write_all(&bytes[..take]);
            }
            if take < bytes.len() {
                observer_bytes.fetch_sub(bytes.len() - take, Ordering::AcqRel);
            }
        });
        exec = exec.observe(observer);

        let cancelled = Arc::new(AtomicBool::new(false));
        let record = JobRecord {
            id: id.clone(),
            command: command.to_string(),
            description: description.trim().to_string(),
            started: Instant::now(),
            finished: None,
            status: JobStatus::Running,
            exit_code: None,
            error: None,
            log: log.clone(),
            log_bytes: Arc::clone(&log_bytes),
            log_truncated: Arc::clone(&log_truncated),
            cancelled: Arc::clone(&cancelled),
            timeout_ms,
        };
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.insert(id.clone(), record);
        } else {
            return ToolResult::error(
                "job_table_poisoned",
                "job: the job table became unavailable; nothing was started",
            );
        }

        let manager = Arc::clone(self);
        let thread_id = id.clone();
        let thread_cancel = Arc::clone(&cancelled);
        if let Err(err) = thread::Builder::new()
            .name(format!("hearth-job-{id}"))
            .spawn(move || {
                let run = Pipe.run_with_cancel_capture(exec, &thread_cancel);
                let mut jobs = match manager.jobs.lock() {
                    Ok(jobs) => jobs,
                    Err(_) => return,
                };
                let Some(job) = jobs.get_mut(&thread_id) else {
                    return;
                };
                job.finished = Some(Instant::now());
                match run {
                    Ok(result) => {
                        job.exit_code = Some(result.exit_code);
                        if result.cancelled {
                            job.status = JobStatus::Killed;
                            job.error = Some("killed by the operator".into());
                        } else {
                            job.status = JobStatus::Exited;
                        }
                    }
                    Err(err) => {
                        if thread_cancel.load(Ordering::Relaxed) {
                            job.status = JobStatus::Killed;
                            job.error = Some("killed by the operator".into());
                        } else if err.message().starts_with(hearth_exec::ERR_TIMEOUT) {
                            job.status = JobStatus::Timeout;
                            job.error = Some(err.message().to_string());
                        } else {
                            job.status = JobStatus::Failed;
                            job.error = Some(err.message().to_string());
                        }
                    }
                }
            })
        {
            if let Ok(mut jobs) = self.jobs.lock() {
                if let Some(job) = jobs.get_mut(&id) {
                    job.status = JobStatus::Failed;
                    job.finished = Some(Instant::now());
                    job.error = Some(format!("could not start the job thread: {err}"));
                }
                jobs.remove(&id);
            }
            return ToolResult::error(
                "job_thread_failed",
                format!("job: could not start a background thread: {err}; nothing was started"),
            );
        }

        let relative = format!(".hearth/jobs/{id}.log");
        ToolResult::ok(format!(
            "job started: {id}\ncommand: {command}\nlog: {relative}\n{JOB_SCOPE_NOTE}\nuse action=status or action=output with id={id}"
        ))
        .with_meta("action", json!("start"))
        .with_meta("id", json!(id))
        .with_meta("command", json!(command))
        .with_meta("log", json!(relative))
        .with_meta("status", json!("running"))
    }

    fn list(&self, workspace: &Path) -> ToolResult {
        let jobs = match self.jobs.lock() {
            Ok(jobs) => jobs,
            Err(_) => {
                return ToolResult::error("job_table_poisoned", "job: the job table is unavailable")
            }
        };
        if jobs.is_empty() {
            return ToolResult::ok(format!(
                "job: no background jobs are tracked in this process\n{JOB_SCOPE_NOTE}\n"
            ))
            .with_meta("count", json!(0));
        }
        let mut output = format!("job: {} tracked\n{JOB_SCOPE_NOTE}\n", jobs.len());
        let rows: Vec<Value> = jobs.values().map(|job| job_row(job, workspace)).collect();
        for row in &rows {
            if let Ok(text) = serde_json::to_string(row) {
                output.push_str(&text);
                output.push('\n');
            }
        }
        ToolResult::ok(output)
            .with_meta("count", json!(rows.len()))
            .with_meta("jobs", json!(rows))
    }

    fn status(&self, id: &str, workspace: &Path) -> ToolResult {
        let jobs = match self.jobs.lock() {
            Ok(jobs) => jobs,
            Err(_) => {
                return ToolResult::error("job_table_poisoned", "job: the job table is unavailable")
            }
        };
        let Some(job) = jobs.get(id) else {
            return ToolResult::error(
                "job_not_found",
                format!(
                    "job: no job {id:?} in this process; jobs are process-local and finished entries are dropped when the table is full"
                ),
            );
        };
        let row = job_row(job, workspace);
        ToolResult::ok(format!(
            "job {id}: {} (exit {})\ncommand: {}\nlog bytes: {}{}\n{JOB_SCOPE_NOTE}\n",
            job.status.as_str(),
            job.exit_code
                .map(|code| code.to_string())
                .unwrap_or_else(|| "-".into()),
            job.command,
            job.log_bytes.load(Ordering::Relaxed),
            if job.log_truncated.load(Ordering::Relaxed) {
                " (log capped)"
            } else {
                ""
            }
        ))
        .with_meta("job", json!(row))
    }

    fn output(&self, id: &str, from: u64, max_bytes: u64, limits: Limits) -> ToolResult {
        let jobs = match self.jobs.lock() {
            Ok(jobs) => jobs,
            Err(_) => {
                return ToolResult::error("job_table_poisoned", "job: the job table is unavailable")
            }
        };
        let Some(job) = jobs.get(id) else {
            return ToolResult::error(
                "job_not_found",
                format!(
                    "job: no job {id:?} in this process; jobs are process-local and finished entries are dropped when the table is full"
                ),
            );
        };
        let path = job.log.clone();
        let status = job.status.as_str().to_string();
        let running = job.status == JobStatus::Running;
        let truncated_log = job.log_truncated.load(Ordering::Relaxed);
        drop(jobs);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == ErrorKind::NotFound => Vec::new(),
            Err(err) => {
                return ToolResult::error(
                    CODE_IO_ERROR,
                    format!("job: could not read {:?}: {err}", path),
                );
            }
        };
        let from = from.min(bytes.len() as u64) as usize;
        let mut cap = if max_bytes == 0 {
            DEFAULT_OUTPUT_BYTES
        } else {
            (max_bytes as usize).min(MAX_OUTPUT_BYTES)
        };
        let limits = effective_limits(limits);
        if limits.max_bytes > 0 {
            cap = cap.min(limits.max_bytes as usize);
        }
        let window_end = bytes.len().min(from.saturating_add(cap));
        let raw = &bytes[from..window_end];
        let (text, used, line_cut) = window_head_bytes(raw, limits.max_lines);
        let more = from + used < bytes.len();
        let cut = line_cut || more;
        let next = (from + used) as u64;
        let mut output = format!(
            "job {id}: {status}; log bytes {}..{} of {}; next offset {next}{}\n{JOB_SCOPE_NOTE}\n",
            from,
            from + used,
            bytes.len(),
            if truncated_log {
                " (log capped at the harness limit)"
            } else {
                ""
            }
        );
        output.push_str(&text);
        if cut {
            output.push_str("\n[output truncated by the tool limit; ask again with from=next]\n");
        }
        let mut meta = Meta::new();
        meta.insert("id".into(), json!(id));
        meta.insert("from".into(), json!(from as u64));
        meta.insert("next".into(), json!(next));
        meta.insert("bytes".into(), json!(bytes.len()));
        meta.insert("status".into(), json!(status));
        meta.insert("logTruncated".into(), json!(truncated_log));
        meta.insert("running".into(), json!(running));
        ToolResult {
            output,
            truncated: cut,
            is_error: false,
            code: String::new(),
            meta,
            parts: Vec::new(),
        }
    }

    fn cancel_all(&self) {
        if let Ok(jobs) = self.jobs.lock() {
            for job in jobs.values() {
                job.cancelled.store(true, Ordering::Relaxed);
            }
        }
    }

    fn kill(&self, id: &str) -> ToolResult {
        let mut jobs = match self.jobs.lock() {
            Ok(jobs) => jobs,
            Err(_) => {
                return ToolResult::error("job_table_poisoned", "job: the job table is unavailable")
            }
        };
        let Some(job) = jobs.get_mut(id) else {
            return ToolResult::error(
                "job_not_found",
                format!(
                    "job: no job {id:?} in this process; jobs are process-local and finished entries are dropped when the table is full"
                ),
            );
        };
        if job.status != JobStatus::Running {
            return ToolResult::ok(format!(
                "job {id}: already {}\n{JOB_SCOPE_NOTE}\n",
                job.status.as_str()
            ))
            .with_meta("id", json!(id))
            .with_meta("status", json!(job.status.as_str()));
        }
        job.cancelled.store(true, Ordering::Relaxed);
        ToolResult::ok(format!(
            "job {id}: kill requested; the runner stops the child and its tree on its next poll\n{JOB_SCOPE_NOTE}\n"
        ))
        .with_meta("id", json!(id))
        .with_meta("status", json!("killing"))
    }
}

/// Cut a log window at a complete line, and report how many raw bytes the
/// returned text consumed. `next` must count bytes of the log, not bytes of a
/// lossy UTF-8 rendering: a replacement character would otherwise make the
/// offset skip or repeat data.
fn window_head_bytes(text: &[u8], max_lines: i64) -> (String, usize, bool) {
    if max_lines <= 0 {
        return (
            String::from_utf8_lossy(text).into_owned(),
            text.len(),
            false,
        );
    }
    let limit = max_lines as usize;
    let mut seen = 0usize;
    for (index, byte) in text.iter().enumerate() {
        if *byte != b'\n' {
            continue;
        }
        seen += 1;
        if seen == limit && index + 1 < text.len() {
            return (
                String::from_utf8_lossy(&text[..=index]).into_owned(),
                index + 1,
                true,
            );
        }
    }
    (
        String::from_utf8_lossy(text).into_owned(),
        text.len(),
        false,
    )
}

fn job_row(job: &JobRecord, _workspace: &Path) -> Value {
    json!({
        "id": job.id,
        "command": job.command,
        "description": job.description,
        "status": job.status.as_str(),
        "exitCode": job.exit_code,
        "error": job.error,
        "log": format!(".hearth/jobs/{}.log", job.id),
        "logBytes": job.log_bytes.load(Ordering::Relaxed),
        "logTruncated": job.log_truncated.load(Ordering::Relaxed),
        "timeoutMs": job.timeout_ms,
        "durationMs": job.finished.unwrap_or_else(Instant::now)
            .saturating_duration_since(job.started)
            .as_millis() as u64,
    })
}

impl Drop for JobManager {
    fn drop(&mut self) {
        if let Ok(jobs) = self.jobs.lock() {
            for job in jobs.values() {
                job.cancelled.store(true, Ordering::Relaxed);
            }
        }
    }
}

impl JobTool {
    pub fn new(limits: Limits, sandbox: Option<Arc<dyn hearth_exec::Sandbox>>) -> Self {
        Self {
            limits: if limits.max_bytes <= 0 && limits.max_lines <= 0 {
                Limits::default()
            } else {
                limits
            },
            manager: Arc::new(JobManager::new(sandbox)),
        }
    }
}

impl Tool for JobTool {
    fn spec(&self) -> hearth_llm::ToolSpec {
        hearth_llm::ToolSpec {
            name: "job".into(),
            description: "Start and observe a background command. Use this for a long build, test suite, server, or watcher that must keep running while the turn continues; use shell when you need the result before the next step.\n\nActions: start (command, optional description, timeout_ms), list, status (id), output (id, optional from byte offset and max_bytes), kill (id). Every answer says that jobs are process-local: a harness restart loses the table, and a running child may outlive it. Kill requests are observed by the runner on its next poll; do not claim a job is gone until status says killed or exited. Output is a byte-addressed log capped at 8 MiB; use from=next to page through it.\n\nExample: {\"action\":\"start\",\"command\":\"cargo test --offline\",\"description\":\"full test suite\"}".into(),
            schema: json!({
                "type":"object",
                "properties":{
                    "action":{"type":"string","enum":["start","list","status","output","kill"],"description":"What to do with the job table."},
                    "id":{"type":"string","description":"Job id returned by start; required by status, output and kill."},
                    "command":{"type":"string","description":"Command line for start."},
                    "description":{"type":"string","description":"Short human-readable label for start."},
                    "timeout_ms":{"type":"integer","description":"Optional deadline for start, in milliseconds; 0 means no deadline."},
                    "from":{"type":"integer","description":"Byte offset for output; defaults to 0."},
                    "max_bytes":{"type":"integer","description":"Maximum bytes for output; defaults to 65536 and caps at 524288."}
                },
                "required":["action"],
                "additionalProperties":false
            }),
        }
    }

    fn call(&self, call: Call) -> ToolResult {
        let args: JobArgs = match decode_args(&call) {
            Ok(args) => args,
            Err(result) => return result,
        };
        let workspace = if call.workspace.is_empty() {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        } else {
            PathBuf::from(&call.workspace)
        };
        match args.action.as_str() {
            "start" => self.manager.start(
                &args.command,
                &args.description,
                args.timeout_ms,
                &workspace,
            ),
            "list" => self.manager.list(&workspace),
            "status" => {
                if args.id.trim().is_empty() {
                    return ToolResult::error(ERR_BAD_ARGS, "job: action=status requires id");
                }
                self.manager.status(args.id.trim(), &workspace)
            }
            "output" => {
                if args.id.trim().is_empty() {
                    return ToolResult::error(ERR_BAD_ARGS, "job: action=output requires id");
                }
                self.manager
                    .output(args.id.trim(), args.from, args.max_bytes, self.limits)
            }
            "kill" => {
                if args.id.trim().is_empty() {
                    return ToolResult::error(ERR_BAD_ARGS, "job: action=kill requires id");
                }
                self.manager.kill(args.id.trim())
            }
            other => ToolResult::error(
                ERR_BAD_ARGS,
                format!("job: unknown action {other:?}; use start, list, status, output or kill"),
            ),
        }
    }

    fn parallel_safe(&self) -> bool {
        false
    }
}

impl Drop for JobTool {
    fn drop(&mut self) {
        // A job outliving the tool that started it is a process nobody can see
        // or stop from the next turn. The runner still owns the kill; this only
        // makes the request, and the job's own status tells the truth later.
        self.manager.cancel_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::Call;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hearth-job-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn call(workspace: &Path, args: Value) -> Call {
        Call {
            id: "job-1".into(),
            name: "job".into(),
            args,
            workspace: workspace.to_string_lossy().into_owned(),
            approved_escalation: false,
            deadline: None,
        }
    }

    fn wait_for(tool: &JobTool, workspace: &Path, id: &str) -> String {
        for _ in 0..100 {
            let result = tool.call(call(workspace, json!({"action":"status","id":id})));
            if result.is_error {
                panic!("{}", result.output);
            }
            if result.output.contains(": exited") || result.output.contains(": failed") {
                return result.output;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "job did not finish: {}",
            tool.call(call(workspace, json!({"action":"status","id":id})))
                .output
        );
    }

    #[test]
    fn output_paging_does_not_skip_a_cut_line() {
        let (text, used, cut) = window_head_bytes(b"a\nb\nc\n", 2);
        assert!(cut);
        assert_eq!(text, "a\nb\n");
        assert_eq!(used, 4);
        assert_eq!(&b"a\nb\nc\n"[used..], b"c\n");
        let (text, used, cut) = window_head_bytes(b"a\nb\n", 2);
        assert!(!cut);
        assert_eq!(text, "a\nb\n");
        assert_eq!(used, 4);
    }

    #[test]
    fn output_paging_counts_raw_bytes_for_invalid_utf8() {
        let raw = b"\xff\nb\n";
        let (text, used, cut) = window_head_bytes(raw, 1);
        assert!(cut);
        assert_eq!(used, 2);
        assert_eq!(&raw[used..], b"b\n");
        // The rendering may contain a replacement character; the offset still
        // names the raw byte after the line, so the next page starts at `b`.
        assert!(text.contains('\u{fffd}'));
    }

    #[test]
    fn a_job_runs_under_the_same_enforcer_as_shell() {
        struct Counting(Arc<AtomicUsize>);
        impl hearth_exec::Sandbox for Counting {
            fn name(&self) -> &str {
                "counting"
            }
            fn apply(&self, _command: &mut std::process::Command) -> hearth_core::Result<()> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        let dir = scratch("sandbox");
        let applies = Arc::new(AtomicUsize::new(0));
        let sandbox: Arc<dyn hearth_exec::Sandbox> = Arc::new(Counting(Arc::clone(&applies)));
        let tool = JobTool::new(Limits::default(), Some(sandbox));
        let started = tool.call(call(
            &dir,
            json!({"action":"start","command":"echo sandboxed"}),
        ));
        assert!(!started.is_error, "{}", started.output);
        let id = started
            .meta
            .get("id")
            .and_then(Value::as_str)
            .expect("id")
            .to_string();
        wait_for(&tool, &dir, &id);
        assert_eq!(
            applies.load(Ordering::SeqCst),
            1,
            "the job child must be submitted to the enforcer exactly once"
        );
    }

    #[test]
    fn starts_observes_and_reports_a_job() {
        let dir = scratch("run");
        let tool = JobTool::new(Limits::default(), None);
        let started = tool.call(call(
            &dir,
            json!({"action":"start","command":"echo hearth-job-ok","description":"echo"}),
        ));
        assert!(!started.is_error, "{}", started.output);
        let id = started
            .meta
            .get("id")
            .and_then(Value::as_str)
            .expect("id")
            .to_string();
        wait_for(&tool, &dir, &id);
        let output = tool.call(call(&dir, json!({"action":"output","id":id})));
        assert!(!output.is_error, "{}", output.output);
        assert!(output.output.contains("hearth-job-ok"), "{}", output.output);
        let listed = tool.call(call(&dir, json!({"action":"list"})));
        assert!(!listed.is_error);
        assert!(listed.output.contains(&id), "{}", listed.output);
    }

    #[test]
    fn kill_is_observable_and_does_not_claim_instant_death() {
        let dir = scratch("kill");
        let tool = JobTool::new(Limits::default(), None);
        let started = tool.call(call(
            &dir,
            json!({"action":"start","command":"echo start","description":"echo"}),
        ));
        let id = started
            .meta
            .get("id")
            .and_then(Value::as_str)
            .expect("id")
            .to_string();
        // The echo may already be done; killing a finished job reports that
        // rather than inventing a running process.
        let killed = tool.call(call(&dir, json!({"action":"kill","id":id})));
        assert!(!killed.is_error, "{}", killed.output);
        assert!(killed.output.contains("kill requested") || killed.output.contains("already"));
    }

    #[test]
    fn empty_command_is_refused_before_anything_starts() {
        let dir = scratch("args");
        let tool = JobTool::new(Limits::default(), None);
        let started = tool.call(call(&dir, json!({"action":"start","command":"   "})));
        assert!(started.is_error);
        assert_eq!(started.code, ERR_BAD_ARGS);
    }
}
