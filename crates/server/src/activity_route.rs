//! Two read-only folds over one session log: its current plan, and what each
//! tool call in it actually did.
//!
//! Layer L3. Both answers are already in the log -- `todo_write` is stateless and
//! every call replaces the previous list, and a `tool/call` pairs with a
//! `tool/result` by `callId` -- so neither route needs process state, a tool
//! registry or a live turn. They answer on a box that has never run a turn and
//! on a session whose provider is dead.
//!
//! What each fold refuses to do:
//!
//! 1. **A rejected plan is not a plan.** `todo_write` refuses an empty list and an
//!    unknown status, and a refused call still writes a `tool/result` with
//!    `ok: false`. Its arguments are the *request* the tool turned down, so
//!    showing them as the current plan would claim the agent is following steps
//!    it never accepted. The browser's `latestPlan` skips them for the same
//!    reason, and the two must not disagree about the same log.
//! 2. **A call with no result has no outcome.** It is reported as `running`, which
//!    covers both "still executing" and "the process died mid-call". The honest
//!    claim is "the log records no conclusion"; calling that a success is a lie
//!    the next reader would act on.
//! 3. **An unknown version is an error, an unreadable line is data.** A record
//!    whose `v` this build does not read makes the whole file unreadable
//!    (`Problem::Read` -> `500 log_read_failed`), because guessing at it would
//!    change the meaning of every other line. A torn line or an unknown type is
//!    skipped, so one bad byte never hides a good plan.
//!
//! Nothing here writes: no append, no file creation, no lock.
//! `hearth_session::Store::open` would create the log it cannot find, so these
//! routes read the bytes themselves, the way `goal_route` does.

use std::fs;
use std::io;
use std::path::Path;

use hearth_core::{Event, EventType};
use hearth_protocol::{activity_state, plan_status, Activity, ActivityCall, Plan, PlanItem};
use serde_json::Value;

/// Why a fold could not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// There is no log at that path, or it holds no record this build can read.
    /// Both are the answer `GET /api/sessions/{id}` gives a session that does not
    /// exist, so the route maps this to `404 not_found`.
    NotFound,
    /// The log is there but could not be read as a v1 log: unreadable bytes, or a
    /// record whose version this build does not know. A route may not call that
    /// "no such session" -- the session may be perfectly fine.
    Read,
}

/// The tool whose calls are the plan.
const TODO_TOOL: &str = "todo_write";

/// Fold the current plan out of a list of events. Pure: no I/O, no clock.
pub fn plan(events: &[Event]) -> Plan {
    for event in events.iter().rev() {
        if event.typ != EventType::TOOL_CALL.0 || rejected_todo(events, event) {
            continue;
        }
        let items = items_of(event.payload.as_ref());
        if items.is_empty() {
            continue;
        }
        // 空列表不是计划：工具会拒绝它，就算某个未来版本写下来了，一个「零步的
        // 计划」也不该覆盖上一条真实计划。跳过它，继续往上读。
        return Plan {
            todos: items,
            updated_at_seq: event.seq,
        };
    }
    Plan {
        todos: Vec::new(),
        updated_at_seq: 0,
    }
}

/// Fold every tool call in the log into `ok`/`error`/`running`, newest first.
///
/// `limit` is applied here rather than by the caller so that the order and the cut
/// cannot drift apart: the list is sorted by `seq` descending and then truncated,
/// which is exactly what `?limit=` promises.
pub fn activity(events: &[Event], limit: usize) -> Activity {
    let mut calls: Vec<ActivityCall> = Vec::new();
    for event in events {
        if event.typ != EventType::TOOL_CALL.0 {
            continue;
        }
        let Some(call_id) = payload_str(event.payload.as_ref(), "callId") else {
            // 没有 callId 的 tool/call 配不上任何 result，也就说不出状态。跳过它，
            // 而不是编一个 id 让读者去追一条不存在的调用。
            continue;
        };
        let tool = payload_str(event.payload.as_ref(), "tool").unwrap_or_default();
        calls.push(ActivityCall {
            call_id,
            tool,
            state: activity_state::RUNNING.to_string(),
            turn: event.turn,
            seq: event.seq,
        });
    }
    // result 只在能配上对时改写状态。一条 result 配一次 call：配不上就跳过，
    // 因为凭一条孤立的 result 造出一个调用，比少一行更难查。
    for event in events {
        if event.typ != EventType::TOOL_RESULT.0 {
            continue;
        }
        let Some(call_id) = payload_str(event.payload.as_ref(), "callId") else {
            continue;
        };
        let Some(call) = calls.iter_mut().find(|call| call.call_id == call_id) else {
            continue;
        };
        call.state = if ok_of(event.payload.as_ref()) {
            activity_state::OK.to_string()
        } else {
            activity_state::ERROR.to_string()
        };
    }
    // 先折完再排序：日志顺序与 seq 顺序本该一致，但一份手改过的日志不该因为行序
    // 颠倒就把「最新的在前」变成一句空话。
    calls.sort_by_key(|call| std::cmp::Reverse(call.seq));
    calls.truncate(limit);
    Activity { calls }
}

