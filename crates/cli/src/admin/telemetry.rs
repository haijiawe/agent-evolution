//! Opt-in telemetry: one OpenTelemetry-shaped span per turn, as JSON Lines.
//!
//! This is intentionally a file sink, not an OTLP client. A collector's
//! `filelog` receiver can read it, and a local operator can read it with
//! `jq`; neither requires this harness to grow an async runtime or a second
//! network stack. Set `AGENT_EVOLUTION_OTEL_FILE` to enable it. With no path, the
//! listener is not installed and the loop pays nothing.
//!
//! Prices are opt-in too: `AGENT_EVOLUTION_PRICE_INPUT_PER_M`,
//! `AGENT_EVOLUTION_PRICE_OUTPUT_PER_M` and `AGENT_EVOLUTION_PRICE_CACHED_PER_M` are USD per
//! million tokens. With no price set, the span says `priced: false` rather than
//! inventing a zero-dollar cost.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::{Arc, Mutex};

use agent_evolution_agent::{Dispatch, EventView};
use serde_json::{json, Value};

#[derive(Default, Clone, Copy)]
struct Usage {
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    /// The part of `input` billed without a cache hit, when the decoder could
    /// split it. `None` means the provider did not report the split.
    uncached_input: Option<i64>,
    /// Set when any message in the turn omitted the split, so the total is not
    /// silently treated as complete.
    uncached_missing: bool,
}

pub fn dispatch(session: &str, model: &str, provider: &str) -> Dispatch {
    let Ok(path) = std::env::var("AGENT_EVOLUTION_OTEL_FILE") else {
        return Dispatch::default();
    };
    if path.trim().is_empty() {
        return Dispatch::default();
    }
    let path = std::path::PathBuf::from(path);
    let session = session.to_string();
    let model = model.to_string();
    let provider = provider.to_string();
    let turns: Arc<Mutex<BTreeMap<u32, Usage>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let state = Arc::clone(&turns);
    Dispatch::default().on_emit(Arc::new(move |event: &EventView<'_>| {
        let Some(payload) = event.payload else {
            return;
        };
        match event.typ {
            "assistant/message" => {
                let Some(usage) = payload.get("usage") else {
                    return;
                };
                let mut turns = match state.lock() {
                    Ok(turns) => turns,
                    Err(poison) => poison.into_inner(),
                };
                let slot = turns.entry(event.turn).or_default();
                slot.input += int(usage, "inputTokens");
                slot.output += int(usage, "outputTokens");
                slot.cache_read += int(usage, "cacheReadTokens");
                slot.cache_write += int(usage, "cacheWriteTokens");
                match usage.get("uncachedInputTokens").and_then(Value::as_i64) {
                    Some(uncached) => {
                        slot.uncached_input = Some(slot.uncached_input.unwrap_or(0) + uncached);
                    }
                    None => slot.uncached_missing = true,
                }
            }
            "turn/end" => {
                let usage = state
                    .lock()
                    .map(|mut turns| turns.remove(&event.turn).unwrap_or_default())
                    .unwrap_or_default();
                // `uncachedInputTokens` is the part of the prompt that was not a
                // cache hit. OpenAI-style APIs report an inclusive input count,
                // Anthropic reports an exclusive one; the decoder normalises the
                // split, so cost uses it when every message reported it.
                let split_known = matches!(
                    (usage.uncached_input, usage.uncached_missing),
                    (Some(_), false)
                );
                let billed_input = if split_known {
                    usage.uncached_input.unwrap_or(usage.input)
                } else {
                    usage.input
                };
                let cache_write = if split_known { usage.cache_write } else { 0 };
                let cache_read = if split_known { usage.cache_read } else { 0 };
                let priced = price("AGENT_EVOLUTION_PRICE_INPUT_PER_M", billed_input)
                    + price("AGENT_EVOLUTION_PRICE_INPUT_PER_M", cache_write)
                    + price("AGENT_EVOLUTION_PRICE_OUTPUT_PER_M", usage.output)
                    + price("AGENT_EVOLUTION_PRICE_CACHED_PER_M", cache_read);
                let priced_any = [
                    "AGENT_EVOLUTION_PRICE_INPUT_PER_M",
                    "AGENT_EVOLUTION_PRICE_OUTPUT_PER_M",
                    "AGENT_EVOLUTION_PRICE_CACHED_PER_M",
                ]
                .iter()
                .any(|name| {
                    std::env::var(name)
                        .ok()
                        .and_then(|raw| raw.trim().parse::<f64>().ok())
                        .map(|per_million| per_million > 0.0)
                        .unwrap_or(false)
                });
                // The cache-write tokens are charged at the input price when a
                // provider reports them separately; the span says which number
                // was used instead of pretending every provider agrees.
                let span = json!({
                    "traceId": trace_id(&session),
                    "spanId": span_id(&session, event.turn),
                    "name": "agent-evolution.turn",
                    "kind": "internal",
                    "attributes": {
                        "session.id": session,
                        "agent-evolution.session.id": session,
                        "gen_ai.system": provider,
                        "gen_ai.request.model": model,
                        "gen_ai.usage.input_tokens": usage.input,
                        "gen_ai.usage.output_tokens": usage.output,
                        "gen_ai.usage.cache_read_tokens": usage.cache_read,
                        "gen_ai.usage.cache_write_tokens": usage.cache_write,
                        "agent-evolution.turn": event.turn,
                        "agent-evolution.turn.reason": payload.get("reason").cloned().unwrap_or(Value::Null),
                        "agent-evolution.turn.steps": payload.get("steps").cloned().unwrap_or(Value::Null),
                        "agent-evolution.cost.usd": priced,
                        "agent-evolution.cost.priced": priced_any,
                    }
                });
                if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
                    let _ = writeln!(file, "{span}");
                }
            }
            _ => {}
        }
    }))
}

