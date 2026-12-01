//! `hearth eval` — a deterministic eval harness for the agent loop.
//!
//! It is deliberately not a model benchmark: the provider is scripted, so the
//! number it reports says nothing about a model's planning. What it does
//! exercise is the real path a task takes — `hearth-agent` turn loop,
//! `hearth-session` append-only log, `hearth-tool` registry/executor/policy,
//! and the event rows a later reader folds.
//!
//! This is the product form of what used to be `crates/cli/examples/eval.rs`.
//! The example still exists as a thin wrapper, so `cargo run --example eval`
//! keeps working while the gated path uses `hearth eval`.

use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use hearth_agent::{
    Agent, EventLog, Options as AgentOptions, ToolResult as AgentToolResult, ToolRunner,
};
use hearth_core::EventType;
use hearth_llm::{Delta, Provider, Request, Role, Stream, ToolCallDelta, Usage};
use hearth_session::{Options as StoreOptions, Store};
use hearth_tool::{AllowAll, Call as ToolCall, DefaultLimits, Executor, ExecutorOptions, Registry};
use serde::Serialize;
use serde_json::{json, Value};

use crate::{one_line, EXIT_FAILURE, EXIT_OK, EXIT_USAGE};

pub const USAGE: &str = "usage: hearth eval [flags]

Run the deterministic agent-loop eval. A scripted provider drives the real
agent, session log, and tool executor; no network or model call is made.

Flags:
  --json            print one JSON object instead of the human report
  --list            list the task names and what each one exercises
  --task <name>     run only this task (also accepts --task=<name>)
  --live            use the configured real provider instead of the scripted one
  --model <id>      model override for --live
  --live-task <n>   run only this live task (read_file|write_file|answer)
  --keep            keep each task's temporary workspace and data dir
  -h, --help        print this message

exit: 0 every selected task passed, 1 a task failed, 2 usage error
";

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Options {
    json: bool,
    list: bool,
    task: Option<String>,
    keep: bool,
    live: bool,
    model: String,
    live_task: Option<String>,
}

