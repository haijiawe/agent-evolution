//! General-task eval cards: one offline fixture check and one live runner.
//!
//! The eight cards under `tests/golden/general/` name a task, its inputs, its
//! allowed tools, its budget, and the checks its output must satisfy. The
//! offline half runs the checks against each card's own fixture. That proves
//! the card, fixture and checker agree; it does **not** prove a model can do the
//! task, so that report says `agent=not-run` out loud.
//!
//! The live half runs the same cards through the real agent loop, a configured
//! provider, the real tool executor and a temporary workspace. It filters the
//! tool surface to the card's `allowedTools`, enforces its tool-call budget, and
//! runs every check including the `liveOnly` ones. A live `PASS` is evidence
//! about one model on one machine, not a benchmark.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use agent_evolution_agent::{Agent, EventLog, Options as AgentOptions, ToolResult, ToolRunner};
use agent_evolution_llm::{Provider, ToolCall as LlmCall, ToolSpec};
use agent_evolution_session::{Options as StoreOptions, Store};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{one_line, EXIT_FAILURE, EXIT_OK, EXIT_USAGE};

static NEXT: AtomicU64 = AtomicU64::new(0);

const CARDS: [&str; 8] = [
    include_str!("../../../../tests/golden/general/g1-research.json"),
    include_str!("../../../../tests/golden/general/g2-document.json"),
    include_str!("../../../../tests/golden/general/g3-operation.json"),
    include_str!("../../../../tests/golden/general/g4-data.json"),
    include_str!("../../../../tests/golden/general/g5-long-task.json"),
    include_str!("../../../../tests/golden/general/g6-spreadsheet.json"),
    include_str!("../../../../tests/golden/general/g7-reconcile.json"),
    include_str!("../../../../tests/golden/general/g8-missing-input.json"),
];

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskCard {
    id: String,
    title: String,
    kind: String,
    summary: String,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    prompts: Vec<String>,
    allowed_tools: Vec<String>,
    budget: Budget,
    requires: Vec<String>,
    #[serde(default)]
    seeds: BTreeMap<String, String>,
    fixture: BTreeMap<String, String>,
    checks: Vec<Check>,
}

#[derive(Debug, Clone, Deserialize)]
struct Budget {
    steps: usize,
    #[serde(rename = "toolCalls")]
    tool_calls: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Check {
    Exists {
        path: String,
        #[serde(default, rename = "liveOnly")]
        live_only: bool,
    },
    Contains {
        path: String,
        text: String,
        #[serde(default, rename = "liveOnly")]
        live_only: bool,
    },
    MinBytes {
        path: String,
        bytes: u64,
        #[serde(default, rename = "liveOnly")]
        live_only: bool,
    },
    JsonEq {
        path: String,
        pointer: String,
        value: Value,
        #[serde(default, rename = "liveOnly")]
        live_only: bool,
    },
    CsvRows {
        path: String,
        rows: usize,
        #[serde(default, rename = "liveOnly")]
        live_only: bool,
    },
    /// Read a DOCX through the same reader `agent-evolution office read` uses, instead
    /// of trusting the model's own JSON report or a file-exists check.
    Docx {
        path: String,
        #[serde(default)]
        paragraphs: Option<usize>,
        #[serde(default)]
        tables: Option<usize>,
        #[serde(default, rename = "tableRows")]
        table_rows: Option<usize>,
        #[serde(default)]
        contains: Vec<String>,
        #[serde(default, rename = "liveOnly")]
        live_only: bool,
    },
    /// Read an XLSX through the same reader `agent-evolution office read` uses.
    Xlsx {
        path: String,
        #[serde(default)]
        sheets: Option<usize>,
        #[serde(default)]
        rows: Option<usize>,
        #[serde(default)]
        contains: Vec<String>,
        #[serde(default, rename = "liveOnly")]
        live_only: bool,
    },
    /// Run the current `agent-evolution` binary with these arguments in the workspace.
    /// This is the only check the agent cannot satisfy by writing a file: a
    /// command that the binary does not implement fails even if the agent
    /// fabricates the expected output file.
    Command {
        /// Report label, not a filesystem path.
        path: String,
        argv: Vec<String>,
        #[serde(default, rename = "expectExit")]
        expect_exit: Option<i32>,
        #[serde(default, rename = "stdoutContains")]
        stdout_contains: Vec<String>,
        #[serde(default, rename = "stderrContains")]
        stderr_contains: Vec<String>,
        #[serde(default, rename = "liveOnly")]
        live_only: bool,
    },
    NotExists {
        path: String,
        #[serde(default, rename = "liveOnly")]
        live_only: bool,
    },
}

impl Check {
    fn live_only(&self) -> bool {
        match self {
            Check::Exists { live_only, .. }
            | Check::Contains { live_only, .. }
            | Check::MinBytes { live_only, .. }
            | Check::JsonEq { live_only, .. }
            | Check::CsvRows { live_only, .. }
            | Check::Docx { live_only, .. }
            | Check::Xlsx { live_only, .. }
            | Check::Command { live_only, .. }
            | Check::NotExists { live_only, .. } => *live_only,
        }
    }

