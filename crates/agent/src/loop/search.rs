//! A stable tool shell with on-demand long-tail loading.
//!
//! The model always sees a small set of core tools plus `tool_search`. A search
//! adds matching tools to the next step's tool list; the adapter delegates those
//! calls to the wrapped runner. The tool array therefore stays stable until the
//! model actually asks for something, instead of paying for every schema on
//! every request.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use agent_evolution_llm::{ToolCall, ToolSpec};
use serde_json::{json, Value};

use crate::tool::{ToolResult, ToolRunner};

/// The one meta tool this adapter adds.
pub const SEARCH_TOOL: &str = "tool_search";

/// At most this many tools are loaded by one search.
const MAX_RESULTS: usize = 5;

/// A runner that advertises `core` plus [`SEARCH_TOOL`] up front, and grows the
/// advertised set when a search finds a long-tail tool.
pub struct SearchingRunner {
    inner: Arc<dyn ToolRunner>,
    core: Vec<String>,
    catalog: Vec<ToolSpec>,
    loaded: Mutex<Vec<String>>,
}

impl SearchingRunner {
    /// Wrap `inner`. `core` names the tools that stay advertised every step.
    ///
    /// Names that the wrapped runner does not provide are kept in the list but
    /// omitted from `specs`; a pack can then move between builds without
    /// panicking on a tool that this build lacks.
    pub fn new(inner: Arc<dyn ToolRunner>, core: Vec<String>) -> Self {
        let mut seen = HashSet::new();
        let core: Vec<String> = core
            .into_iter()
            .filter(|name| !name.is_empty() && name != SEARCH_TOOL)
            .filter(|name| seen.insert(name.clone()))
            .collect();
        let catalog = inner
            .specs()
            .into_iter()
            .filter(|spec| spec.name != SEARCH_TOOL && spec.name != "batch")
            .collect();
        Self {
            inner,
            core,
            catalog,
            loaded: Mutex::new(Vec::new()),
        }
    }

    fn loaded(&self) -> Vec<String> {
        self.loaded
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    fn mark_loaded(&self, names: &[String]) {
        let mut loaded = self
            .loaded
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        for name in names {
            if !loaded.iter().any(|have| have == name) {
                loaded.push(name.clone());
            }
        }
    }

    fn is_advertised(&self, name: &str) -> bool {
        name == SEARCH_TOOL
            || self.core.iter().any(|core| core == name)
            || self.loaded().iter().any(|loaded| loaded == name)
    }

    fn search(&self, call: &ToolCall) -> agent_evolution_core::Result<ToolResult> {
        let query = call
            .args
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_lowercase();
        if query.is_empty() {
            return Ok(tool_error(
                "bad_args",
                "tool_search needs a non-empty `query` string",
            ));
        }
        let limit = call
            .args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(MAX_RESULTS as u64)
            .clamp(1, MAX_RESULTS as u64) as usize;
        let terms: Vec<&str> = query.split_whitespace().collect();

        let mut matches: Vec<(usize, &ToolSpec)> = self
            .catalog
            .iter()
            .filter(|spec| !self.core.iter().any(|core| core == &spec.name))
            .filter_map(|spec| {
                let name = spec.name.to_lowercase();
                let description = spec.description.to_lowercase();
                let score: usize = terms
                    .iter()
                    .map(|term| {
                        let mut score = 0;
                        if name == *term {
                            score += 8;
                        } else if name.contains(term) {
                            score += 4;
                        }
                        if description.contains(term) {
                            score += 2;
                        }
                        score
                    })
                    .sum();
                (score > 0).then_some((score, spec))
            })
            .collect();
        matches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        // A name hit is a stronger signal than a description hit. When there is
        // one, keep only the name-level matches; a query like "repo map" should
        // not also load every tool whose prose happens to contain "repository".
        if matches.first().is_some_and(|(score, _)| *score >= 4) {
            matches.retain(|(score, _)| *score >= 4);
        }
        let picked: Vec<&ToolSpec> = matches
            .into_iter()
            .take(limit)
            .map(|(_, spec)| spec)
            .collect();

        if picked.is_empty() {
            let output = json!({
                "loaded": [],
                "note": format!("no tool matched {query:?}; try a shorter name or a capability word"),
            });
            return Ok(ToolResult {
                output: serde_json::to_string_pretty(&output).unwrap_or_default(),
                ..ToolResult::default()
            });
        }

        let names: Vec<String> = picked.iter().map(|spec| spec.name.clone()).collect();
        self.mark_loaded(&names);
        let rows: Vec<Value> = picked
            .iter()
            .map(|spec| {
                json!({
                    "name": spec.name,
                    "description": clip(&spec.description, 240),
                })
            })
            .collect();
        let output = json!({
            "loaded": rows,
            "note": "these tools are in your tool list on the next step; call them directly",
        });
        Ok(ToolResult {
            output: serde_json::to_string_pretty(&output).unwrap_or_default(),
            ..ToolResult::default()
        })
    }
}

impl ToolRunner for SearchingRunner {
    fn specs(&self) -> Vec<ToolSpec> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for name in &self.core {
            if let Some(spec) = self.catalog.iter().find(|spec| &spec.name == name) {
                if seen.insert(spec.name.clone()) {
                    out.push(spec.clone());
                }
            }
        }
        if seen.insert(SEARCH_TOOL.to_string()) {
            out.push(search_spec());
        }
        for name in self.loaded() {
            if seen.contains(&name) {
                continue;
            }
            if let Some(spec) = self.catalog.iter().find(|spec| spec.name == name) {
                if seen.insert(spec.name.clone()) {
                    out.push(spec.clone());
                }
            }
        }
        out
    }