/// Read one session log and fold the plan out of it.
///
/// The caller owns the path (`Server::session_path` builds it from a validated id).
pub fn read_plan(path: &Path) -> Result<Plan, Problem> {
    Ok(plan(&read_events(path)?))
}

/// Read one session log and fold its tool calls into an activity list.
pub fn read_activity(path: &Path, limit: usize) -> Result<Activity, Problem> {
    Ok(activity(&read_events(path)?, limit))
}

/// The records of one log, skipping the lines this build cannot read.
///
/// Two different failures, two different answers: a line that is not an event
/// envelope at all is data we skip (rule 2 of AGENTS.md), while a line carrying a
/// version this build does not read refuses the whole file -- that is the one
/// unknown that can silently change the meaning of every other record.
fn read_events(path: &Path) -> Result<Vec<Event>, Problem> {
    let metadata = fs::metadata(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            Problem::NotFound
        } else {
            Problem::Read
        }
    })?;
    if !metadata.is_file() {
        return Err(Problem::NotFound);
    }
    let content = fs::read_to_string(path).map_err(|_| Problem::Read)?;
    let mut events = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // 版本要先于封装判断：一行 v2 记录在 serde 里可能连 type 都读不出来，
        // 那时它会被当成一条坏行跳过，而法则 2 要求的是拒绝整份文件。
        if let Some(version) = version_of(line) {
            if version != u64::from(hearth_core::event::FORMAT_VERSION) {
                return Err(Problem::Read);
            }
        }
        // seq == 0 不是 store 写过的记录；fold_session 也丢掉它，留着会让一条手写
        // 的行看起来像第零条事件。
        if let Ok(event) = Event::parse_line(line) {
            if event.seq == 0 {
                continue;
            }
            events.push(event);
        }
    }
    // 一条像样的记录都没有：这不是「没有计划」，是「这份日志里没有本版本读得懂的
    // 证据」。这里与 fold_session 保持一致，404 而不是一个看起来正确的空答案。
    if events.is_empty() {
        return Err(Problem::NotFound);
    }
    Ok(events)
}

/// The `v` member of a raw line, when the line parses as a JSON object.
fn version_of(line: &str) -> Option<u64> {
    let tree: Value = serde_json::from_str(line).ok()?;
    tree.get("v").and_then(Value::as_u64)
}

/// Did `todo_write` itself turn this call down?
///
/// A refusal is written as a later `tool/result` with the same `callId` and
/// `ok: false`. An `ok: false` result for some *other* tool says nothing about this
/// call, so the match is by id and by tool name.
fn rejected_todo(events: &[Event], call: &Event) -> bool {
    let Some(call_id) = payload_str(call.payload.as_ref(), "callId") else {
        return false;
    };
    // 只有「result 明确说 ok: true」才算这次调用落了地，其余一律跳过。浏览器那边
    // `tool/result` 折叠出的 `ok` 恒为布尔值、`latestPlan` 跳过 `tool.ok === false`，
    // 也就是「没说成功就不算成功」——两边的判据必须逐字一致，否则同一份日志在界面上
    // 和接口上会给出两个计划。ok 缺席按未落地处理，也是法则 3：读不出来的结论不是成功。
    events.iter().any(|event| {
        event.typ == EventType::TOOL_RESULT.0
            && event.seq > call.seq
            && payload_str(event.payload.as_ref(), "callId").as_deref() == Some(call_id.as_str())
            && payload_str(event.payload.as_ref(), "tool").as_deref() == Some(TODO_TOOL)
            && event
                .payload
                .as_ref()
                .and_then(|payload| payload.get("ok"))
                .and_then(Value::as_bool)
                != Some(true)
    })
}