    fn path(&self) -> &str {
        match self {
            Check::Exists { path, .. }
            | Check::Contains { path, .. }
            | Check::MinBytes { path, .. }
            | Check::JsonEq { path, .. }
            | Check::CsvRows { path, .. }
            | Check::Docx { path, .. }
            | Check::Xlsx { path, .. }
            | Check::Command { path, .. }
            | Check::NotExists { path, .. } => path,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ListReport {
    mode: &'static str,
    agent_ran: bool,
    tasks: Vec<ListEntry>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ListEntry {
    id: String,
    title: String,
    kind: String,
    summary: String,
    prompt_turns: usize,
    allowed_tools: Vec<String>,
    requires: Vec<String>,
    steps: usize,
    tool_calls: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RunReport<'a> {
    mode: &'static str,
    agent_ran: bool,
    passed: usize,
    total: usize,
    tasks: &'a [TaskReport],
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskReport {
    id: String,
    title: String,
    passed: bool,
    checks: usize,
    skipped: usize,
    elapsed_ms: u64,
    failures: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kept_dir: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveRunReport<'a> {
    mode: &'static str,
    agent_ran: bool,
    model: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    recorded_at: Option<String>,
    repeat: usize,
    passed: usize,
    total: usize,
    tasks: &'a [LiveTaskReport],
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<BaselineReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gate: Option<GateReport>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GateReport {
    failed: bool,
    regressions: Vec<GateRegression>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GateRegression {
    id: String,
    baseline_passed: usize,
    baseline_total: usize,
    current_passed: usize,
    current_total: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HistoryView {
    mode: &'static str,
    dir: String,
    total: usize,
    skipped: usize,
    runs: Vec<HistoryEntry>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HistoryEntry {
    file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    recorded_at: Option<String>,
    model: String,
    repeat: usize,
    passed: usize,
    total: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BaselineReport {
    path: String,
    recorded: bool,
    model: String,
    repeat: usize,
    tasks: Vec<BaselineCard>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BaselineCard {
    id: String,
    passed: usize,
    total: usize,
    current_passed: usize,
    current_total: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveTaskReport {
    id: String,
    title: String,
    attempt: usize,
    passed: bool,
    checks: usize,
    steps: usize,
    tool_calls: usize,
    tool_errors: usize,
    input_tokens: i64,
    output_tokens: i64,
    elapsed_ms: u64,
    final_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    failures: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kept_dir: Option<String>,
}

pub fn run(
    json: bool,
    list: bool,
    task: Option<&str>,
    keep: bool,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    let cards = match cards() {
        Ok(cards) => cards,
        Err(message) => {
            let _ = writeln!(stderr, "agent-evolution eval: general cards: {message}");
            return EXIT_FAILURE;
        }
    };
    if list {
        if task.is_some() {
            let _ = writeln!(
                stderr,
                "agent-evolution eval: --general --list cannot be combined with --task"
            );
            return EXIT_USAGE;
        }
        return render_list(&cards, json, stdout, stderr);
    }
    let selected = match select(cards, task, stderr) {
        Ok(selected) => selected,
        Err(code) => return code,
    };
    let mut reports = Vec::with_capacity(selected.len());
    for card in &selected {
        reports.push(run_fixture(card, keep));
    }
    let passed = reports.iter().filter(|report| report.passed).count();
    let total = reports.len();
    if json {
        let doc = RunReport {
            mode: "general-offline",
            agent_ran: false,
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

/// Run the same cards through a real provider and the real tool executor.
///
/// Offline mode is the cheap gate: a live run against a broken card would
/// measure the card, not the model. The caller still has to ask for `--live`
/// explicitly; no default path spends tokens.
pub struct LiveOptions<'a> {
    pub json: bool,
    pub list: bool,
    pub task: Option<&'a str>,
    pub keep: bool,
    pub model_override: &'a str,
    pub repeat: usize,
    pub baseline: Option<&'a Path>,
    pub history: Option<&'a Path>,
    pub brief: Option<&'a Path>,
    pub gate: bool,
}

pub fn run_live(options: LiveOptions<'_>, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let LiveOptions {
        json,
        list,
        task,
        keep,
        model_override,
        repeat,
        baseline,
        history,
        brief,
        gate,
    } = options;
    if gate {
        let Some(path) = baseline else {
            let _ = writeln!(
                stderr,
                "agent-evolution eval: --gate requires --baseline <file>"
            );
            return EXIT_USAGE;
        };
        if !path.exists() {
            let _ = writeln!(
                stderr,
                "agent-evolution eval: --gate requires an existing baseline; record one first with --baseline"
            );
            return EXIT_USAGE;
        }
    }
    let cards = match cards() {
        Ok(cards) => cards,
        Err(message) => {
            let _ = writeln!(stderr, "agent-evolution eval: general cards: {message}");
            return EXIT_FAILURE;
        }
    };
    if list {
        if task.is_some() {
            let _ = writeln!(
                stderr,
                "agent-evolution eval: --general --list cannot be combined with --task"
            );
            return EXIT_USAGE;
        }
        return render_list(&cards, json, stdout, stderr);
    }
    let selected = match select(cards, task, stderr) {
        Ok(selected) => selected,
        Err(code) => return code,
    };
    let path = match agent_evolution_config::default_path() {
        Ok(path) => path,
        Err(err) => {
            let _ = writeln!(stderr, "agent-evolution eval: config: {}", err.message());
            return EXIT_FAILURE;
        }
    };
    let cfg = match agent_evolution_config::Config::load(&path) {
        Ok(cfg) => cfg,
        Err(err) => {
            let _ = writeln!(stderr, "agent-evolution eval: config: {}", err.message());
            return EXIT_FAILURE;
        }
    };
    let model = if model_override.trim().is_empty() {
        cfg.model.trim().to_string()
    } else {
        model_override.trim().to_string()
    };
    if model.is_empty() {
        let _ = writeln!(
            stderr,
            "agent-evolution eval: no model configured; pass --model or set config.json model"
        );
        return EXIT_USAGE;
    }
    let (provider, _label) = match crate::build_provider(&cfg) {
        Ok(provider) => provider,
        Err(err) => {
            let _ = writeln!(stderr, "agent-evolution eval: provider: {}", err.message());
            return EXIT_FAILURE;
        }
    };
    let mut reports = Vec::with_capacity(selected.len() * repeat);
    for attempt in 1..=repeat {
        for card in &selected {
            let mut report = run_live_card(card, &model, Arc::clone(&provider), keep);
            report.attempt = attempt;
            reports.push(report);
        }
    }
    let passed = reports.iter().filter(|report| report.passed).count();
    let total = reports.len();
    let baseline = match baseline {
        Some(path) => match baseline_report(path, &reports, repeat, &model) {
            Ok(report) => Some(report),
            Err(message) => {
                // The cards did run. If a baseline refuses this run (for
                // example it would have to record a failing run), keep the
                // history archive and improvement brief instead of losing the
                // evidence with the error path.
                if history.is_some() || brief.is_some() {
                    let doc = LiveRunReport {
                        mode: "general-live",
                        agent_ran: true,
                        model: &model,
                        recorded_at: Some(agent_evolution_market::store::now_rfc3339()),
                        repeat,
                        passed,
                        total,
                        tasks: &reports,
                        baseline: None,
                        gate: None,
                    };
                    if let Some(dir) = history {
                        if let Err(history_message) = write_history(dir, &doc) {
                            let _ = writeln!(
                                stderr,
                                "agent-evolution eval: history: {history_message}"
                            );
                            return EXIT_FAILURE;
                        }
                    }
                    if let Some(brief_dir) = brief {
                        if let Err(brief_message) = write_briefs(brief_dir, &doc) {
                            let _ =
                                writeln!(stderr, "agent-evolution eval: brief: {brief_message}");
                            return EXIT_FAILURE;
                        }
                    }
                }
                let _ = writeln!(stderr, "agent-evolution eval: baseline: {message}");
                return EXIT_USAGE;
            }
        },
        None => None,
    };
    let gate_report = if gate {
        Some(gate_report(baseline.as_ref()))
    } else {
        None
    };
    let doc = LiveRunReport {
        mode: "general-live",
        agent_ran: true,
        model: &model,
        recorded_at: Some(agent_evolution_market::store::now_rfc3339()),
        repeat,
        passed,
        total,
        tasks: &reports,
        baseline,
        gate: gate_report,
    };
    if let Some(dir) = history {
        if let Err(message) = write_history(dir, &doc) {
            let _ = writeln!(stderr, "agent-evolution eval: history: {message}");
            return EXIT_FAILURE;
        }
    }
    if let Some(record) = &doc.baseline {
        if record.recorded {
            if let Err(message) = write_baseline(&record.path, &doc) {
                let _ = writeln!(stderr, "agent-evolution eval: baseline: {message}");
                return EXIT_FAILURE;
            }
        }
    }
    if let Some(dir) = brief {
        if let Err(message) = write_briefs(dir, &doc) {
            let _ = writeln!(stderr, "agent-evolution eval: brief: {message}");
            return EXIT_FAILURE;
        }
    }
    if json {
        let code = crate::write_json(stdout, stderr, "eval", &doc);
        if code != EXIT_OK {
            return code;
        }
    } else {
        render_live_human(stdout, &doc);
    }
    let gate_failed = doc.gate.as_ref().is_some_and(|gate| gate.failed);
    if passed == total && !gate_failed {
        EXIT_OK
    } else {
        EXIT_FAILURE
    }
}

#[derive(Debug, Clone)]
struct CardCount {
    id: String,
    passed: usize,
    total: usize,
}

fn current_card_counts(reports: &[LiveTaskReport]) -> Vec<CardCount> {
    let mut order = Vec::new();
    let mut counts: BTreeMap<String, CardCount> = BTreeMap::new();
    for report in reports {
        let entry = counts.entry(report.id.clone()).or_insert_with(|| {
            order.push(report.id.clone());
            CardCount {
                id: report.id.clone(),
                passed: 0,
                total: 0,
            }
        });
        entry.total += 1;
        if report.passed {
            entry.passed += 1;
        }
    }
    order
        .into_iter()
        .filter_map(|id| counts.remove(&id))
        .collect()
}

fn is_regression(card: &BaselineCard) -> bool {
    let saved_rate = card.passed as u64 * card.current_total as u64;
    let current_rate = card.current_passed as u64 * card.total as u64;
    current_rate < saved_rate
}

fn gate_report(baseline: Option<&BaselineReport>) -> GateReport {
    let regressions = baseline
        .map(|baseline| {
            baseline
                .tasks
                .iter()
                .filter(|card| is_regression(card))
                .map(|card| GateRegression {
                    id: card.id.clone(),
                    baseline_passed: card.passed,
                    baseline_total: card.total,
                    current_passed: card.current_passed,
                    current_total: card.current_total,
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    GateReport {
        failed: !regressions.is_empty(),
        regressions,
    }
}

fn write_history(dir: &Path, doc: &LiveRunReport<'_>) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|err| format!("create {}: {err}", dir.display()))?;
    let stamp = doc
        .recorded_at
        .as_deref()
        .unwrap_or("unknown")
        .replace(':', "-");
    let model = sanitize_component(doc.model);
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!(
        "{stamp}-{}-{sequence:03}-{model}.json",
        std::process::id()
    ));
    let body = serde_json::to_string_pretty(doc)
        .map_err(|err| format!("encode {}: {err}", path.display()))?;
    fs::write(&path, body).map_err(|err| format!("write {}: {err}", path.display()))?;
    Ok(path)
}

/// Turn one live run into a self-contained improvement brief.
///
/// A failed check is otherwise a line in a terminal that scrolls away. The
/// brief keeps the failure, the model's final answer, the repro command and
/// the evidence path together, so a later turn can act on it without the
/// original terminal. It deliberately does not edit code or the task card:
/// the brief is evidence, not a verdict.
fn write_briefs(dir: &Path, doc: &LiveRunReport<'_>) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|err| format!("create {}: {err}", dir.display()))?;
    let stamp = doc
        .recorded_at
        .as_deref()
        .unwrap_or("unknown")
        .replace(':', "-");
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    let run_dir = dir.join(format!("{stamp}-{}-{sequence:03}", std::process::id()));
    fs::create_dir_all(&run_dir).map_err(|err| format!("create {}: {err}", run_dir.display()))?;

    let failed: Vec<&LiveTaskReport> = doc.tasks.iter().filter(|task| !task.passed).collect();
    let mut index = String::new();
    index.push_str("# Agent Evolution improvement brief\n\n");
    index.push_str(&format!("- Run: `{}`\n", doc.mode));
    index.push_str(&format!("- Model: `{}`\n", doc.model));
    index.push_str(&format!(
        "- Recorded: `{}`\n",
        doc.recorded_at.as_deref().unwrap_or("unknown")
    ));
    index.push_str(&format!("- Repeat: {}\n", doc.repeat));
    index.push_str(&format!("- Result: {}/{}\n", doc.passed, doc.total));
    let gate_state = match &doc.gate {
        Some(gate) if gate.failed => "failed",
        Some(_) => "passed",
        None => "not requested",
    };
    index.push_str(&format!("- Gate: {gate_state}\n\n"));

    if failed.is_empty() {
        index.push_str("No failed tasks. Nothing to improve from this run.\n");
    } else {
        index.push_str("## Failed tasks\n\n");
        for (position, task) in failed.iter().enumerate() {
            let name = format!(
                "{:02}-{}-a{}.md",
                position + 1,
                sanitize_component(&task.id),
                task.attempt
            );
            index.push_str(&format!(
                "- [{} attempt {}]({}) — {} failure(s)\n",
                task.id,
                task.attempt,
                name,
                task.failures.len()
            ));
            write_task_brief(&run_dir.join(&name), doc, task)?;
        }
    }

    if let Some(gate) = &doc.gate {
        if !gate.regressions.is_empty() {
            index.push_str("\n## Gate regressions\n\n");
            for card in &gate.regressions {
                index.push_str(&format!(
                    "- {}: {}/{} -> {}/{}\n",
                    card.id,
                    card.baseline_passed,
                    card.baseline_total,
                    card.current_passed,
                    card.current_total
                ));
            }
            index.push_str(
                "\nA gate regression with no failed card is a signal to check for flakiness \
                 or a reporting bug before changing the task.\n",
            );
        }
    }

    let index_path = run_dir.join("index.md");
    fs::write(&index_path, index)
        .map_err(|err| format!("write {}: {err}", index_path.display()))?;
    Ok(run_dir)
}

fn write_task_brief(
    path: &Path,
    doc: &LiveRunReport<'_>,
    task: &LiveTaskReport,
) -> Result<(), String> {
    let mut body = String::new();
    body.push_str(&format!("# {} — attempt {}\n\n", task.id, task.attempt));
    body.push_str(&format!("- Title: {}\n", task.title));
    body.push_str(&format!("- Task: `{}`\n", task.id));
    body.push_str(&format!("- Checks: {}\n", task.checks));
    body.push_str(&format!("- Steps: {}\n", task.steps));
    body.push_str(&format!("- Tool calls: {}\n", task.tool_calls));
    body.push_str(&format!("- Tool errors: {}\n", task.tool_errors));
    body.push_str(&format!(
        "- Tokens: {} input / {} output\n",
        task.input_tokens, task.output_tokens
    ));
    body.push_str(&format!("- Elapsed: {} ms\n", task.elapsed_ms));
    body.push_str(&format!(
        "- Kept workspace: {}\n\n",
        task.kept_dir
            .as_deref()
            .unwrap_or("not kept (`--keep` was not set)")
    ));

    body.push_str("## What failed\n\n");
    if task.failures.is_empty() {
        body.push_str("- The task did not pass, but the runner recorded no failure line.\n");
    } else {
        for failure in &task.failures {
            body.push_str(&format!("- {failure}\n"));
        }
    }
    if let Some(error) = &task.error {
        body.push_str(&format!("\nRunner error: `{error}`\n"));
    }

    body.push_str("\n## Final answer\n\n");
    body.push_str(&indent_block(&task.final_text));

    body.push_str("\n## Reproduce\n\n```\n");
    body.push_str(&format!(
        "agent-evolution eval --general --live --task {} --model {} --keep\n",
        task.id, doc.model
    ));
    body.push_str("```\n\n");
    body.push_str(
        "If the repro passes, run it a few times with `--repeat 3` before treating this as a \
         product bug; a flaky card needs a flake fix, not a stricter check.\n",
    );

    body.push_str("\n## Next actions\n\n");
    body.push_str(
        "1. Reproduce with `--keep` and read the retained workspace under the kept path.\n\
         2. Compare the failing check with the task card and its fixture; change the smallest \
         thing that explains the failure.\n\
         3. Add or tighten a regression check for the bug you found.\n\
         4. Rerun this card, then the full `agent-evolution eval --general --live --gate` run.\n\
         5. Never edit an expected value just to turn a red run green; if the expectation was \
         wrong, say why and record a new baseline.\n",
    );

    fs::write(path, body).map_err(|err| format!("write {}: {err}", path.display()))
}

fn indent_block(text: &str) -> String {
    const LIMIT: usize = 6000;
    let clipped: String = text.chars().take(LIMIT).collect();
    let truncated = clipped.len() < text.len();
    let mut out = String::new();
    if clipped.is_empty() {
        out.push_str("    (empty)\n");
    } else {
        for line in clipped.lines() {
            out.push_str("    ");
            out.push_str(line);
            out.push('\n');
        }
    }
    if truncated {
        out.push_str("\n    ... (truncated)\n");
    }
    out
}

fn sanitize_component(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

pub fn trend(json: bool, dir: &Path, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            let _ = writeln!(
                stderr,
                "agent-evolution eval: history: read {}: {err}",
                dir.display()
            );
            return EXIT_FAILURE;
        }
    };
    let mut files = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
            files.push(path);
        }
    }
    files.sort();

    let mut runs = Vec::new();
    let mut skipped = 0usize;
    for path in &files {
        let parsed = fs::read_to_string(path)
            .ok()
            .and_then(|body| serde_json::from_str::<Value>(&body).ok());
        let Some(value) = parsed else {
            skipped += 1;
            continue;
        };
        let total = value["total"].as_u64().unwrap_or(0) as usize;
        if total == 0 {
            skipped += 1;
            continue;
        }
        runs.push(HistoryEntry {
            file: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            recorded_at: value["recordedAt"].as_str().map(str::to_string),
            model: value["model"].as_str().unwrap_or("?").to_string(),
            repeat: value["repeat"].as_u64().unwrap_or(1) as usize,
            passed: value["passed"].as_u64().unwrap_or(0) as usize,
            total,
        });
    }
    let total = runs.len();
    if skipped > 0 {
        let _ = writeln!(
            stderr,
            "agent-evolution eval: history: skipped {skipped} unreadable file(s)"
        );
    }
    let shown = if total > 10 {
        runs.split_off(total - 10)
    } else {
        runs
    };
    if json {
        let view = HistoryView {
            mode: "general-history",
            dir: dir.to_string_lossy().into_owned(),
            total,
            skipped,
            runs: shown,
        };
        let code = crate::write_json(stdout, stderr, "eval", &view);
        if code != EXIT_OK {
            return code;
        }
    } else {
        let _ = writeln!(stdout, "history: {} ({total} runs)", dir.display());
        for entry in &shown {
            let stamp = entry.recorded_at.as_deref().unwrap_or(&entry.file);
            let _ = writeln!(
                stdout,
                "  {stamp}  {}  repeat={}  {}/{}",
                entry.model, entry.repeat, entry.passed, entry.total
            );
        }
        if total > shown.len() {
            let _ = writeln!(stdout, "  ... {} earlier run(s)", total - shown.len());
        }
    }
    if total == 0 && !files.is_empty() {
        EXIT_FAILURE
    } else {
        EXIT_OK
    }
}

fn baseline_report(
    path: &Path,
    reports: &[LiveTaskReport],
    repeat: usize,
    model: &str,
) -> Result<BaselineReport, String> {
    let current = current_card_counts(reports);
    let shown = path.to_string_lossy().into_owned();
    if !path.exists() {
        if reports.iter().any(|report| !report.passed) {
            return Err(format!(
                "refusing to record a baseline from a failing run; keep the JSON instead of {}",
                shown
            ));
        }
        return Ok(BaselineReport {
            path: shown,
            recorded: true,
            model: model.to_string(),
            repeat,
            tasks: current
                .into_iter()
                .map(|card| BaselineCard {
                    id: card.id,
                    passed: card.passed,
                    total: card.total,
                    current_passed: card.passed,
                    current_total: card.total,
                })
                .collect(),
        });
    }

    let body = fs::read_to_string(path).map_err(|err| format!("read {}: {err}", path.display()))?;
    let doc: Value = serde_json::from_str(&body)
        .map_err(|err| format!("{} is not JSON: {err}", path.display()))?;
    if doc["mode"] != "general-live" {
        return Err(format!("{} is not a general-live report", path.display()));
    }
    let baseline_model = doc["model"]
        .as_str()
        .ok_or_else(|| format!("{} has no model", path.display()))?;
    if baseline_model != model {
        return Err(format!(
            "baseline was recorded with {baseline_model:?}, current model is {model:?}; use a separate baseline path"
        ));
    }
    let baseline_repeat = doc["repeat"].as_u64().unwrap_or(1) as usize;
    let mut saved: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for task in doc["tasks"].as_array().into_iter().flatten() {
        let Some(id) = task["id"].as_str() else {
            continue;
        };
        let entry = saved.entry(id.to_string()).or_insert((0, 0));
        entry.1 += 1;
        if task["passed"].as_bool().unwrap_or(false) {
            entry.0 += 1;
        }
    }
    if saved.is_empty() {
        return Err(format!("{} has no task results", path.display()));
    }
    for card in &current {
        if !saved.contains_key(&card.id) {
            return Err(format!(
                "{} has no result for {}; record a new baseline for this card set",
                path.display(),
                card.id
            ));
        }
    }
    Ok(BaselineReport {
        path: shown,
        recorded: false,
        model: model.to_string(),
        repeat: baseline_repeat,
        tasks: current
            .into_iter()
            .map(|card| {
                let (passed, total) = saved.get(&card.id).copied().unwrap_or((0, 0));
                BaselineCard {
                    id: card.id,
                    passed,
                    total,
                    current_passed: card.passed,
                    current_total: card.total,
                }
            })
            .collect(),
    })
}

fn write_baseline(path: &str, doc: &LiveRunReport<'_>) -> Result<(), String> {
    let path = Path::new(path);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("create {}: {err}", parent.display()))?;
        }
    }
    let body =
        serde_json::to_string_pretty(doc).map_err(|err| format!("encode baseline: {err}"))?;
    fs::write(path, body).map_err(|err| format!("write {}: {err}", path.display()))
}

fn run_live_card(
    card: &TaskCard,
    model: &str,
    provider: Arc<dyn Provider>,
    keep: bool,
) -> LiveTaskReport {
    let started = Instant::now();
    let base = unique_base();
    let mut report = match run_live_card_inner(card, model, provider, &base) {
        Ok(report) => report,
        Err(message) => LiveTaskReport {
            id: card.id.clone(),
            title: card.title.clone(),
            attempt: 0,
            passed: false,
            checks: 0,
            steps: 0,
            tool_calls: 0,
            tool_errors: 0,
            input_tokens: 0,
            output_tokens: 0,
            elapsed_ms: 0,
            final_text: String::new(),
            error: Some(message.clone()),
            failures: vec![message],
            kept_dir: None,
        },
    };
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    if keep {
        report.kept_dir = Some(base.to_string_lossy().into_owned());
    } else {
        let _ = fs::remove_dir_all(&base);
    }
    report
}

fn run_live_card_inner(
    card: &TaskCard,
    model: &str,
    provider: Arc<dyn Provider>,
    base: &Path,
) -> Result<LiveTaskReport, String> {
    let workspace = base.join("workspace");
    let data_dir = base.join("data");
    fs::create_dir_all(&workspace).map_err(|err| format!("create live workspace: {err}"))?;
    fs::create_dir_all(&data_dir).map_err(|err| format!("create live data dir: {err}"))?;
    for (path, text) in &card.seeds {
        write_relative(&workspace, path, text)?;
    }
    if card.allowed_tools.iter().any(|tool| tool == "shell") {
        install_agent_evolution_shim(&workspace)?;
    }

    let inner = crate::evalcmd::ToolFactory::plain().build(&workspace, &data_dir);
    verify_allowed_tools(inner.as_ref(), &card.allowed_tools)?;
    let tools = Arc::new(CardTools::new(
        inner,
        &card.allowed_tools,
        card.budget.tool_calls,
    ));

    let log_path = data_dir
        .join("sessions")
        .join(format!("s_{}.jsonl", card.id.to_ascii_lowercase()));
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

    let prompts: Vec<String> = if card.prompts.is_empty() {
        card.prompt.iter().cloned().collect()
    } else {
        card.prompts.clone()
    };
    let session = format!("s_general_{}", card.id.to_ascii_lowercase());
    let mut steps = 0;
    let mut final_text = String::new();
    let mut error = None;
    for prompt in &prompts {
        let mut options = AgentOptions::new(
            Arc::clone(&provider),
            Arc::clone(&store) as Arc<dyn EventLog>,
            model,
            session.clone(),
            workspace.to_string_lossy().into_owned(),
        );
        options.system = live_system(card, &workspace);
        options.tools = Some(Arc::clone(&tools) as Arc<dyn ToolRunner>);
        options.max_steps = card.budget.steps;
        options.dispatch = crate::telemetry::dispatch(&session, model, "general-eval");
        let agent = match Agent::new(options) {
            Ok(agent) => agent,
            Err(err) => {
                error = Some(format!("build agent: {}", err.message()));
                break;
            }
        };
        let (result, turn_error) = agent.run(prompt);
        steps += result.steps;
        if let Some(err) = turn_error {
            error = Some(format!("agent error: {}", err.message()));
            break;
        }
        if result.reason != "completed" {
            error = Some(format!("turn reason is {}", result.reason));
            break;
        }
        final_text = result
            .final_answer
            .clone()
            .unwrap_or_else(|| result.last_text.clone());
    }

    let stats = crate::evalcmd::read_log(&store)?;
    let (checks, _, check_failures) = run_checks(&workspace, &card.checks, false);
    let mut failures = Vec::new();
    if let Some(message) = &error {
        failures.push(message.clone());
    }
    failures.extend(tools.violations());
    failures.extend(check_failures);
    Ok(LiveTaskReport {
        id: card.id.clone(),
        title: card.title.clone(),
        attempt: 0,
        passed: failures.is_empty(),
        checks,
        steps,
        tool_calls: stats.tool_calls,
        tool_errors: stats.tool_errors,
        input_tokens: stats.input_tokens,
        output_tokens: stats.output_tokens,
        elapsed_ms: 0,
        final_text,
        error,
        failures,
        kept_dir: None,
    })
}

fn live_system(card: &TaskCard, workspace: &Path) -> String {
    let exe = std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "agent-evolution".to_string());
    format!(
        "You are running general-agent acceptance card {} ({}). Work only inside the \
         workspace {}. Use the tools you are offered. This card allows at most {} steps \
         and {} tool calls; a call outside `allowedTools` or beyond the budget is refused \
         and fails the card. Do not claim work you did not do: the files are the evidence. \
         The agent-evolution executable is at {}.",
        card.id,
        card.title,
        workspace.display(),
        card.budget.steps,
        card.budget.tool_calls,
        exe
    )
}

fn verify_allowed_tools(inner: &dyn ToolRunner, allowed: &[String]) -> Result<(), String> {
    let available: BTreeSet<String> = inner.specs().into_iter().map(|spec| spec.name).collect();
    let missing: Vec<&str> = allowed
        .iter()
        .map(String::as_str)
        .filter(|name| !available.contains(*name))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "card allows tools the registry does not offer: {}; available: {}",
        missing.join(", "),
        available.into_iter().collect::<Vec<_>>().join(", ")
    ))
}

fn install_agent_evolution_shim(workspace: &Path) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|err| format!("resolve current executable for the agent-evolution shim: {err}"))?;
    let exe = exe.to_string_lossy();
    #[cfg(windows)]
    let (name, body) = (
        "agent-evolution.cmd",
        format!("@echo off\r\n\"{exe}\" %*\r\n"),
    );
    #[cfg(not(windows))]
    let (name, body) = (
        "agent-evolution",
        format!("#!/bin/sh\nexec \"{exe}\" \"$@\"\n"),
    );
    let path = workspace.join(name);
    fs::write(&path, body).map_err(|err| format!("write {}: {err}", path.display()))?;
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&path)
            .map_err(|err| format!("stat {}: {err}", path.display()))?
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions)
            .map_err(|err| format!("chmod {}: {err}", path.display()))?;
    }
    Ok(())
}

/// The real runner, narrowed to one card's `allowedTools` and tool-call budget.
///
/// Denials are tool errors, not process errors: the model sees why a call did
/// not run and can still finish. Every denial is also recorded, because a card
/// that silently tolerated an out-of-contract tool call would be measuring the
/// wrong thing.
struct CardTools {
    inner: Arc<dyn ToolRunner>,
    allowed: BTreeSet<String>,
    budget: usize,
    calls: Mutex<usize>,
    violations: Mutex<Vec<String>>,
}

impl CardTools {
    fn new(inner: Arc<dyn ToolRunner>, allowed: &[String], budget: usize) -> Self {
        Self {
            inner,
            allowed: allowed.iter().cloned().collect(),
            budget,
            calls: Mutex::new(0),
            violations: Mutex::new(Vec::new()),
        }
    }

    fn violations(&self) -> Vec<String> {
        self.violations
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    fn violate(&self, code: &'static str, message: String) -> ToolResult {
        {
            let mut violations = self
                .violations
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if !violations.iter().any(|existing| existing == &message) {
                violations.push(message.clone());
            }
        }
        ToolResult {
            output: message,
            is_error: true,
            code: code.to_string(),
            ..ToolResult::default()
        }
    }

    fn run_guarded(
        &self,
        call: LlmCall,
        workspace: Option<&str>,
    ) -> agent_evolution_core::Result<ToolResult> {
        let name = call.name.clone();
        {
            let mut calls = self
                .calls
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if *calls >= self.budget {
                return Ok(self.violate(
                    "tool_budget_exhausted",
                    format!(
                        "tool call refused: this card allows at most {} calls, and that budget is spent",
                        self.budget
                    ),
                ));
            }
            *calls += 1;
        }
        if !self.allowed.contains(&name) {
            return Ok(self.violate(
                "tool_not_allowed",
                format!(
                    "tool {:?} is not in this card's allowedTools; allowed: {}",
                    name,
                    self.allowed.iter().cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        match workspace {
            Some(workspace) => self.inner.run_in(call, workspace),
            None => self.inner.run(call),
        }
    }
}

impl ToolRunner for CardTools {
    fn specs(&self) -> Vec<ToolSpec> {
        self.inner
            .specs()
            .into_iter()
            .filter(|spec| self.allowed.contains(&spec.name))
            .collect()
    }

    fn run(&self, call: LlmCall) -> agent_evolution_core::Result<ToolResult> {
        self.run_guarded(call, None)
    }

    fn run_in(&self, call: LlmCall, workspace: &str) -> agent_evolution_core::Result<ToolResult> {
        self.run_guarded(call, Some(workspace))
    }

    fn parallel_safe(&self, name: &str) -> bool {
        self.allowed.contains(name) && self.inner.parallel_safe(name)
    }
}

fn render_live_human(stdout: &mut dyn Write, doc: &LiveRunReport<'_>) {
    let reports = doc.tasks;
    let repeat = doc.repeat;
    let passed = doc.passed;
    let total = doc.total;
    let model = doc.model;
    for report in reports {
        let attempt = if repeat > 1 {
            format!("#{}/{} ", report.attempt, repeat)
        } else {
            String::new()
        };
        let _ = writeln!(
            stdout,
            "{} live {}{} {:<11} checks={} steps={} tools={} errors={} tokens={}/{} wall={}ms  {}",
            if report.passed { "PASS" } else { "FAIL" },
            attempt,
            report.id,
            report.title,
            report.checks,
            report.steps,
            report.tool_calls,
            report.tool_errors,
            report.input_tokens,
            report.output_tokens,
            report.elapsed_ms,
            if report.passed { "" } else { "see failures" }
        );
        for failure in &report.failures {
            let _ = writeln!(stdout, "  - {failure}");
        }
        if let Some(path) = &report.kept_dir {
            let _ = writeln!(stdout, "  kept: {path}");
        }
    }
    if repeat > 1 {
        let _ = writeln!(
            stdout,
            "{passed}/{total} live attempts passed (repeat={repeat}); model={model}"
        );
        let counts = current_card_counts(reports);
        let mut per_card = Vec::new();
        for card in &counts {
            per_card.push(format!("{} {}/{}", card.id, card.passed, card.total));
        }
        let _ = writeln!(stdout, "per card: {}", per_card.join(", "));
    } else {
        let _ = writeln!(stdout, "{passed}/{total} live tasks passed; model={model}");
    }
    if let Some(baseline) = doc.baseline.as_ref() {
        if baseline.recorded {
            let _ = writeln!(stdout, "baseline recorded: {}", baseline.path);
        } else {
            let _ = writeln!(
                stdout,
                "baseline: {} (model={}, repeat={})",
                baseline.path, baseline.model, baseline.repeat
            );
            for card in &baseline.tasks {
                let saved_rate = card.passed as u64 * card.current_total as u64;
                let current_rate = card.current_passed as u64 * card.total as u64;
                let mark = match current_rate.cmp(&saved_rate) {
                    std::cmp::Ordering::Less => " (down)",
                    std::cmp::Ordering::Greater => " (up)",
                    std::cmp::Ordering::Equal => "",
                };
                let _ = writeln!(
                    stdout,
                    "  {} {}/{} -> {}/{}{}",
                    card.id, card.passed, card.total, card.current_passed, card.current_total, mark
                );
            }
        }
    }
    if let Some(gate) = doc.gate.as_ref() {
        if gate.failed {
            let _ = writeln!(stdout, "gate: FAIL");
            for regression in &gate.regressions {
                let _ = writeln!(
                    stdout,
                    "  - {} {}/{} is below baseline {}/{}",
                    regression.id,
                    regression.current_passed,
                    regression.current_total,
                    regression.baseline_passed,
                    regression.baseline_total
                );
            }
        } else {
            let _ = writeln!(stdout, "gate: pass");
        }
    }
}

fn cards() -> Result<Vec<TaskCard>, String> {
    if let Some(dir) = general_card_dir() {
        return cards_from_dir(&dir);
    }
    cards_from_texts(CARDS.iter().map(|text| (*text).to_string()).collect())
}

/// A checkout may grow its own cards after the binary was compiled. Prefer the
/// `tests/golden/general` directory of the nearest checkout above the working
/// directory, and fall back to the embedded eight for an installed binary that
/// is not sitting in a repository.
fn general_card_dir() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("AGENT_EVOLUTION_GENERAL_CARDS") {
        let path = PathBuf::from(path);
        if path.is_dir() {
            return Some(path);
        }
        return None;
    }
    let cwd = std::env::current_dir().ok()?;
    for ancestor in cwd.ancestors() {
        let candidate = ancestor.join("tests").join("golden").join("general");
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

fn cards_from_dir(dir: &Path) -> Result<Vec<TaskCard>, String> {
    let mut texts = Vec::new();
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|err| format!("read {}: {err}", dir.display()))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(|name| name != "baseline.json")
                .unwrap_or(false)
        })
        .collect();
    entries.sort();
    for path in entries {
        let text =
            fs::read_to_string(&path).map_err(|err| format!("read {}: {err}", path.display()))?;
        texts.push((path.display().to_string(), text));
    }
    if texts.is_empty() {
        return Err(format!("no general cards in {}", dir.display()));
    }
    cards_from_named_texts(texts)
}

fn cards_from_texts(texts: Vec<String>) -> Result<Vec<TaskCard>, String> {
    cards_from_named_texts(
        texts
            .into_iter()
            .enumerate()
            .map(|(index, text)| (format!("card {}", index + 1), text))
            .collect(),
    )
}

fn cards_from_named_texts(texts: Vec<(String, String)>) -> Result<Vec<TaskCard>, String> {
    let mut cards = Vec::with_capacity(texts.len());
    let mut ids = BTreeMap::new();
    for (index, (name, text)) in texts.iter().enumerate() {
        let card: TaskCard =
            serde_json::from_str(text).map_err(|err| format!("{name} does not parse: {err}"))?;
        if card.id.trim().is_empty() {
            return Err(format!("{name} has an empty id"));
        }
        if ids.insert(card.id.clone(), index).is_some() {
            return Err(format!("card id {:?} is used twice", card.id));
        }
        if card.prompt.is_none() && card.prompts.is_empty() {
            return Err(format!("card {} has no prompt", card.id));
        }
        if card.checks.is_empty() {
            return Err(format!("card {} has no checks", card.id));
        }
        cards.push(card);
    }
    Ok(cards)
}

fn select(
    cards: Vec<TaskCard>,
    task: Option<&str>,
    stderr: &mut dyn Write,
) -> Result<Vec<TaskCard>, i32> {
    let Some(name) = task else {
        return Ok(cards);
    };
    let wanted = name.trim().to_ascii_uppercase();
    if !cards.iter().any(|card| card.id == wanted) {
        let known = cards
            .iter()
            .map(|card| card.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            stderr,
            "agent-evolution eval: unknown general task {:?}; known: {known}",
            one_line(name)
        );
        return Err(EXIT_USAGE);
    }
    Ok(cards.into_iter().filter(|card| card.id == wanted).collect())
}

fn render_list(
    cards: &[TaskCard],
    json: bool,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    let tasks = cards
        .iter()
        .map(|card| ListEntry {
            id: card.id.clone(),
            title: card.title.clone(),
            kind: card.kind.clone(),
            summary: card.summary.clone(),
            prompt_turns: if card.prompts.is_empty() {
                usize::from(card.prompt.is_some())
            } else {
                card.prompts.len()
            },
            allowed_tools: card.allowed_tools.clone(),
            requires: card.requires.clone(),
            steps: card.budget.steps,
            tool_calls: card.budget.tool_calls,
        })
        .collect();
    if json {
        let doc = ListReport {
            mode: "general",
            agent_ran: false,
            tasks,
        };
        crate::write_json(stdout, stderr, "eval", &doc)
    } else {
        for task in &tasks {
            let _ = writeln!(
                stdout,
                "{:<4} {:<11} turns={} steps={} tools={}  {}",
                task.id, task.kind, task.prompt_turns, task.steps, task.tool_calls, task.title
            );
            let _ = writeln!(
                stdout,
                "     requires: {}",
                if task.requires.is_empty() {
                    "none".to_string()
                } else {
                    task.requires.join(", ")
                }
            );
        }
        EXIT_OK
    }
}

fn run_fixture(card: &TaskCard, keep: bool) -> TaskReport {
    let started = Instant::now();
    let base = unique_base();
    let result = run_fixture_inner(card, &base);
    let (checks, skipped, failures) = match result {
        Ok(counts) => counts,
        Err(message) => (0, 0, vec![message]),
    };
    let mut report = TaskReport {
        id: card.id.clone(),
        title: card.title.clone(),
        passed: failures.is_empty(),
        checks,
        skipped,
        elapsed_ms: started.elapsed().as_millis() as u64,
        failures,
        kept_dir: None,
    };
    if keep {
        report.kept_dir = Some(base.to_string_lossy().into_owned());
    } else {
        let _ = fs::remove_dir_all(&base);
    }
    report
}

fn run_fixture_inner(card: &TaskCard, base: &Path) -> Result<(usize, usize, Vec<String>), String> {
    let workspace = base.join("workspace");
    fs::create_dir_all(&workspace)
        .map_err(|err| format!("create {}: {err}", workspace.display()))?;
    for (path, text) in &card.seeds {
        write_relative(&workspace, path, text)?;
    }
    for (path, text) in &card.fixture {
        write_relative(&workspace, path, text)?;
    }
    Ok(run_checks(&workspace, &card.checks, true))
}

fn run_checks(workspace: &Path, checks: &[Check], skip_live: bool) -> (usize, usize, Vec<String>) {
    let mut ran = 0;
    let mut skipped = 0;
    let mut failures = Vec::new();
    for check in checks {
        if skip_live && check.live_only() {
            skipped += 1;
            continue;
        }
        ran += 1;
        if let Err(message) = run_check(workspace, check) {
            failures.push(format!("{}: {message}", check.path()));
        }
    }
    (ran, skipped, failures)
}

fn run_check(workspace: &Path, check: &Check) -> Result<(), String> {
    let path = workspace_path(workspace, check.path())?;
    match check {
        Check::Exists { .. } => {
            if path.is_file() {
                Ok(())
            } else {
                Err("the file does not exist".to_string())
            }
        }
        Check::Contains { text, .. } => {
            let body = read_text(&path)?;
            if body.contains(text) {
                Ok(())
            } else {
                Err(format!("the text does not contain {text:?}"))
            }
        }
        Check::MinBytes { bytes, .. } => {
            let size = fs::metadata(&path)
                .map_err(|err| format!("stat {}: {err}", path.display()))?
                .len();
            if size >= *bytes {
                Ok(())
            } else {
                Err(format!(
                    "the file is {size} bytes, below the {bytes}-byte floor"
                ))
            }
        }
        Check::JsonEq { pointer, value, .. } => {
            let body = read_text(&path)?;
            let doc: Value = serde_json::from_str(&body)
                .map_err(|err| format!("the file is not JSON: {err}"))?;
            let actual = doc
                .pointer(pointer)
                .ok_or_else(|| format!("the JSON has no value at {pointer}"))?;
            if actual == value {
                Ok(())
            } else {
                Err(format!("at {pointer} expected {value}, found {actual}"))
            }
        }
        Check::CsvRows { rows, .. } => {
            let body = read_text(&path)?;
            let data_rows = body
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count()
                .saturating_sub(1);
            if data_rows == *rows {
                Ok(())
            } else {
                Err(format!(
                    "the CSV has {data_rows} data rows, expected {rows}"
                ))
            }
        }
        Check::Docx {
            paragraphs,
            tables,
            table_rows,
            contains,
            ..
        } => {
            let summary = crate::officefmt::read(&path)
                .map_err(|err| format!("the file is not a readable DOCX: {err}"))?;
            if let Some(expected) = paragraphs {
                if summary.paragraphs.len() != *expected {
                    return Err(format!(
                        "the DOCX has {} body paragraphs, expected {expected}",
                        summary.paragraphs.len()
                    ));
                }
            }
            if let Some(expected) = tables {
                if summary.tables.len() != *expected {
                    return Err(format!(
                        "the DOCX has {} tables, expected {expected}",
                        summary.tables.len()
                    ));
                }
            }
            if let Some(expected) = table_rows {
                let actual = summary.tables.first().map(Vec::len).unwrap_or(0);
                if actual != *expected {
                    return Err(format!(
                        "the first DOCX table has {actual} rows, expected {expected}"
                    ));
                }
            }
            if !contains.is_empty() {
                let mut text = summary.paragraphs.join("\n");
                for table in &summary.tables {
                    for row in table {
                        text.push('\n');
                        text.push_str(&row.join("\t"));
                    }
                }
                for needle in contains {
                    if !text.contains(needle) {
                        return Err(format!("the DOCX text does not contain {needle:?}"));
                    }
                }
            }
            Ok(())
        }
        Check::Xlsx {
            sheets,
            rows,
            contains,
            ..
        } => {
            let summary = crate::officefmt::read(&path)
                .map_err(|err| format!("the file is not a readable XLSX: {err}"))?;
            if let Some(expected) = sheets {
                if summary.sheets.len() != *expected {
                    return Err(format!(
                        "the XLSX has {} sheets, expected {expected}",
                        summary.sheets.len()
                    ));
                }
            }
            if let Some(expected) = rows {
                let actual = summary
                    .sheets
                    .first()
                    .map(|sheet| sheet.rows.len())
                    .unwrap_or(0);
                if actual != *expected {
                    return Err(format!(
                        "the first XLSX sheet has {actual} rows, expected {expected}"
                    ));
                }
            }
            if !contains.is_empty() {
                let mut text = summary
                    .sheets
                    .iter()
                    .map(|sheet| sheet.name.clone())
                    .collect::<Vec<_>>()
                    .join("\n");
                for sheet in &summary.sheets {
                    for row in &sheet.rows {
                        text.push('\n');
                        text.push_str(&row.join("\t"));
                    }
                }
                for needle in contains {
                    if !text.contains(needle) {
                        return Err(format!("the XLSX text does not contain {needle:?}"));
                    }
                }
            }
            Ok(())
        }
        Check::Command {
            argv,
            expect_exit,
            stdout_contains,
            stderr_contains,
            ..
        } => {
            let exe = std::env::current_exe()
                .map_err(|err| format!("cannot find the current agent-evolution binary: {err}"))?;
            let output = std::process::Command::new(&exe)
                .args(argv)
                .current_dir(workspace)
                .output()
                .map_err(|err| format!("cannot run {}: {err}", exe.display()))?;
            let code = output.status.code().unwrap_or(-1);
            let expected = expect_exit.unwrap_or(0);
            if code != expected {
                let tail = one_line(&format!(
                    "{} {}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                ));
                return Err(format!(
                    "command exited {code}, expected {expected}; output: {tail}"
                ));
            }
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            for needle in stdout_contains {
                if !stdout.contains(needle) {
                    return Err(format!("stdout does not contain {needle:?}"));
                }
            }
            for needle in stderr_contains {
                if !stderr.contains(needle) {
                    return Err(format!("stderr does not contain {needle:?}"));
                }
            }
            Ok(())
        }
        Check::NotExists { .. } => {
            if path.exists() {
                Err("the file exists, but this card says it must not".to_string())
            } else {
                Ok(())
            }
        }
    }
}

fn read_text(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|err| format!("read {}: {err}", path.display()))
}

fn write_relative(root: &Path, relative: &str, text: &str) -> Result<(), String> {
    let path = workspace_path(root, relative)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("create {}: {err}", parent.display()))?;
    }
    fs::write(&path, text).map_err(|err| format!("write {}: {err}", path.display()))
}

/// Join a card-relative path without letting a card escape its workspace.
fn workspace_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let path = Path::new(relative);
    if path.is_absolute() {
        return Err(format!(
            "{relative:?} is absolute; cards may only write inside the workspace"
        ));
    }
    for component in path.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            other => {
                return Err(format!(
                    "{relative:?} contains {other:?}; cards may only write inside the workspace"
                ))
            }
        }
    }
    Ok(root.join(path))
}

fn unique_base() -> PathBuf {
    std::env::temp_dir().join(format!(
        "agent-evolution-general-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn render_human(stdout: &mut dyn Write, reports: &[TaskReport], passed: usize, total: usize) {
    let mut skipped = 0;
    for report in reports {
        skipped += report.skipped;
        let _ = writeln!(
            stdout,
            "{} fixture {} {:<11} checks={} skipped={} wall={}ms  {}",
            if report.passed { "PASS" } else { "FAIL" },
            report.id,
            report.title,
            report.checks,
            report.skipped,
            report.elapsed_ms,
            if report.passed { "" } else { "see failures" }
        );
        for failure in &report.failures {
            let _ = writeln!(stdout, "  - {failure}");
        }
        if let Some(path) = &report.kept_dir {
            let _ = writeln!(stdout, "  kept: {path}");
        }
    }
    let _ = writeln!(
        stdout,
        "{passed}/{total} fixtures passed; agent=not-run; live-only checks skipped={skipped}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_card_parses_and_has_a_unique_id() {
        let cards = cards().expect("cards");
        assert!(cards.len() >= 8);
        let mut ids = cards
            .iter()
            .map(|card| card.id.as_str())
            .collect::<Vec<_>>();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), cards.len(), "card ids must be unique");
        for baseline in ["G1", "G2", "G3", "G4", "G5", "G6", "G7", "G8"] {
            assert!(
                ids.contains(&baseline),
                "the embedded baseline card {baseline} is missing"
            );
        }
    }

    #[test]
    fn a_checkout_can_add_a_card_without_recompiling_the_embedded_list() {
        let dir = unique_base();
        fs::create_dir_all(&dir).expect("card dir");
        fs::write(
            dir.join("g9-test.json"),
            r#"{
              "id": "G9",
              "title": "A ninth card",
              "kind": "data",
              "summary": "one new card",
              "prompt": "write answer.txt",
              "allowedTools": ["fs_write"],
              "budget": {"steps": 2, "toolCalls": 1},
              "requires": ["fs_write"],
              "seeds": {},
              "fixture": {"answer.txt": "ok\n"},
              "checks": [{"kind": "contains", "path": "answer.txt", "text": "ok"}]
            }"#,
        )
        .expect("card");
        fs::write(dir.join("baseline.json"), r#"{"mode":"general-live"}"#).expect("baseline");
        let cards = cards_from_dir(&dir).expect("load cards");
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].id, "G9");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_command_check_parses_as_a_live_only_check() {
        let check: Check = serde_json::from_str(
            r#"{"kind":"command","path":"office read --sheet","argv":["office","read","x.xlsx","--sheet","Budget","--json"],"stdoutContains":["Budget"],"liveOnly":true}"#,
        )
        .expect("command check");
        assert!(check.live_only());
        assert_eq!(check.path(), "office read --sheet");
    }

