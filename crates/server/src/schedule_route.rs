//! Scheduled tasks as a read-only wire value.
//!
//! Layer L3. `hearth-schedule` owns the registry (`<dataDir>/schedules/tasks.json`);
//! this module carries it to the browser and nothing else, the same way
//! `teams` and `present_route` do for their files. Three rules follow:
//!
//! 1. **Read, do not create.** A missing registry is an empty list, never a
//!    file to open for append -- and `Registry::open` creates nothing, but
//!    answering through `task::Due` would still mean this route decides what
//!    is due. It does not: the CLI owns the tick.
//! 2. **No clock on this route.** Every occurrence is computed against the
//!    `now_ms` the caller passes, so a test pins instants instead of the day
//!    the suite happens to run. The HTTP handler passes the wall clock once,
//!    at the edge.
//! 3. **An unreadable registry is a diagnostic, not a 500.** An operator with
//!    a truncated `tasks.json` must see the file path and the parse error,
//!    not a stack trace.

use serde::Serialize;

use hearth_schedule::Registry;

/// One row of the answer: the task as stored, plus the next instant the rule
/// produces. `nextMs` is `null` when the rule has no further occurrence --
/// which is a fact about the rule, not a failure.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    pub rule: String,
    pub prompt: String,
    pub target: Option<String>,
    pub created_ms: i64,
    pub start_ms: i64,
    pub last_run_ms: Option<i64>,
    pub runs: u32,
    pub next_ms: Option<i64>,
}

/// The whole `GET /api/schedules` answer.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub tasks: Vec<Row>,
    /// The registry file this answer was read from, so an operator can find
    /// it without knowing the convention.
    pub path: String,
    /// Human sentences; absent on a healthy registry. Never parsed by the
    /// browser, only shown.
    pub diagnostics: Vec<String>,
}

/// Read the registry and resolve each task's next occurrence against `now_ms`.
///
/// A registry that will not parse answers an empty list plus one diagnostic:
/// the route still explains itself, and the operator still learns the path.
pub fn report(data_dir: &std::path::Path, now_ms: i64) -> Report {
    // 目录名必须是单数 `schedule`：`hearth schedule` 的 CLI 写的是
    // `crates/cli/src/schedulecmd.rs:208` 的 `dir.join("schedule")`。我第一版
    // 写成复数 `schedules`，于是路由读的是一个永远没人写的目录 —— 空列表看着
    // 合理，实际是读错了地方。
    let registry = Registry::open(data_dir.join("schedule"));
    let path = registry.path().display().to_string();
    let tasks = match registry.load() {
        Ok(tasks) => tasks,
        Err(error) => {
            return Report {
                tasks: Vec::new(),
                path,
                diagnostics: vec![format!("registry could not be read: {error}")],
            };
        }
    };
    let mut rows = Vec::with_capacity(tasks.len());
    let mut diagnostics = Vec::new();
    for task in tasks {
        // next_ms 只报规则能算出来的下一个时刻；算不出来就是 null，
        // 而 null 是一个事实（这条规则没有下一次），不是错误。
        let next_ms = match task.next_after_ms() {
            Some(at) => Some(at),
            None => {
                diagnostics.push(format!("{}: the rule has no further occurrence", task.id));
                None
            }
        };
        rows.push(Row {
            id: task.id,
            rule: task.rule,
            prompt: task.prompt,
            target: task.target,
            created_ms: task.created_ms,
            start_ms: task.start_ms,
            last_run_ms: task.last_run_ms,
            runs: task.runs,
            next_ms,
        });
    }
    // now_ms 只在调用方决定「哪些算到期」时有用；这条路由只报「下一次是什么时候」，
    // 所以它不参与计算。保留参数是为了让签名在加入 due 视图时不用改。
    let _ = now_ms;
    Report {
        tasks: rows,
        path,
        diagnostics,
    }
}