/// The readable items of one `todo_write` call, in the order the model wrote them.
///
/// An entry that is not `{text, status}` with a known status is dropped rather than
/// guessed at: the list is the plan, and a guessed row is a step nobody asked for.
/// This mirrors `planFromArgs` in `web/src/state/plan.ts`.
fn items_of(payload: Option<&Value>) -> Vec<PlanItem> {
    let Some(items) = payload
        .and_then(|payload| payload.get("args"))
        .and_then(|args| args.get("items"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    for raw in items {
        let Some(text) = raw.get("text").and_then(Value::as_str) else {
            continue;
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let Some(status) = raw.get("status").and_then(Value::as_str) else {
            continue;
        };
        let status = status.trim().to_lowercase();
        if !matches!(
            status.as_str(),
            plan_status::PENDING | plan_status::IN_PROGRESS | plan_status::COMPLETED
        ) {
            continue;
        }
        out.push(PlanItem {
            text: text.to_string(),
            status,
        });
    }
    out
}

/// A string member of an event payload.
fn payload_str(payload: Option<&Value>, key: &str) -> Option<String> {
    payload
        .and_then(|payload| payload.get(key))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// `tool/result.ok`. Absent means "this build cannot tell", and a result nobody can
/// read must never look like a pass.
fn ok_of(payload: Option<&Value>) -> bool {
    payload
        .and_then(|payload| payload.get("ok"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    const SESSION: &str = "s_01jya7c9q3r5t7v9w1x3y5z7ab";

    fn call(seq: u64, call_id: &str, tool: &str, args: Value) -> Event {
        let mut event = Event::new(
            SESSION,
            EventType::TOOL_CALL,
            Some(json!({ "callId": call_id, "tool": tool, "args": args })),
        );
        event.seq = seq;
        event.turn = 1;
        event
    }

    fn result(seq: u64, call_id: &str, tool: &str, ok: bool) -> Event {
        let mut event = Event::new(
            SESSION,
            EventType::TOOL_RESULT,
            Some(json!({ "callId": call_id, "tool": tool, "ok": ok, "output": "…" })),
        );
        event.seq = seq;
        event.turn = 1;
        event
    }

    fn plan_args(items: Value) -> Value {
        json!({ "items": items })
    }

    fn encoded<T: serde::Serialize>(value: &T) -> String {
        serde_json::to_string(value).expect("encode")
    }

    #[test]
    fn a_session_that_never_wrote_a_plan_answers_an_empty_list() {
        assert_eq!(encoded(&plan(&[])), r#"{"todos":[],"updatedAtSeq":0}"#);
        // 别的工具调用是数据，不是计划。
        let others = [call(1, "c1", "fs.read", json!({ "path": "a.txt" }))];
        assert_eq!(plan(&others).updated_at_seq, 0);
    }

    #[test]
    fn the_newest_readable_plan_wins() {
        let events = [
            call(
                1,
                "c1",
                TODO_TOOL,
                plan_args(json!([{ "text": "read the log", "status": "completed" }])),
            ),
            call(
                2,
                "c2",
                TODO_TOOL,
                plan_args(json!([
                    { "text": "write the route", "status": "in_progress" },
                    { "text": "run the gate", "status": "pending" }
                ])),
            ),
        ];
        let folded = plan(&events);
        assert_eq!(folded.updated_at_seq, 2);
        assert_eq!(
            folded
                .todos
                .iter()
                .map(|item| (item.text.as_str(), item.status.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("write the route", "in_progress"),
                ("run the gate", "pending")
            ]
        );
    }

    #[test]
    fn a_rejected_plan_is_not_the_current_plan() {
        // 第三次调用被工具拒绝（条目全不可读，等于没给列表），它的参数是「被拒的
        // 那个请求」，把它当计划等于声称 agent 在走一条它没接受的步骤。
        let events = [
            call(
                1,
                "c1",
                TODO_TOOL,
                plan_args(json!([{ "text": "ship it", "status": "in_progress" }])),
            ),
            result(2, "c1", TODO_TOOL, true),
            call(
                3,
                "c2",
                TODO_TOOL,
                plan_args(json!([{ "text": "later plan", "status": "pending" }])),
            ),
            result(4, "c2", TODO_TOOL, false),
        ];
        let folded = plan(&events);
        assert_eq!(folded.updated_at_seq, 1);
        assert_eq!(folded.todos.len(), 1);
        assert_eq!(folded.todos[0].text, "ship it");
    }

    #[test]
    fn a_failure_for_another_tool_does_not_reject_a_plan() {
        // 同一轮里另一个工具失败了，它和这条 todo_write 没有关系。
        let events = [
            call(
                1,
                "c1",
                TODO_TOOL,
                plan_args(json!([{ "text": "ship it", "status": "pending" }])),
            ),
            result(2, "c1", TODO_TOOL, true),
            result(3, "c9", "shell", false),
        ];
        assert_eq!(plan(&events).updated_at_seq, 1);
    }

    #[test]
    fn a_result_without_ok_does_not_count_as_landed() {
        // result 没有 ok 成员：本版本读不出结论，按法则 3 它不是成功。判据与浏览器
        // （tool/result 折出的 ok 恒为布尔，latestPlan 跳过 ok === false）逐字一致。
        let mut bare = Event::new(
            SESSION,
            EventType::TOOL_RESULT,
            Some(json!({ "callId": "c1", "tool": TODO_TOOL })),
        );
        bare.seq = 2;
        let events = [
            call(
                1,
                "c1",
                TODO_TOOL,
                plan_args(json!([{ "text": "unreadable outcome", "status": "pending" }])),
            ),
            bare,
        ];
        assert_eq!(plan(&events).updated_at_seq, 0);
    }

    #[test]
    fn a_call_still_running_counts_because_nothing_refused_it() {
        // 最新一次调用还没有 result：它没被拒绝，所以它确实是模型现在说的计划。
        let events = [
            call(
                1,
                "c1",
                TODO_TOOL,
                plan_args(json!([{ "text": "old", "status": "pending" }])),
            ),
            call(
                2,
                "c2",
                TODO_TOOL,
                plan_args(json!([{ "text": "new", "status": "pending" }])),
            ),
        ];
        assert_eq!(plan(&events).updated_at_seq, 2);
    }

    #[test]
    fn an_entry_this_build_cannot_read_is_dropped_not_guessed() {
        let events = [call(
            1,
            "c1",
            TODO_TOOL,
            plan_args(json!([
                { "text": "keep me", "status": "pending" },
                { "text": "   ", "status": "pending" },
                { "text": "unknown status", "status": "exploded" },
                { "status": "pending" },
                "not an object"
            ])),
        )];
        let folded = plan(&events);
        assert_eq!(folded.todos.len(), 1);
        assert_eq!(folded.todos[0].text, "keep me");
    }

    #[test]
    fn a_call_with_no_result_is_running() {
        let events = [
            call(1, "c1", "fs.read", json!({ "path": "a.txt" })),
            result(2, "c1", "fs.read", true),
            call(3, "c2", "shell", json!({ "command": "cargo test" })),
        ];
        let folded = activity(&events, 100);
        assert_eq!(folded.calls.len(), 2);
        // 最新的在前，且没有配对的 result 是 running，不是 ok。
        assert_eq!(folded.calls[0].call_id, "c2");
        assert_eq!(folded.calls[0].state, activity_state::RUNNING);
        assert_eq!(folded.calls[1].call_id, "c1");
        assert_eq!(folded.calls[1].state, activity_state::OK);
        assert_eq!(folded.calls[1].tool, "fs.read");
        assert_eq!(folded.calls[1].turn, 1);
        assert_eq!(folded.calls[1].seq, 1);
    }

    #[test]
    fn a_failed_result_is_error_and_a_result_without_ok_is_error() {
        let mut no_ok = Event::new(
            SESSION,
            EventType::TOOL_RESULT,
            Some(json!({ "callId": "c2", "tool": "shell" })),
        );
        no_ok.seq = 4;
        let events = [
            call(1, "c1", "shell", json!({})),
            result(2, "c1", "shell", false),
            call(3, "c2", "shell", json!({})),
            // 没有 ok 成员的 result：读不懂的结论不能当成功，所以是 error 而不是 ok。
            no_ok,
        ];
        let folded = activity(&events, 100);
        assert!(folded
            .calls
            .iter()
            .all(|call| call.state == activity_state::ERROR));
    }

    #[test]
    fn limit_keeps_the_newest_calls_in_descending_seq_order() {
        let mut events = Vec::new();
        for index in 1..=10u64 {
            events.push(call(index, &format!("c{index}"), "fs.read", json!({})));
        }
        let folded = activity(&events, 3);
        assert_eq!(folded.calls.len(), 3);
        assert_eq!(
            folded.calls.iter().map(|call| call.seq).collect::<Vec<_>>(),
            vec![10, 9, 8]
        );
        assert_eq!(folded.calls[0].call_id, "c10");
    }

    #[test]
    fn the_wire_words_are_camel_case() {
        let events = [
            call(7, "c1", "fs.read", json!({})),
            result(8, "c1", "fs.read", true),
        ];
        let folded = activity(&events, 100);
        assert_eq!(
            encoded(&folded),
            r#"{"calls":[{"callId":"c1","tool":"fs.read","state":"ok","turn":1,"seq":7}]}"#
        );
    }

    #[test]
    fn a_result_with_no_matching_call_does_not_invent_one() {
        let events = [
            call(1, "c1", "fs.read", json!({})),
            result(2, "ghost", "fs.read", true),
        ];
        let folded = activity(&events, 100);
        assert_eq!(folded.calls.len(), 1);
        assert_eq!(folded.calls[0].call_id, "c1");
        assert_eq!(folded.calls[0].state, activity_state::RUNNING);
    }

    // -----------------------------------------------------------------------
    // The file reader: the part that could do what a read-only route may not.
    // -----------------------------------------------------------------------

    static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

    struct TempLog(PathBuf);

    impl TempLog {
        fn new(label: &str) -> TempLog {
            TempLog(std::env::temp_dir().join(format!(
                "hearth-activity-route-{}-{}-{}.jsonl",
                label,
                std::process::id(),
                NEXT_FILE.fetch_add(1, Ordering::Relaxed)
            )))
        }

        fn path(&self) -> &Path {
            &self.0
        }

        /// 按 store 的规矩把事件写成一份日志：seq 从 1 稠密递增，id/ts 由这里给。
        fn write(&self, events: &[Event]) -> String {
            let mut text = String::new();
            for (index, event) in events.iter().enumerate() {
                let mut record = event.clone();
                record.seq = index as u64 + 1;
                record.ts = 1_794_787_200_000 + index as i64;
                record.id = format!("{:032x}", index as u128 + 0xb0b0);
                text.push_str(&record.canonical().expect("canonical line"));
                text.push('\n');
            }
            text
        }
    }

    impl Drop for TempLog {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    #[test]
    fn a_missing_log_is_not_found_and_is_still_missing() {
        let log = TempLog::new("missing");
        assert_eq!(read_plan(log.path()), Err(Problem::NotFound));
        assert_eq!(read_activity(log.path(), 10), Err(Problem::NotFound));
        assert!(
            !log.path().exists(),
            "the route created {}",
            log.path().display()
        );
    }

    #[test]
    fn a_log_with_no_readable_record_is_not_found() {
        let log = TempLog::new("empty");
        fs::write(log.path(), "\nnot json\n").expect("write log");
        assert_eq!(read_plan(log.path()), Err(Problem::NotFound));
        assert_eq!(read_activity(log.path(), 10), Err(Problem::NotFound));
    }

    #[test]
    fn a_torn_line_does_not_hide_the_plan_or_the_calls() {
        let log = TempLog::new("torn");
        let events = [
            call(
                1,
                "c1",
                TODO_TOOL,
                plan_args(json!([{ "text": "ship it", "status": "pending" }])),
            ),
            result(2, "c1", TODO_TOOL, true),
        ];
        let mut text = log.write(&events);
        text.push_str("{\"v\":1,\"seq\":3,\"id\":\"torn");
        fs::write(log.path(), text).expect("write log");

        let folded = read_plan(log.path()).expect("read log");
        assert_eq!(folded.todos.len(), 1);
        assert_eq!(folded.updated_at_seq, 1);
        assert_eq!(
            read_activity(log.path(), 10).expect("read log").calls.len(),
            1
        );
    }

    #[test]
    fn an_unknown_version_refuses_the_file_instead_of_answering_empty() {
        let log = TempLog::new("v2");
        fs::write(
            log.path(),
            "{\"v\":2,\"seq\":1,\"id\":\"aa\",\"ts\":1794787200000,\"session\":\"s\",\"type\":\"tool/call\",\"payload\":{\"callId\":\"c1\",\"tool\":\"todo_write\",\"args\":{\"items\":[]}}}\n",
        )
        .expect("write log");
        assert_eq!(read_plan(log.path()), Err(Problem::Read));
        assert_eq!(read_activity(log.path(), 10), Err(Problem::Read));
    }

    #[test]
    fn a_readable_log_round_trips_through_a_file() {
        let log = TempLog::new("wire");
        let events = [call(
            1,
            "c1",
            TODO_TOOL,
            plan_args(json!([{ "text": "ship it", "status": "in_progress" }])),
        )];
        fs::write(log.path(), log.write(&events)).expect("write log");
        assert_eq!(
            encoded(&read_plan(log.path()).expect("read log")),
            r#"{"todos":[{"text":"ship it","status":"in_progress"}],"updatedAtSeq":1}"#
        );
        let calls = read_activity(log.path(), 10).expect("read log").calls;
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].state, activity_state::RUNNING);
    }
}