    fn run(&self, call: ToolCall) -> agent_evolution_core::Result<ToolResult> {
        if call.name == SEARCH_TOOL {
            return self.search(&call);
        }
        if !self.is_advertised(&call.name) {
            return Ok(tool_error(
                "tool_not_advertised",
                format!(
                    "tool {:?} is not loaded; call tool_search first, then call a tool it returns",
                    call.name
                ),
            ));
        }
        self.inner.run(call)
    }

    fn run_in(&self, call: ToolCall, workspace: &str) -> agent_evolution_core::Result<ToolResult> {
        if call.name == SEARCH_TOOL {
            return self.search(&call);
        }
        if !self.is_advertised(&call.name) {
            return Ok(tool_error(
                "tool_not_advertised",
                format!(
                    "tool {:?} is not loaded; call tool_search first, then call a tool it returns",
                    call.name
                ),
            ));
        }
        self.inner.run_in(call, workspace)
    }

    fn auto_verify(&self) -> Option<String> {
        self.inner.auto_verify()
    }

    fn parallel_safe(&self, name: &str) -> bool {
        name != SEARCH_TOOL && self.is_advertised(name) && self.inner.parallel_safe(name)
    }
}

fn search_spec() -> ToolSpec {
    ToolSpec {
        name: SEARCH_TOOL.to_string(),
        description:
            "Search the long-tail tool catalog by keyword. Matching tools are added to your \
                      tool list on the next step; call them directly then. Core tools are already \
                      available and do not need a search."
                .to_string(),
        schema: json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Capability words, e.g. \"repo map\", \"browser\", \"pdf\""
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_RESULTS,
                    "description": "How many matches to load (default 5)"
                }
            },
            "required": ["query"],
            "additionalProperties": false
        }),
    }
}