fn int(usage: &Value, key: &str) -> i64 {
    usage.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn trace_id(session: &str) -> String {
    format!("{:016x}{:016x}", hash(session, 0), hash(session, 1))
}

fn span_id(session: &str, turn: u32) -> String {
    format!(
        "{:016x}",
        hash(session, turn as u64 ^ 0x9e37_79b9_7f4a_7c15)
    )
}

fn hash(text: &str, salt: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    salt.hash(&mut hasher);
    text.hash(&mut hasher);
    hasher.finish()
}

fn price(env: &str, tokens: i64) -> f64 {
    let Ok(raw) = std::env::var(env) else {
        return 0.0;
    };
    let Ok(per_million) = raw.trim().parse::<f64>() else {
        return 0.0;
    };
    if per_million <= 0.0 || tokens <= 0 {
        return 0.0;
    }
    per_million * tokens as f64 / 1_000_000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_evolution_core::EventType;

    #[test]
    fn price_is_per_million_and_never_negative() {
        std::env::set_var("AGENT_EVOLUTION_TEST_PRICE", "10");
        assert!((price("AGENT_EVOLUTION_TEST_PRICE", 500_000) - 5.0).abs() < 1e-9);
        assert_eq!(price("AGENT_EVOLUTION_TEST_PRICE", 0), 0.0);
        std::env::remove_var("AGENT_EVOLUTION_TEST_PRICE");
    }

    #[test]
    fn a_turn_writes_one_span_with_usage_and_cost() {
        let path = std::env::temp_dir().join(format!(
            "agent-evolution-telemetry-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_file(&path);
        std::env::set_var("AGENT_EVOLUTION_OTEL_FILE", &path);
        std::env::set_var("AGENT_EVOLUTION_PRICE_INPUT_PER_M", "1");
        let dispatch = dispatch("s_test", "fake-model", "openai");
        assert_eq!(dispatch.len(), 1);
        let usage = json!({
            "usage": {"inputTokens": 1_000_000, "outputTokens": 0, "cacheReadTokens": 0}
        });
        dispatch.emit(&EventView::new(
            &EventType::ASSISTANT_MESSAGE,
            1,
            0,
            Some(&usage),
        ));
        dispatch.emit(&EventView::new(
            &EventType::TURN_END,
            1,
            1,
            Some(&json!({"reason": "completed", "steps": 1})),
        ));
        let text = std::fs::read_to_string(&path).expect("span file");
        let span: Value = serde_json::from_str(text.trim()).expect("one JSON span");
        assert_eq!(span["attributes"]["gen_ai.usage.input_tokens"], 1_000_000);
        assert_eq!(span["attributes"]["agent-evolution.cost.priced"], true);
        assert!(
            (span["attributes"]["agent-evolution.cost.usd"]
                .as_f64()
                .unwrap()
                - 1.0)
                .abs()
                < 1e-9
        );
        std::env::remove_var("AGENT_EVOLUTION_OTEL_FILE");
        std::env::remove_var("AGENT_EVOLUTION_PRICE_INPUT_PER_M");
        let _ = std::fs::remove_file(&path);
    }
}
