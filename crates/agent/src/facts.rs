//! What one finished turn cost and what it asked a human to approve.
//!
//! The log is the only source. A surface that wants the turn summary reads it
//! once, streaming, and keeps only these small facts; the events themselves are
//! dropped as the cursor advances. This used to be three full scans in the CLI
//! (usage, approvals, no-approver), which parsed the same 4 KiB records three
//! times and shared nothing but the file.

use std::collections::HashMap;

use hearth_core::EventType;
use hearth_llm::Usage;
use serde_json::Value;

use crate::tool::EventLog;

/// One approval decision, named the way the wire names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnApproval {
    pub call_id: String,
    pub tool: String,
    pub decision: String,
}

/// The facts a surface reports about one turn.
#[derive(Debug, Clone, Default)]
pub struct TurnFacts {
    pub usage: Usage,
    /// Decisions, not requests: a request without a decision is still pending
    /// and belongs to the inbox, not to a finished turn.
    pub approvals: Vec<TurnApproval>,
    /// A tool result said there was nobody to ask.
    pub ask_denied: bool,
}

/// Fold one turn out of `log` in a single streaming pass.
///
/// `no_approver_code` is the tool-result code that means "no human was
/// available"; the caller owns that vocabulary because this crate deliberately
/// does not depend on `hearth-tool`. A read error yields an empty summary, the
/// same answer the three old readers gave when the log could not be read.
pub fn turn_facts(log: &dyn EventLog, turn: u32, no_approver_code: &str) -> TurnFacts {
    let mut usage_parts = Vec::new();
    let mut by_approval: HashMap<String, (String, String)> = HashMap::new();
    let mut approvals = Vec::new();
    let mut ask_denied = false;
    let read = log.read_after(0, &mut |event| {
        if event.turn != turn {
            return Ok(());
        }
        if event.typ == EventType::ASSISTANT_MESSAGE.as_str() {
            if let Some(payload) = &event.payload {
                if let Some(value) = payload.get("usage") {
                    if let Ok(part) = serde_json::from_value::<Usage>(value.clone()) {
                        usage_parts.push(part);
                    }
                }
            }
        } else if event.typ == EventType::APPROVAL_REQUEST.as_str() {
            let Some(payload) = event.payload.as_ref() else {
                return Ok(());
            };
            let id = payload
                .get("approvalId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let call_id = payload
                .get("callId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let tool = payload
                .get("tool")
                .and_then(Value::as_str)
                .unwrap_or_default();
            by_approval.insert(id, (call_id.to_string(), tool.to_string()));
        } else if event.typ == EventType::APPROVAL_DECISION.as_str() {
            let Some(payload) = event.payload.as_ref() else {
                return Ok(());
            };
            let id = payload
                .get("approvalId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let (fallback_call, tool) = by_approval
                .get(id)
                .map(|(call, tool)| (call.as_str(), tool.as_str()))
                .unwrap_or_default();
            let call_id = payload
                .get("callId")
                .and_then(Value::as_str)
                .unwrap_or(fallback_call);
            let decision = payload
                .get("decision")
                .and_then(Value::as_str)
                .unwrap_or_default();
            approvals.push(TurnApproval {
                call_id: call_id.to_string(),
                tool: tool.to_string(),
                decision: decision.to_string(),
            });
        } else if event.typ == EventType::TOOL_RESULT.as_str() && !ask_denied {
            if let Some(payload) = &event.payload {
                if payload.get("ok").and_then(Value::as_bool) == Some(false)
                    && payload.get("code").and_then(Value::as_str) == Some(no_approver_code)
                {
                    ask_denied = true;
                }
            }
        }
        Ok(())
    });
    if read.is_err() {
        return TurnFacts::default();
    }
    approvals.sort_by(|a, b| a.call_id.cmp(&b.call_id).then(a.tool.cmp(&b.tool)));
    TurnFacts {
        usage: merge_usage(usage_parts),
        approvals,
        ask_denied,
    }
}

/// Add up one usage record per step.
///
/// "Uncached input" missing means "not reported", not zero. If any step stayed
/// silent the turn cannot state that split: adding up the reported steps would
/// produce a precise-looking lower bound, so the total keeps its other buckets
/// and drops the split. The other buckets have no such ambiguity.
pub fn merge_usage(parts: impl IntoIterator<Item = Usage>) -> Usage {
    let mut usage = Usage::default();
    let mut uncached_incomplete = false;
    for part in parts {
        if part.uncached_input_tokens.is_none() {
            uncached_incomplete = true;
        }
        usage.add(part);
    }
    if uncached_incomplete {
        usage.uncached_input_tokens = None;
    }
    usage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_usage_keeps_uncached_only_when_every_step_reported_it() {
        let reported = Usage {
            input_tokens: 100,
            output_tokens: 20,
            uncached_input_tokens: Some(60),
            ..Usage::default()
        };
        let silent = Usage {
            input_tokens: 50,
            output_tokens: 5,
            ..Usage::default()
        };
        let both = merge_usage(vec![reported, reported]);
        assert_eq!(both.input_tokens, 200);
        assert_eq!(both.uncached_input_tokens, Some(120));
        // One silent step: the total survives, the split does not.
        let partial = merge_usage(vec![reported, silent]);
        assert_eq!(partial.input_tokens, 150);
        assert_eq!(partial.uncached_input_tokens, None);
    }
}
