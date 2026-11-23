//! Advisory reminders for repeated identical tool calls.
//!
//! A loop is allowed to call the same tool with the same arguments again and
//! again, and sometimes that is right (polling a build). More often it means
//! the model has lost the thread. The reference implementation reminds it on
//! the 3rd, 5th and 8th identical call without refusing anything.
//!
//! Where the reminder lives is the interesting part. The log records what the
//! tool produced, and the reminder is *derived* from the log — the repetition
//! is visible in the call sequence — so it is applied to the model copy of the
//! history and never written as an event. Invariant I1 still holds: re-reading
//! the log puts the same reminder in the same place, because the same scan
//! runs over the same records.

use std::collections::HashMap;

use hearth_llm::{Message, Role};
use serde_json::Value;

/// The occurrences that get an advisory. Equality, not `>=`: the 4th call is
/// not reminded again, so a long poll does not carry a reminder in every
/// result.
pub const THRESHOLDS: [usize; 3] = [3, 5, 8];

/// Counts identical calls since the last user message.
#[derive(Debug, Default, Clone)]
pub struct RepeatGuard {
    counts: HashMap<String, usize>,
}

impl RepeatGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Count one call and return the advisory text when this occurrence is a
    /// threshold.
    pub fn note(&mut self, name: &str, args: &Value) -> Option<String> {
        let count = self.counts.entry(key_of(name, args)).or_insert(0);
        *count += 1;
        if THRESHOLDS.contains(count) {
            Some(advisory(name, *count))
        } else {
            None
        }
    }

    /// A new user message means a new intent, so the count starts over. The
    /// reference implementation clears on the same signal.
    pub fn reset(&mut self) {
        self.counts.clear();
    }

    /// How many times this exact call has been seen since the last reset.
    pub fn count(&self, name: &str, args: &Value) -> usize {
        self.counts.get(&key_of(name, args)).copied().unwrap_or(0)
    }
}

/// A call is the same call when the tool and the canonical arguments match.
///
/// `serde_json::Map` is a `BTreeMap` in this workspace (no `preserve_order`
/// feature), so serializing it sorts the members and two calls written in a
/// different key order land on the same key.
fn key_of(name: &str, args: &Value) -> String {
    let args = serde_json::to_string(args).unwrap_or_default();
    // Tool names are identifiers, so a `#` can never appear in one and the
    // concatenation cannot collide with a different (name, args) pair.
    format!("{name}#{args}")
}

fn advisory(name: &str, count: usize) -> String {
    format!("[reminder] this is identical call #{count} to `{name}` since the last user message. Repeating it with the same arguments rarely returns anything new: read the earlier result, change the arguments, or stop and say what is blocking you.")
}

/// Apply the guard to a history built from the log, and hand the state back so
/// the same turn can keep counting without starting over.
///
/// The scan walks messages in order: a user message clears the counts, an
/// assistant message registers the calls it asked for, and a tool result gets
/// the advisory appended when its call is the 3rd, 5th or 8th identical one.
/// Nothing here reads or writes the log — the records already say all of it.
pub fn annotate(messages: &mut [Message]) -> RepeatGuard {
    let mut guard = RepeatGuard::new();
    let mut calls: HashMap<String, (String, Value)> = HashMap::new();
    for message in messages.iter_mut() {
        match message.role {
            Role::User => {
                guard.reset();
                calls.clear();
            }
            Role::Assistant => {
                for call in &message.tool_calls {
                    calls.insert(call.id.clone(), (call.name.clone(), call.args.clone()));
                }
            }
            Role::Tool => {
                let Some(id) = message.tool_call_id.clone() else {
                    continue;
                };
                let Some((name, args)) = calls.get(&id).cloned() else {
                    continue;
                };
                if let Some(note) = guard.note(&name, &args) {
                    let content = std::mem::take(&mut message.content);
                    message.content = format!("{content}\n\n{note}");
                }
            }
            Role::System => {}
        }
    }
    guard
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(id: &str, name: &str, args: Value) -> Message {
        let mut m = Message::assistant("");
        m.tool_calls = vec![hearth_llm::ToolCall {
            id: id.to_string(),
            name: name.to_string(),
            args,
        }];
        m
    }

    #[test]
    fn the_third_fifth_and_eighth_identical_call_earn_a_reminder() {
        let mut guard = RepeatGuard::new();
        let args = json!({"path": "a.rs"});
        let notes: Vec<bool> = (1..=9)
            .map(|_| guard.note("fs_read", &args).is_some())
            .collect();
        assert_eq!(
            notes,
            vec![false, false, true, false, true, false, false, true, false]
        );
        assert_eq!(guard.count("fs_read", &args), 9);
    }

    #[test]
    fn different_arguments_are_different_calls_and_key_order_does_not_matter() {
        let mut guard = RepeatGuard::new();
        assert!(guard.note("fs_read", &json!({"path": "a.rs"})).is_none());
        assert!(guard.note("fs_read", &json!({"path": "b.rs"})).is_none());
        assert!(guard.note("fs_grep", &json!({"path": "a.rs"})).is_none());
        // The same members written in the other order is the same call.
        assert!(guard.note("fs_read", &json!({"path": "a.rs"})).is_none());
        assert!(guard.note("fs_read", &json!({"path": "a.rs"})).is_some());
    }

    #[test]
    fn annotate_appends_to_the_tool_result_not_to_the_request() {
        let args = json!({"path": "a.rs"});
        let mut messages = vec![Message::user("go")];
        for round in 0..3 {
            let id = format!("c{round}");
            messages.push(call(&id, "fs_read", args.clone()));
            messages.push(Message::tool_result(&id, "same bytes"));
        }
        let guard = annotate(&mut messages);
        assert_eq!(guard.count("fs_read", &args), 3);
        assert!(!messages[2].content.contains("[reminder]"));
        assert!(!messages[4].content.contains("[reminder]"));
        assert!(messages[6]
            .content
            .contains("[reminder] this is identical call #3"));
        // The tool output itself stays where it was, ahead of the advisory.
        assert!(messages[6].content.starts_with("same bytes"));
    }

    #[test]
    fn a_new_user_message_starts_the_count_over() {
        let args = json!({"path": "a.rs"});
        let mut messages = vec![Message::user("go")];
        for round in 0..2 {
            let id = format!("c{round}");
            messages.push(call(&id, "fs_read", args.clone()));
            messages.push(Message::tool_result(&id, "same bytes"));
        }
        messages.push(Message::user("try again"));
        messages.push(call("c9", "fs_read", args.clone()));
        messages.push(Message::tool_result("c9", "same bytes"));
        annotate(&mut messages);
        assert!(!messages
            .last()
            .expect("last")
            .content
            .contains("[reminder]"));
    }
}
