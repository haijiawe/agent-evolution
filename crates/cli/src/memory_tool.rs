//! The `memory` tool: what the model can ask the cross-session notebook.
//!
//! The storage itself lives beside the server routes (`hearth_server::memory_route`)
//! because the UI and the model must read and append the same file. This tool is
//! only the model-facing adapter: it does not invent a second store, and a failed
//! read is a tool error rather than an empty list.

use std::path::PathBuf;
use std::sync::OnceLock;

use hearth_llm::ToolSpec;
use hearth_protocol::memory_scope;
use hearth_tool::{Call, Result, Tool};
use serde_json::Value;

pub const NAME: &str = "memory";

const SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "action": {"type": "string", "enum": ["recall", "remember", "forget"]},
    "scope": {"type": "string", "enum": ["project", "global"]},
    "text": {"type": "string"},
    "id": {"type": "string"},
    "workspace": {"type": "string"}
  },
  "required": ["action"]
}"#;

pub struct MemoryTool {
    data_dir: PathBuf,
}

impl MemoryTool {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
    }

    fn workspace<'a>(&self, call: &'a Call, args: &'a Value) -> &'a str {
        args.get("workspace")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(&call.workspace)
    }
}

impl Tool for MemoryTool {
    fn spec(&self) -> ToolSpec {
        static PARSED: OnceLock<Value> = OnceLock::new();
        let schema = PARSED
            .get_or_init(|| serde_json::from_str(SCHEMA).expect("the memory schema is a constant"))
            .clone();
        ToolSpec {
            name: NAME.to_string(),
            description: "Read or update the cross-session notebook. `recall` lists live entries; \
                          `remember` appends one; `forget` removes one by id. Project scope needs \
                          the session workspace; global scope is shared by every project."
                .to_string(),
            schema,
        }
    }

    fn call(&self, call: Call) -> Result {
        let args = &call.args;
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("recall")
            .trim();
        let scope = args
            .get("scope")
            .and_then(Value::as_str)
            .unwrap_or(memory_scope::PROJECT);
        let workspace = self.workspace(&call, args);
        let outcome: std::result::Result<String, hearth_server::memory_route::Problem> =
            match action {
                "recall" => hearth_server::memory_route::report(&self.data_dir, scope, workspace)
                    .and_then(|list| {
                        serde_json::to_string(&list).map_err(|error| {
                            hearth_server::memory_route::Problem::Encode(error.to_string())
                        })
                    }),
                "remember" => {
                    let text = args.get("text").and_then(Value::as_str).unwrap_or("");
                    hearth_server::memory_route::remember(
                        &self.data_dir,
                        scope,
                        workspace,
                        text,
                        now_ms(),
                    )
                    .and_then(|entry| {
                        serde_json::to_string(&entry).map_err(|error| {
                            hearth_server::memory_route::Problem::Encode(error.to_string())
                        })
                    })
                }
                "forget" => {
                    let id = args.get("id").and_then(Value::as_str).unwrap_or("");
                    hearth_server::memory_route::forget(&self.data_dir, id, now_ms()).and_then(
                        |row| {
                            serde_json::to_string(&row).map_err(|error| {
                                hearth_server::memory_route::Problem::Encode(error.to_string())
                            })
                        },
                    )
                }
                other => {
                    return Result::error(
                        "bad_args",
                        format!("unknown memory action {other:?}; use recall, remember or forget"),
                    )
                }
            };
        match outcome {
            Ok(text) => Result::ok(text),
            Err(problem) => {
                let (code, message) = match problem {
                    hearth_server::memory_route::Problem::Invalid(message) => ("bad_args", message),
                    hearth_server::memory_route::Problem::Unknown(id) => {
                        ("not_found", format!("no live memory with id {id:?}"))
                    }
                    hearth_server::memory_route::Problem::Corrupt(message) => {
                        ("memory_corrupt", message)
                    }
                    hearth_server::memory_route::Problem::Io(message) => ("memory_io", message),
                    hearth_server::memory_route::Problem::Encode(message) => {
                        ("memory_encode", message)
                    }
                };
                Result::error(code, message)
            }
        }
    }
}

fn now_ms() -> i64 {
    hearth_core::now_millis()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hearth-memory-tool-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn remember_then_recall_and_forget_round_trip() {
        let dir = scratch("roundtrip");
        let tool = MemoryTool::new(dir.clone());
        let workspace = dir.join("project");
        fs::create_dir_all(&workspace).expect("workspace");

        let remembered = tool.call(Call::new(
            "c1",
            NAME,
            json!({"action": "remember", "scope": "project", "text": "the build uses MSVC"}),
            workspace.to_string_lossy().to_string(),
        ));
        assert!(!remembered.is_error, "{}", remembered.output);

        let recalled = tool.call(Call::new(
            "c2",
            NAME,
            json!({"action": "recall", "scope": "project"}),
            workspace.to_string_lossy().to_string(),
        ));
        assert!(!recalled.is_error, "{}", recalled.output);
        assert!(recalled.output.contains("the build uses MSVC"));

        let id: Value = serde_json::from_str(&remembered.output).expect("entry");
        let id = id.get("id").and_then(Value::as_str).expect("id");
        let forgotten = tool.call(Call::new(
            "c3",
            NAME,
            json!({"action": "forget", "id": id}),
            workspace.to_string_lossy().to_string(),
        ));
        assert!(!forgotten.is_error, "{}", forgotten.output);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recalled_memory_reaches_the_system_prompt_and_forget_removes_it() {
        let dir = scratch("prompt");
        let workspace = dir.join("project");
        fs::create_dir_all(&workspace).expect("workspace");
        let tool = MemoryTool::new(dir.clone());
        let remembered = tool.call(Call::new(
            "c5",
            NAME,
            json!({"action": "remember", "scope": "project", "text": "prefers tabs"}),
            workspace.to_string_lossy().to_string(),
        ));
        assert!(!remembered.is_error, "{}", remembered.output);
        let system =
            crate::wiring::system_with_memory(None, "base", &dir, &workspace.to_string_lossy());
        assert!(system.contains("prefers tabs"), "{system}");

        let id: Value = serde_json::from_str(&remembered.output).expect("entry");
        let id = id.get("id").and_then(Value::as_str).expect("id");
        let forgotten = tool.call(Call::new(
            "c6",
            NAME,
            json!({"action": "forget", "id": id}),
            workspace.to_string_lossy().to_string(),
        ));
        assert!(!forgotten.is_error, "{}", forgotten.output);
        let system =
            crate::wiring::system_with_memory(None, "base", &dir, &workspace.to_string_lossy());
        assert!(!system.contains("prefers tabs"), "{system}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_memory_file_is_an_error_not_an_empty_list() {
        let dir = scratch("broken");
        let path = hearth_server::memory_route::path(&dir);
        fs::create_dir_all(path.parent().expect("parent")).expect("memory dir");
        fs::write(&path, "{bad}\n").expect("write corrupt memory");
        let tool = MemoryTool::new(dir.clone());
        let result = tool.call(Call::new(
            "c4",
            NAME,
            json!({"action": "recall", "scope": "global"}),
            "",
        ));
        assert!(result.is_error);
        assert_eq!(result.code, "memory_corrupt");
        let _ = fs::remove_dir_all(&dir);
    }
}