fn parse(args: &[String], stderr: &mut dyn Write) -> Result<Options, i32> {
    let mut json = false;
    let mut list = false;
    let mut task: Option<String> = None;
    let mut keep = false;
    let mut live = false;
    let mut model = String::new();
    let mut live_task: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        match arg.as_str() {
            "--json" => json = true,
            "--list" => list = true,
            "--keep" => keep = true,
            "--live" => live = true,
            "--model" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(stderr, "hearth eval: --model needs a value\n\n{USAGE}");
                    return Err(EXIT_USAGE);
                };
                model = value.clone();
                index += 1;
            }
            "--live-task" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(stderr, "hearth eval: --live-task needs a value\n\n{USAGE}");
                    return Err(EXIT_USAGE);
                };
                live_task = Some(value.clone());
                index += 1;
            }
            "--task" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(stderr, "hearth eval: --task needs a value\n\n{USAGE}");
                    return Err(EXIT_USAGE);
                };
                if task.is_some() {
                    let _ = writeln!(
                        stderr,
                        "hearth eval: only one --task may be given\n\n{USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                if value.is_empty() {
                    let _ = writeln!(
                        stderr,
                        "hearth eval: --task needs a non-empty name\n\n{USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                task = Some(value.clone());
                index += 1;
            }
            other if other.starts_with("--task=") => {
                let value = &other["--task=".len()..];
                if task.is_some() {
                    let _ = writeln!(
                        stderr,
                        "hearth eval: only one --task may be given\n\n{USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                if value.is_empty() {
                    let _ = writeln!(
                        stderr,
                        "hearth eval: --task needs a non-empty name\n\n{USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                task = Some(value.to_string());
            }
            other if other.starts_with('-') => {
                let _ = writeln!(stderr, "hearth eval: unknown flag {other:?}\n\n{USAGE}");
                return Err(EXIT_USAGE);
            }
            other => {
                let _ = writeln!(
                    stderr,
                    "hearth eval: unexpected argument {:?}\n\n{USAGE}",
                    one_line(other)
                );
                return Err(EXIT_USAGE);
            }
        }
    }
    if list && task.is_some() {
        let _ = writeln!(
            stderr,
            "hearth eval: --list and --task cannot be combined\n\n{USAGE}"
        );
        return Err(EXIT_USAGE);
    }
    if !live && (!model.trim().is_empty() || live_task.is_some()) {
        let _ = writeln!(
            stderr,
            "hearth eval: --model and --live-task require --live\n\n{USAGE}"
        );
        return Err(EXIT_USAGE);
    }
    Ok(Options {
        json,
        list,
        task,
        keep,
        live,
        model,
        live_task,
    })
}

pub fn run(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    if crate::wants_help(args) {
        let _ = stdout.write_all(USAGE.as_bytes());
        return EXIT_OK;
    }
    let options = match parse(args, stderr) {
        Ok(options) => options,
        Err(code) => return code,
    };
    if options.list {
        return render_task_list(&options, stdout, stderr);
    }
    if options.live {
        return run_live(&options, stdout, stderr);
    }
    let selected = match select_tasks(options.task.as_deref(), stderr) {
        Ok(tasks) => tasks,
        Err(code) => return code,
    };
    let mut reports = Vec::with_capacity(selected.len());
    for task in &selected {
        reports.push(run_task(task, options.keep));
    }
    let passed = reports.iter().filter(|report| report.passed).count();
    let total = reports.len();

    if options.json {
        let doc = EvalReport {
            passed,
            total,
            tasks: &reports,
        };
        let code = crate::write_json(stdout, stderr, "eval", &doc);
        if code != EXIT_OK {
            return code;
        }
    } else {
        render_human(stdout, &reports, passed, total);
    }

    if passed == total {
        EXIT_OK
    } else {
        EXIT_FAILURE
    }
}

fn select_tasks(task: Option<&str>, stderr: &mut dyn Write) -> Result<Vec<Task>, i32> {
    let all = tasks();
    let Some(name) = task else {
        return Ok(all);
    };
    if !all.iter().any(|task| task.name == name) {
        let known = all
            .iter()
            .map(|task| task.name)
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            stderr,
            "hearth eval: unknown task {:?}; known: {known}",
            one_line(name)
        );
        return Err(EXIT_USAGE);
    }
    Ok(all.into_iter().filter(|task| task.name == name).collect())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct EvalReport<'a> {
    passed: usize,
    total: usize,
    tasks: &'a [Report],
}

#[derive(Debug, Serialize)]
struct TaskList {
    tasks: Vec<TaskInfo>,
}

#[derive(Debug, Serialize)]
struct TaskInfo {
    name: &'static str,
    description: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    task: &'static str,
    passed: bool,
    steps: usize,
    tool_calls: usize,
    tool_errors: usize,
    requests: usize,
    input_tokens: i64,
    output_tokens: i64,
    elapsed_ms: u64,
    model_ms: i64,
    final_text: String,
    error: Option<String>,
    failures: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kept_dir: Option<String>,
}

fn render_task_list(options: &Options, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    if options.live {
        if options.json {
            let doc = TaskList {
                tasks: live_tasks()
                    .iter()
                    .map(|task| TaskInfo {
                        name: task.name,
                        description: task.description,
                    })
                    .collect(),
            };
            return crate::write_json(stdout, stderr, "eval", &doc);
        }
        for task in live_tasks() {
            let _ = writeln!(stdout, "{:<22} {}", task.name, task.description);
        }
        return EXIT_OK;
    }
    if options.json {
        let doc = TaskList {
            tasks: tasks()
                .iter()
                .map(|task| TaskInfo {
                    name: task.name,
                    description: task.description,
                })
                .collect(),
        };
        return crate::write_json(stdout, stderr, "eval", &doc);
    }
    for task in tasks() {
        let _ = writeln!(stdout, "{:<22} {}", task.name, task.description);
    }
    EXIT_OK
}

fn render_human(stdout: &mut dyn Write, reports: &[Report], passed: usize, total: usize) {
    for report in reports {
        let _ = writeln!(
            stdout,
            "{} {} steps={} tools={} errors={} tokens={}/{} model={}ms wall={}ms",
            if report.passed { "PASS" } else { "FAIL" },
            report.task,
            report.steps,
            report.tool_calls,
            report.tool_errors,
            report.input_tokens,
            report.output_tokens,
            report.model_ms,
            report.elapsed_ms
        );
        for failure in &report.failures {
            let _ = writeln!(stdout, "  - {failure}");
        }
        if let Some(path) = &report.kept_dir {
            let _ = writeln!(stdout, "  kept: {path}");
        }
    }
    let _ = writeln!(stdout, "{passed}/{total} tasks passed");
}

/// One real-model task. The scripted tasks above assert exact tool timing; a
/// live model is allowed to answer differently, so these assert the outcome
/// (the file exists, the answer is right), not a fixed call count.
struct LiveTask {
    name: &'static str,
    description: &'static str,
    prompt: &'static str,
    final_contains: &'static str,
    check: fn(&Path) -> Result<(), String>,
}

fn live_tasks() -> Vec<LiveTask> {
    vec![
        LiveTask {
            name: "read_file",
            description: "the model reads a fixture through a real tool and answers with its word",
            prompt: "Read notes.txt with the read tool and tell me the single word in it.",
            final_contains: "hearth",
            check: no_check,
        },
        LiveTask {
            name: "write_file",
            description: "the model writes alpha.txt through a real file tool",
            prompt: "Write the exact text alpha followed by a newline into alpha.txt using the write tool, then say written.",
            final_contains: "",
            check: wrote_alpha,
        },
        LiveTask {
            name: "answer",
            description: "a plain answer with no tool call",
            prompt: "What is 6 times 7? Answer with the number only.",
            final_contains: "42",
            check: no_check,
        },
    ]
}

fn run_live(options: &Options, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let path = match hearth_config::default_path() {
        Ok(path) => path,
        Err(err) => {
            let _ = writeln!(stderr, "hearth eval: config: {}", err.message());
            return EXIT_FAILURE;
        }
    };
    let cfg = match hearth_config::Config::load(&path) {
        Ok(cfg) => cfg,
        Err(err) => {
            let _ = writeln!(stderr, "hearth eval: config: {}", err.message());
            return EXIT_FAILURE;
        }
    };
    let model = if options.model.trim().is_empty() {
        cfg.model.trim().to_string()
    } else {
        options.model.trim().to_string()
    };
    if model.is_empty() {
        let _ = writeln!(
            stderr,
            "hearth eval: no model configured; pass --model or set config.json model"
        );
        return EXIT_USAGE;
    }
    let (provider, _label) = match crate::build_provider(&cfg) {
        Ok(provider) => provider,
        Err(err) => {
            let _ = writeln!(stderr, "hearth eval: provider: {}", err.message());
            return EXIT_FAILURE;
        }
    };
    let mut selected = live_tasks();
    if let Some(name) = options.live_task.as_deref() {
        if !selected.iter().any(|task| task.name == name) {
            let known = selected
                .iter()
                .map(|task| task.name)
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(
                stderr,
                "hearth eval: unknown live task {:?}; known: {known}",
                one_line(name)
            );
            return EXIT_USAGE;
        }
        selected.retain(|task| task.name == name);
    }
    let mut reports = Vec::with_capacity(selected.len());
    for task in &selected {
        reports.push(run_live_task(
            task,
            &model,
            Arc::clone(&provider),
            options.keep,
        ));
    }
    let passed = reports.iter().filter(|report| report.passed).count();
    let total = reports.len();
    if options.json {
        let doc = EvalReport {
            passed,
            total,
            tasks: &reports,
        };
        let code = crate::write_json(stdout, stderr, "eval", &doc);
        if code != EXIT_OK {
            return code;
        }
    } else {
        render_human(stdout, &reports, passed, total);
    }
    if passed == total {
        EXIT_OK
    } else {
        EXIT_FAILURE
    }
}

fn run_live_task(task: &LiveTask, model: &str, provider: Arc<dyn Provider>, keep: bool) -> Report {
    let base = unique_base();
    let mut report = match run_live_task_inner(task, model, provider, &base) {
        Ok(report) => report,
        Err(message) => failed_live_report(task, message),
    };
    if keep {
        report.kept_dir = Some(base.to_string_lossy().into_owned());
    } else {
        let _ = fs::remove_dir_all(&base);
    }
    report
}

fn failed_live_report(task: &LiveTask, message: String) -> Report {
    Report {
        task: task.name,
        passed: false,
        steps: 0,
        tool_calls: 0,
        tool_errors: 0,
        requests: 0,
        input_tokens: 0,
        output_tokens: 0,
        elapsed_ms: 0,
        model_ms: 0,
        final_text: String::new(),
        error: Some(message.clone()),
        failures: vec![message],
        kept_dir: None,
    }
}

fn run_live_task_inner(
    task: &LiveTask,
    model: &str,
    provider: Arc<dyn Provider>,
    base: &Path,
) -> Result<Report, String> {
    let workspace = base.join("workspace");
    let data_dir = base.join("data");
    fs::create_dir_all(&workspace).map_err(|err| format!("create live workspace: {err}"))?;
    fs::create_dir_all(&data_dir).map_err(|err| format!("create live data dir: {err}"))?;
    fs::write(workspace.join("notes.txt"), "hearth\n")
        .map_err(|err| format!("write live fixture: {err}"))?;

    let log_path = data_dir.join("sessions").join("s_live_eval.jsonl");
    if let Some(sessions) = log_path.parent() {
        fs::create_dir_all(sessions).map_err(|err| format!("create live sessions: {err}"))?;
    }
    let store = Arc::new(
        Store::open(
            &log_path,
            StoreOptions {
                no_fsync: true,
                ..StoreOptions::default()
            },
        )
        .map_err(|err| format!("open live log: {}", err.message()))?,
    );
    let mut options = AgentOptions::new(
        provider,
        Arc::clone(&store) as Arc<dyn EventLog>,
        model,
        format!("s_live_eval_{}", task.name),
        workspace.to_string_lossy().into_owned(),
    );
    options.system =
        "You are running a small live eval task. Use a tool when the task names one.".to_string();
    options.tools = Some(make_tools(&workspace, &data_dir));
    options.max_steps = 10;
    options.dispatch = crate::telemetry::dispatch("s_live_eval", model, "live-eval");
    let agent =
        Agent::new(options).map_err(|err| format!("build live agent: {}", err.message()))?;

    let started = Instant::now();
    let (result, error) = agent.run(task.prompt);
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let stats = read_log(&store)?;
    let steps = result.steps;

    let mut failures = Vec::new();
    if let Some(err) = &error {
        failures.push(format!("agent error: {}", err.message()));
    }
    if result.reason != "completed" {
        failures.push(format!("reason is {}", result.reason));
    }
    if !task.final_contains.is_empty() && !result.text.contains(task.final_contains) {
        failures.push(format!(
            "final text {:?} lacks {:?}",
            result.text, task.final_contains
        ));
    }
    if let Err(message) = (task.check)(&workspace) {
        failures.push(message);
    }
    Ok(Report {
        task: task.name,
        passed: failures.is_empty(),
        steps,
        tool_calls: stats.tool_calls,
        tool_errors: stats.tool_errors,
        requests: stats.requests,
        input_tokens: stats.input_tokens,
        output_tokens: stats.output_tokens,
        elapsed_ms,
        model_ms: stats.model_ms,
        final_text: result.text,
        error: error.as_ref().map(|err| err.message().to_string()),
        failures,
        kept_dir: None,
    })
}

/// One scripted model step. The provider queue is per task, so a tool step and
/// its final answer cannot leak into the next task.
#[derive(Clone)]
enum Step {
    /// Call one tool, then wait for its result before the next step.
    Tool {
        name: &'static str,
        args: Value,
        usage: Usage,
    },
    /// Finish the turn with text.
    Final { text: &'static str, usage: Usage },
}

struct ScriptedProvider {
    steps: Mutex<VecDeque<Step>>,
    requests: Mutex<Vec<Request>>,
    usage: Mutex<Vec<Usage>>,
}

impl ScriptedProvider {
    fn new(steps: Vec<Step>) -> Self {
        Self {
            steps: Mutex::new(steps.into_iter().collect()),
            requests: Mutex::new(Vec::new()),
            usage: Mutex::new(Vec::new()),
        }
    }

    fn request_count(&self) -> usize {
        self.requests
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .len()
    }

    fn total_usage(&self) -> (i64, i64) {
        let usage = self
            .usage
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        (
            usage.iter().map(|u| u.input_tokens).sum(),
            usage.iter().map(|u| u.output_tokens).sum(),
        )
    }

    /// Whether a request after the first carries `needle` in a tool message.
    fn saw_tool_output(&self, needle: &str) -> bool {
        self.requests
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .iter()
            .skip(1)
            .any(|request| {
                request
                    .messages
                    .iter()
                    .any(|message| message.role == Role::Tool && message.content.contains(needle))
            })
    }
}

impl Provider for ScriptedProvider {
    fn stream(&self, req: &Request) -> hearth_core::Result<Box<dyn Stream>> {
        self.requests
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(req.clone());
        let step = self
            .steps
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .pop_front()
            .ok_or_else(|| {
                hearth_core::Error::new(hearth_core::ErrorKind::Invalid, "eval: no script left")
            })?;
        self.usage
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(step.usage());
        let mut deltas = Vec::new();
        match step {
            Step::Tool { name, args, usage } => {
                deltas.push(Delta {
                    tool_call: Some(ToolCallDelta {
                        index: 0,
                        id: format!("call_{}", self.request_count()),
                        name: name.to_string(),
                        args_fragment: args.to_string(),
                    }),
                    ..Default::default()
                });
                deltas.push(Delta {
                    usage: Some(usage),
                    stop_reason: Some("tool_calls".into()),
                    ..Default::default()
                });
            }
            Step::Final { text, usage } => {
                deltas.push(Delta {
                    text: text.to_string(),
                    usage: Some(usage),
                    stop_reason: Some("stop".into()),
                    ..Default::default()
                });
            }
        }
        Ok(Box::new(ScriptedStream {
            deltas: deltas.into_iter().collect(),
        }))
    }
}

impl Step {
    fn usage(&self) -> Usage {
        match self {
            Step::Tool { usage, .. } | Step::Final { usage, .. } => *usage,
        }
    }
}

struct ScriptedStream {
    deltas: VecDeque<Delta>,
}

impl Stream for ScriptedStream {
    fn recv(&mut self) -> hearth_core::Result<Option<Delta>> {
        Ok(self.deltas.pop_front())
    }
    fn close(&mut self) {}
}

struct Task {
    name: &'static str,
    description: &'static str,
    prompt: &'static str,
    steps: Vec<Step>,
    expected_tool_calls: usize,
    expected_tool_errors: usize,
    /// The second model request must carry this text in a `tool` message. This
    /// is what separates "the tool ran" from "the loop fed the result back".
    expected_tool_output: Option<&'static str>,
    final_contains: &'static str,
    /// Optional post-condition, e.g. "the file the tool wrote really exists".
    check: fn(&Path) -> Result<(), String>,
}

#[derive(Default)]
struct LogStats {
    events: usize,
    tool_calls: usize,
    tool_errors: usize,
    requests: usize,
    input_tokens: i64,
    output_tokens: i64,
    model_ms: i64,
}

fn usage(input: i64, output: i64) -> Usage {
    Usage {
        input_tokens: input,
        output_tokens: output,
        ..Default::default()
    }
}

fn no_check(_: &Path) -> Result<(), String> {
    Ok(())
}

fn wrote_alpha(workspace: &Path) -> Result<(), String> {
    let text = fs::read_to_string(workspace.join("alpha.txt")).map_err(|e| e.to_string())?;
    if text.trim() == "alpha" {
        Ok(())
    } else {
        Err(format!("alpha.txt contains {:?}", text))
    }
}

fn tasks() -> Vec<Task> {
    vec![
        Task {
            name: "read_one_file",
            description: "reads notes.txt and feeds the tool result back to the model",
            prompt: "Read notes.txt and tell me the word in it.",
            steps: vec![
                Step::Tool {
                    name: "fs_read",
                    args: json!({"path": "notes.txt"}),
                    usage: usage(11, 7),
                },
                Step::Final {
                    text: "hearth",
                    usage: usage(12, 3),
                },
            ],
            expected_tool_calls: 1,
            expected_tool_errors: 0,
            expected_tool_output: Some("hearth"),
            final_contains: "hearth",
            check: no_check,
        },
        Task {
            name: "write_one_file",
            description: "writes alpha.txt through the real executor and verifies it on disk",
            prompt: "Write alpha to alpha.txt.",
            steps: vec![
                Step::Tool {
                    name: "fs_write",
                    args: json!({"path": "alpha.txt", "content": "alpha\n"}),
                    usage: usage(10, 6),
                },
                Step::Final {
                    text: "written",
                    usage: usage(10, 3),
                },
            ],
            expected_tool_calls: 1,
            expected_tool_errors: 0,
            expected_tool_output: Some("alpha.txt"),
            final_contains: "written",
            check: wrote_alpha,
        },
        Task {
            name: "tool_error_is_visible",
            description: "a missing file becomes a visible tool error, not a skipped step",
            prompt: "Read missing.txt and tell me it is not there.",
            steps: vec![
                Step::Tool {
                    name: "fs_read",
                    args: json!({"path": "missing.txt"}),
                    usage: usage(9, 5),
                },
                Step::Final {
                    text: "not found",
                    usage: usage(10, 3),
                },
            ],
            expected_tool_calls: 1,
            expected_tool_errors: 1,
            expected_tool_output: Some("missing.txt"),
            final_contains: "not found",
            check: no_check,
        },
        Task {
            name: "answer_without_tool",
            description: "a plain answer path with no tool call",
            prompt: "What is 6 times 7? Answer only.",
            steps: vec![Step::Final {
                text: "42",
                usage: usage(8, 2),
            }],
            expected_tool_calls: 0,
            expected_tool_errors: 0,
            expected_tool_output: None,
            final_contains: "42",
            check: no_check,
        },
    ]
}

fn unique_base() -> PathBuf {
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("hearth-eval-{}-{n}", std::process::id()))
}

struct Runner {
    executor: Executor,
}

impl ToolRunner for Runner {
    fn specs(&self) -> Vec<hearth_llm::ToolSpec> {
        self.executor.specs()
    }

    fn parallel_safe(&self, name: &str) -> bool {
        self.executor.parallel_safe(name)
    }

    fn run(&self, call: hearth_llm::ToolCall) -> hearth_core::Result<AgentToolResult> {
        let call = ToolCall::from_tool_call(&call, self.executor.workspace());
        let result = self.executor.run(call);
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

fn make_tools(workspace: &Path, data_dir: &Path) -> Arc<dyn ToolRunner> {
    let mut options = hearth_tool::Options::new(DefaultLimits);
    options.data_dir = data_dir.to_path_buf();
    let registry = Registry::new(hearth_tool::all(&options));
    let executor = Executor::new(
        Arc::new(registry),
        ExecutorOptions {
            policy: Some(Arc::new(AllowAll) as Arc<dyn hearth_tool::Policy>),
            workspace: workspace.to_string_lossy().into_owned(),
            ..ExecutorOptions::default()
        },
    );
    Arc::new(Runner { executor })
}

fn read_log(store: &Store) -> Result<LogStats, String> {
    let mut stats = LogStats::default();
    store
        .read_from(0, |event| {
            stats.events += 1;
            if event.typ == EventType::TOOL_CALL.0 {
                stats.tool_calls += 1;
            }
            if event.typ == EventType::TOOL_RESULT.0
                && event
                    .payload
                    .as_ref()
                    .and_then(|payload| payload.get("ok"))
                    .and_then(Value::as_bool)
                    == Some(false)
            {
                stats.tool_errors += 1;
            }
            if event.typ == EventType::ASSISTANT_MESSAGE.0 {
                stats.requests += 1;
                if let Some(payload) = event.payload.as_ref() {
                    stats.model_ms += payload
                        .get("durationMs")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    if let Some(usage) = payload.get("usage") {
                        stats.input_tokens += usage
                            .get("inputTokens")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        stats.output_tokens += usage
                            .get("outputTokens")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                    }
                }
            }
            Ok(())
        })
        .map_err(|err| format!("read eval log: {}", err.message()))?;
    Ok(stats)
}

fn failed_report(task: &Task, message: String) -> Report {
    Report {
        task: task.name,
        passed: false,
        steps: 0,
        tool_calls: 0,
        tool_errors: 0,
        requests: 0,
        input_tokens: 0,
        output_tokens: 0,
        elapsed_ms: 0,
        model_ms: 0,
        final_text: String::new(),
        error: Some(message.clone()),
        failures: vec![message],
        kept_dir: None,
    }
}

fn run_task(task: &Task, keep: bool) -> Report {
    let base = unique_base();
    let mut report = match run_task_inner(task, &base) {
        Ok(report) => report,
        Err(message) => failed_report(task, message),
    };
    if keep {
        report.kept_dir = Some(base.to_string_lossy().into_owned());
    } else {
        let _ = fs::remove_dir_all(&base);
    }
    report
}

fn run_task_inner(task: &Task, base: &Path) -> Result<Report, String> {
    let workspace = base.join("workspace");
    let data_dir = base.join("data");
    fs::create_dir_all(&workspace).map_err(|err| format!("create eval workspace: {err}"))?;
    fs::create_dir_all(&data_dir).map_err(|err| format!("create eval data dir: {err}"))?;
    fs::write(workspace.join("notes.txt"), "hearth\n")
        .map_err(|err| format!("write eval fixture: {err}"))?;

    let provider = Arc::new(ScriptedProvider::new(task.steps.clone()));
    let log_path = data_dir.join("sessions").join("s_eval.jsonl");
    let sessions = log_path
        .parent()
        .ok_or_else(|| "eval log path has no parent".to_string())?;
    fs::create_dir_all(sessions).map_err(|err| format!("create eval sessions: {err}"))?;
    let store = Arc::new(
        Store::open(
            &log_path,
            StoreOptions {
                no_fsync: true,
                ..StoreOptions::default()
            },
        )
        .map_err(|err| format!("open eval log: {}", err.message()))?,
    );

    let mut options = AgentOptions::new(
        provider.clone(),
        Arc::clone(&store) as Arc<dyn EventLog>,
        "scripted-eval",
        "s_eval",
        workspace.to_string_lossy().into_owned(),
    );
    options.system = "You are an eval task. Use a tool when the task asks for one.".into();
    options.tools = Some(make_tools(&workspace, &data_dir));
    options.max_steps = 8;
    let agent =
        Agent::new(options).map_err(|err| format!("build eval agent: {}", err.message()))?;

    let started = Instant::now();
    let (result, error) = agent.run(task.prompt);
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let stats = read_log(&store)?;
    let (provider_in, provider_out) = provider.total_usage();

    let mut failures = Vec::new();
    let error_text = error.as_ref().map(|err| err.message().to_string());
    if let Some(message) = &error_text {
        failures.push(format!("agent error: {message}"));
    }
    if result.reason != "completed" {
        failures.push(format!("reason is {}", result.reason));
    }
    if !result.text.contains(task.final_contains) {
        failures.push(format!(
            "final text {:?} lacks {:?}",
            result.text, task.final_contains
        ));
    }
    if stats.tool_calls != task.expected_tool_calls {
        failures.push(format!(
            "tool calls {}, expected {}",
            stats.tool_calls, task.expected_tool_calls
        ));
    }
    if stats.tool_errors != task.expected_tool_errors {
        failures.push(format!(
            "tool errors {}, expected {}",
            stats.tool_errors, task.expected_tool_errors
        ));
    }
    if (stats.input_tokens, stats.output_tokens) != (provider_in, provider_out) {
        failures.push(format!(
            "the log recorded {}/{} tokens, the provider reported {provider_in}/{provider_out}",
            stats.input_tokens, stats.output_tokens
        ));
    }
    if let Some(needle) = task.expected_tool_output {
        if !provider.saw_tool_output(needle) {
            failures.push(format!(
                "the follow-up model request never saw tool output {needle:?}"
            ));
        }
    }
    if stats.events == 0 {
        failures.push("the run wrote no events".into());
    }
    if let Err(message) = (task.check)(&workspace) {
        failures.push(format!("check: {message}"));
    }

    Ok(Report {
        task: task.name,
        passed: failures.is_empty(),
        steps: result.steps,
        tool_calls: stats.tool_calls,
        tool_errors: stats.tool_errors,
        requests: provider.request_count(),
        input_tokens: stats.input_tokens,
        output_tokens: stats.output_tokens,
        elapsed_ms,
        model_ms: stats.model_ms,
        final_text: result.text,
        error: error_text,
        failures,
        kept_dir: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn help_prints_the_eval_usage() {
        let (code, stdout, stderr) = run_cli(&["--help"]);
        assert_eq!(code, 0);
        assert!(stderr.is_empty());
        assert!(stdout.starts_with("usage: hearth eval [flags]\n"));
        assert!(stdout.contains("scripted provider"));
    }

    #[test]
    fn list_names_every_task_without_running_one() {
        let (code, stdout, stderr) = run_cli(&["--list"]);
        assert_eq!(code, 0);
        assert!(stderr.is_empty(), "{stderr}");
        for name in [
            "read_one_file",
            "write_one_file",
            "tool_error_is_visible",
            "answer_without_tool",
        ] {
            assert!(stdout.contains(name), "missing {name}: {stdout}");
        }
        assert_eq!(stdout.lines().count(), 4);
    }

    #[test]
    fn list_json_is_a_task_table() {
        let (code, stdout, stderr) = run_cli(&["--list", "--json"]);
        assert_eq!(code, 0);
        assert!(stderr.is_empty(), "{stderr}");
        let value: Value = serde_json::from_str(&stdout).expect("json");
        let tasks = value["tasks"].as_array().expect("tasks");
        assert_eq!(tasks.len(), 4);
        assert_eq!(tasks[0]["name"], "read_one_file");
        assert!(tasks[0]["description"]
            .as_str()
            .unwrap_or("")
            .contains("notes.txt"));
    }

    #[test]
    fn unknown_task_is_a_usage_error_naming_the_known_tasks() {
        let (code, stdout, stderr) = run_cli(&["--task", "nope"]);
        assert_eq!(code, 2);
        assert!(stdout.is_empty());
        assert!(stderr.contains("unknown task"), "{stderr}");
        assert!(stderr.contains("read_one_file"), "{stderr}");
    }

    #[test]
    fn list_and_task_cannot_be_combined() {
        let (code, _stdout, stderr) = run_cli(&["--list", "--task", "read_one_file"]);
        assert_eq!(code, 2);
        assert!(stderr.contains("--list and --task"), "{stderr}");
    }

    #[test]
    fn one_task_goes_through_the_real_loop_and_reports_json() {
        let (code, stdout, stderr) = run_cli(&["--json", "--task", "read_one_file"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(stderr.is_empty(), "{stderr}");
        let value: Value = serde_json::from_str(&stdout).expect("json");
        assert_eq!(value["passed"], 1);
        assert_eq!(value["total"], 1);
        let tasks = value["tasks"].as_array().expect("tasks");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["task"], "read_one_file");
        assert_eq!(tasks[0]["passed"], true);
        assert_eq!(tasks[0]["steps"], 2);
        assert_eq!(tasks[0]["toolCalls"], 1);
        assert_eq!(tasks[0]["requests"], 2);
    }

    #[test]
    fn all_scripted_tasks_pass() {
        let (code, stdout, stderr) = run_cli(&["--json"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(stderr.is_empty(), "{stderr}");
        let value: Value = serde_json::from_str(&stdout).expect("json");
        assert_eq!(value["passed"], 4);
        assert_eq!(value["total"], 4);
        assert_eq!(value["tasks"].as_array().expect("tasks").len(), 4);
    }

    #[test]
    fn live_flags_require_live_and_live_list_names_real_tasks() {
        let (code, _stdout, stderr) = run_cli(&["--model", "x"]);
        assert_eq!(code, 2);
        assert!(stderr.contains("require --live"), "{stderr}");
        let (code, stdout, stderr) = run_cli(&["--list", "--live"]);
        assert_eq!(code, 0, "{stderr}");
        for name in ["read_file", "write_file", "answer"] {
            assert!(stdout.contains(name), "missing {name}: {stdout}");
        }
    }

    #[test]
    fn a_wrong_expectation_turns_into_a_failed_report() {
        let mut task = tasks().into_iter().next().expect("a task");
        task.name = "failing_expectation";
        task.expected_tool_calls = 99;
        let report = run_task(&task, false);
        assert!(!report.passed);
        assert_eq!(report.tool_calls, 1);
        assert!(
            report
                .failures
                .iter()
                .any(|failure| failure.contains("tool calls 1, expected 99")),
            "{:?}",
            report.failures
        );
    }
}
