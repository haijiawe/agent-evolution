//! Card schema, check definitions and the report shapes.

use super::*;
pub(super) static NEXT: AtomicU64 = AtomicU64::new(0);

pub(super) const CARDS: [&str; 8] = [
    include_str!("../../../../../tests/golden/general/g1-research.json"),
    include_str!("../../../../../tests/golden/general/g2-document.json"),
    include_str!("../../../../../tests/golden/general/g3-operation.json"),
    include_str!("../../../../../tests/golden/general/g4-data.json"),
    include_str!("../../../../../tests/golden/general/g5-long-task.json"),
    include_str!("../../../../../tests/golden/general/g6-spreadsheet.json"),
    include_str!("../../../../../tests/golden/general/g7-reconcile.json"),
    include_str!("../../../../../tests/golden/general/g8-missing-input.json"),
];

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TaskCard {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) kind: String,
    pub(super) summary: String,
    #[serde(default)]
    pub(super) prompt: Option<String>,
    #[serde(default)]
    pub(super) prompts: Vec<String>,
    pub(super) allowed_tools: Vec<String>,
    pub(super) budget: Budget,
    pub(super) requires: Vec<String>,
    #[serde(default)]
    pub(super) seeds: BTreeMap<String, String>,
    pub(super) fixture: BTreeMap<String, String>,
    pub(super) checks: Vec<Check>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Budget {
    pub(super) steps: usize,
    #[serde(rename = "toolCalls")]
    pub(super) tool_calls: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Check {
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
    pub(super) fn live_only(&self) -> bool {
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

    pub(super) fn path(&self) -> &str {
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
pub(super) struct ListReport {
    pub(super) mode: &'static str,
    pub(super) agent_ran: bool,
    pub(super) tasks: Vec<ListEntry>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ListEntry {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) kind: String,
    pub(super) summary: String,
    pub(super) prompt_turns: usize,
    pub(super) allowed_tools: Vec<String>,
    pub(super) requires: Vec<String>,
    pub(super) steps: usize,
    pub(super) tool_calls: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RunReport<'a> {
    pub(super) mode: &'static str,
    pub(super) agent_ran: bool,
    pub(super) passed: usize,
    pub(super) total: usize,
    pub(super) tasks: &'a [TaskReport],
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TaskReport {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) passed: bool,
    pub(super) checks: usize,
    pub(super) skipped: usize,
    pub(super) elapsed_ms: u64,
    pub(super) failures: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) kept_dir: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LiveRunReport<'a> {
    pub(super) mode: &'static str,
    pub(super) agent_ran: bool,
    pub(super) model: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) recorded_at: Option<String>,
    pub(super) repeat: usize,
    pub(super) passed: usize,
    pub(super) total: usize,
    pub(super) tasks: &'a [LiveTaskReport],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) baseline: Option<BaselineReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) gate: Option<GateReport>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GateReport {
    pub(super) failed: bool,
    pub(super) regressions: Vec<GateRegression>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GateRegression {
    pub(super) id: String,
    pub(super) baseline_passed: usize,
    pub(super) baseline_total: usize,
    pub(super) current_passed: usize,
    pub(super) current_total: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HistoryView {
    pub(super) mode: &'static str,
    pub(super) dir: String,
    pub(super) total: usize,
    pub(super) skipped: usize,
    pub(super) runs: Vec<HistoryEntry>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HistoryEntry {
    pub(super) file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) recorded_at: Option<String>,
    pub(super) model: String,
    pub(super) repeat: usize,
    pub(super) passed: usize,
    pub(super) total: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BaselineReport {
    pub(super) path: String,
    pub(super) recorded: bool,
    pub(super) model: String,
    pub(super) repeat: usize,
    pub(super) tasks: Vec<BaselineCard>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BaselineCard {
    pub(super) id: String,
    pub(super) passed: usize,
    pub(super) total: usize,
    pub(super) current_passed: usize,
    pub(super) current_total: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LiveTaskReport {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) attempt: usize,
    pub(super) passed: bool,
    pub(super) checks: usize,
    pub(super) steps: usize,
    pub(super) tool_calls: usize,
    pub(super) tool_errors: usize,
    pub(super) input_tokens: i64,
    pub(super) output_tokens: i64,
    pub(super) elapsed_ms: u64,
    pub(super) final_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) error: Option<String>,
    pub(super) failures: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) kept_dir: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct CardCount {
    pub(super) id: String,
    pub(super) passed: usize,
    pub(super) total: usize,
}