    fn fake_live_report(id: &str, attempt: usize, passed: bool) -> LiveTaskReport {
        LiveTaskReport {
            id: id.to_string(),
            title: id.to_string(),
            attempt,
            passed,
            checks: 0,
            steps: 0,
            tool_calls: 0,
            tool_errors: 0,
            input_tokens: 0,
            output_tokens: 0,
            elapsed_ms: 0,
            final_text: String::new(),
            error: None,
            failures: Vec::new(),
            kept_dir: None,
        }
    }

    #[test]
    fn an_improvement_brief_keeps_the_failure_answer_and_repro() {
        let base = unique_base();
        let mut failed = fake_live_report("G6", 1, false);
        failed.checks = 4;
        failed.steps = 7;
        failed.tool_calls = 3;
        failed.tool_errors = 1;
        failed.final_text = "I wrote 41 instead of 42".to_string();
        failed.failures = vec!["C5: expected 42, got 41".to_string()];
        failed.kept_dir = Some("C:/tmp/kept-g6".to_string());
        let reports = vec![fake_live_report("G1", 1, true), failed];
        let doc = LiveRunReport {
            mode: "general-live",
            agent_ran: true,
            model: "auto/test",
            recorded_at: Some("2026-12-05T10:00:00Z".to_string()),
            repeat: 1,
            passed: 1,
            total: 2,
            tasks: &reports,
            baseline: None,
            gate: None,
        };

        let run = write_briefs(&base, &doc).expect("briefs");
        let index = fs::read_to_string(run.join("index.md")).expect("index");
        assert!(index.contains("- Result: 1/2"), "{index}");
        assert!(index.contains("G6 attempt 1"), "{index}");

        let task = fs::read_to_string(run.join("01-G6-a1.md")).expect("task brief");
        assert!(task.contains("C5: expected 42, got 41"), "{task}");
        assert!(task.contains("I wrote 41 instead of 42"), "{task}");
        assert!(task.contains("C:/tmp/kept-g6"), "{task}");
        assert!(
            task.contains(
                "agent-evolution eval --general --live --task G6 --model auto/test --keep"
            ),
            "{task}"
        );
        assert!(task.contains("Never edit an expected value"), "{task}");
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn an_improvement_brief_without_failures_says_so() {
        let base = unique_base();
        let reports = vec![fake_live_report("G1", 1, true)];
        let doc = LiveRunReport {
            mode: "general-live",
            agent_ran: true,
            model: "auto/test",
            recorded_at: None,
            repeat: 1,
            passed: 1,
            total: 1,
            tasks: &reports,
            baseline: None,
            gate: None,
        };

        let run = write_briefs(&base, &doc).expect("briefs");
        let index = fs::read_to_string(run.join("index.md")).expect("index");
        assert!(index.contains("No failed tasks"), "{index}");
        assert_eq!(
            fs::read_dir(&run).expect("read dir").count(),
            1,
            "only index.md is written when nothing failed"
        );
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn a_gate_regression_is_called_out_even_without_a_failed_card() {
        let base = unique_base();
        let reports = vec![fake_live_report("G1", 1, true)];
        let doc = LiveRunReport {
            mode: "general-live",
            agent_ran: true,
            model: "auto/test",
            recorded_at: None,
            repeat: 2,
            passed: 2,
            total: 2,
            tasks: &reports,
            baseline: None,
            gate: Some(GateReport {
                failed: true,
                regressions: vec![GateRegression {
                    id: "G1".to_string(),
                    baseline_passed: 2,
                    baseline_total: 2,
                    current_passed: 1,
                    current_total: 2,
                }],
            }),
        };

        let run = write_briefs(&base, &doc).expect("briefs");
        let index = fs::read_to_string(run.join("index.md")).expect("index");
        assert!(index.contains("Gate regressions"), "{index}");
        assert!(index.contains("G1: 2/2 -> 1/2"), "{index}");
        assert!(index.contains("check for flakiness"), "{index}");
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn a_baseline_records_only_passing_runs_and_rejects_another_model() {
        let base = unique_base();
        fs::create_dir_all(&base).expect("base");
        let path = base.join("baseline.json");
        let failing = vec![fake_live_report("G1", 1, false)];
        assert!(baseline_report(&path, &failing, 1, "m").is_err());
        assert!(!path.exists(), "a failing run must not create a baseline");

        let reports = vec![
            fake_live_report("G1", 1, true),
            fake_live_report("G1", 2, true),
        ];
        let record = baseline_report(&path, &reports, 2, "m").expect("record");
        assert!(record.recorded);
        let doc = LiveRunReport {
            mode: "general-live",
            agent_ran: true,
            model: "m",
            recorded_at: None,
            repeat: 2,
            passed: 2,
            total: 2,
            tasks: &reports,
            baseline: Some(record),
            gate: None,
        };
        write_baseline(path.to_str().expect("utf-8 path"), &doc).expect("write");

        let compare = baseline_report(&path, &reports, 2, "m").expect("compare");
        assert!(!compare.recorded);
        assert_eq!(compare.tasks.len(), 1);
        assert_eq!(compare.tasks[0].passed, 2);
        assert_eq!(compare.tasks[0].current_passed, 2);
        assert!(baseline_report(&path, &reports, 2, "other").is_err());
        let extended = vec![
            fake_live_report("G1", 1, true),
            fake_live_report("G1", 2, true),
            fake_live_report("G2", 1, true),
        ];
        let err = baseline_report(&path, &extended, 2, "m").expect_err("missing card");
        assert!(err.contains("no result for G2"), "{err}");
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn a_baseline_marks_a_lower_pass_rate_as_down() {
        let reports = vec![
            fake_live_report("G1", 1, true),
            fake_live_report("G1", 2, true),
            fake_live_report("G1", 3, false),
        ];
        let baseline = BaselineReport {
            path: "base.json".to_string(),
            recorded: false,
            model: "m".to_string(),
            repeat: 1,
            tasks: vec![BaselineCard {
                id: "G1".to_string(),
                passed: 1,
                total: 1,
                current_passed: 2,
                current_total: 3,
            }],
        };
        let mut out = Vec::new();
        let doc = LiveRunReport {
            mode: "general-live",
            agent_ran: true,
            model: "m",
            recorded_at: None,
            repeat: 3,
            passed: 2,
            total: 3,
            tasks: &reports,
            baseline: Some(baseline),
            gate: None,
        };
        render_live_human(&mut out, &doc);
        let text = String::from_utf8(out).expect("utf-8");
        assert!(text.contains("G1 1/1 -> 2/3 (down)"), "{text}");
    }

    #[test]
    fn the_gate_fails_only_when_a_card_rate_drops() {
        let dropped = BaselineReport {
            path: "base.json".to_string(),
            recorded: false,
            model: "m".to_string(),
            repeat: 1,
            tasks: vec![BaselineCard {
                id: "G1".to_string(),
                passed: 1,
                total: 1,
                current_passed: 2,
                current_total: 3,
            }],
        };
        let gate = gate_report(Some(&dropped));
        assert!(gate.failed);
        assert_eq!(gate.regressions.len(), 1);
        assert_eq!(gate.regressions[0].id, "G1");

        let equal = BaselineReport {
            path: "base.json".to_string(),
            recorded: false,
            model: "m".to_string(),
            repeat: 1,
            tasks: vec![BaselineCard {
                id: "G1".to_string(),
                passed: 1,
                total: 1,
                current_passed: 3,
                current_total: 3,
            }],
        };
        assert!(!gate_report(Some(&equal)).failed);
    }

    #[test]
    fn history_archives_a_run_and_trend_reads_it_back() {
        let base = unique_base();
        fs::create_dir_all(&base).expect("base");
        let reports = vec![fake_live_report("G1", 1, true)];
        let first = LiveRunReport {
            mode: "general-live",
            agent_ran: true,
            model: "m",
            recorded_at: Some("2026-12-04T12:00:00Z".to_string()),
            repeat: 1,
            passed: 1,
            total: 1,
            tasks: &reports,
            baseline: None,
            gate: None,
        };
        let path = write_history(&base, &first).expect("history");
        assert!(path.exists());
        let body = fs::read_to_string(&path).expect("read history");
        assert!(body.contains("\"model\": \"m\""), "{body}");

        let mut out = Vec::new();
        let mut err = Vec::new();
        assert_eq!(trend(false, &base, &mut out, &mut err), EXIT_OK);
        let text = String::from_utf8(out).expect("utf-8");
        assert!(text.contains("1 runs"), "{text}");
        assert!(text.contains("1/1"), "{text}");
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn history_archives_a_failing_run() {
        let base = unique_base();
        fs::create_dir_all(&base).expect("base");
        let reports = vec![fake_live_report("G1", 1, false)];
        let doc = LiveRunReport {
            mode: "general-live",
            agent_ran: true,
            model: "m",
            recorded_at: Some("2026-12-04T12:05:00Z".to_string()),
            repeat: 1,
            passed: 0,
            total: 1,
            tasks: &reports,
            baseline: None,
            gate: None,
        };
        let path = write_history(&base, &doc).expect("history");
        let body = fs::read_to_string(&path).expect("read history");
        assert!(body.contains("\"passed\": 0"), "{body}");
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn a_docx_check_reads_the_file_not_the_manifest() {
        let base = unique_base();
        fs::create_dir_all(&base).expect("base");
        let spec: crate::officefmt::WriteSpec = serde_json::from_str(
            r#"{"blocks":[
                {"type":"paragraph","text":"Dear Ms. Vega,"},
                {"type":"paragraph","text":"Thank you for your order. It ships Monday."},
                {"type":"paragraph","text":"Sincerely, A. Ito"},
                {"type":"table","rows":[["Item","Qty"],["Notebook","4"],["Pen","12"]]}
            ]}"#,
        )
        .expect("spec");
        crate::officefmt::write(&base.join("letter.docx"), &spec).expect("write docx");

        let check: Check = serde_json::from_str(
            r#"{"kind":"docx","path":"letter.docx","paragraphs":3,"tables":1,
                "tableRows":3,"contains":["Dear Ms. Vega","Notebook","Pen"]}"#,
        )
        .expect("check");
        run_check(&base, &check).expect("the generated DOCX matches");

        let wrong: Check =
            serde_json::from_str(r#"{"kind":"docx","path":"letter.docx","paragraphs":4}"#)
                .expect("check");
        assert!(run_check(&base, &wrong).is_err(), "a wrong count must fail");
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn an_xlsx_check_reads_the_file_not_the_manifest() {
        let base = unique_base();
        fs::create_dir_all(&base).expect("base");
        let spec: crate::officefmt::WriteSpec = serde_json::from_str(
            r#"{"format":"xlsx","sheets":[{"name":"Budget","rows":[
                ["Item","Cost"],["Hosting",120],["Domain",15],["Total","=SUM(B2:B3)"]
            ]}]}"#,
        )
        .expect("spec");
        crate::officefmt::write(&base.join("budget.xlsx"), &spec).expect("write xlsx");
        let check: Check = serde_json::from_str(
            r#"{"kind":"xlsx","path":"budget.xlsx","sheets":1,"rows":4,
                "contains":["Budget","Hosting","=SUM(B2:B3)"]}"#,
        )
        .expect("check");
        run_check(&base, &check).expect("the generated XLSX matches");
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn a_not_exists_check_fails_only_when_the_file_is_there() {
        let base = unique_base();
        fs::create_dir_all(&base).expect("base");
        let check: Check =
            serde_json::from_str(r#"{"kind":"not_exists","path":"total.json"}"#).expect("check");
        run_check(&base, &check).expect("missing");
        fs::write(base.join("total.json"), "{}").expect("write");
        assert!(
            run_check(&base, &check).is_err(),
            "an existing file must fail"
        );
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn every_fixture_passes_its_own_checks() {
        for card in cards().expect("cards") {
            let report = run_fixture(&card, false);
            assert!(
                report.passed,
                "{} fixture failed: {:?}",
                card.id, report.failures
            );
            let offline_checks = card
                .checks
                .iter()
                .filter(|check| !check.live_only())
                .count();
            if offline_checks > 0 {
                assert!(report.checks > 0, "{} ran no checks", card.id);
            } else {
                assert_eq!(
                    report.checks, 0,
                    "{} has only live-only checks and must run none offline",
                    card.id
                );
                assert!(report.skipped > 0, "{} skipped nothing", card.id);
            }
        }
    }

    #[test]
    fn a_broken_fixture_is_reported_as_a_failure() {
        let mut card = cards().expect("cards").remove(0);
        card.fixture
            .insert("report.md".to_string(), "no citations here\n".to_string());
        let report = run_fixture(&card, false);
        assert!(!report.passed);
        assert!(
            report
                .failures
                .iter()
                .any(|line| line.contains("does not contain")),
            "{:?}",
            report.failures
        );
    }

    #[test]
    fn a_card_cannot_write_outside_its_workspace() {
        let root = unique_base();
        fs::create_dir_all(&root).expect("root");
        let err = write_relative(&root, "../escape.txt", "no").unwrap_err();
        assert!(err.contains("inside the workspace"), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_human_report_never_claims_the_agent_ran() {
        let mut out = Vec::new();
        let reports = vec![TaskReport {
            id: "G1".to_string(),
            title: "fixture".to_string(),
            passed: true,
            checks: 1,
            skipped: 0,
            elapsed_ms: 0,
            failures: Vec::new(),
            kept_dir: None,
        }];
        render_human(&mut out, &reports, 1, 1);
        let text = String::from_utf8(out).expect("utf8");
        assert!(text.contains("fixture G1"), "{text}");
        assert!(text.contains("agent=not-run"), "{text}");
    }

    #[test]
    fn list_and_task_is_a_usage_error() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(true, true, Some("G1"), false, &mut out, &mut err);
        assert_eq!(code, 2);
        assert!(out.is_empty());
        let text = String::from_utf8(err).expect("utf8");
        assert!(text.contains("cannot be combined with --task"), "{text}");
    }

    struct FakeRunner {
        specs: Vec<ToolSpec>,
    }

    impl ToolRunner for FakeRunner {
        fn specs(&self) -> Vec<ToolSpec> {
            self.specs.clone()
        }

        fn run(&self, _call: LlmCall) -> agent_evolution_core::Result<ToolResult> {
            Ok(ToolResult {
                output: "ok".to_string(),
                ..ToolResult::default()
            })
        }
    }

    fn fake_spec(name: &str) -> ToolSpec {
        ToolSpec {
            name: name.to_string(),
            description: String::new(),
            schema: Value::Null,
        }
    }

    fn fake_call(name: &str) -> LlmCall {
        LlmCall {
            id: "call-1".to_string(),
            name: name.to_string(),
            args: Value::Null,
        }
    }

    #[test]
    fn card_tools_hide_disallowed_specs_and_refuse_them() {
        let inner = Arc::new(FakeRunner {
            specs: vec![fake_spec("fs_read"), fake_spec("shell")],
        });
        let tools = CardTools::new(inner, &["fs_read".to_string()], 10);
        let names: Vec<String> = tools.specs().into_iter().map(|spec| spec.name).collect();
        assert_eq!(names, ["fs_read"]);

        let refused = tools
            .run(fake_call("shell"))
            .expect("denial is a tool result");
        assert!(refused.is_error);
        assert_eq!(refused.code, "tool_not_allowed");
        assert!(
            refused.output.contains("not in this card's allowedTools"),
            "{}",
            refused.output
        );
        assert_eq!(tools.violations().len(), 1);
    }

    #[test]
    fn card_tools_enforce_the_tool_call_budget() {
        let inner = Arc::new(FakeRunner {
            specs: vec![fake_spec("fs_read")],
        });
        let tools = CardTools::new(inner, &["fs_read".to_string()], 1);
        assert!(!tools.run(fake_call("fs_read")).expect("first").is_error);
        let refused = tools.run(fake_call("fs_read")).expect("budget denial");
        assert!(refused.is_error);
        assert_eq!(refused.code, "tool_budget_exhausted");
        assert!(
            refused.output.contains("budget is spent"),
            "{}",
            refused.output
        );
    }

    #[test]
    fn a_card_cannot_allow_a_tool_the_registry_does_not_offer() {
        let inner = FakeRunner {
            specs: vec![fake_spec("fs_read"), fake_spec("fs_write")],
        };
        let err = verify_allowed_tools(&inner, &["checkpoint".to_string()])
            .expect_err("checkpoint is not a tool");
        assert!(err.contains("checkpoint"), "{err}");
    }

    #[test]
    fn a_live_check_runs_the_live_only_rule_too() {
        let card = cards()
            .expect("cards")
            .into_iter()
            .find(|card| card.id == "G2")
            .expect("G2");
        let base = unique_base();
        let workspace = base.join("workspace");
        fs::create_dir_all(&workspace).expect("workspace");
        for (path, text) in &card.fixture {
            write_relative(&workspace, path, text).expect("fixture");
        }
        let (checks, skipped, failures) = run_checks(&workspace, &card.checks, false);
        assert_eq!(checks, 4);
        assert_eq!(skipped, 0);
        assert!(
            failures.iter().any(|line| line.contains("letter.docx")),
            "{failures:?}"
        );
        let _ = fs::remove_dir_all(&base);
    }
}