fn tool_error(code: &str, message: impl Into<String>) -> ToolResult {
    ToolResult {
        output: message.into(),
        is_error: true,
        code: code.to_string(),
        ..ToolResult::default()
    }
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        specs: Vec<ToolSpec>,
        calls: Mutex<Vec<String>>,
    }

    impl ToolRunner for Fake {
        fn specs(&self) -> Vec<ToolSpec> {
            self.specs.clone()
        }

        fn run(&self, call: ToolCall) -> agent_evolution_core::Result<ToolResult> {
            self.calls
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .push(call.name.clone());
            Ok(ToolResult {
                output: format!("ran {}", call.name),
                ..ToolResult::default()
            })
        }
    }

    fn spec(name: &str, description: &str) -> ToolSpec {
        ToolSpec {
            name: name.to_string(),
            description: description.to_string(),
            schema: json!({"type": "object"}),
        }
    }

    fn fake() -> Arc<Fake> {
        Arc::new(Fake {
            specs: vec![
                spec("fs_read", "read a file"),
                spec("shell", "run a command"),
                spec("browser_session", "open and drive a browser page"),
                spec("read_pdf", "read a PDF"),
                spec("batch", "executor batch wrapper"),
            ],
            calls: Mutex::new(Vec::new()),
        })
    }

    #[test]
    fn a_search_loads_the_match_and_leaves_batch_out() {
        let fake = fake();
        let runner = SearchingRunner::new(fake.clone(), vec!["fs_read".into(), "shell".into()]);
        let names: Vec<String> = runner.specs().into_iter().map(|spec| spec.name).collect();
        assert_eq!(names, ["fs_read", "shell", SEARCH_TOOL]);

        let result = runner
            .run(ToolCall {
                id: "s1".into(),
                name: SEARCH_TOOL.into(),
                args: json!({"query": "browser"}),
            })
            .expect("search");
        assert!(!result.is_error, "{}", result.output);

        let names: Vec<String> = runner.specs().into_iter().map(|spec| spec.name).collect();
        assert_eq!(names, ["fs_read", "shell", SEARCH_TOOL, "browser_session"]);

        let result = runner
            .run(ToolCall {
                id: "s2".into(),
                name: "browser_session".into(),
                args: json!({}),
            })
            .expect("loaded tool");
        assert!(!result.is_error, "{}", result.output);
        assert_eq!(
            fake.calls
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .as_slice(),
            ["browser_session"]
        );
    }

    #[test]
    fn an_unloaded_tool_is_refused_with_a_pointer_to_search() {
        let runner = SearchingRunner::new(fake(), vec!["fs_read".into()]);
        let result = runner
            .run(ToolCall {
                id: "s1".into(),
                name: "shell".into(),
                args: json!({}),
            })
            .expect("refusal is a tool result");
        assert!(result.is_error);
        assert_eq!(result.code, "tool_not_advertised");
        assert!(result.output.contains("tool_search"), "{}", result.output);
    }

    #[test]
    fn a_query_with_no_match_loads_nothing() {
        let runner = SearchingRunner::new(fake(), vec!["fs_read".into()]);
        let result = runner
            .run(ToolCall {
                id: "s1".into(),
                name: SEARCH_TOOL.into(),
                args: json!({"query": "quantum"}),
            })
            .expect("search");
        assert!(!result.is_error);
        assert_eq!(
            runner
                .specs()
                .into_iter()
                .map(|spec| spec.name)
                .collect::<Vec<_>>(),
            ["fs_read", SEARCH_TOOL]
        );
    }

    #[test]
    fn search_does_not_load_the_core_tools_again() {
        let runner = SearchingRunner::new(fake(), vec!["fs_read".into(), "shell".into()]);
        let result = runner
            .run(ToolCall {
                id: "s1".into(),
                name: SEARCH_TOOL.into(),
                args: json!({"query": "shell"}),
            })
            .expect("search");
        assert!(!result.is_error);
        assert_eq!(
            runner
                .specs()
                .into_iter()
                .map(|spec| spec.name)
                .collect::<Vec<_>>(),
            ["fs_read", "shell", SEARCH_TOOL]
        );
    }
}
