//! `hearth trace` — a read-only summary and timeline of one session log.
//!
//! The event log is already the trace; this command makes it legible without
//! pretending to be a second source of truth. It reads the records in order,
//! counts what is there and what is missing, and prints a deterministic report.
//! Unknown event types are data (counted, never interpreted); an unknown format
//! version is an error (the log is not ours to read).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use hearth_core::event::FORMAT_VERSION;
use hearth_core::Event;
use serde::Serialize;
use serde_json::Value;

use crate::{default_data_dir, one_line, EXIT_FAILURE, EXIT_OK, EXIT_USAGE};

pub const USAGE: &str = "usage: hearth trace <sessionId> [flags]

Print a summary and timeline of one session log. Read-only: the command never
appends a record.

Flags:
  --json            print one JSON object instead of the human report
  --summary         omit the event timeline (and its JSON rows)
  --data-dir <dir>  read sessions from <dir> instead of config.json's dataDir

exit: 0 report written, 1 session log missing or unreadable, 2 usage error
";

struct Options {
    session: String,
    json: bool,
    summary_only: bool,
    data_dir: Option<PathBuf>,
}

fn parse(args: &[String], stderr: &mut dyn Write) -> Result<Options, i32> {
    let mut session: Option<String> = None;
    let mut json = false;
    let mut summary_only = false;
    let mut data_dir: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        match arg.as_str() {
            "--json" => json = true,
            "--summary" => summary_only = true,
            "--data-dir" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(stderr, "hearth trace: --data-dir needs a value\n\n{USAGE}");
                    return Err(EXIT_USAGE);
                };
                data_dir = Some(PathBuf::from(value));
                index += 1;
            }
            other if other.starts_with('-') => {
                let _ = writeln!(stderr, "hearth trace: unknown flag {other:?}\n\n{USAGE}");
                return Err(EXIT_USAGE);
            }
            other => {
                if session.is_some() {
                    let _ = writeln!(
                        stderr,
                        "hearth trace: expected exactly one session id\n\n{USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                session = Some(other.to_string());
            }
        }
    }
    let Some(session) = session else {
        let _ = writeln!(stderr, "hearth trace: a session id is required\n\n{USAGE}");
        return Err(EXIT_USAGE);
    };
    if session.is_empty() || session == ".." || session.contains('/') || session.contains('\\') {
        let _ = writeln!(
            stderr,
            "hearth trace: invalid session id {session:?}\n\n{USAGE}"
        );
        return Err(EXIT_USAGE);
    }
    Ok(Options {
        session,
        json,
        summary_only,
        data_dir,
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
    let data_dir = match options.data_dir {
        Some(dir) => dir,
        None => match default_data_dir() {
            Ok(dir) => dir,
            Err(err) => {
                let _ = writeln!(
                    stderr,
                    "hearth trace: read config: {}",
                    one_line(err.message())
                );
                return EXIT_FAILURE;
            }
        },
    };
    let path = data_dir
        .join("sessions")
        .join(format!("{}.jsonl", options.session));
    if !path.is_file() {
        let _ = writeln!(
            stderr,
            "hearth trace: no such session log: {}",
            path.display()
        );
        return EXIT_FAILURE;
    }
    let data = match read_trace(&path, &options.session) {
        Ok(data) => data,
        Err(message) => {
            let _ = writeln!(stderr, "hearth trace: {message}");
            return EXIT_FAILURE;
        }
    };
    if options.json {
        let doc = JsonTrace {
            session: data.session.clone(),
            path: path.to_string_lossy().into_owned(),
            summary: data.summary.clone(),
            timeline: (!options.summary_only).then(|| data.timeline.clone()),
            events: (!options.summary_only).then(|| data.events.clone()),
        };
        return crate::write_json(stdout, stderr, "hearth trace", &doc);
    }
    render_human(stdout, &data, &path, options.summary_only);
    EXIT_OK
}

/// The report for one log. Kept separate from `run` so tests can feed a file
/// without setting a process-global data directory.
#[derive(Debug, Clone)]
struct TraceData {
    session: String,
    summary: Summary,
    timeline: Vec<TimelineRow>,
    events: Vec<Event>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Summary {
    events: usize,
    first_seq: Option<u64>,
    last_seq: Option<u64>,
    turns: usize,
    steps: usize,
    tool_calls: usize,
    tool_errors: usize,
    errors: usize,
    failed_turns: usize,
    cancelled_turns: usize,
    approvals: usize,
    hook_rewrites: usize,
    unknown_types: usize,
    seq_gaps: usize,
    partial_tail: bool,
    tokens: Tokens,
    tools: Vec<ToolStat>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Tokens {
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    uncached_input: i64,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct ToolStat {
    name: String,
    calls: usize,
    errors: usize,
    duration_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TimelineRow {
    seq: u64,
    turn: u32,
    step: u32,
    #[serde(rename = "type")]
    typ: String,
    summary: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct JsonTrace {
    session: String,
    path: String,
    summary: Summary,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeline: Option<Vec<TimelineRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    events: Option<Vec<Event>>,
}

fn read_trace(path: &Path, expected_session: &str) -> Result<TraceData, String> {
    let (events, partial_tail) = read_records(path, expected_session)?;
    Ok(build_trace(
        expected_session.to_string(),
        events,
        partial_tail,
    ))
}

/// Parse a log without touching it. Shared by `hearth trace` and `hearth pr`:
/// both need the same strict version/session check, both must treat an
/// incomplete final line as data to report rather than bytes to repair.
pub(crate) fn read_records(
    path: &Path,
    expected_session: &str,
) -> Result<(Vec<Event>, bool), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|err| format!("{path}: {err}", path = path.display()))?;
    let mut events = Vec::new();
    let mut partial_tail = false;
    let chunks: Vec<&str> = text.split_inclusive('\n').collect();
    for (index, chunk) in chunks.iter().enumerate() {
        let line_no = index + 1;
        let has_newline = chunk.ends_with('\n');
        let line = chunk.trim();
        if line.is_empty() {
            continue;
        }
        if !has_newline {
            // A live writer can be between `write` and the newline. Do not
            // interpret a record that is not complete, and say so.
            partial_tail = true;
            continue;
        }
        let event: Event = serde_json::from_str(line)
            .map_err(|err| format!("{path}: line {line_no}: {err}", path = path.display()))?;
        if event.v != FORMAT_VERSION {
            return Err(format!(
                "{path}: line {line_no}: format version {} is not {FORMAT_VERSION}",
                event.v,
                path = path.display()
            ));
        }
        if event.session != expected_session {
            return Err(format!(
                "{path}: line {line_no}: session {:?} is not {expected_session:?}",
                event.session,
                path = path.display()
            ));
        }
        events.push(event);
    }
    Ok((events, partial_tail))
}

fn build_trace(session: String, events: Vec<Event>, partial_tail: bool) -> TraceData {
    let mut summary = Summary {
        events: events.len(),
        partial_tail,
        ..Summary::default()
    };
    let mut tools: BTreeMap<String, ToolStat> = BTreeMap::new();
    let mut call_names: BTreeMap<String, String> = BTreeMap::new();
    let mut previous_seq: Option<u64> = None;
    let mut timeline = Vec::with_capacity(events.len());
    for event in &events {
        summary.first_seq.get_or_insert(event.seq);
        summary.last_seq = Some(event.seq);
        if let Some(previous) = previous_seq {
            if event.seq != previous.saturating_add(1) {
                summary.seq_gaps += 1;
            }
        }
        previous_seq = Some(event.seq);
        if !event.known() {
            summary.unknown_types += 1;
        }
        if event.typ == "turn/start" {
            summary.turns += 1;
        }
        if event.typ == "step/start" {
            summary.steps += 1;
        }
        if event.typ == "error" {
            summary.errors += 1;
        }
        if event.typ == "approval/request" {
            summary.approvals += 1;
        }
        if event.typ == "hook/rewrite" {
            summary.hook_rewrites += 1;
        }
        if event.typ == "turn/end" {
            match event.payload.as_ref().and_then(|p| p.get("reason")) {
                Some(reason) if reason.as_str() == Some("error") => summary.failed_turns += 1,
                Some(reason) if reason.as_str() == Some("cancelled") => {
                    summary.cancelled_turns += 1
                }
                _ => {}
            }
        }
        if event.typ == "assistant/message" {
            if let Some(usage) = event.payload.as_ref().and_then(|p| p.get("usage")) {
                summary.tokens.input += number(usage.get("inputTokens"));
                summary.tokens.output += number(usage.get("outputTokens"));
                summary.tokens.cache_read += number(usage.get("cacheReadTokens"));
                summary.tokens.cache_write += number(usage.get("cacheWriteTokens"));
                summary.tokens.uncached_input += number(usage.get("uncachedInputTokens"));
            }
        }
        if event.typ == "tool/call" {
            summary.tool_calls += 1;
            if let Some(payload) = &event.payload {
                let name = payload
                    .get("tool")
                    .and_then(Value::as_str)
                    .unwrap_or("?")
                    .to_string();
                if let Some(call_id) = payload.get("callId").and_then(Value::as_str) {
                    call_names.insert(call_id.to_string(), name.clone());
                }
                tools
                    .entry(name.clone())
                    .or_insert_with(|| ToolStat {
                        name,
                        ..ToolStat::default()
                    })
                    .calls += 1;
            }
        }
        if event.typ == "tool/result" {
            let payload = event.payload.as_ref();
            let name = payload
                .and_then(|p| p.get("tool"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    payload
                        .and_then(|p| p.get("callId"))
                        .and_then(Value::as_str)
                        .and_then(|id| call_names.get(id).cloned())
                })
                .unwrap_or_else(|| "?".to_string());
            let ok = payload
                .and_then(|p| p.get("ok"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let duration = payload
                .and_then(|p| p.get("meta"))
                .and_then(|m| m.get("durationMs"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let stat = tools.entry(name.clone()).or_insert_with(|| ToolStat {
                name,
                ..ToolStat::default()
            });
            if !ok {
                stat.errors += 1;
                summary.tool_errors += 1;
            }
            stat.duration_ms += duration;
        }
        timeline.push(TimelineRow {
            seq: event.seq,
            turn: event.turn,
            step: event.step,
            typ: event.typ.clone(),
            summary: summarize(event),
        });
    }
    summary.tools = tools.into_values().collect();
    summary
        .tools
        .sort_by(|a, b| b.calls.cmp(&a.calls).then_with(|| a.name.cmp(&b.name)));
    TraceData {
        session,
        summary,
        timeline,
        events,
    }
}

fn number(value: Option<&Value>) -> i64 {
    value.and_then(Value::as_i64).unwrap_or(0)
}

fn summarize(event: &Event) -> String {
    let payload = event.payload.as_ref();
    match event.typ.as_str() {
        "session/start" => format!(
            "workspace={} model={}",
            field(payload, "workspace"),
            field(payload, "model")
        ),
        "session/end" => format!("reason={}", field(payload, "reason")),
        "session/system" => format!(
            "system {} bytes",
            number(payload.and_then(|p| p.get("bytes"))),
        ),
        "turn/start" => "turn start".to_string(),
        "turn/end" => format!(
            "reason={} steps={}",
            field(payload, "reason"),
            field(payload, "steps")
        ),
        "step/start" => format!("model={}", field(payload, "model")),
        "step/end" => format!("reason={}", field(payload, "reason")),
        "request/header" => format!(
            "reason={} model={}",
            field(payload, "reason"),
            field(payload, "model")
        ),
        "request/context" => format!(
            "model={} maxTokens={} systemBytes={}",
            field(payload, "model"),
            field(payload, "maxTokens"),
            field(payload, "systemBytes")
        ),
        "llm/call" => format!(
            "model={} messages={} tools={}",
            field(payload, "model"),
            field(payload, "messages"),
            clip(payload, "tools")
        ),
        "user/message" => format!("text={}", clip(payload, "text")),
        "assistant/message" => format!(
            "text={} stop={}",
            clip(payload, "text"),
            field(payload, "stopReason")
        ),
        "tool/call" => format!(
            "tool={} args={}",
            field(payload, "tool"),
            clip(payload, "args")
        ),
        "tool/result" => {
            let ok = payload.and_then(|p| p.get("ok")).and_then(Value::as_bool);
            let code = payload
                .and_then(|p| p.get("code"))
                .and_then(Value::as_str)
                .map(|c| format!(" code={c}"))
                .unwrap_or_default();
            let duration = payload
                .and_then(|p| p.get("meta"))
                .and_then(|m| m.get("durationMs"))
                .and_then(Value::as_i64)
                .map(|d| format!(" {d}ms"))
                .unwrap_or_default();
            format!(
                "tool={} ok={}{code}{duration}",
                field(payload, "tool"),
                ok.map(|b| b.to_string()).unwrap_or_else(|| "?".into())
            )
        }
        "approval/request" => format!(
            "tool={} reason={}",
            field(payload, "tool"),
            clip(payload, "reason")
        ),
        "approval/decision" => format!(
            "decision={} by={} note={}",
            field(payload, "decision"),
            field(payload, "decidedBy"),
            clip(payload, "note")
        ),
        "error" => format!(
            "code={} message={}",
            field(payload, "code"),
            clip(payload, "message")
        ),
        "hook/rewrite" => format!(
            "phase={} hook={} changed={} call={}",
            field(payload, "phase"),
            field(payload, "hook"),
            field(payload, "changed"),
            field(payload, "callId")
        ),
        "context/compressed" => format!(
            "from={} to={} summary={}",
            field(payload, "from"),
            field(payload, "to"),
            clip(payload, "summary")
        ),
        "subagent/catalog" => format!(
            "child={} name={}",
            field(payload, "childId"),
            field(payload, "name")
        ),
        other if !event.known() => format!("unknown event type {other}"),
        other => other.to_string(),
    }
}

fn field(payload: Option<&Value>, key: &str) -> String {
    payload
        .and_then(|p| p.get(key))
        .map(|value| match value {
            Value::String(text) => one_line(text),
            other => one_line(&other.to_string()),
        })
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "-".to_string())
}

fn clip(payload: Option<&Value>, key: &str) -> String {
    let text = field(payload, key);
    if text.chars().count() <= 80 {
        text
    } else {
        let mut clipped: String = text.chars().take(77).collect();
        clipped.push_str("...");
        clipped
    }
}

fn render_human(stdout: &mut dyn Write, data: &TraceData, path: &Path, summary_only: bool) {
    let summary = &data.summary;
    let _ = writeln!(stdout, "session {}", data.session);
    let _ = writeln!(stdout, "log {}", path.display());
    let _ = writeln!(
        stdout,
        "events {}  seq {}..{}  turns {}  steps {}",
        summary.events,
        summary
            .first_seq
            .map(|s| s.to_string())
            .unwrap_or_else(|| "-".into()),
        summary
            .last_seq
            .map(|s| s.to_string())
            .unwrap_or_else(|| "-".into()),
        summary.turns,
        summary.steps
    );
    let _ = writeln!(
        stdout,
        "tools {} calls ({} errors)  approvals {}  hook/rewrite {}",
        summary.tool_calls, summary.tool_errors, summary.approvals, summary.hook_rewrites
    );
    let _ = writeln!(
        stdout,
        "errors {}  failed turns {}  cancelled turns {}",
        summary.errors, summary.failed_turns, summary.cancelled_turns
    );
    let _ = writeln!(
        stdout,
        "tokens input={} output={} cacheRead={} cacheWrite={} uncachedInput={}",
        summary.tokens.input,
        summary.tokens.output,
        summary.tokens.cache_read,
        summary.tokens.cache_write,
        summary.tokens.uncached_input
    );
    let _ = writeln!(
        stdout,
        "unknown types {}  seq gaps {}  partial tail {}",
        summary.unknown_types, summary.seq_gaps, summary.partial_tail
    );
    if !summary.tools.is_empty() {
        let _ = writeln!(stdout, "\ntools:");
        for tool in &summary.tools {
            let _ = writeln!(
                stdout,
                "  {:<20} {:>5} calls  {:>4} errors  {:>6} ms",
                tool.name, tool.calls, tool.errors, tool.duration_ms
            );
        }
    }
    if summary_only {
        return;
    }
    let _ = writeln!(stdout, "\ntimeline:");
    for row in &data.timeline {
        let _ = writeln!(
            stdout,
            "  #{:<4} turn {:<3} step {:<3} {:<22} {}",
            row.seq, row.turn, row.step, row.typ, row.summary
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::{Event, EventType};
    use serde_json::json;

    fn event(seq: u64, typ: EventType, turn: u32, step: u32, payload: Value) -> Event {
        let mut event = Event::new("s_trace", typ, Some(payload));
        event.seq = seq;
        event.turn = turn;
        event.step = step;
        event
    }

    #[test]
    fn a_trace_counts_tools_errors_and_usage() {
        let events = vec![
            event(
                1,
                EventType::SESSION_START,
                0,
                0,
                json!({"workspace": "/work", "model": "m"}),
            ),
            event(2, EventType::TURN_START, 1, 0, json!({})),
            event(
                3,
                EventType::TOOL_CALL,
                1,
                1,
                json!({"callId": "c1", "tool": "shell", "args": {}}),
            ),
            event(
                4,
                EventType::TOOL_RESULT,
                1,
                1,
                json!({"callId": "c1", "tool": "shell", "ok": false, "code": "exit_1", "meta": {"durationMs": 12}}),
            ),
            event(
                5,
                EventType::ASSISTANT_MESSAGE,
                1,
                1,
                json!({"text": "done", "usage": {"inputTokens": 11, "outputTokens": 3}}),
            ),
            event(
                6,
                EventType::TURN_END,
                1,
                1,
                json!({"reason": "completed", "steps": 1}),
            ),
        ];
        let trace = build_trace("s_trace".into(), events, false);
        assert_eq!(trace.summary.events, 6);
        assert_eq!(trace.summary.turns, 1);
        assert_eq!(trace.summary.tool_calls, 1);
        assert_eq!(trace.summary.tool_errors, 1);
        assert_eq!(trace.summary.tokens.input, 11);
        assert_eq!(trace.summary.tools[0].calls, 1);
        assert_eq!(trace.summary.tools[0].errors, 1);
        assert_eq!(trace.summary.tools[0].duration_ms, 12);
        assert_eq!(trace.summary.seq_gaps, 0);
    }

    #[test]
    fn unknown_types_are_counted_and_gaps_are_reported() {
        let events = vec![
            event(1, EventType::SESSION_START, 0, 0, json!({})),
            event(3, EventType("future/thing"), 1, 0, json!({})),
            event(5, EventType::TURN_END, 1, 0, json!({"reason": "completed"})),
        ];
        let trace = build_trace("s_trace".into(), events, true);
        assert_eq!(trace.summary.unknown_types, 1);
        assert_eq!(trace.summary.seq_gaps, 2);
        assert!(trace.summary.partial_tail);
        assert_eq!(trace.summary.errors, 0);
    }

    #[test]
    fn a_foreign_session_or_version_is_refused() {
        let dir = std::env::temp_dir().join(format!("hearth-trace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("s.jsonl");
        let wrong_session = r#"{"v":1,"seq":1,"id":"e1","ts":1,"session":"other","type":"session/start","payload":{}}"#;
        std::fs::write(&path, format!("{wrong_session}\n")).expect("write");
        let error = read_trace(&path, "s_trace").expect_err("wrong session");
        assert!(error.contains("is not"), "{error}");

        let wrong_version = r#"{"v":2,"seq":1,"id":"e1","ts":1,"session":"s_trace","type":"session/start","payload":{}}"#;
        std::fs::write(&path, format!("{wrong_version}\n")).expect("write");
        let error = read_trace(&path, "s_trace").expect_err("wrong version");
        assert!(error.contains("format version"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_partial_last_line_is_not_interpreted() {
        let dir = std::env::temp_dir().join(format!("hearth-trace-tail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("s.jsonl");
        std::fs::write(
            &path,
            "{\"v\":1,\"seq\":1,\"id\":\"e1\",\"ts\":1,\"session\":\"s_trace\",\"type\":\"session/start\",\"payload\":{}}\n{\"v\":1,\"seq\":2",
        )
        .expect("write");
        let trace = read_trace(&path, "s_trace").expect("read");
        assert_eq!(trace.events.len(), 1);
        assert!(trace.summary.partial_tail);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flags_may_appear_before_or_after_the_session() {
        let mut err = Vec::new();
        let options = parse(
            &[
                "--json".into(),
                "s1".into(),
                "--data-dir".into(),
                "D:/data".into(),
            ],
            &mut err,
        )
        .expect("parse");
        assert_eq!(options.session, "s1");
        assert!(options.json);
        assert_eq!(options.data_dir, Some(PathBuf::from("D:/data")));
    }
}
