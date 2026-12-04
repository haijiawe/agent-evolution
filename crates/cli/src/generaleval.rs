//! General-task eval cards: the Wave 0 half that can be checked without a model.
//!
//! The five cards under `tests/golden/general/` name a task, its inputs, its
//! allowed tools, its budget, and the checks its output must satisfy. This
//! module runs the checks against each card's own fixture. That proves the
//! card, fixture and checker agree; it does **not** prove a model can do the
//! task, so every report says `agent=not-run` out loud.
//!
//! The next half is a live runner over the same cards. It is deliberately not
//! faked here: a fixture passing its own checks would be a photograph, not a
//! measurement.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{one_line, EXIT_FAILURE, EXIT_OK, EXIT_USAGE};

static NEXT: AtomicU64 = AtomicU64::new(0);

const CARDS: [&str; 5] = [
    include_str!("../../../tests/golden/general/g1-research.json"),
    include_str!("../../../tests/golden/general/g2-document.json"),
    include_str!("../../../tests/golden/general/g3-operation.json"),
    include_str!("../../../tests/golden/general/g4-data.json"),
    include_str!("../../../tests/golden/general/g5-long-task.json"),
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
}

impl Check {
    fn live_only(&self) -> bool {
        match self {
            Check::Exists { live_only, .. }
            | Check::Contains { live_only, .. }
            | Check::MinBytes { live_only, .. }
            | Check::JsonEq { live_only, .. }
            | Check::CsvRows { live_only, .. } => *live_only,
        }
    }

    fn path(&self) -> &str {
        match self {
            Check::Exists { path, .. }
            | Check::Contains { path, .. }
            | Check::MinBytes { path, .. }
            | Check::JsonEq { path, .. }
            | Check::CsvRows { path, .. } => path,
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
            let _ = writeln!(stderr, "hearth eval: general cards: {message}");
            return EXIT_FAILURE;
        }
    };
    if list {
        if task.is_some() {
            let _ = writeln!(
                stderr,
                "hearth eval: --general --list cannot be combined with --task"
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

fn cards() -> Result<Vec<TaskCard>, String> {
    let mut cards = Vec::with_capacity(CARDS.len());
    let mut ids = BTreeMap::new();
    for (index, text) in CARDS.iter().enumerate() {
        let card: TaskCard = serde_json::from_str(text)
            .map_err(|err| format!("card {} does not parse: {err}", index + 1))?;
        if card.id.trim().is_empty() {
            return Err(format!("card {} has an empty id", index + 1));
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
            "hearth eval: unknown general task {:?}; known: {known}",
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
    let mut checks = 0;
    let mut skipped = 0;
    let mut failures = Vec::new();
    for check in &card.checks {
        if check.live_only() {
            skipped += 1;
            continue;
        }
        checks += 1;
        if let Err(message) = run_check(&workspace, check) {
            failures.push(format!("{}: {message}", check.path()));
        }
    }
    Ok((checks, skipped, failures))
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
        "hearth-general-{}-{}",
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
        assert_eq!(cards.len(), 5);
        assert_eq!(
            cards
                .iter()
                .map(|card| card.id.as_str())
                .collect::<Vec<_>>(),
            ["G1", "G2", "G3", "G4", "G5"]
        );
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
            assert!(report.checks > 0, "{} ran no checks", card.id);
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
}
