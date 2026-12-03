//! Tool wiring shared by every host: the built-ins plus the bridges that reach
//! outside this process (MCP servers, installed skills, subagent delegation,
//! plugins, experts and teams).
//!
//! This lives in `hearth-runtime`, not in `hearth-tool`, because it is the
//! place that knows all three of "what the operator configured", "which
//! process owns the MCP children" and "who is allowed to approve". The host
//! supplies those as `BuildOptions`; the runtime owns the resulting registry,
//! policy and child-process lifecycle. A library that dialled without owning
//! the lifecycle would leak MCP children on every restart.
//!
//! Ordering matters and is deliberate:
//!
//! 1. built-ins first, so the unconditional names exist even when nothing else
//!    is configured;
//! 2. every MCP tool becomes its own `mcp__<server>__<tool>` entry with an
//!    `ask` rule ahead of the sandbox defaults — a remote process is not the
//!    sandbox, and the operator should see the call before it leaves;
//! 3. one `skill` tool for the whole installed set, registered only when at
//!    least one skill was found (an always-present tool that can only say
//!    "there are no skills" costs tokens on every request);
//! 4. the `subagent` tool last, because it has to be built from the registry
//!    it is about to join.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use hearth_config::Config;
use hearth_llm::{Provider, ToolSpec};
use hearth_mcp::{CallResult, Client, Content, Server as McpServer, ToolDef, Transport};
use hearth_skill::{scan, Set as SkillSet, Skill};
use hearth_tool::{
    decode_args, effective_limits, resolve, truncate, Call, Decision, Executor, ExecutorOptions,
    Limits, Meta, Policy, Registry, Result as ToolResult, Rules, Tool, ACTION_ASK, CODE_IO_ERROR,
    CODE_NOT_FOUND, CODE_OUTSIDE_WORKSPACE, CODE_TIMEOUT, ERR_BAD_ARGS,
};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::bridges;

/// Prefix of every bridged MCP tool name.
pub const MCP_NAME_PREFIX: &str = "mcp__";

/// The MCP call succeeded at the protocol level but the server said the tool
/// failed. The model should read the text and decide.
pub const CODE_MCP_TOOL_ERROR: &str = "mcp_tool_error";
/// The server is gone for the rest of the session (sticky in `hearth-mcp`).
pub const CODE_MCP_SERVER_GONE: &str = "mcp_server_gone";
/// A transport or protocol failure that is the remote's fault.
pub const CODE_MCP_CALL_FAILED: &str = "mcp_call_failed";

/// The one tool that exposes every installed skill.
pub const SKILL_TOOL_NAME: &str = "skill";
/// How many skill names the single tool description lists. The description is
/// sent on every request, so an operator with 300 skills must not pay for all
/// of them.
pub const MAX_SKILLS_IN_DESCRIPTION: usize = 24;

const EMPTY_OBJECT_SCHEMA: &str = r#"{"type":"object","properties":{}}"#;

const SKILL_TOOL_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "name": {"type": "string", "description": "Name of the skill to load."},
    "file": {"type": "string", "description": "Optional path of an auxiliary file inside that skill's directory (for example \"reference.md\"). Omit to get the skill body."}
  },
  "required": ["name"],
  "additionalProperties": false
}"#;

/// A line the caller should print on stderr (a skipped server, a skill
/// warning). Collected rather than printed so this module stays testable
/// without capturing a process's stderr.
pub type Notes = Vec<String>;

/// Host-provided MCP OAuth lookup. The interactive browser/loopback login lives
/// in the host (today, `hearth-cli`); the reusable runtime only asks for a token.
pub trait McpAuth: Send + Sync {
    fn access_token(
        &self,
        oauth: &hearth_config::MCPOAuthConfig,
        server: &str,
        data_dir: &str,
        ca_file: Option<&str>,
    ) -> std::result::Result<String, String>;
}

/// Everything needed to build the tool set for one command.
pub struct BuildOptions<'a> {
    pub cfg: &'a Config,
    /// The log this turn appends to. `Some` registers the four log tools
    /// (`session_trace` and the three context tools); `None` leaves them out,
    /// because a tool that cannot resolve one specific log is a trap.
    pub log: Option<PathBuf>,
    pub provider: Arc<dyn Provider>,
    pub model: String,
    pub data_dir: PathBuf,
    pub workspace: String,
    pub sandbox: String,
    /// Remote shell commands, if the operator chose an SSH execution surface.
    /// `None` keeps every command local. File tools are remote only when
    /// `remote_fs` is also set; `remote` by itself is the remote shell surface.
    pub remote: Option<hearth_tool::RemoteShell>,
    /// A probed remote sandbox for `remote`. `None` leaves the remote account as
    /// the only boundary; `Some(Unavailable)` still registers `shell` but every
    /// call refuses, which is what "fail closed" means here.
    pub remote_sandbox: Option<hearth_tool::RemoteSandbox>,
    /// When set, the file tools run against this SSH host rather than the
    /// local workspace. `remote` still controls `shell`; both normally carry the
    /// same destination, but keeping them separate makes the two decisions
    /// explicit at the call site.
    pub remote_fs: Option<hearth_tool::RemoteShell>,
    /// The sandbox installed on every child process the tools start.
    ///
    /// `None` runs them with this process's own privileges, which is right for a
    /// test harness that builds a registry and starts nothing, and wrong for a
    /// real turn: `chat` and `web` both build an enforcer before they get here, so
    /// a missing value would be a bug rather than a mode.
    pub exec_sandbox: Option<Arc<dyn hearth_exec::Sandbox>>,
    /// `None` means no human is available; every `ask` is refused by the
    /// executor, which is the intended unattended behaviour.
    pub approver: Option<Arc<dyn hearth_tool::Approver>>,
    /// Host-provided MCP OAuth. `None` means a configured OAuth server is
    /// skipped with a note instead of starting an interactive login here.
    pub mcp_auth: Option<Arc<dyn McpAuth>>,
    /// An optional memory tool. The CLI passes its server-backed implementation;
    /// a host without one simply does not register the capability.
    pub memory: Option<Arc<dyn Tool>>,
    pub limits: Limits,
    pub system: String,
    pub parent_session: String,
    /// Whether this turn is one round of an open goal. It decides whether
    /// `goal_end` exists at all: the tool is how the model talks to the loop,
    /// and there is no loop to talk to in a one-shot turn.
    pub goal: bool,
    /// The capability pack this turn runs under, already resolved by the caller
    /// from the session's log. `None` means no pack: every tool this build
    /// provides stays, which is what `hearth chat` did before workbenches
    /// existed and what a caller with no pack root still gets.
    pub workbench: Option<&'a hearth_workbench::Workbench>,
    /// Somewhere a human can answer a question about this turn. `None` means no
    /// `ask_user` tool at all: with nobody reachable, offering the tool would
    /// only teach the model to fail in a way that looks like a policy problem.
    pub asker: Option<Arc<dyn hearth_tool::Asker>>,
}

/// The operator's rules plus the bridge rules wiring discovered at startup.
///
/// The bridge half is behind a lock because an MCP server can add a tool after
/// the session started. `Rules` itself is immutable, and rebuilding the whole
/// policy would leave every already-built executor on the old copy; this
/// wrapper lets new remote tools ask without losing the base mode.
struct OverlayPolicy {
    base: Rules,
    extra: Arc<RwLock<Vec<hearth_tool::Rule>>>,
}

impl OverlayPolicy {
    fn new(base: Rules, extra: Arc<RwLock<Vec<hearth_tool::Rule>>>) -> Self {
        Self { base, extra }
    }
}

/// Append one bridge rule unless the exact rule is already there.
fn push_bridge_rule(extra: &Arc<RwLock<Vec<hearth_tool::Rule>>>, rule: hearth_tool::Rule) {
    let mut rules = extra
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if rules.iter().any(|existing| {
        existing.tool == rule.tool && existing.path == rule.path && existing.action == rule.action
    }) {
        return;
    }
    rules.push(rule);
}

impl Policy for OverlayPolicy {
    fn decide(&self, call: &Call) -> (Decision, String) {
        // Bridge rules are checked first, the order `merge` used: a remote
        // tool's `ask` must beat the sandbox mode's `allow`.
        let rules = self
            .extra
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for rule in rules.iter() {
            if rule.tool != "*" && rule.tool != call.name {
                continue;
            }
            // Every bridge rule is name-only today. A path rule here would
            // silently match every call, so skip it rather than widen it.
            if !rule.path.is_empty() {
                continue;
            }
            let decision = match rule.action.as_str() {
                hearth_tool::ACTION_ALLOW => Decision::Allow,
                hearth_tool::ACTION_ASK => Decision::Ask,
                hearth_tool::ACTION_DENY => Decision::Deny,
                _ => continue,
            };
            return (
                decision,
                format!(
                    "bridge rule {:?} -> {} for tool {:?}",
                    rule.tool, rule.action, call.name
                ),
            );
        }
        drop(rules);
        self.base.decide(call)
    }

    fn escalation_is_redundant(&self) -> bool {
        self.base.escalation_is_redundant()
    }
}

/// The result of wiring: a registry the loop reads specs from, the policy that
/// gates it, and the MCP clients that must be closed on exit.
pub struct WiredTools {
    pub registry: Arc<Registry>,
    pub policy: Arc<dyn Policy>,
    pub notes: Notes,
    approver: Option<Arc<dyn hearth_tool::Approver>>,
    limits: Limits,
    workspace: String,
    clients: Vec<Arc<Mutex<Box<dyn Client>>>>,
    /// Kept alive for the life of the turn: dropping a `Host` unloads every
    /// plugin, and a plugin tool that outlived its host would fail on its first
    /// call with "not loaded".
    plugins: Option<Arc<hearth_plugin::Host>>,
    /// The rewrite seams contributed by loaded plugins. Empty when no enabled
    /// plugin claims any hook phase, and empty is inert: the loop then never
    /// consults a hook and writes no `hook/rewrite`.
    hooks: hearth_agent::Hooks,
}

impl WiredTools {
    /// The executor the loop runs tools through: the registry this wiring built,
    /// the policy that includes every MCP `ask` rule, and the approver the caller
    /// supplied (a human, or nobody).
    pub fn executor(&self) -> Executor {
        Executor::new(
            Arc::clone(&self.registry),
            ExecutorOptions {
                policy: Some(Arc::clone(&self.policy)),
                approver: self.approver.clone(),
                limits: self.limits,
                workspace: self.workspace.clone(),
                spill_bytes: hearth_tool::executor::DEFAULT_SPILL_BYTES,
                batch_max: hearth_tool::DEFAULT_BATCH_MAX,
            },
        )
    }

    /// Names in registry order, for the `tools=N` diagnostic line.
    pub fn names(&self) -> Vec<String> {
        self.registry.names()
    }

    /// The plugin host, if any plugin was loaded.
    ///
    /// The field exists to keep the host alive: dropping it unloads every plugin
    /// (its `Drop` does that), and a `PluginTool` that outlived its host would
    /// fail on its first call. Reading it is therefore only for callers that want
    /// to ask a plugin something out of band — the tools hold their own `Arc`.
    pub fn plugins(&self) -> Option<&Arc<hearth_plugin::Host>> {
        self.plugins.as_ref()
    }

    /// The hook seams a loaded plugin contributed. Empty means the loop runs
    /// with no extension point installed — the inert case.
    pub fn hooks(&self) -> &hearth_agent::Hooks {
        &self.hooks
    }

    /// Close every MCP client. Idempotent; children are killed here, so it must
    /// run before the process exits even on the error paths.
    pub fn close(&mut self) {
        for client in &self.clients {
            let mut guard = match client.lock() {
                Ok(guard) => guard,
                // A poisoned lock means a tool call panicked while holding the
                // connection; closing through the poison is still correct.
                Err(poisoned) => poisoned.into_inner(),
            };
            let _ = guard.close();
        }
        self.clients.clear();
    }
}

impl Drop for WiredTools {
    fn drop(&mut self) {
        self.close();
    }
}

// ---------------------------------------------------------------------------
// MCP naming
// ---------------------------------------------------------------------------

/// Escapes one name segment so the result contains only `[a-z0-9_]`.
///
/// `_` becomes `__` and `.` becomes `_dot_`; every other byte outside
/// `[a-z0-9]` becomes `_u<2 hex>_`, uppercase letters included — lower-casing
/// `Read` would collide with a real `read`. The result is pure ASCII and
/// deterministic, so the same server yields the same tool name on every run,
/// which is what lets a policy rule name it.
pub fn escape_mcp_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 8);
    for byte in name.bytes() {
        match byte {
            b'a'..=b'z' | b'0'..=b'9' => out.push(byte as char),
            b'_' => out.push_str("__"),
            b'.' => out.push_str("_dot_"),
            // Escaped per byte, so a multi-byte rune becomes several escapes
            // rather than one lossy character.
            other => out.push_str(&format!("_u{other:02x}_")),
        }
    }
    out
}

/// `mcp__<server>__<tool>`, the frozen bridge name.
///
/// `MCP_NAME_PREFIX` already carries its trailing double underscore, so the
/// separator here is exactly one more `__` between the two escaped segments.
pub fn mcp_tool_name(server: &str, remote: &str) -> String {
    format!(
        "{MCP_NAME_PREFIX}{}__{}",
        escape_mcp_name(server),
        escape_mcp_name(remote)
    )
}

/// One remote tool behind the `Tool` interface.
struct McpTool {
    /// Shared with every other tool of the same server: a `Client` is `&mut`
    /// for every call, so the connection is serialised. Two MCP servers stay
    /// independent because they have two handles.
    client: Arc<Mutex<Box<dyn Client>>>,
    server: String,
    /// The name the server knows.
    remote: String,
    /// `mcp__<server>__<tool>`.
    name: String,
    /// Precomputed: the loop asks for the spec on every request, and a remote
    /// description must not be re-fetched per request.
    spec: ToolSpec,
    limits: Limits,
}

impl Tool for McpTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn call(&self, call: Call) -> ToolResult {
        // Verbatim, not decoded and re-encoded: the arguments belong to the
        // remote tool's schema, and a round trip would drop fields this build
        // does not know about.
        let args = if call.args.is_null() {
            json!({})
        } else {
            call.args.clone()
        };

        let mut guard = match self.client.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let outcome = guard.call(&self.remote, args);

        let mut meta = Meta::new();
        meta.insert("server".into(), json!(self.server));
        meta.insert("tool".into(), json!(self.remote));

        match outcome {
            Ok(result) => {
                meta.insert("blocks".into(), json!(result.content.len()));
                let (output, cut) = truncate(&self.render(&result), effective_limits(self.limits));
                let mut out = ToolResult::ok(output);
                out.meta = meta;
                out.truncated = cut;
                if result.is_error {
                    // The server said the call failed. Pass that through but
                    // keep its text: it is usually the only explanation.
                    out.is_error = true;
                    out.code = CODE_MCP_TOOL_ERROR.to_string();
                }
                out
            }
            Err(err) => {
                let code = self.failure_code(&err);
                let mut out = ToolResult::error(code, self.failure_text(code, &err));
                out.meta = meta;
                out
            }
        }
    }
}

/// One MCP resource surface behind one tool per server.
struct McpResourceTool {
    client: Arc<Mutex<Box<dyn Client>>>,
    server: String,
    spec: ToolSpec,
    limits: Limits,
}

impl Tool for McpResourceTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn call(&self, call: Call) -> ToolResult {
        let uri = call
            .args
            .get("uri")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if uri.is_empty() {
            return ToolResult::error(ERR_BAD_ARGS, "mcp_resource: \"uri\" is required");
        }
        let mut guard = match self.client.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        match guard.read_resource(uri) {
            Ok(contents) => {
                if contents.is_empty() {
                    return ToolResult::ok(format!(
                        "mcp_resource: server {:?} returned no content for {uri:?}",
                        self.server
                    ))
                    .with_meta("server", json!(self.server))
                    .with_meta("uri", json!(uri));
                }
                let mut text = String::new();
                for content in &contents {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&content.as_text());
                }
                let (text, cut) = truncate(&text, effective_limits(self.limits));
                let mut out = ToolResult::ok(text);
                out.truncated = cut;
                out.meta.insert("server".into(), json!(self.server));
                out.meta.insert("uri".into(), json!(uri));
                out.meta.insert("blocks".into(), json!(contents.len()));
                out
            }
            Err(err) => ToolResult::error(
                CODE_MCP_CALL_FAILED,
                format!("mcp_resource: server {:?}: {err}", self.server),
            ),
        }
    }
}

/// One MCP change-notification surface. The protocol delivers these
/// asynchronously; this tool is where the model drains them. It is deliberately
/// polling rather than hot-swapping the registry: a tool list that changes
/// under a running turn would let the model call a tool that was never in the
/// request it just sent.
struct McpNotificationTool {
    client: Arc<Mutex<Box<dyn Client>>>,
    server: String,
    spec: ToolSpec,
    limits: Limits,
}

impl Tool for McpNotificationTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn call(&self, call: Call) -> ToolResult {
        let action = call
            .args
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let mut guard = match self.client.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        match action {
            "poll" => {
                let notes = guard.notifications();
                let mut lines = Vec::new();
                for note in notes.iter().take(50) {
                    lines.push(format!("- {}", note.render()));
                }
                if notes.len() > 50 {
                    lines.push(format!(
                        "- ... and {} more; poll again after this batch",
                        notes.len() - 50
                    ));
                }
                let body = if lines.is_empty() {
                    format!(
                        "mcp_changes: server {:?} has no queued notifications",
                        self.server
                    )
                } else {
                    format!(
                        "mcp_changes: {} notification(s) from server {:?}:\n{}",
                        notes.len(),
                        self.server,
                        lines.join("\n")
                    )
                };
                let (body, cut) = truncate(&body, effective_limits(self.limits));
                let mut out = ToolResult::ok(body);
                out.truncated = cut;
                out.meta.insert("server".into(), json!(self.server));
                out.meta.insert("action".into(), json!("poll"));
                out.meta.insert("count".into(), json!(notes.len()));
                out.meta.insert(
                    "notifications".into(),
                    serde_json::to_value(&notes).unwrap_or(Value::Null),
                );
                out
            }
            "subscribe" | "unsubscribe" => {
                let uri = call
                    .args
                    .get("uri")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if uri.is_empty() {
                    return ToolResult::error(
                        ERR_BAD_ARGS,
                        format!("mcp_changes: action={action} requires \"uri\""),
                    );
                }
                let result = if action == "subscribe" {
                    guard.subscribe(uri)
                } else {
                    guard.unsubscribe(uri)
                };
                match result {
                    Ok(()) => ToolResult::ok(format!(
                        "mcp_changes: {action}d {uri:?} on server {:?}\nNotifications are queued in this process; use action=poll to read them.",
                        self.server
                    ))
                    .with_meta("server", json!(self.server))
                    .with_meta("action", json!(action))
                    .with_meta("uri", json!(uri)),
                    Err(err) => ToolResult::error(
                        CODE_MCP_CALL_FAILED,
                        format!("mcp_changes: server {:?}: {err}", self.server),
                    ),
                }
            }
            other => ToolResult::error(
                ERR_BAD_ARGS,
                format!(
                    "mcp_changes: unknown action {other:?}; use poll, subscribe or unsubscribe"
                ),
            ),
        }
    }

    fn parallel_safe(&self) -> bool {
        false
    }
}

/// Re-read one MCP server's `tools/list` and update the live registry.
///
/// The loop asks the registry for specs before every request, so a tool added
/// here is advertised from the next request without restarting the session.
/// Removal is immediate: a tool the server withdrew disappears from the
/// registry, and a call already in flight keeps the `Arc` it looked up.
struct McpRefreshTool {
    client: Arc<Mutex<Box<dyn Client>>>,
    server: String,
    registry: Arc<Registry>,
    extra: Arc<RwLock<Vec<hearth_tool::Rule>>>,
    /// Full bridge names this server's tool surface owned at the previous
    /// refresh. Only these may be removed; another server's tools share the
    /// registry but not this set.
    known: Arc<Mutex<BTreeSet<String>>>,
    /// Resource URIs this server listed at the previous refresh, so a refresh
    /// can say what it added and removed instead of just "changed".
    resource_known: Arc<Mutex<BTreeSet<String>>>,
    /// Prompt names this server listed at the previous refresh.
    prompt_known: Arc<Mutex<BTreeSet<String>>>,
    /// Which lists the server promised can change. A surface that did not
    /// declare `listChanged` is not re-read: re-reading it would turn a
    /// notification bridge into a polling loop the server never agreed to.
    surfaces: McpSurfaces,
    resource_name: String,
    prompt_name: String,
    /// Whether this server got the bridge name. A duplicate server name can
    /// lose it to the first server, and the loser must not steal it back.
    owns_resource: bool,
    owns_prompt: bool,
    /// Names this server has already spent on resources, prompts, changes and
    /// refresh. A remote tool with the same short name must not overwrite them.
    reserved: BTreeSet<String>,
    spec: ToolSpec,
    limits: Limits,
}

/// `(total, added, removed, skipped)` from a tool-list refresh.
type ToolRefresh = (usize, Vec<String>, Vec<String>, Vec<String>);
/// `(total, added, removed)` from a resource or prompt refresh.
type ListRefresh = (usize, Vec<String>, Vec<String>);

impl McpRefreshTool {
    fn apply_tools(&self, defs: Vec<ToolDef>) -> ToolRefresh {
        let mut next: BTreeSet<String> = BTreeSet::new();
        let mut added = Vec::new();
        let mut skipped = Vec::new();
        for def in defs {
            let remote = def.name.trim().to_string();
            if remote.is_empty() {
                continue;
            }
            let name = mcp_tool_name(&self.server, &remote);
            if !next.insert(name.clone()) {
                continue;
            }
            if self.reserved.contains(&name) {
                skipped.push(remote);
                continue;
            }
            let tool = McpTool {
                client: Arc::clone(&self.client),
                server: self.server.clone(),
                remote: remote.clone(),
                spec: mcp_spec(&name, &self.server, &remote, &def),
                name: name.clone(),
                limits: self.limits,
            };
            let existed = self.registry.upsert_arc(Arc::new(tool)).is_some();
            if !existed {
                added.push(name.clone());
                push_bridge_rule(&self.extra, hearth_tool::Rule::new(name, "", ACTION_ASK));
            }
        }

        let mut removed = Vec::new();
        let mut known = match self.known.lock() {
            Ok(known) => known,
            Err(poisoned) => poisoned.into_inner(),
        };
        for old in known.iter() {
            if next.contains(old) {
                continue;
            }
            if self.registry.remove(old).is_some() {
                removed.push(old.clone());
            }
        }
        let total = next.len();
        *known = next;
        (total, added, removed, skipped)
    }

    fn apply_resources(&self, list: Vec<hearth_mcp::ResourceDef>) -> ListRefresh {
        let next: BTreeSet<String> = list
            .iter()
            .map(|resource| resource.uri.trim().to_string())
            .filter(|uri| !uri.is_empty())
            .collect();
        let existed = self.registry.lookup(&self.resource_name).is_some();
        if next.is_empty() {
            if existed {
                self.registry.remove(&self.resource_name);
            }
        } else if self.owns_resource {
            let tool = McpResourceTool {
                client: Arc::clone(&self.client),
                server: self.server.clone(),
                spec: mcp_resource_spec(&self.resource_name, &self.server, &list),
                limits: self.limits,
            };
            self.registry.upsert_arc(Arc::new(tool));
            if !existed {
                push_bridge_rule(
                    &self.extra,
                    hearth_tool::Rule::new(self.resource_name.clone(), "", ACTION_ASK),
                );
            }
        }
        let mut known = match self.resource_known.lock() {
            Ok(known) => known,
            Err(poisoned) => poisoned.into_inner(),
        };
        let added: Vec<String> = next.difference(&known).cloned().collect();
        let removed: Vec<String> = known.difference(&next).cloned().collect();
        let total = next.len();
        *known = next;
        (total, added, removed)
    }

    fn apply_prompts(&self, list: Vec<hearth_mcp::PromptDef>) -> ListRefresh {
        let next: BTreeSet<String> = list
            .iter()
            .map(|prompt| prompt.name.trim().to_string())
            .filter(|name| !name.is_empty())
            .collect();
        let existed = self.registry.lookup(&self.prompt_name).is_some();
        if next.is_empty() {
            if existed {
                self.registry.remove(&self.prompt_name);
            }
        } else if self.owns_prompt {
            let tool = McpPromptTool {
                client: Arc::clone(&self.client),
                server: self.server.clone(),
                spec: mcp_prompt_spec(&self.prompt_name, &self.server, &list),
                limits: self.limits,
                prompts: list,
            };
            self.registry.upsert_arc(Arc::new(tool));
            if !existed {
                push_bridge_rule(
                    &self.extra,
                    hearth_tool::Rule::new(self.prompt_name.clone(), "", ACTION_ASK),
                );
            }
        }
        let mut known = match self.prompt_known.lock() {
            Ok(known) => known,
            Err(poisoned) => poisoned.into_inner(),
        };
        let added: Vec<String> = next.difference(&known).cloned().collect();
        let removed: Vec<String> = known.difference(&next).cloned().collect();
        let total = next.len();
        *known = next;
        (total, added, removed)
    }
}

impl Tool for McpRefreshTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn call(&self, _call: Call) -> ToolResult {
        let mut guard = match self.client.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let mut attempted = 0usize;
        let mut problems = Vec::new();
        let mut tools: Option<ToolRefresh> = None;
        if self.surfaces.tools {
            attempted += 1;
            match guard.tools() {
                Ok(defs) => tools = Some(self.apply_tools(defs)),
                Err(err) => problems.push(format!("tools/list: {err}")),
            }
        }
        let mut resources: Option<ListRefresh> = None;
        if self.surfaces.resources {
            attempted += 1;
            match guard.resources() {
                Ok(list) => resources = Some(self.apply_resources(list)),
                Err(err) => problems.push(format!("resources/list: {err}")),
            }
        }
        let mut prompts: Option<ListRefresh> = None;
        if self.surfaces.prompts {
            attempted += 1;
            match guard.prompts() {
                Ok(list) => prompts = Some(self.apply_prompts(list)),
                Err(err) => problems.push(format!("prompts/list: {err}")),
            }
        }
        drop(guard);

        let mut body = format!("mcp_refresh: server {:?}", self.server);
        if let Some((total, added, removed, skipped)) = &tools {
            body.push_str(&format!(
                " now lists {total} tool(s); {} added, {} removed.",
                added.len(),
                removed.len()
            ));
            if !added.is_empty() {
                body.push_str(&format!("\nAdded: {}", added.join(", ")));
            }
            if !removed.is_empty() {
                body.push_str(&format!("\nRemoved: {}", removed.join(", ")));
            }
            if !skipped.is_empty() {
                body.push_str(&format!(
                    "\nSkipped (name already used by a bridge surface): {}",
                    skipped.join(", ")
                ));
            }
        } else if !self.surfaces.tools {
            body.push_str(" (tools not refreshed)");
        }
        if let Some((total, added, removed)) = &resources {
            body.push_str(&format!(
                "\nResources: {total} now; {} added, {} removed.",
                added.len(),
                removed.len()
            ));
            if !added.is_empty() {
                body.push_str(&format!("\nResource added: {}", added.join(", ")));
            }
            if !removed.is_empty() {
                body.push_str(&format!("\nResource removed: {}", removed.join(", ")));
            }
        }
        if let Some((total, added, removed)) = &prompts {
            body.push_str(&format!(
                "\nPrompts: {total} now; {} added, {} removed.",
                added.len(),
                removed.len()
            ));
            if !added.is_empty() {
                body.push_str(&format!("\nPrompt added: {}", added.join(", ")));
            }
            if !removed.is_empty() {
                body.push_str(&format!("\nPrompt removed: {}", removed.join(", ")));
            }
        }
        if !problems.is_empty() {
            body.push_str(&format!("\nNot refreshed: {}", problems.join("; ")));
        }
        body.push_str(
            "\nNew tools are advertised from the next model request. Resource and prompt lists changed here take effect on the next request too; a surface this server did not declare as changeable stays fixed until restart.",
        );
        let (body, cut) = truncate(&body, effective_limits(self.limits));

        if attempted > 0 && problems.len() == attempted {
            return ToolResult::error(CODE_MCP_CALL_FAILED, body);
        }
        let mut out = ToolResult::ok(body)
            .with_meta("server", json!(self.server))
            .with_meta("surfaces", {
                let mut names = Vec::new();
                if self.surfaces.tools {
                    names.push("tools");
                }
                if self.surfaces.resources {
                    names.push("resources");
                }
                if self.surfaces.prompts {
                    names.push("prompts");
                }
                json!(names)
            });
        if let Some((total, added, removed, _)) = tools {
            out = out
                .with_meta("total", json!(total))
                .with_meta("added", json!(added))
                .with_meta("removed", json!(removed));
        }
        if let Some((total, added, removed)) = resources {
            out = out.with_meta(
                "resources",
                json!({"total": total, "added": added, "removed": removed}),
            );
        }
        if let Some((total, added, removed)) = prompts {
            out = out.with_meta(
                "prompts",
                json!({"total": total, "added": added, "removed": removed}),
            );
        }
        out.truncated = cut;
        out
    }

    fn parallel_safe(&self) -> bool {
        false
    }
}

/// One MCP prompt surface behind one tool per server.
struct McpPromptTool {
    client: Arc<Mutex<Box<dyn Client>>>,
    server: String,
    spec: ToolSpec,
    limits: Limits,
    prompts: Vec<hearth_mcp::PromptDef>,
}

fn missing_required_prompt_args(prompt: &hearth_mcp::PromptDef, arguments: &Value) -> Vec<String> {
    let Some(values) = arguments.as_object() else {
        return prompt
            .arguments
            .iter()
            .filter(|arg| arg.required)
            .map(|arg| arg.name.clone())
            .collect();
    };
    prompt
        .arguments
        .iter()
        .filter(|arg| arg.required)
        .filter(|arg| match values.get(&arg.name) {
            None | Some(Value::Null) => true,
            Some(_) => false,
        })
        .map(|arg| arg.name.clone())
        .collect()
}

impl Tool for McpPromptTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn call(&self, call: Call) -> ToolResult {
        let name = call
            .args
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if name.is_empty() {
            return ToolResult::error(ERR_BAD_ARGS, "mcp_prompt: \"name\" is required");
        }
        let arguments = match call.args.get("arguments") {
            None => json!({}),
            Some(value @ Value::Object(_)) => value.clone(),
            Some(_) => {
                return ToolResult::error(
                    ERR_BAD_ARGS,
                    "mcp_prompt: \"arguments\" must be an object",
                )
            }
        };
        let Some(prompt) = self.prompts.iter().find(|prompt| prompt.name == name) else {
            let available: Vec<&str> = self.prompts.iter().map(|p| p.name.as_str()).collect();
            return ToolResult::error(
                ERR_BAD_ARGS,
                format!(
                    "mcp_prompt: server {:?} has no prompt {:?}; available: {}",
                    self.server,
                    name,
                    available.join(", ")
                ),
            );
        };
        let missing = missing_required_prompt_args(prompt, &arguments);
        if !missing.is_empty() {
            return ToolResult::error(
                ERR_BAD_ARGS,
                format!(
                    "mcp_prompt: prompt {:?} requires argument(s): {}",
                    name,
                    missing.join(", ")
                ),
            );
        }
        let mut guard = match self.client.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        match guard.prompt(name, arguments) {
            Ok(prompt) => {
                let (text, cut) = truncate(&prompt.as_text(), effective_limits(self.limits));
                let mut out = ToolResult::ok(text);
                out.truncated = cut;
                out.meta.insert("server".into(), json!(self.server));
                out.meta.insert("prompt".into(), json!(name));
                out
            }
            Err(err) => ToolResult::error(
                CODE_MCP_CALL_FAILED,
                format!("mcp_prompt: server {:?}: {err}", self.server),
            ),
        }
    }
}

impl McpTool {
    fn render(&self, result: &CallResult) -> String {
        if result.content.is_empty() {
            return format!("{}: the MCP server returned no content.", self.name);
        }
        let mut out = String::new();
        for (index, block) in result.content.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            out.push_str(&render_block(block));
        }
        out
    }

    fn failure_code(&self, err: &hearth_mcp::Error) -> &'static str {
        match err {
            // Sticky by design: the same client will never answer again, so a
            // retry is a guaranteed lost turn.
            hearth_mcp::Error::ServerGone(_) => CODE_MCP_SERVER_GONE,
            hearth_mcp::Error::Timeout(_) => CODE_TIMEOUT,
            _ => CODE_MCP_CALL_FAILED,
        }
    }

    fn failure_text(&self, code: &str, err: &hearth_mcp::Error) -> String {
        match code {
            CODE_MCP_SERVER_GONE => format!(
                "{}: MCP server {:?} is gone ({err}). Do not retry this tool: that server will not answer again in this session. Continue without its tools, or tell the user the server needs to be restarted.",
                self.name, self.server
            ),
            CODE_TIMEOUT => format!(
                "{}: MCP server {:?} did not answer in time: {err}",
                self.name, self.server
            ),
            _ => format!(
                "{}: MCP server {:?} call failed: {err}",
                self.name, self.server
            ),
        }
    }
}

/// Text blocks pass through; binary blocks are summarised by type, size and
/// MIME type and their base64 payload is dropped — a base64 image in the
/// context window is thousands of tokens the model cannot decode.
fn render_block(block: &Content) -> String {
    match block.type_.as_str() {
        "text" | "" => block.text.clone().unwrap_or_default(),
        "image" => format!("[{}]", summarise_binary("image", block)),
        other => {
            // Unknown block types keep their text if the server sent any (the
            // spec allows extra fields), otherwise they are summarised.
            match &block.text {
                Some(text) if !text.is_empty() => text.clone(),
                _ => format!("[{}]", summarise_binary(other, block)),
            }
        }
    }
}

fn summarise_binary(kind: &str, block: &Content) -> String {
    let mime = match &block.mime_type {
        Some(mime) if !mime.is_empty() => mime.as_str(),
        _ => "unknown type",
    };
    // `data` is base64, so 3/4 of its length is the decoded size: close enough
    // for a summary, and never an excuse to decode the payload.
    let decoded = block
        .data
        .as_ref()
        .map(|data| data.len() / 4 * 3)
        .unwrap_or(0);
    format!("{kind} {mime}, about {decoded} bytes; payload not shown")
}

// ---------------------------------------------------------------------------
// Skills
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct SkillToolArgs {
    #[serde(default)]
    name: String,
    #[serde(default)]
    file: String,
}

/// The single tool for a scanned skill set.
struct SkillTool {
    by_name: BTreeMap<String, Skill>,
    /// Sorted, so the description and every "available skills" list is stable.
    names: Vec<String>,
    description: String,
    limits: Limits,
}

/// The schema is a build-time constant; parsing it once keeps every tool-list
/// request from re-decoding the same JSON. `ToolSpec` owns a `Value`, so the
/// clone is the only per-call cost left.
static SKILL_SCHEMA: OnceLock<serde_json::Value> = OnceLock::new();

impl Tool for SkillTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: SKILL_TOOL_NAME.to_string(),
            description: self.description.clone(),
            schema: SKILL_SCHEMA
                .get_or_init(|| {
                    serde_json::from_str(SKILL_TOOL_SCHEMA).expect("the skill schema is a constant")
                })
                .clone(),
        }
    }

    fn call(&self, call: Call) -> ToolResult {
        let args: SkillToolArgs = match decode_args(&call) {
            Ok(args) => args,
            Err(fail) => return fail,
        };
        let name = args.name.trim();
        if name.is_empty() {
            return ToolResult::error(
                ERR_BAD_ARGS,
                format!(
                    "{SKILL_TOOL_NAME}: \"name\" is required; available skills: {}",
                    self.available()
                ),
            );
        }
        let Some(skill) = self.by_name.get(name) else {
            // not_found rather than bad_args: the name was well formed, the
            // skill simply is not installed, and the list is the recovery hint.
            return ToolResult::error(
                CODE_NOT_FOUND,
                format!(
                    "{SKILL_TOOL_NAME}: no skill named {name:?}; available skills: {}",
                    self.available()
                ),
            );
        };

        let want = args.file.trim();
        if !want.is_empty() {
            return self.read_file(skill, want);
        }

        // Loaded at call time, so wiring 50 skills reads no files and an edited
        // SKILL.md is picked up by the next call instead of after a restart.
        let loaded = match skill.load() {
            Ok(loaded) => loaded,
            Err(err) => {
                return ToolResult::error(
                    CODE_IO_ERROR,
                    format!("{SKILL_TOOL_NAME}: load skill {name:?}: {err}"),
                )
            }
        };
        let mut out = loaded.body.trim().to_string();
        if out.is_empty() && loaded.files.is_empty() {
            out = format!("Skill {name:?} has an empty body.");
        }
        if !loaded.files.is_empty() {
            out = append_file_list(out, &loaded.files);
        }
        let (text, cut) = truncate(&out, effective_limits(self.limits));
        let mut result = ToolResult::ok(text);
        result.truncated = cut;
        result.meta.insert("skill".into(), json!(name));
        result
            .meta
            .insert("files".into(), json!(loaded.files.len()));
        result
    }
}

impl SkillTool {
    fn available(&self) -> String {
        if self.names.is_empty() {
            return "none".to_string();
        }
        self.names.join(", ")
    }

    /// Reads one auxiliary file from inside the skill directory.
    ///
    /// The containment check is a security boundary, not a convenience: a skill
    /// is third-party content, and a prompt-injected model must not be able to
    /// turn `{"name":"x","file":"../../config.json"}` into a read of the user's
    /// configuration. `resolve` cleans the path and rechecks it after resolving
    /// symlinks, so both `..` and a symlink out of the directory are refused.
    fn read_file(&self, skill: &Skill, want: &str) -> ToolResult {
        if skill.dir.trim().is_empty() {
            return ToolResult::error(
                CODE_NOT_FOUND,
                format!(
                    "{SKILL_TOOL_NAME}: skill {:?} has no directory on disk",
                    skill.name
                ),
            );
        }
        let path = match resolve(&skill.dir, want) {
            Ok(path) => path,
            Err(err) => {
                if hearth_tool::is_outside(&err) {
                    return ToolResult::error(
                        CODE_OUTSIDE_WORKSPACE,
                        format!(
                            "{SKILL_TOOL_NAME}: {want:?} is outside the skill directory of {:?}; only files inside it can be read",
                            skill.name
                        ),
                    );
                }
                return ToolResult::error(
                    CODE_NOT_FOUND,
                    format!("{SKILL_TOOL_NAME}: {}", describe(&err)),
                );
            }
        };
        let meta = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(err) => {
                return ToolResult::error(
                    CODE_NOT_FOUND,
                    format!("{SKILL_TOOL_NAME}: {want:?}: {err}"),
                )
            }
        };
        if meta.is_dir() {
            return ToolResult::error(
                CODE_IO_ERROR,
                format!(
                    "{SKILL_TOOL_NAME}: {want:?} is a directory in skill {:?}, not a file; its files are: {}",
                    skill.name,
                    if skill.files.is_empty() {
                        "none".to_string()
                    } else {
                        skill.files.join(", ")
                    }
                ),
            );
        }
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                return ToolResult::error(
                    CODE_IO_ERROR,
                    format!("{SKILL_TOOL_NAME}: read {want:?}: {err}"),
                )
            }
        };
        let text = String::from_utf8_lossy(&bytes).to_string();
        let (output, cut) = truncate(&text, effective_limits(self.limits));
        let mut result = ToolResult::ok(output);
        result.truncated = cut;
        result.meta.insert("skill".into(), json!(skill.name));
        result.meta.insert("file".into(), json!(want));
        result.meta.insert("bytes".into(), json!(bytes.len()));
        result
    }
}

fn append_file_list(body: String, files: &[String]) -> String {
    let mut out = body;
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str("Files in this skill's directory: ");
    out.push_str(&files.join(", "));
    out
}

fn describe(err: &hearth_tool::PathError) -> String {
    format!("{err}")
}

fn skill_description(names: &[String], by_name: &BTreeMap<String, Skill>) -> String {
    let mut out = String::from(
        "Load an installed skill: the full instructions for a task, kept in a skill directory. Call with {\"name\": ...}; pass \"file\" to read one auxiliary file from that skill's directory.",
    );
    if names.is_empty() {
        out.push_str(" No skills are installed in this session.");
        return out;
    }
    out.push_str(" Available skills:");
    for (index, name) in names.iter().enumerate() {
        if index == MAX_SKILLS_IN_DESCRIPTION {
            // Sorted order makes the truncation stable across runs.
            out.push_str(&format!(
                " …and {} more (call with a name to use one).",
                names.len() - index
            ));
            break;
        }
        let description = by_name
            .get(name)
            .map(|skill| skill.description.trim().to_string())
            .unwrap_or_default();
        if description.is_empty() {
            out.push_str(&format!(" {name}."));
        } else {
            out.push_str(&format!(" {name} ({description})."));
        }
    }
    out
}

/// Keep only the skills a workbench named, and return the names it asked for
/// that this machine does not have.
///
/// An empty `requested` list is "no opinion", not "none": a pack that does not
/// mention skills keeps the whole scanned set. The order of the returned missing
/// names follows the pack so diagnostics read like the file the operator wrote.
fn restrict_skills(set: &mut SkillSet, requested: &[String]) -> Vec<String> {
    use std::collections::BTreeSet;

    let wanted: BTreeSet<&str> = requested
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let missing: Vec<String> = wanted
        .iter()
        .filter(|name| !set.skills.iter().any(|skill| skill.name == **name))
        .map(|name| (*name).to_string())
        .collect();
    set.skills
        .retain(|skill| wanted.contains(skill.name.as_str()));
    missing
}

fn skill_tool(set: SkillSet, limits: Limits) -> SkillTool {
    let mut by_name = BTreeMap::new();
    let mut names = Vec::new();
    for skill in set.skills {
        if skill.name.trim().is_empty() {
            continue;
        }
        // `scan` already resolves duplicates (first root wins); this only stops
        // a hand-built set from silently shadowing one.
        if by_name.contains_key(&skill.name) {
            continue;
        }
        names.push(skill.name.clone());
        by_name.insert(skill.name.clone(), skill);
    }
    names.sort();
    let description = skill_description(&names, &by_name);
    SkillTool {
        by_name,
        names,
        description,
        limits,
    }
}

// ---------------------------------------------------------------------------
// Loggers
// ---------------------------------------------------------------------------

/// A logger that collects diagnostics for the caller to print. Both
/// `hearth-mcp` and `hearth-subagent` define their own narrow `Logger` trait on
/// purpose (neither may depend on a CLI type), so this implements both.
#[derive(Clone, Default)]
pub struct NoteLogger {
    notes: Arc<Mutex<Vec<String>>>,
}

impl NoteLogger {
    pub fn take(&self) -> Notes {
        match self.notes.lock() {
            Ok(mut notes) => std::mem::take(&mut *notes),
            Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
        }
    }

    fn push(&self, level: &str, message: &str) {
        if let Ok(mut notes) = self.notes.lock() {
            notes.push(format!("{level}: {message}"));
        }
    }
}

impl hearth_mcp::Logger for NoteLogger {
    fn debug(&self, message: &str) {
        // Debug output is protocol chatter; it is only interesting when
        // something is wrong, and then the warning says so.
        let _ = message;
    }

    fn warn(&self, message: &str) {
        self.push("mcp", message);
    }
}

impl hearth_subagent::Logger for NoteLogger {
    fn info(&self, message: &str) {
        self.push("subagent", message);
    }

    fn warn(&self, message: &str) {
        self.push("subagent", message);
    }

    fn error(&self, message: &str) {
        self.push("subagent", message);
    }
}

/// Wires the frozen `Executor` into the agent's `ToolRunner` boundary.
struct ExecutorRunner {
    executor: Executor,
    /// `Some(only)` when the parent opted into auto verify and its registry
    /// actually carries `verify`. A subagent tool adapter reads this through
    /// `ToolRunner::auto_verify` and runs it only when the child's filtered tool
    /// list also advertises `verify`.
    auto_verify: Option<String>,
}

impl hearth_agent::ToolRunner for ExecutorRunner {
    fn specs(&self) -> Vec<ToolSpec> {
        self.executor.specs()
    }

    fn parallel_safe(&self, name: &str) -> bool {
        self.executor.parallel_safe(name)
    }

    fn auto_verify(&self) -> Option<String> {
        self.auto_verify.clone()
    }

    fn run(&self, call: hearth_llm::ToolCall) -> hearth_core::Result<hearth_agent::ToolResult> {
        let input = Call::from_tool_call(&call, self.executor.workspace());
        Ok(agent_result(self.executor.run(input)))
    }

    fn run_in(
        &self,
        call: hearth_llm::ToolCall,
        workspace: &str,
    ) -> hearth_core::Result<hearth_agent::ToolResult> {
        let input = Call::from_tool_call(&call, workspace);
        Ok(agent_result(
            self.executor
                .with_workspace(workspace.to_string())
                .run(input),
        ))
    }
}

/// The auto-verify group a subagent/team runner should expose. The child only
/// runs it when its own filtered tool list advertises `verify`; this function
/// decides whether the parent has both the opt-in and the tool at all.
fn auto_verify_group(registry: &Registry, cfg: &Config) -> Option<String> {
    if !cfg.verify.after_edit {
        return None;
    }
    registry
        .specs()
        .iter()
        .any(|spec| spec.name == "verify")
        .then(|| cfg.verify.only.clone())
}

fn agent_result(out: hearth_tool::Result) -> hearth_agent::ToolResult {
    hearth_agent::ToolResult {
        output: out.output,
        is_error: out.is_error,
        code: out.code,
        truncated: out.truncated,
        meta: if out.meta.is_empty() {
            None
        } else {
            Some(Value::Object(out.meta))
        },
        parts: out.parts,
    }
}

// ---------------------------------------------------------------------------
// Wiring
// ---------------------------------------------------------------------------

/// The system prompt for a turn under `pack`.
///
/// The pack's body goes first and the caller's own prompt after a rule, because
/// the body is the standing instruction ("you are in the writing workbench") and
/// the caller's text is this invocation's addition. The marker is an HTML
/// comment: it is invisible to a renderer and greppable in a log, so a reader can
/// tell which pack produced a request without a second copy of the prompt.
///
/// Pure: no clock, no filesystem, no randomness. Two calls with the same pack and
/// the same base produce the same bytes, which is what makes the prompt
/// fingerprint in `request/context` a stable identity.
pub fn system_for(pack: Option<&hearth_workbench::Workbench>, base: &str) -> String {
    let Some(pack) = pack else {
        return base.to_string();
    };
    let mut out = format!("<!-- workbench:{} -->\n\n{}", pack.slug, pack.prompt);
    if !base.trim().is_empty() {
        out.push_str("\n\n---\n\n");
        out.push_str(base);
    }
    out
}

// The system prompt with the repository's standing instructions and the
// memories the model is allowed to see is a host adapter: it needs the
// host-owned memory storage and project-instruction reader. The reusable
// runtime only keeps the pure workbench composition in [`system_for`].

/// Builds the full tool set for one command.
///
/// Refuses (rather than notes) when the workbench names a tool this build does
/// not provide: a pack that promised `shell` and got a turn without it would
/// discover the gap mid-call, and the model would improvise around a tool the
/// operator believed was there.
pub fn build(options: BuildOptions<'_>) -> hearth_core::Result<WiredTools> {
    let mut notes: Notes = Vec::new();
    let logger = NoteLogger::default();

    // --- Platform tools ----------------------------------------------------
    // The network client is built once per command, not per turn: TLS roots are
    // expensive to assemble, and a bad CA file must be reported once rather than
    // surfacing as a failing `web_fetch` in the middle of a conversation.
    let mut tool_options = hearth_tool::Options::new(options.limits);
    tool_options.data_dir = options.data_dir.clone();
    tool_options.goal = options.goal;
    tool_options.session_log = options.log.clone();
    tool_options.asker = options.asker.clone();
    // The shell tool starts children; this is the enforcer they are submitted to.
    tool_options.sandbox = options.exec_sandbox.clone();
    // Remote shell is an execution surface: only `shell` talks to it. The file
    // tools keep the local workspace, which is why the remote directory must
    // already be the same tree.
    tool_options.remote = match (&options.remote, &options.remote_sandbox) {
        (Some(remote), Some(sandbox)) => Some(remote.clone().with_sandbox(sandbox.clone())),
        (Some(remote), None) => Some(remote.clone()),
        (None, _) => None,
    };
    tool_options.remote_fs = options.remote_fs.clone();
    // The remote browser is a separate capability from the local one: the SSH
    // host must have Node 22 and a Chromium browser in its own PATH. Probe it
    // here so a host without either gets no tool instead of a failing one.
    if let Some(remote) = &options.remote_fs {
        let remote_fs = hearth_tool::builtin::RemoteFs::new(remote.clone());
        tool_options.remote_browser =
            hearth_tool::builtin::RemoteBrowserCheck::available(&remote_fs);
        if !tool_options.remote_browser {
            notes.push(format!(
                "remote browser_check disabled on {}: Node 22 and Edge/Chrome/Chromium are required there",
                remote.target()
            ));
        }
    }
    // Browser verification is a platform capability: Node 22 supplies the CDP
    // client, a local Edge/Chrome supplies the browser. Detection happens once
    // here so an absent pair is a missing tool, not a call that always fails.
    tool_options.browser = hearth_tool::builtin::BrowserCheck::available();
    if !tool_options.browser {
        notes.push("browser_check disabled: Node 22 and Edge/Chrome/Chromium are required".into());
    }
    // A real terminal is a full-access capability on this platform. The
    // Windows enforcer cannot install an AppContainer on ConPTY's raw
    // CreateProcessW, so confined modes get no `pty` tool rather than a
    // terminal that silently is not confined.
    tool_options.pty = cfg!(windows)
        && options.sandbox == "full-access"
        && options.remote_fs.is_none()
        && options.remote.is_none();
    // The same rule for the real desktop: full-access on Windows only. It is a
    // local capability, so a remote file surface gets no `computer` tool.
    tool_options.computer = cfg!(windows)
        && options.sandbox == "full-access"
        && options.remote_fs.is_none()
        && options.remote.is_none();
    // Language servers are named by the operator, never discovered on the
    // model's behalf. An empty list means no `lsp` tool at all.
    let lsp_servers: Vec<hearth_tool::LspServer> = options
        .cfg
        .usable_lsp_servers()
        .into_iter()
        .map(|server| hearth_tool::LspServer {
            name: server.name.clone(),
            language: server.language.clone(),
            command: server.command.clone(),
            args: server.args.clone(),
            extensions: server.extensions.clone(),
            timeout_ms: if server.timeout_ms > 0 {
                server.timeout_ms as u64
            } else {
                10_000
            },
        })
        .collect();
    if !lsp_servers.is_empty() {
        tool_options.lsp = Some(hearth_tool::LspOptions {
            servers: lsp_servers,
        });
    }
    for warning in options.cfg.lsp_warnings() {
        notes.push(warning);
    }
    match hearth_net::Client::new(hearth_net::ClientOptions {
        ca_file: options.cfg.ca_file.as_deref().map(PathBuf::from),
        ..hearth_net::ClientOptions::default()
    }) {
        Ok(client) => {
            let client = Arc::new(client);
            tool_options.net = Some(Arc::clone(&client));
            let endpoint = options.cfg.search.endpoint.trim();
            let provider = options.cfg.search.provider.trim().to_ascii_lowercase();
            let kind = if provider == "duckduckgo" || provider == "ddg" {
                Some(hearth_tool::SearchKind::DuckDuckGo)
            } else if provider == "bing" {
                Some(hearth_tool::SearchKind::Bing)
            } else if !endpoint.is_empty() {
                Some(hearth_tool::SearchKind::Json)
            } else {
                None
            };
            if let Some(kind) = kind {
                let endpoint = if !endpoint.is_empty() {
                    endpoint
                } else if provider == "bing" {
                    "https://www.bing.com/search"
                } else {
                    "https://html.duckduckgo.com/html/"
                };
                tool_options.search = Some(hearth_tool::SearchConfig {
                    kind,
                    endpoint: endpoint.to_string(),
                    key: options.cfg.search.key.clone(),
                });
            }
        }
        Err(err) => {
            // No client means no `web_fetch` and no `web_search`. Say so once:
            // an absent tool is discoverable, a tool that always fails is not.
            notes.push(format!("web tools disabled: {err}"));
        }
    }

    let mut registry = Arc::new(Registry::new(hearth_tool::all(&tool_options)));
    // Memory is optional here: the CLI passes its server-backed tool, while a
    // host without memory simply does not offer the capability. It is still a
    // normal tool, so it gets an allow rule in every sandbox mode.
    let mut bridge_rules: Vec<hearth_tool::Rule> = Vec::new();
    if let Some(memory) = options.memory.clone() {
        let memory_name = memory.spec().name;
        registry.register_arc(memory);
        bridge_rules.push(hearth_tool::Rule::new(
            memory_name,
            "",
            hearth_tool::ACTION_ALLOW,
        ));
    }
    let mut clients: Vec<Arc<Mutex<Box<dyn Client>>>> = Vec::new();
    // The live half of the policy. MCP refresh tools append a rule here when a
    // server reveals a tool after startup; the overlay reads it on every call.
    let shared_bridge_rules: Arc<RwLock<Vec<hearth_tool::Rule>>> =
        Arc::new(RwLock::new(Vec::new()));

    // --- Context (addressable compression) ---------------------------------
    // These three read and describe the session log, so they are registered only
    // when the caller handed over the log it is writing. All three are `allow`:
    // they never touch the workspace, the network or a child process — the only
    // thing `compress` changes is which records the next request pays for, and
    // the loop records that as an event like any other.
    if let Some(log) = &options.log {
        for tool in crate::context_tools::tools(options.limits, log) {
            registry.register_arc(tool);
        }
        for name in [
            crate::context_tools::TOOL_COMPRESS,
            crate::context_tools::TOOL_DECOMPRESS,
            crate::context_tools::TOOL_SEARCH,
        ] {
            bridge_rules.push(hearth_tool::Rule::new(name, "", hearth_tool::ACTION_ALLOW));
        }
    }

    // --- MCP ---------------------------------------------------------------
    let mut contributed: BTreeSet<String> = BTreeSet::new();
    for server in options.cfg.usable_mcp_servers() {
        let mut headers: Vec<String> = server
            .headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}"))
            .collect();
        if let Some(oauth) = server.oauth.as_ref() {
            let Some(auth) = options.mcp_auth.as_ref() else {
                notes.push(format!(
                    "mcp server skipped: {:?}: oauth: no host MCP auth",
                    server.name
                ));
                continue;
            };
            match auth.access_token(
                oauth,
                &server.name,
                &options.cfg.data_dir,
                options.cfg.ca_file.as_deref(),
            ) {
                Ok(token) => {
                    // OAuth is the configured credential for this server. Do
                    // not send two Authorization headers if the operator also
                    // left one in `headers`.
                    headers.retain(|header| {
                        !header.to_ascii_lowercase().starts_with("authorization:")
                    });
                    headers.push(format!("Authorization: Bearer {token}"));
                }
                Err(err) => {
                    notes.push(format!(
                        "mcp server skipped: {:?}: oauth: {err}",
                        server.name
                    ));
                    continue;
                }
            }
        }
        let mut spec = McpServer {
            name: server.name.clone(),
            transport: transport_of(server.effective_transport()),
            command: server.command.clone(),
            env: server.env.clone(),
            url: server.url.clone(),
            headers,
            timeout_ms: if server.timeout_ms > 0 {
                server.timeout_ms as u64
            } else {
                0
            },
        };
        if spec.name.trim().is_empty() {
            spec.name = server.name.clone();
        }

        let mut client = match hearth_mcp::dial(&spec, Arc::new(logger.clone())) {
            Ok(client) => client,
            Err(err) => {
                // One bad server must not cost the operator the other servers
                // or the turn: say which one and continue.
                notes.push(format!("mcp server skipped: {:?}: {err}", server.name,));
                continue;
            }
        };
        let info = match client.initialize() {
            Ok(info) => info,
            Err(err) => {
                notes.push(format!(
                    "mcp server skipped: {:?}: initialize: {err}",
                    server.name
                ));
                let _ = client.close();
                continue;
            }
        };
        let defs = match client.tools() {
            Ok(defs) => defs,
            Err(err) => {
                notes.push(format!(
                    "mcp server skipped: {:?}: list tools: {err}",
                    server.name
                ));
                let _ = client.close();
                continue;
            }
        };
        // Resources and prompts are negotiated surfaces, not guesses: only ask
        // when the server declared them. A method-level failure stays a note,
        // because one broken surface must not remove the server's tools.
        let mut resources = Vec::new();
        if info.capabilities.get("resources").is_some() {
            match client.resources() {
                Ok(list) => resources = list,
                Err(err) => notes.push(format!(
                    "mcp server {:?}: resources/list failed: {err}",
                    server.name
                )),
            }
        }
        let mut prompts = Vec::new();
        if info.capabilities.get("prompts").is_some() {
            match client.prompts() {
                Ok(list) => prompts = list,
                Err(err) => notes.push(format!(
                    "mcp server {:?}: prompts/list failed: {err}",
                    server.name
                )),
            }
        }
        let handle: Arc<Mutex<Box<dyn Client>>> = Arc::new(Mutex::new(client));
        clients.push(Arc::clone(&handle));
        let mut surfaces = McpSurfaces::of(&info.capabilities);
        let has_resources = info.capabilities.get("resources").is_some();
        let has_prompts = info.capabilities.get("prompts").is_some();
        let has_changes = mcp_change_surface(&info.capabilities);
        let resource_name = format!(
            "{MCP_NAME_PREFIX}{}__resources",
            escape_mcp_name(&server.name)
        );
        let prompt_name = format!(
            "{MCP_NAME_PREFIX}{}__prompts",
            escape_mcp_name(&server.name)
        );
        let changes_name = format!(
            "{MCP_NAME_PREFIX}{}__changes",
            escape_mcp_name(&server.name)
        );
        let refresh_name = format!(
            "{MCP_NAME_PREFIX}{}__refresh",
            escape_mcp_name(&server.name)
        );
        let mut reserved: BTreeSet<String> = BTreeSet::new();
        // Claim bridge names before remote tools, whether or not the list is
        // empty right now. A remote tool that happens to be called `resources`
        // must not take the name a later `resources/list` refresh needs.
        let owns_resource = has_resources && contributed.insert(resource_name.clone());
        if has_resources {
            reserved.insert(resource_name.clone());
        }
        let owns_prompt = has_prompts && contributed.insert(prompt_name.clone());
        if has_prompts {
            reserved.insert(prompt_name.clone());
        }
        // A bridge this server could not claim belongs to another server with
        // the same escaped name; refreshing it would overwrite the winner.
        surfaces.resources &= owns_resource;
        surfaces.prompts &= owns_prompt;
        let owns_changes = has_changes && contributed.insert(changes_name.clone());
        if has_changes {
            reserved.insert(changes_name.clone());
        }
        let owns_refresh = surfaces.any() && contributed.insert(refresh_name.clone());
        if surfaces.any() {
            reserved.insert(refresh_name.clone());
        }

        let mut server_tools: BTreeSet<String> = BTreeSet::new();
        for def in defs {
            let remote = def.name.trim().to_string();
            if remote.is_empty() {
                // A nameless remote tool cannot be called or named.
                continue;
            }
            let name = mcp_tool_name(&server.name, &remote);
            if !contributed.insert(name.clone()) {
                // A server listing the same tool twice would give the registry
                // two entries with one name, and registration panics on that.
                continue;
            }
            server_tools.insert(name.clone());
            let tool = McpTool {
                client: Arc::clone(&handle),
                server: server.name.clone(),
                remote: remote.clone(),
                spec: mcp_spec(&name, &server.name, &remote, &def),
                name: name.clone(),
                limits: options.limits,
            };
            registry.register_arc(Arc::new(tool));
            // Every remote tool asks, whatever the sandbox mode says: the call
            // leaves this process and the operator should see it first. The
            // rule is prepended by `merge`, so it beats the mode defaults.
            bridge_rules.push(hearth_tool::Rule::new(name, "", ACTION_ASK));
        }

        if owns_resource && !resources.is_empty() {
            registry.register_arc(Arc::new(McpResourceTool {
                client: Arc::clone(&handle),
                server: server.name.clone(),
                spec: mcp_resource_spec(&resource_name, &server.name, &resources),
                limits: options.limits,
            }));
            bridge_rules.push(hearth_tool::Rule::new(
                resource_name.clone(),
                "",
                ACTION_ASK,
            ));
        }
        let resource_known: BTreeSet<String> = resources
            .iter()
            .map(|resource| resource.uri.trim().to_string())
            .filter(|uri| !uri.is_empty())
            .collect();

        if owns_prompt && !prompts.is_empty() {
            registry.register_arc(Arc::new(McpPromptTool {
                client: Arc::clone(&handle),
                server: server.name.clone(),
                spec: mcp_prompt_spec(&prompt_name, &server.name, &prompts),
                limits: options.limits,
                prompts: prompts.clone(),
            }));
            bridge_rules.push(hearth_tool::Rule::new(prompt_name.clone(), "", ACTION_ASK));
        }
        let prompt_known: BTreeSet<String> = prompts
            .iter()
            .map(|prompt| prompt.name.trim().to_string())
            .filter(|name| !name.is_empty())
            .collect();

        if owns_changes {
            let subscribable = info
                .capabilities
                .get("resources")
                .and_then(|resources| resources.get("subscribe"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut actions = vec!["poll"];
            if subscribable {
                actions.push("subscribe");
                actions.push("unsubscribe");
            }
            let mut hints = Vec::new();
            if surfaces.tools {
                hints.push(
                    "`notifications/tools/list_changed`: the tool list changed; call the refresh bridge.",
                );
            }
            if surfaces.resources {
                hints.push(
                    "`notifications/resources/list_changed`: the resource list changed; call the refresh bridge.",
                );
            }
            if surfaces.prompts {
                hints.push(
                    "`notifications/prompts/list_changed`: the prompt list changed; call the refresh bridge.",
                );
            }
            let hint_text = if hints.is_empty() {
                "This server declared no `listChanged` capability, so a list change requires restarting the session.".to_string()
            } else {
                hints.join(" ")
            };
            let description = format!(
                "Read change notifications queued by the MCP server {:?}, or subscribe to one resource URI when the server declared `resources.subscribe`. A poll drains the queue; it does not replay. {hint_text} The server runs outside hearth; every call asks for approval.",
                server.name
            );
            let schema = json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": actions },
                    "uri": { "type": "string", "description": "Required by subscribe and unsubscribe." }
                },
                "required": ["action"],
                "additionalProperties": false
            });
            registry.register_arc(Arc::new(McpNotificationTool {
                client: Arc::clone(&handle),
                server: server.name.clone(),
                spec: ToolSpec {
                    name: changes_name.clone(),
                    description,
                    schema,
                },
                limits: options.limits,
            }));
            bridge_rules.push(hearth_tool::Rule::new(changes_name.clone(), "", ACTION_ASK));
        }

        // A `listChanged` declaration is a promise that the list can move. The
        // registry and both bridge specs are live, so one explicit refresh is
        // enough; without any such promise the bridge would be a button that
        // can only fail.
        if owns_refresh {
            let mut lists = Vec::new();
            if surfaces.tools {
                lists.push("tool");
            }
            if surfaces.resources {
                lists.push("resource");
            }
            if surfaces.prompts {
                lists.push("prompt");
            }
            let description = format!(
                "Re-read the {} list(s) of the MCP server {:?} and update this session. Use after a change notification from `{}`. New tools and list entries take effect on the next model request; removed tools disappear immediately. A surface the server did not declare as changeable is left alone. The server runs outside hearth; every call asks for approval.",
                lists.join(" and "),
                server.name,
                changes_name
            );
            let schema = json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            });
            registry.register_arc(Arc::new(McpRefreshTool {
                client: Arc::clone(&handle),
                server: server.name.clone(),
                registry: Arc::clone(&registry),
                extra: Arc::clone(&shared_bridge_rules),
                known: Arc::new(Mutex::new(server_tools)),
                resource_known: Arc::new(Mutex::new(resource_known)),
                prompt_known: Arc::new(Mutex::new(prompt_known)),
                surfaces,
                resource_name: resource_name.clone(),
                prompt_name: prompt_name.clone(),
                owns_resource,
                owns_prompt,
                reserved: reserved.clone(),
                spec: ToolSpec {
                    name: refresh_name.clone(),
                    description,
                    schema,
                },
                limits: options.limits,
            }));
            bridge_rules.push(hearth_tool::Rule::new(refresh_name.clone(), "", ACTION_ASK));
        }
    }

    // --- Plugins -----------------------------------------------------------
    // A plugin is a child process the operator named in `plugins.enabled`. The
    // host is started here but spawns nothing until a plugin is loaded, and a
    // plugin that fails to load is a note rather than a failed turn: one broken
    // third-party process must not cost the operator their session.
    let mut plugin_host: Option<Arc<hearth_plugin::Host>> = None;
    let mut plugin_hooks = hearth_agent::Hooks::none();
    if !options.cfg.plugins.enabled.is_empty() {
        let mut host = hearth_plugin::Host::start(options.cfg.plugin_root());
        // Read market-installed bundles too, so a plugin enabled by name is found
        // whether it was hand-installed under plugins/ or installed by the market.
        host.add_root(
            std::path::Path::new(&options.cfg.data_dir)
                .join("market")
                .join("bundles"),
        );
        let host = Arc::new(host);
        for name in &options.cfg.plugins.enabled {
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            match host.load(name) {
                Ok(loaded) => {
                    let version = &loaded.handshake.version;
                    let capabilities = &loaded.handshake.capabilities;
                    let mut parts: Vec<String> = Vec::new();
                    if capabilities.tools {
                        parts.push("tools".to_string());
                    }
                    if capabilities.prompts {
                        parts.push("prompts".to_string());
                    }
                    if !capabilities.hooks.is_empty() {
                        parts.push(format!("hooks={}", capabilities.hooks.join(",")));
                    }
                    notes.push(format!(
                        "plugin {name} {version} loaded ({})",
                        if parts.is_empty() {
                            "no capabilities".to_string()
                        } else {
                            parts.join(", ")
                        }
                    ));
                    // A plugin that claims any tool lifecycle phase gets one hook
                    // closure on the loop; the closure routes each phase to the
                    // matching plugin hook. A plugin that claims none is not called,
                    // which is what makes its capability list mean something.
                    if ["before_turn", "before_tool", "after_tool"]
                        .iter()
                        .any(|phase| capabilities.runs_hook(phase))
                    {
                        plugin_hooks.push(bridges::plugin_hook(Arc::clone(&host), name));
                    }
                }
                Err(err) => notes.push(format!("plugin {name} skipped: {err}")),
            }
        }
        for (plugin, spec) in host.all_tools() {
            let remote = spec.name.clone();
            let name = format!("{plugin}{}{remote}", bridges::PLUGIN_NAME_SEPARATOR);
            if !contributed.insert(name.clone()) {
                // Two plugins cannot share a tool name once namespaced, so a
                // duplicate here means the same plugin was listed twice.
                continue;
            }
            // `hearth_plugin::ToolSpec` is the plugin's own copy of the shape (the
            // plugin crate does not depend on the LLM crate), so the host's answer
            // is translated here rather than made to share a type.
            let spec = ToolSpec {
                name: name.clone(),
                description: spec.description.clone(),
                schema: if spec.schema.is_object() {
                    spec.schema.clone()
                } else {
                    serde_json::from_str(EMPTY_OBJECT_SCHEMA)
                        .expect("the empty schema is a constant")
                },
            };
            let tool = bridges::PluginTool::new(
                Arc::clone(&host),
                plugin.clone(),
                remote,
                spec,
                options.limits,
            );
            registry.register_arc(Arc::new(tool));
            // Plugin tools ask every time, for the reason MCP tools do: the call
            // leaves this process and the operator should see it first.
            bridge_rules.push(hearth_tool::Rule::new(name, "", ACTION_ASK));
        }
        plugin_host = Some(host);
    }

    // --- Experts -----------------------------------------------------------
    // One `expert` tool for the whole roster, registered only when the roster
    // holds at least one summonable expert: an always-present tool that can only
    // say "the roster is empty" costs tokens on every request.
    let mut expert_set: Option<hearth_experts::Set> = None;
    let expert_roots: Vec<PathBuf> = options
        .cfg
        .expert_roots()
        .iter()
        .map(|root| PathBuf::from(root.trim()))
        .filter(|root| !root.as_os_str().is_empty())
        .collect();
    if !expert_roots.is_empty() {
        for root in &expert_roots {
            match hearth_experts::scan(root) {
                Ok(set) => {
                    if set.is_empty() {
                        continue;
                    }
                    if let Some(existing) = &mut expert_set {
                        notes.push(format!(
                            "expert root {} ignored: the first roster with experts wins",
                            root.display()
                        ));
                        let _ = existing;
                    } else {
                        expert_set = Some(set);
                    }
                }
                Err(err) => notes.push(format!("expert roster {}: {err}", root.display())),
            }
        }
    }
    if let Some(pack) = options.workbench {
        if !pack.experts.is_empty() {
            if let Some(set) = expert_set.take() {
                for name in set.missing_experts(&pack.experts) {
                    notes.push(format!(
                        "workbench {:?}: expert {:?} is not installed",
                        pack.slug, name
                    ));
                }
                expert_set = Some(set.select_experts(&pack.experts));
            }
        }
    }
    if let Some(set) = &expert_set {
        if !bridges::expert_slugs(set).is_empty() {
            registry.register_arc(Arc::new(bridges::ExpertTool::new(
                set.clone(),
                options.limits,
            )));
            // Reading a roster touches nothing outside this process, so every
            // mode may do it. Without a rule the mode fallback decides, and in
            // `read-only` and `workspace-write` the fallback is `deny`: the tool
            // would be registered and unusable, which reads as a missing feature.
            bridge_rules.push(hearth_tool::Rule::new(
                bridges::EXPERT_TOOL_NAME,
                "",
                hearth_tool::ACTION_ALLOW,
            ));
        }
    }

    // --- Teams -------------------------------------------------------------
    // `team` spends money per worker, so it exists only when the operator asked
    // for it (`team.maxParallel > 0`) and there is a roster with a team in it.
    // The runner needs the finished policy (workers run tools through it), so the
    // tool itself is registered after the policy is built — the `ask` rule has to
    // exist first, and rules are a list, not a callback.
    let mut team_wanted = false;
    if options.cfg.team.max_parallel > 0 {
        if let Some(set) = &expert_set {
            if !set.teams().is_empty() {
                team_wanted = true;
                bridge_rules.push(hearth_tool::Rule::new(
                    bridges::TEAM_TOOL_NAME,
                    "",
                    ACTION_ASK,
                ));
            }
        }
    }

    // --- Skills ------------------------------------------------------------
    let roots: Vec<PathBuf> = options
        .cfg
        .skill_roots()
        .iter()
        .map(|root| PathBuf::from(root.as_str().trim()))
        .filter(|root| !root.as_os_str().is_empty())
        .collect();
    if !roots.is_empty() {
        match scan(&roots) {
            Ok(set) => {
                let mut set = set;
                for warning in &set.warnings {
                    notes.push(format!("skill: {warning}"));
                }
                for skipped in &set.skipped {
                    notes.push(format!("skill skipped: {skipped}"));
                }
                if let Some(pack) = options.workbench {
                    if !pack.skills.is_empty() {
                        for name in restrict_skills(&mut set, &pack.skills) {
                            notes.push(format!(
                                "workbench {:?}: skill {:?} is not installed",
                                pack.slug, name
                            ));
                        }
                    }
                }
                if !set.skills.is_empty() {
                    registry.register(skill_tool(set, options.limits));
                    // The skill tool only reads the operator-configured skill
                    // roots. Like memory, it must stay available in every
                    // sandbox mode; without this rule the confined modes fall
                    // through to `deny` and advertise a tool that cannot run.
                    bridge_rules.push(hearth_tool::Rule::new(
                        SKILL_TOOL_NAME,
                        "",
                        hearth_tool::ACTION_ALLOW,
                    ));
                }
            }
            Err(err) => notes.push(format!("skill: scan: {}", err.message())),
        }
    }

    // --- Workbench (capability pack) ---------------------------------------
    // Applied *before* the team and subagent bridges, because both hand a copy
    // of this registry to a child (below). Filtering afterwards would leave a
    // delegated turn holding tools the pack denied — the one thing a deny list
    // must not do.
    let mut allowed: Option<BTreeSet<String>> = None;
    if let Some(pack) = options.workbench {
        let mut available = registry.names();
        // Two names are registered below, once the policy exists. They count as
        // available here so a pack may name them; the check at the end of this
        // function catches the case where building one of them failed.
        if team_wanted {
            available.push(bridges::TEAM_TOOL_NAME.to_string());
        }
        if options.cfg.subagent.max_depth > 0 {
            available.push(hearth_subagent::TOOL_NAME.to_string());
        }
        available.sort();
        available.dedup();
        let missing = hearth_workbench::missing_tools(pack, &available);
        if !missing.is_empty() {
            let listed = missing
                .iter()
                .map(|name| format!("{name:?}"))
                .collect::<Vec<_>>()
                .join(", ");
            let message = if missing.len() == 1 {
                format!(
                    "workbench {:?} requires tool {listed}, which this build does not provide",
                    pack.slug
                )
            } else {
                format!(
                    "workbench {:?} requires tools {listed}, which this build does not provide",
                    pack.slug
                )
            };
            return Err(hearth_core::Error::new(
                hearth_core::ErrorKind::Invalid,
                message,
            ));
        }
        let mut keep = hearth_workbench::effective_tools(pack, &available);
        // `goal_end` is how the model tells the goal loop it is finished. A pack
        // that forgot it would leave an open goal unable to close, so in goal
        // mode it is kept even when the allow list omitted it — and said out
        // loud, because a tool the pack did not ask for is the operator's
        // business.
        if options.goal
            && !keep.iter().any(|name| name == "goal_end")
            && registry.lookup("goal_end").is_some()
        {
            keep.push("goal_end".to_string());
            notes.push(format!(
                "workbench {:?}: goal_end kept in goal mode although the pack did not list it",
                pack.slug
            ));
        }
        allowed = Some(keep.iter().cloned().collect());
        let kept: Vec<Arc<dyn Tool>> = keep
            .iter()
            .filter_map(|name| registry.lookup(name))
            .collect();
        let before = registry.len();
        if kept.len() != before {
            notes.push(format!(
                "workbench {:?}: {} of {} tools",
                pack.slug,
                kept.len(),
                before
            ));
            registry = Arc::new(Registry::new(kept));
        }
    }

    // --- Policy ------------------------------------------------------------
    let base = hearth_tool::default_rules(&options.sandbox);
    {
        let mut shared = shared_bridge_rules
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *shared = bridge_rules;
    }
    let policy: Arc<dyn Policy> =
        Arc::new(OverlayPolicy::new(base, Arc::clone(&shared_bridge_rules)));

    // --- Team tool (registered now that the policy exists) -------------------
    if team_wanted
        && allowed
            .as_ref()
            .is_none_or(|set| set.contains(bridges::TEAM_TOOL_NAME))
    {
        match build_worker_runner(
            &options,
            Arc::clone(&registry),
            Arc::clone(&policy),
            logger.clone(),
        ) {
            Ok(runner) => {
                let workers = Arc::new(bridges::SubagentWorkers::new(
                    Arc::clone(&runner),
                    options.workspace.clone(),
                ));
                let tool = bridges::TeamTool::new(
                    workers,
                    bridges::team_root(&options.data_dir),
                    options.cfg.team.max_parallel as usize,
                    options.limits,
                );
                // A member's `expert` is expanded only when a roster exists;
                // without one the plain tool stays, exactly like `subagent`,
                // and the schema does not advertise a field it would ignore.
                match &expert_set {
                    Some(set) => registry.register_arc(Arc::new(bridges::ExpertAwareTeam::new(
                        Arc::new(tool.with_expert_field()),
                        set.clone(),
                    ))),
                    None => registry.register_arc(Arc::new(tool)),
                }
            }
            Err(err) => notes.push(format!("team tool skipped: {}", err.message())),
        }
    }

    // --- Subagent ----------------------------------------------------------
    // Only when the operator asked for it: `maxDepth` defaults to zero, and a
    // tool nobody configured is a tool that spends a turn discovering that.
    if options.cfg.subagent.max_depth > 0
        && allowed
            .as_ref()
            .is_none_or(|set| set.contains(hearth_subagent::TOOL_NAME))
    {
        let auto_verify = auto_verify_group(&registry, options.cfg);
        let parent_runner: Arc<dyn hearth_agent::ToolRunner> = Arc::new(ExecutorRunner {
            executor: Executor::new(
                Arc::clone(&registry),
                ExecutorOptions {
                    policy: Some(Arc::clone(&policy)),
                    approver: None,
                    limits: options.limits,
                    workspace: options.workspace.clone(),
                    spill_bytes: hearth_tool::executor::DEFAULT_SPILL_BYTES,
                    batch_max: hearth_tool::DEFAULT_BATCH_MAX,
                },
            ),
            auto_verify,
        });
        let mut sub = hearth_subagent::Options::new(
            Arc::clone(&options.provider),
            options.data_dir.clone(),
            options.workspace.clone(),
            options.model.clone(),
        );
        sub.system = options.system.clone();
        sub.tools = Some(Arc::clone(&parent_runner));
        sub.max_depth = options.cfg.subagent.max_depth as usize;
        // Zero means "the package default" (one, serial). A higher number lets the
        // model fan out; excess children queue on the runner's pool.
        sub.max_active = options.cfg.subagent.max_active.max(0) as usize;
        // Named out-of-process backends. Registering one is the operator saying
        // "this child leaves the process"; not naming a default keeps the
        // in-process path, so nothing is rerouted by accident.
        for entry in &options.cfg.subagent.providers {
            let mut backend =
                hearth_subagent::ProcessBackend::new(&entry.program, entry.args.clone());
            if entry.timeout_secs > 0 {
                backend =
                    backend.with_timeout(std::time::Duration::from_secs(entry.timeout_secs as u64));
            }
            match sub
                .providers
                .register_named(entry.name.trim(), Arc::new(backend))
            {
                Ok(()) => notes.push(format!("subagent provider {:?} registered", entry.name)),
                Err(err) => notes.push(format!(
                    "subagent provider {:?} skipped: {}",
                    entry.name,
                    err.message()
                )),
            }
        }
        if !options.cfg.subagent.backend.trim().is_empty() {
            sub.backend_name = Some(options.cfg.subagent.backend.trim().to_string());
        }
        sub.parent_session_id = options.parent_session.clone();
        if !options.parent_session.is_empty() {
            // The parent log, so the runner can reserve a sibling name and hand
            // the loop a catalog row. The runner only reads this path.
            sub.parent_log = Some(
                options
                    .data_dir
                    .join("sessions")
                    .join(format!("{}.jsonl", options.parent_session)),
            );
        }
        sub.logger = Arc::new(logger.clone());
        sub.policy = Some(Arc::clone(&policy));
        sub.limits = options.limits;
        match hearth_subagent::Runner::new(sub) {
            Ok(runner) => {
                let runner = Arc::new(runner);
                let tool = runner.tool();
                match &expert_set {
                    Some(set) => registry.register_arc(Arc::new(
                        bridges::ExpertAwareSubagent::new(tool, set.clone()),
                    )),
                    None => registry.register_arc(tool),
                }
                // A child is another model call, so enabling `maxDepth` makes
                // the tool exist but does not pre-approve every delegation.
                // Gate it exactly like `team`: ask in every sandbox mode.
                push_bridge_rule(
                    &shared_bridge_rules,
                    hearth_tool::Rule::new(hearth_subagent::TOOL_NAME, "", hearth_tool::ACTION_ASK),
                );
            }
            Err(err) => notes.push(format!("subagent tool skipped: {}", err.message())),
        }
    }

    // Every name the pack allowed must really exist now. The two bridges above
    // can fail to build (a roster with no team, a runner that would not start),
    // and a turn that silently lacked a tool the pack promised is the trap this
    // refusal exists to prevent.
    if let (Some(pack), Some(set)) = (options.workbench, allowed.as_ref()) {
        for name in set {
            if registry.lookup(name).is_none() {
                return Err(hearth_core::Error::new(
                    hearth_core::ErrorKind::Invalid,
                    format!(
                        "workbench {:?} requires tool {:?}, which this build does not provide",
                        pack.slug, name
                    ),
                ));
            }
        }
    }

    // Diagnostics the bridges collected (a child process that complained, a
    // skill that was skipped) are the operator's business.
    notes.extend(logger.take());

    Ok(WiredTools {
        registry,
        policy,
        notes,
        approver: options.approver,
        limits: options.limits,
        workspace: options.workspace,
        clients,
        plugins: plugin_host,
        hooks: plugin_hooks,
    })
}

/// A subagent runner for team workers.
///
/// Separate from the `subagent` tool's runner on purpose: a team worker is not a
/// delegated turn of this session (it has no parent session, and its transcript
/// belongs to the board), so the two runs differ in exactly the fields that make
/// the difference and agree on everything else.
fn build_worker_runner(
    options: &BuildOptions<'_>,
    registry: Arc<Registry>,
    policy: Arc<dyn Policy>,
    logger: NoteLogger,
) -> hearth_core::Result<Arc<hearth_subagent::Runner>> {
    let auto_verify = auto_verify_group(&registry, options.cfg);
    let parent_runner: Arc<dyn hearth_agent::ToolRunner> = Arc::new(ExecutorRunner {
        executor: Executor::new(
            registry,
            ExecutorOptions {
                policy: Some(policy),
                approver: None,
                limits: options.limits,
                workspace: options.workspace.clone(),
                spill_bytes: hearth_tool::executor::DEFAULT_SPILL_BYTES,
                batch_max: hearth_tool::DEFAULT_BATCH_MAX,
            },
        ),
        auto_verify,
    });
    let mut sub = hearth_subagent::Options::new(
        Arc::clone(&options.provider),
        options.data_dir.clone(),
        options.workspace.clone(),
        options.model.clone(),
    );
    sub.system = options.system.clone();
    sub.tools = Some(parent_runner);
    // A worker is one level deep, whatever `subagent.maxDepth` says: the roster
    // said how many workers, not how many generations of workers.
    sub.max_depth = 1;
    // Team parallelism lives in the team runner's permits, but the subagent
    // runner has its own pool. Give it room for the whole team, or the pool
    // (default one) would serialise workers the team meant to run together.
    sub.max_active = options.cfg.team.max_parallel.max(1) as usize;
    sub.logger = Arc::new(logger);
    sub.limits = options.limits;
    Ok(Arc::new(hearth_subagent::Runner::new(sub)?))
}

/// Maps the config's transport spelling onto the client's enum. Anything that
/// is not `http` is stdio, which is the config default and the only other
/// transport the contract defines.
fn transport_of(value: &str) -> Transport {
    if value.trim().eq_ignore_ascii_case("http") {
        Transport::Http
    } else {
        Transport::Stdio
    }
}

/// Whether a server declared any change surface this client can expose. The
/// capability is read, not guessed: a server that only has `resources: {}` may
/// answer `resources/list` and still never emit an update.
fn mcp_change_surface(capabilities: &Value) -> bool {
    hearth_mcp::change_surface(capabilities)
}

/// Which of one server's lists promised that they can change. MCP lets each
/// surface opt in separately; treating one `listChanged` as if it covered the
/// others would re-read a list the server never said was dynamic.
#[derive(Clone, Copy, Debug, Default)]
struct McpSurfaces {
    tools: bool,
    resources: bool,
    prompts: bool,
}

impl McpSurfaces {
    fn of(capabilities: &Value) -> Self {
        Self {
            tools: mcp_list_changed(capabilities, "tools"),
            resources: mcp_list_changed(capabilities, "resources"),
            prompts: mcp_list_changed(capabilities, "prompts"),
        }
    }

    fn any(self) -> bool {
        self.tools || self.resources || self.prompts
    }
}

fn mcp_list_changed(capabilities: &Value, surface: &str) -> bool {
    capabilities
        .get(surface)
        .and_then(|value| value.get("listChanged"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn mcp_spec(name: &str, server: &str, remote: &str, def: &ToolDef) -> ToolSpec {
    let description = def.description.trim();
    let text = if description.is_empty() {
        format!("Remote tool {remote:?} on the MCP server {server:?} (the server supplied no description).")
    } else {
        // Provenance matters: the model should know this capability lives
        // outside the harness, because a failure here is the remote's fault.
        format!("{description}\n\n(Remote tool {remote:?} on MCP server {server:?}. It runs outside hearth and asks for approval every time.)")
    };
    let schema = if def.input_schema.is_object() {
        def.input_schema.clone()
    } else {
        serde_json::from_str(EMPTY_OBJECT_SCHEMA).expect("the empty schema is a constant")
    };
    ToolSpec {
        name: name.to_string(),
        description: text,
        schema,
    }
}

fn mcp_resource_spec(name: &str, server: &str, resources: &[hearth_mcp::ResourceDef]) -> ToolSpec {
    let mut lines = Vec::new();
    for resource in resources.iter().take(40) {
        let label = if resource.name.trim().is_empty() {
            resource.uri.clone()
        } else {
            format!("{} ({})", resource.uri, resource.name.trim())
        };
        lines.push(format!("- {label}"));
    }
    let description = format!(
        "Read a resource exposed by the MCP server {:?}. Available resources:\n{}\n\nThe server runs outside hearth; every call asks for approval.",
        server,
        lines.join("\n")
    );
    let uris: Vec<&str> = resources.iter().map(|r| r.uri.as_str()).collect();
    let schema = json!({
        "type": "object",
        "properties": {
            "uri": { "type": "string", "enum": uris }
        },
        "required": ["uri"],
        "additionalProperties": false
    });
    ToolSpec {
        name: name.to_string(),
        description,
        schema,
    }
}

fn mcp_prompt_spec(name: &str, server: &str, prompts: &[hearth_mcp::PromptDef]) -> ToolSpec {
    let mut lines = Vec::new();
    let names: Vec<&str> = prompts.iter().map(|p| p.name.as_str()).collect();
    for prompt in prompts.iter().take(40) {
        let args: Vec<String> = prompt
            .arguments
            .iter()
            .map(|arg| {
                if arg.required {
                    arg.name.clone()
                } else {
                    format!("{}?", arg.name)
                }
            })
            .collect();
        let suffix = if args.is_empty() {
            String::new()
        } else {
            format!(" args: {}", args.join(", "))
        };
        lines.push(format!("- {}{}", prompt.name, suffix));
    }
    let description = format!(
        "Fetch a prompt template exposed by the MCP server {:?}, filling its arguments. Available prompts:\n{}\n\nThe server runs outside hearth; every call asks for approval.",
        server,
        lines.join("\n")
    );
    let schema = json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "enum": names },
            "arguments": { "type": "object", "additionalProperties": true }
        },
        "required": ["name"],
        "additionalProperties": false
    });
    ToolSpec {
        name: name.to_string(),
        description,
        schema,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_agent::{Agent, Options as AgentOptions};
    use hearth_config::SANDBOX_WORKSPACE_WRITE;
    use hearth_mcp::Error as McpError;
    use hearth_tool::DefaultLimits;

    use std::path::Path;

    /// A client stand-in that records the calls it received.
    struct FakeClient {
        tools: Arc<Mutex<Vec<ToolDef>>>,
        resources: Arc<Mutex<Vec<hearth_mcp::ResourceDef>>>,
        prompts: Arc<Mutex<Vec<hearth_mcp::PromptDef>>>,
        answer: std::result::Result<CallResult, String>,
        calls: Arc<Mutex<Vec<(String, Value)>>>,
        closed: Arc<Mutex<bool>>,
        notifications: Vec<hearth_mcp::Notification>,
        subscriptions: Arc<Mutex<Vec<String>>>,
    }

    impl Client for FakeClient {
        fn initialize(&mut self) -> std::result::Result<hearth_mcp::ServerInfo, McpError> {
            Ok(hearth_mcp::ServerInfo {
                name: "fake".into(),
                version: "1".into(),
                capabilities: json!({}),
            })
        }

        fn resources(&mut self) -> std::result::Result<Vec<hearth_mcp::ResourceDef>, McpError> {
            Ok(self.resources.lock().expect("resources lock").clone())
        }

        fn read_resource(
            &mut self,
            uri: &str,
        ) -> std::result::Result<Vec<hearth_mcp::ResourceContent>, McpError> {
            if self
                .resources
                .lock()
                .expect("resources lock")
                .iter()
                .any(|resource| resource.uri == uri)
            {
                Ok(vec![hearth_mcp::ResourceContent {
                    uri: uri.into(),
                    text: Some(format!("content of {uri}")),
                    ..hearth_mcp::ResourceContent::default()
                }])
            } else {
                Err(McpError::protocol("no such resource"))
            }
        }

        fn subscribe(&mut self, uri: &str) -> std::result::Result<(), McpError> {
            self.subscriptions
                .lock()
                .expect("subscriptions lock")
                .push(format!("subscribe:{uri}"));
            Ok(())
        }

        fn unsubscribe(&mut self, uri: &str) -> std::result::Result<(), McpError> {
            self.subscriptions
                .lock()
                .expect("subscriptions lock")
                .push(format!("unsubscribe:{uri}"));
            Ok(())
        }

        fn notifications(&mut self) -> Vec<hearth_mcp::Notification> {
            std::mem::take(&mut self.notifications)
        }

        fn prompts(&mut self) -> std::result::Result<Vec<hearth_mcp::PromptDef>, McpError> {
            Ok(self.prompts.lock().expect("prompts lock").clone())
        }

        fn prompt(
            &mut self,
            name: &str,
            _arguments: Value,
        ) -> std::result::Result<hearth_mcp::PromptResult, McpError> {
            if self
                .prompts
                .lock()
                .expect("prompts lock")
                .iter()
                .any(|prompt| prompt.name == name)
            {
                Ok(hearth_mcp::PromptResult::default())
            } else {
                Err(McpError::protocol("no such prompt"))
            }
        }

        fn tools(&mut self) -> std::result::Result<Vec<ToolDef>, McpError> {
            Ok(self.tools.lock().expect("tools lock").clone())
        }

        fn call(&mut self, name: &str, args: Value) -> std::result::Result<CallResult, McpError> {
            self.calls
                .lock()
                .expect("calls lock")
                .push((name.to_string(), args.clone()));
            match &self.answer {
                Ok(result) => Ok(result.clone()),
                Err(text) if text == "gone" => Err(McpError::gone("child exited")),
                Err(text) if text == "timeout" => Err(McpError::timeout("no answer")),
                Err(text) => Err(McpError::protocol(text.clone())),
            }
        }

        fn close(&mut self) -> std::result::Result<(), McpError> {
            *self.closed.lock().expect("closed lock") = true;
            Ok(())
        }

        fn clone_handle(&self) -> Box<dyn Client> {
            Box::new(FakeClient {
                tools: Arc::clone(&self.tools),
                resources: Arc::clone(&self.resources),
                prompts: Arc::clone(&self.prompts),
                answer: self.answer.clone(),
                calls: Arc::clone(&self.calls),
                closed: Arc::clone(&self.closed),
                notifications: self.notifications.clone(),
                subscriptions: Arc::clone(&self.subscriptions),
            })
        }
    }

    /// What a fake MCP tool remembers: one `(tool, args)` pair per call.
    type RecordedCalls = Arc<Mutex<Vec<(String, Value)>>>;

    fn tool_over(answer: std::result::Result<CallResult, String>) -> (McpTool, RecordedCalls) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let client = FakeClient {
            tools: Arc::new(Mutex::new(Vec::new())),
            resources: Arc::new(Mutex::new(Vec::new())),
            prompts: Arc::new(Mutex::new(Vec::new())),
            answer,
            calls: Arc::clone(&calls),
            closed: Arc::new(Mutex::new(false)),
            notifications: Vec::new(),
            subscriptions: Arc::new(Mutex::new(Vec::new())),
        };
        let name = mcp_tool_name("files", "read.file");
        let def = ToolDef {
            name: "read.file".into(),
            description: "read a file".into(),
            input_schema: json!({"type":"object"}),
        };
        let tool = McpTool {
            client: Arc::new(Mutex::new(Box::new(client) as Box<dyn Client>)),
            server: "files".into(),
            remote: "read.file".into(),
            spec: mcp_spec(&name, "files", "read.file", &def),
            name,
            limits: DefaultLimits,
        };
        (tool, calls)
    }

    /// One remote definition with a real input schema, so the bridge spec is
    /// not the empty fallback.
    fn mcp_def(name: &str) -> ToolDef {
        ToolDef {
            name: name.into(),
            description: format!("the {name} tool"),
            input_schema: json!({"type":"object","properties":{"path":{"type":"string"}}}),
        }
    }

    #[test]
    fn a_refresh_replaces_the_live_registry_and_adds_an_ask_rule() {
        let old = mcp_tool_name("files", "old");
        let new = mcp_tool_name("files", "new");
        let refresh_name = format!("{MCP_NAME_PREFIX}files__refresh");
        let tools = Arc::new(Mutex::new(vec![mcp_def("old")]));
        let client = FakeClient {
            tools: Arc::clone(&tools),
            resources: Arc::new(Mutex::new(Vec::new())),
            prompts: Arc::new(Mutex::new(Vec::new())),
            answer: Ok(CallResult::default()),
            calls: Arc::new(Mutex::new(Vec::new())),
            closed: Arc::new(Mutex::new(false)),
            notifications: Vec::new(),
            subscriptions: Arc::new(Mutex::new(Vec::new())),
        };
        let handle: Arc<Mutex<Box<dyn Client>>> =
            Arc::new(Mutex::new(Box::new(client) as Box<dyn Client>));
        let registry = Arc::new(Registry::default());
        let old_def = mcp_def("old");
        registry.register_arc(Arc::new(McpTool {
            client: Arc::clone(&handle),
            server: "files".into(),
            remote: "old".into(),
            spec: mcp_spec(&old, "files", "old", &old_def),
            name: old.clone(),
            limits: DefaultLimits,
        }));
        let extra = Arc::new(RwLock::new(vec![hearth_tool::Rule::new(
            old.clone(),
            "",
            ACTION_ASK,
        )]));
        let known = Arc::new(Mutex::new(BTreeSet::from([old.clone()])));
        let refresh = McpRefreshTool {
            client: Arc::clone(&handle),
            server: "files".into(),
            registry: Arc::clone(&registry),
            extra: Arc::clone(&extra),
            known,
            resource_known: Arc::new(Mutex::new(BTreeSet::new())),
            prompt_known: Arc::new(Mutex::new(BTreeSet::new())),
            surfaces: McpSurfaces {
                tools: true,
                resources: false,
                prompts: false,
            },
            resource_name: format!("{MCP_NAME_PREFIX}files__resources"),
            prompt_name: format!("{MCP_NAME_PREFIX}files__prompts"),
            owns_resource: false,
            owns_prompt: false,
            reserved: BTreeSet::new(),
            spec: ToolSpec {
                name: refresh_name.clone(),
                description: "refresh".into(),
                schema: json!({"type":"object"}),
            },
            limits: DefaultLimits,
        };

        // The server withdrew `old` and revealed `new`.
        *tools.lock().expect("tools lock") = vec![mcp_def("new")];
        let out = refresh.call(Call::new("c1", &refresh_name, json!({}), "/workspace"));
        assert!(!out.is_error, "{}", out.output);
        assert!(out.output.contains("1 added, 1 removed"), "{}", out.output);
        assert!(
            registry.lookup(&old).is_none(),
            "the withdrawn tool must go"
        );
        assert!(registry.lookup(&new).is_some(), "the new tool must be live");

        let policy =
            OverlayPolicy::new(hearth_tool::default_rules("read-only"), Arc::clone(&extra));
        let (decision, reason) =
            policy.decide(&Call::new("c2", &new, json!({"path": "x"}), "/workspace"));
        assert_eq!(decision, Decision::Ask, "{reason}");

        // A second refresh sees the same list and changes nothing.
        let again = refresh.call(Call::new("c3", &refresh_name, json!({}), "/workspace"));
        assert!(!again.is_error, "{}", again.output);
        assert!(
            again.output.contains("0 added, 0 removed"),
            "{}",
            again.output
        );
    }

    #[test]
    fn list_changed_is_read_per_surface_instead_of_inferred() {
        let only_tools = McpSurfaces::of(&json!({
            "tools": {"listChanged": true},
            "resources": {},
            "prompts": {"listChanged": false}
        }));
        assert!(only_tools.tools);
        assert!(!only_tools.resources);
        assert!(!only_tools.prompts);
        assert!(only_tools.any());

        let none = McpSurfaces::of(&json!({"resources": {"subscribe": true}}));
        assert!(!none.any());
    }

    #[test]
    fn a_refresh_rebuilds_resource_and_prompt_bridges_when_their_lists_change() {
        let resource_name = format!("{MCP_NAME_PREFIX}files__resources");
        let prompt_name = format!("{MCP_NAME_PREFIX}files__prompts");
        let refresh_name = format!("{MCP_NAME_PREFIX}files__refresh");
        let resources = Arc::new(Mutex::new(Vec::new()));
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let client = FakeClient {
            tools: Arc::new(Mutex::new(Vec::new())),
            resources: Arc::clone(&resources),
            prompts: Arc::clone(&prompts),
            answer: Ok(CallResult::default()),
            calls: Arc::new(Mutex::new(Vec::new())),
            closed: Arc::new(Mutex::new(false)),
            notifications: Vec::new(),
            subscriptions: Arc::new(Mutex::new(Vec::new())),
        };
        let handle: Arc<Mutex<Box<dyn Client>>> =
            Arc::new(Mutex::new(Box::new(client) as Box<dyn Client>));
        let registry = Arc::new(Registry::default());
        let extra = Arc::new(RwLock::new(Vec::new()));
        let refresh = McpRefreshTool {
            client: Arc::clone(&handle),
            server: "files".into(),
            registry: Arc::clone(&registry),
            extra: Arc::clone(&extra),
            known: Arc::new(Mutex::new(BTreeSet::new())),
            resource_known: Arc::new(Mutex::new(BTreeSet::new())),
            prompt_known: Arc::new(Mutex::new(BTreeSet::new())),
            surfaces: McpSurfaces {
                tools: false,
                resources: true,
                prompts: true,
            },
            resource_name: resource_name.clone(),
            prompt_name: prompt_name.clone(),
            owns_resource: true,
            owns_prompt: true,
            reserved: BTreeSet::new(),
            spec: ToolSpec {
                name: refresh_name.clone(),
                description: "refresh".into(),
                schema: json!({"type":"object"}),
            },
            limits: DefaultLimits,
        };

        *resources.lock().expect("resources lock") = vec![hearth_mcp::ResourceDef {
            uri: "file:///notes/a.md".into(),
            name: "a".into(),
            ..hearth_mcp::ResourceDef::default()
        }];
        *prompts.lock().expect("prompts lock") = vec![hearth_mcp::PromptDef {
            name: "review".into(),
            arguments: vec![hearth_mcp::PromptArgument {
                name: "code".into(),
                required: true,
                ..hearth_mcp::PromptArgument::default()
            }],
            ..hearth_mcp::PromptDef::default()
        }];

        let out = refresh.call(Call::new("c1", &refresh_name, json!({}), "/workspace"));
        assert!(!out.is_error, "{}", out.output);
        assert!(
            out.output.contains("Resources: 1 now; 1 added, 0 removed."),
            "{}",
            out.output
        );
        assert!(
            out.output.contains("Prompts: 1 now; 1 added, 0 removed."),
            "{}",
            out.output
        );

        let resource = registry.lookup(&resource_name).expect("resource bridge");
        let spec = resource.spec();
        assert!(
            spec.description.contains("file:///notes/a.md"),
            "{}",
            spec.description
        );
        assert_eq!(
            spec.schema["properties"]["uri"]["enum"],
            json!(["file:///notes/a.md"])
        );
        let prompt = registry.lookup(&prompt_name).expect("prompt bridge");
        let spec = prompt.spec();
        assert!(
            spec.description.contains("review args: code"),
            "{}",
            spec.description
        );
        assert_eq!(spec.schema["properties"]["name"]["enum"], json!(["review"]));

        let policy =
            OverlayPolicy::new(hearth_tool::default_rules("read-only"), Arc::clone(&extra));
        for name in [&resource_name, &prompt_name] {
            let (decision, reason) = policy.decide(&Call::new("c2", name, json!({}), "/workspace"));
            assert_eq!(decision, Decision::Ask, "{name}: {reason}");
        }

        resources.lock().expect("resources lock").clear();
        prompts.lock().expect("prompts lock").clear();
        let out = refresh.call(Call::new("c3", &refresh_name, json!({}), "/workspace"));
        assert!(!out.is_error, "{}", out.output);
        assert!(
            out.output.contains("Resources: 0 now; 0 added, 1 removed."),
            "{}",
            out.output
        );
        assert!(
            out.output.contains("Prompts: 0 now; 0 added, 1 removed."),
            "{}",
            out.output
        );
        assert!(registry.lookup(&resource_name).is_none());
        assert!(registry.lookup(&prompt_name).is_none());
    }

    #[test]
    fn escapes_every_segment_into_a_policy_safe_name() {
        assert_eq!(escape_mcp_name("files"), "files");
        assert_eq!(escape_mcp_name("read_file"), "read__file");
        assert_eq!(escape_mcp_name("read.file"), "read_dot_file");
        // Uppercase is escaped, not lower-cased: `Read` must not collide with
        // a real `read`.
        assert_eq!(escape_mcp_name("Read"), "_u52_ead");
        // `mcp__` + escape(server) + `__` + escape(remote): the separator is the
        // doubled underscore, so the prefix itself is `mcp__`.
        assert_eq!(
            mcp_tool_name("my.server", "do_thing"),
            "mcp__my_dot_server__do__thing"
        );
    }

    #[test]
    fn renders_text_and_summarises_binary_blocks() {
        let text = Content {
            type_: "text".into(),
            text: Some("hello".into()),
            ..Content::default()
        };
        let image = Content {
            type_: "image".into(),
            data: Some("A".repeat(400)),
            mime_type: Some("image/png".into()),
            ..Content::default()
        };
        let unknown = Content {
            type_: "audio".into(),
            text: None,
            ..Content::default()
        };
        assert_eq!(render_block(&text), "hello");
        assert_eq!(
            render_block(&image),
            "[image image/png, about 300 bytes; payload not shown]"
        );
        assert_eq!(
            render_block(&unknown),
            "[audio unknown type, about 0 bytes; payload not shown]"
        );
    }

    #[test]
    fn passes_arguments_verbatim_and_maps_failure_codes() {
        let (tool, calls) = tool_over(Ok(CallResult::default()));
        let out = tool.call(Call::new(
            "c1",
            &tool.name,
            json!({"path":"a","x":[1,2]}),
            ".",
        ));
        // No content from the server is said out loud, not silently empty.
        assert!(out.output.contains("returned no content"), "{}", out.output);
        assert_eq!(
            calls.lock().expect("calls").as_slice(),
            &[("read.file".to_string(), json!({"path":"a","x":[1,2]}))]
        );

        let (gone, _) = tool_over(Err("gone".into()));
        let out = gone.call(Call::new("c1", &gone.name, json!({}), "."));
        assert_eq!(out.code, CODE_MCP_SERVER_GONE);
        assert!(out.is_error);
        // The advice is part of the output: the model, not the operator,
        // decides whether to retry.
        assert!(out.output.contains("Do not retry this tool"));

        let (slow, _) = tool_over(Err("timeout".into()));
        let out = slow.call(Call::new("c1", &slow.name, json!({}), "."));
        assert_eq!(out.code, CODE_TIMEOUT);

        let (broken, _) = tool_over(Err("bad frame".into()));
        let out = broken.call(Call::new("c1", &broken.name, json!({}), "."));
        assert_eq!(out.code, CODE_MCP_CALL_FAILED);
    }

    #[test]
    fn a_server_side_tool_error_keeps_its_text() {
        let result = CallResult {
            content: vec![Content {
                type_: "text".into(),
                text: Some("path does not exist".into()),
                ..Content::default()
            }],
            is_error: true,
        };
        let (tool, _) = tool_over(Ok(result));
        let out = tool.call(Call::new("c1", &tool.name, json!({}), "."));
        assert!(out.is_error);
        assert_eq!(out.code, CODE_MCP_TOOL_ERROR);
        assert!(out.output.contains("path does not exist"));
        assert_eq!(out.meta.get("blocks").and_then(Value::as_u64), Some(1));
    }

    #[test]
    fn null_arguments_become_an_object() {
        let (tool, calls) = tool_over(Ok(CallResult {
            content: vec![Content {
                type_: "text".into(),
                text: Some("ok".into()),
                ..Content::default()
            }],
            is_error: false,
        }));
        tool.call(Call::new("c1", &tool.name, Value::Null, "."));
        assert_eq!(
            calls.lock().expect("calls")[0].1,
            json!({}),
            "an MCP call with no arguments still needs an object"
        );
    }

    #[test]
    fn change_notifications_are_polled_once_and_subscriptions_are_recorded() {
        let subscriptions = Arc::new(Mutex::new(Vec::new()));
        let client = FakeClient {
            tools: Arc::new(Mutex::new(Vec::new())),
            resources: Arc::new(Mutex::new(Vec::new())),
            prompts: Arc::new(Mutex::new(Vec::new())),
            answer: Ok(CallResult::default()),
            calls: Arc::new(Mutex::new(Vec::new())),
            closed: Arc::new(Mutex::new(false)),
            notifications: vec![hearth_mcp::Notification {
                method: "notifications/tools/list_changed".into(),
                params: Value::Null,
            }],
            subscriptions: Arc::clone(&subscriptions),
        };
        let tool = McpNotificationTool {
            client: Arc::new(Mutex::new(Box::new(client) as Box<dyn Client>)),
            server: "files".into(),
            spec: ToolSpec {
                name: "mcp__files__changes".into(),
                description: "changes".into(),
                schema: json!({"type":"object"}),
            },
            limits: DefaultLimits,
        };
        let polled = tool.call(Call::new(
            "c1",
            &tool.spec.name,
            json!({"action":"poll"}),
            ".",
        ));
        assert!(!polled.is_error, "{}", polled.output);
        assert!(polled.output.contains("notifications/tools/list_changed"));
        assert_eq!(polled.meta.get("count").and_then(Value::as_u64), Some(1));

        let again = tool.call(Call::new(
            "c2",
            &tool.spec.name,
            json!({"action":"poll"}),
            ".",
        ));
        assert!(!again.is_error);
        assert!(again.output.contains("no queued notifications"));
        assert_eq!(again.meta.get("count").and_then(Value::as_u64), Some(0));

        let subscribed = tool.call(Call::new(
            "c3",
            &tool.spec.name,
            json!({"action":"subscribe","uri":"file:///notes.txt"}),
            ".",
        ));
        assert!(!subscribed.is_error, "{}", subscribed.output);
        assert_eq!(
            subscriptions.lock().expect("subscriptions").as_slice(),
            &["subscribe:file:///notes.txt".to_string()]
        );
    }

    #[test]
    fn change_surface_is_read_from_capabilities_not_from_the_surface_existing() {
        assert!(!mcp_change_surface(&json!({"resources":{}})));
        assert!(mcp_change_surface(&json!({"resources":{"subscribe":true}})));
        assert!(mcp_change_surface(&json!({"prompts":{"listChanged":true}})));
        assert!(!mcp_change_surface(&json!({"prompts":{"subscribe":true}})));
    }

    fn skill(name: &str, description: &str, dir: &str) -> Skill {
        Skill {
            name: name.to_string(),
            description: description.to_string(),
            dir: dir.to_string(),
            path: format!("{dir}/SKILL.md"),
            body: String::new(),
            files: Vec::new(),
        }
    }

    #[test]
    fn skill_description_lists_names_and_truncates_stably() {
        let set = SkillSet {
            skills: vec![skill("beta", "second", ""), skill("alpha", "", "")],
            skipped: Vec::new(),
            warnings: Vec::new(),
        };
        let tool = skill_tool(set, DefaultLimits);
        assert_eq!(tool.names, vec!["alpha", "beta"]);
        assert!(tool.description.contains(" alpha."));
        assert!(tool.description.contains(" beta (second)."));

        let many: Vec<Skill> = (0..30)
            .map(|index| skill(&format!("s{index:02}"), "", ""))
            .collect();
        let tool = skill_tool(
            SkillSet {
                skills: many,
                skipped: Vec::new(),
                warnings: Vec::new(),
            },
            DefaultLimits,
        );
        assert!(
            tool.description.contains("…and 6 more"),
            "{}",
            tool.description
        );
        assert!(!tool.description.contains("s24"));
    }

    #[test]
    fn a_workbench_skill_list_filters_the_scanned_set_and_names_missing_skills() {
        let mut set = SkillSet {
            skills: vec![skill("alpha", "", ""), skill("beta", "", "")],
            skipped: Vec::new(),
            warnings: Vec::new(),
        };
        let missing = restrict_skills(&mut set, &["beta".to_string(), "gamma".to_string()]);
        assert_eq!(
            set.skills
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["beta"]
        );
        assert_eq!(missing, ["gamma"]);
    }

    #[test]
    fn an_empty_workbench_skill_list_is_not_a_deny_list() {
        let mut set = SkillSet {
            skills: vec![skill("alpha", "", ""), skill("beta", "", "")],
            skipped: Vec::new(),
            warnings: Vec::new(),
        };
        assert!(restrict_skills(&mut set, &[]).is_empty());
        assert_eq!(set.skills.len(), 2);
    }

    #[test]
    fn missing_skill_name_is_bad_args_and_unknown_name_is_not_found() {
        let tool = skill_tool(
            SkillSet {
                skills: vec![skill("alpha", "", "")],
                skipped: Vec::new(),
                warnings: Vec::new(),
            },
            DefaultLimits,
        );
        let out = tool.call(Call::new("c1", SKILL_TOOL_NAME, json!({}), "."));
        assert_eq!(out.code, ERR_BAD_ARGS);
        assert!(out.output.contains("alpha"));

        let out = tool.call(Call::new(
            "c1",
            SKILL_TOOL_NAME,
            json!({"name":"nope"}),
            ".",
        ));
        assert_eq!(out.code, CODE_NOT_FOUND);
        assert!(out.output.contains("alpha"));
    }

    #[test]
    fn skill_file_read_refuses_to_escape_the_skill_directory() {
        let root = std::env::temp_dir().join(format!("hearth-skill-{}", std::process::id()));
        let dir = root.join("alpha");
        std::fs::create_dir_all(&dir).expect("create skill dir");
        std::fs::write(dir.join("SKILL.md"), "---\nname: alpha\n---\nbody\n").expect("write");
        std::fs::write(root.join("secret.txt"), "outside").expect("write");

        let tool = skill_tool(
            SkillSet {
                skills: vec![skill("alpha", "", dir.to_str().expect("utf-8 path"))],
                skipped: Vec::new(),
                warnings: Vec::new(),
            },
            DefaultLimits,
        );
        let out = tool.call(Call::new(
            "c1",
            SKILL_TOOL_NAME,
            json!({"name":"alpha","file":"../secret.txt"}),
            ".",
        ));
        assert_eq!(out.code, CODE_OUTSIDE_WORKSPACE, "{}", out.output);

        let out = tool.call(Call::new(
            "c1",
            SKILL_TOOL_NAME,
            json!({"name":"alpha","file":"SKILL.md"}),
            ".",
        ));
        assert!(out.is_ok(), "{}", out.output);
        assert!(out.output.contains("alpha"));

        let _ = std::fs::remove_dir_all(&root);
    }

    // -----------------------------------------------------------------------
    // The three bridges: what they add to a turn, and what gates them.
    //
    // These exist because `build` is the only place where "the operator's
    // configuration" and "what the model can actually call" meet, and every
    // failure mode of that join is silent: a tool registered without a policy
    // rule is denied at call time, and a tool that never registers looks like a
    // feature that was never finished.
    // -----------------------------------------------------------------------

    /// A provider that answers every request without calling anything. The
    /// team runner needs one, and nothing here runs a turn with it.
    struct SilentProvider;

    struct SilentStream;

    impl hearth_llm::Stream for SilentStream {
        fn recv(&mut self) -> std::result::Result<Option<hearth_llm::Delta>, hearth_core::Error> {
            Ok(Some(hearth_llm::Delta {
                stop_reason: Some("stop".to_string()),
                ..Default::default()
            }))
        }
        fn close(&mut self) {}
    }

    impl hearth_llm::Provider for SilentProvider {
        fn stream(
            &self,
            _request: &hearth_llm::Request,
        ) -> std::result::Result<Box<dyn hearth_llm::Stream>, hearth_core::Error> {
            Ok(Box::new(SilentStream))
        }
    }

    fn provider() -> Arc<dyn hearth_llm::Provider> {
        Arc::new(SilentProvider)
    }

    fn build_options<'a>(cfg: &'a Config, data_dir: &Path, workspace: &str) -> BuildOptions<'a> {
        BuildOptions {
            cfg,
            provider: provider(),
            model: "fake-model".to_string(),
            data_dir: data_dir.to_path_buf(),
            workspace: workspace.to_string(),
            sandbox: SANDBOX_WORKSPACE_WRITE.to_string(),
            remote: None,
            remote_sandbox: None,
            remote_fs: None,
            // The bridge tests build a registry; they start no process, so there
            // is nothing for an enforcer to confine.
            exec_sandbox: None,
            approver: None,
            mcp_auth: None,
            memory: None,
            limits: DefaultLimits,
            system: String::new(),
            parent_session: String::new(),
            goal: false,
            // The bridge tests build a registry, not a turn: no log means the
            // context tools stay out, which is exactly what a caller without a
            // log should get.
            log: None,
            workbench: None,
            // No person is reachable from a unit test, so the question tool
            // stays out of the set — the same rule the real hosts follow.
            asker: None,
        }
    }

    /// Copy the plugin crate's reference plugin into a scratch root, because
    /// `hearth-plugin` owns the fixture and the CLI must not link its test tree.
    const REFERENCE_PLUGIN: (&str, &str) = (
        "plugin.json",
        r#"{"name":"reference","version":"1.0.0","description":"a reference plugin","runtime":"node","entry":"index.js"}"#,
    );
    const REFERENCE_ENTRY: &str = include_str!("../../plugin/tests/reference-node/index.js");

    /// A scratch directory under the system temp root, canonicalised.
    ///
    /// Windows hands out 8.3 short names (`C:\Users\RUNNER~1\AppData\Local\Temp`)
    /// in `TEMP` on some hosted runners. Rust creates files through one happily,
    /// but the child process is a different reader: the hosted Windows job failed
    /// with Node reporting it could not find an `index.js` that had just been
    /// written. Resolving the root once — and trimming the `\\?\` prefix that
    /// `canonicalize` adds on Windows — gives the test and the child the same
    /// long path instead of two spellings of it.
    fn scratch(label: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("hearth-wiring-{}-{label}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create the scratch root");
        let canonical = std::fs::canonicalize(&root).expect("canonicalise the scratch root");
        match canonical.to_string_lossy().strip_prefix(r"\\?\") {
            Some(rest) => PathBuf::from(rest),
            None => canonical,
        }
    }

    /// A plugin root inside a scratch base directory.
    ///
    /// The base, not the plugin root, is what callers pass as `data_dir`, and
    /// each test removes only its own base at the end. That distinction is
    /// load-bearing: an earlier version handed `root.parent()` — the system
    /// temp directory itself — to `build`, and the cleanup then tried to
    /// delete all of `TEMP`. It passed locally because Windows refuses to
    /// remove files that are open, and destroyed the neighbouring scratch
    /// directories on CI, where the Linux job really does own `/tmp`.
    fn plugin_root(label: &str) -> PathBuf {
        let base = scratch(label);
        let root = base.join("plugins");
        let dir = root.join("reference");
        std::fs::create_dir_all(&dir).expect("create plugin dir");
        std::fs::write(dir.join(REFERENCE_PLUGIN.0), REFERENCE_PLUGIN.1).expect("write manifest");
        std::fs::write(dir.join("index.js"), REFERENCE_ENTRY).expect("write entry");
        assert!(
            dir.join("index.js").is_file(),
            "the entry must exist before the host is asked to run it"
        );
        root
    }

    fn node_available() -> bool {
        std::process::Command::new("node")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok()
    }

    /// Copy the expert roster fixture into a scratch base's `experts/`.
    fn roster_root(label: &str) -> PathBuf {
        let root = scratch(label).join("experts");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../experts/tests/fixtures/good");
        copy_tree(&source, &root);
        root
    }

    fn copy_tree(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).expect("create the fixture directory");
        for entry in std::fs::read_dir(from).expect("read the fixture directory") {
            let entry = entry.expect("fixture entry");
            let path = entry.path();
            let target = to.join(entry.file_name());
            if path.is_dir() {
                copy_tree(&path, &target);
            } else {
                std::fs::copy(&path, &target).expect("copy a fixture file");
            }
        }
    }

    /// The names in a directory, for failure messages that need ground truth.
    fn entries(dir: &Path) -> Vec<String> {
        match std::fs::read_dir(dir) {
            Ok(read) => read
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect(),
            Err(err) => vec![format!("<unreadable: {err}>")],
        }
    }

    /// Every tool the build added, and the decision the configured policy makes
    /// about it. A tool with no rule falls to the mode's fallback, so a bridge
    /// that forgot `ask` shows up here as `Deny` (or `Allow`, which is worse).
    fn decisions(wired: &WiredTools, names: &[&str]) -> Vec<(String, String, String)> {
        names
            .iter()
            .map(|name| {
                let (decision, reason) =
                    wired.policy.decide(&Call::new("c1", *name, json!({}), "."));
                ((*name).to_string(), decision.as_str().to_string(), reason)
            })
            .collect()
    }

    /// `--sandbox` reaches the kernel only if the tool set is built with the
    /// enforcer the host made. `build` used to drop it on the floor: the value
    /// existed, nothing read it, and every `shell` command ran unrestricted.
    #[test]
    fn the_tool_set_is_built_with_the_sandbox_the_host_built() {
        struct Named;
        impl hearth_exec::Sandbox for Named {
            fn name(&self) -> &str {
                "host-enforcer"
            }
            fn apply(&self, _command: &mut std::process::Command) -> hearth_core::Result<()> {
                Ok(())
            }
        }
        let cfg = Config::defaults();
        let data_dir = std::env::temp_dir();
        let mut options = build_options(&cfg, &data_dir, ".");
        options.exec_sandbox = Some(Arc::new(Named));
        let wired = build(options).expect("build");
        let shell = wired
            .registry
            .specs()
            .into_iter()
            .find(|spec| spec.name == "shell")
            .expect("the shell tool is in the set");
        assert!(
            shell.description.contains("host-enforcer"),
            "the shell tool must carry the host's enforcer: {}",
            shell.description
        );
    }

    #[test]
    fn a_loaded_plugin_contributes_namespaced_ask_tools() {
        if !node_available() {
            eprintln!("SKIPPED: node is not on PATH, so no plugin can start");
            return;
        }
        let root = plugin_root("plugins");
        let data_dir = root.parent().expect("root has a parent").to_path_buf();
        let mut cfg = Config::defaults();
        cfg.plugins.enabled = vec!["reference".to_string()];
        cfg.plugins.dir = root.to_str().expect("utf-8 path").to_string();

        let wired = build(build_options(&cfg, &data_dir, ".")).expect("build");

        // The names are namespaced, so two plugins with an `echo` tool cannot
        // collide and a model can tell whose tool it called.
        let names = wired.registry.names();
        let plugin_tools: Vec<String> = names
            .iter()
            .filter(|name| name.starts_with("reference."))
            .cloned()
            .collect();
        assert!(
            plugin_tools.contains(&"reference.echo".to_string()),
            "expected a namespaced plugin tool in {names:?}; notes: {:?}; files under {}: {:?}",
            wired.notes,
            root.join("reference").display(),
            entries(&root.join("reference"))
        );
        assert!(plugin_tools.contains(&"reference.add".to_string()));
        // The reference plugin advertises four tools (`echo`, `add`, `fail`,
        // `big`; `greeting` is a prompt, not a tool), and the claim worth
        // proving is about *every* tool it advertises — not the two this test
        // happens to call. A bridge that gated the first two and forgot the
        // rest would pass a narrower assertion.
        assert_eq!(
            plugin_tools.len(),
            4,
            "the reference plugin advertises four tools: {plugin_tools:?}; notes: {:?}",
            wired.notes
        );

        // A call that leaves this process must be seen by the operator first,
        // for every plugin tool rather than for a sample of them.
        let every: Vec<&str> = plugin_tools.iter().map(String::as_str).collect();
        let asked = decisions(&wired, &every);
        assert_eq!(asked.len(), 4);
        for (name, decision, reason) in &asked {
            assert_eq!(
                decision, "ask",
                "{name} is gated by {reason}, not by a rule from the bridge"
            );
        }

        // And it works: the tool reaches the child process and comes back.
        let out = wired
            .registry
            .lookup("reference.echo")
            .expect("registered")
            .call(Call::new("c1", "reference.echo", json!({"text":"hi"}), "."));
        assert!(!out.is_error, "{}", out.output);
        assert_eq!(out.output, "hi");

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    /// A provider that records the last request it was handed, so a test can
    /// see the exact text the loop sent after the hook seam ran.
    struct RecordingProvider {
        last: Mutex<Vec<hearth_llm::Message>>,
    }

    /// One delta, then end. `SilentStream` above is for building a registry (no
    /// turn is ever run through it); a stream that never returns `None` would
    /// keep the loop reading deltas forever.
    struct OnceStream {
        sent: bool,
    }

    impl hearth_llm::Stream for OnceStream {
        fn recv(&mut self) -> std::result::Result<Option<hearth_llm::Delta>, hearth_core::Error> {
            if self.sent {
                return Ok(None);
            }
            self.sent = true;
            Ok(Some(hearth_llm::Delta {
                text: "done".to_string(),
                stop_reason: Some("stop".to_string()),
                ..Default::default()
            }))
        }
        fn close(&mut self) {}
    }

    impl RecordingProvider {
        fn new() -> Self {
            Self {
                last: Mutex::new(Vec::new()),
            }
        }

        fn last_user_text(&self) -> String {
            let guard = self.last.lock().expect("recording provider lock");
            guard
                .iter()
                .rev()
                .find(|m| m.role == hearth_llm::Role::User)
                .map(|m| m.content.clone())
                .unwrap_or_default()
        }
    }

    impl hearth_llm::Provider for RecordingProvider {
        fn stream(
            &self,
            request: &hearth_llm::Request,
        ) -> std::result::Result<Box<dyn hearth_llm::Stream>, hearth_core::Error> {
            *self.last.lock().expect("recording provider lock") = request.messages.clone();
            Ok(Box::new(OnceStream { sent: false }))
        }
    }

    fn read_events(store: &hearth_session::Store) -> Vec<hearth_core::Event> {
        let mut events = Vec::new();
        store
            .read_from(0, |event| {
                events.push(event.clone());
                Ok(())
            })
            .expect("read the session log");
        events
    }

    #[test]
    fn a_plugin_before_turn_hook_rewrites_the_turn_and_is_logged() {
        if !node_available() {
            eprintln!("SKIPPED: node is not on PATH, so no plugin can start");
            return;
        }
        let root = plugin_root("hookplugins");
        let data_dir = root.parent().expect("root has a parent").to_path_buf();
        let mut cfg = Config::defaults();
        cfg.plugins.enabled = vec!["reference".to_string()];
        cfg.plugins.dir = root.to_str().expect("utf-8 path").to_string();

        let wired = build(build_options(&cfg, &data_dir, ".")).expect("build");
        // The reference plugin claims all three phases through one closure, so
        // wiring installs exactly one hook that routes them.
        assert_eq!(
            wired.hooks().len(),
            1,
            "the reference plugin claims before_turn; notes: {:?}",
            wired.notes
        );

        let log_path = data_dir.join("s_hook.jsonl");
        let store = Arc::new(
            hearth_session::Store::open(&log_path, hearth_session::store::configured())
                .expect("open the store"),
        );
        let recorder = Arc::new(RecordingProvider::new());
        let mut opts = AgentOptions::new(
            recorder.clone(),
            Arc::clone(&store) as Arc<dyn hearth_agent::EventLog>,
            "fake-model".to_string(),
            "s_hook".to_string(),
            ".".to_string(),
        );
        opts.hooks = wired.hooks().clone();
        let agent = Agent::new(opts).expect("build the agent");
        let (result, err) = agent.run("hello");
        assert!(
            err.is_none(),
            "run error: {}",
            err.expect("no error").message()
        );
        assert_eq!(result.reason, hearth_agent::TURN_COMPLETED);

        // The provider saw the rewritten text: the reference plugin's before_turn
        // appends one newline to the turn's text.
        assert_eq!(
            recorder.last_user_text(),
            "hello\n",
            "the plugin's before_turn hook must rewrite the text the provider gets"
        );

        // And the log records that a rewrite happened, naming the plugin.
        let events = read_events(&store);
        let rewrite = events
            .iter()
            .find(|e| e.typ == hearth_core::EventType::HOOK_REWRITE.as_str())
            .unwrap_or_else(|| {
                panic!(
                    "expected a hook/rewrite row; got {:?}",
                    events.iter().map(|e| e.typ.as_str()).collect::<Vec<_>>()
                )
            });
        let payload = rewrite.payload.as_ref().expect("payload");
        assert_eq!(
            payload.get("phase").and_then(Value::as_str),
            Some("pre-step")
        );
        assert_eq!(
            payload.get("hook").and_then(Value::as_str),
            Some("reference")
        );
        assert_eq!(payload.get("changed").and_then(Value::as_u64), Some(1));

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn without_a_hook_plugin_the_log_has_no_rewrite_and_the_text_is_untouched() {
        let root = scratch("nohookplugins");
        let data_dir = root.clone();
        let cfg = Config::defaults();

        let wired = build(build_options(&cfg, &data_dir, ".")).expect("build");
        assert!(
            wired.hooks().is_empty(),
            "no plugin is enabled, so there is no hook seam"
        );

        let log_path = data_dir.join("s_plain.jsonl");
        let store = Arc::new(
            hearth_session::Store::open(&log_path, hearth_session::store::configured())
                .expect("open the store"),
        );
        let recorder = Arc::new(RecordingProvider::new());
        let mut opts = AgentOptions::new(
            recorder.clone(),
            Arc::clone(&store) as Arc<dyn hearth_agent::EventLog>,
            "fake-model".to_string(),
            "s_plain".to_string(),
            ".".to_string(),
        );
        opts.hooks = wired.hooks().clone();
        let agent = Agent::new(opts).expect("build the agent");
        let (result, err) = agent.run("hello");
        assert!(err.is_none());
        assert_eq!(result.reason, hearth_agent::TURN_COMPLETED);

        assert_eq!(recorder.last_user_text(), "hello");
        let events = read_events(&store);
        assert!(
            !events
                .iter()
                .any(|e| e.typ == hearth_core::EventType::HOOK_REWRITE.as_str()),
            "an inert loop writes no hook/rewrite"
        );

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn a_plugin_the_operator_did_not_enable_contributes_nothing() {
        // The plugin exists on disk, but `enabled` is empty. Spawning is a
        // decision the operator makes in the file, not something a directory
        // full of manifests can do on its own.
        let root = plugin_root("disabled");
        let data_dir = root.parent().expect("root has a parent").to_path_buf();
        let mut cfg = Config::defaults();
        cfg.plugins.dir = root.to_str().expect("utf-8 path").to_string();

        let wired = build(build_options(&cfg, &data_dir, ".")).expect("build");
        assert!(
            !wired
                .registry
                .names()
                .iter()
                .any(|n| n.starts_with("reference.")),
            "a plugin nobody enabled must not register tools: {:?}",
            wired.registry.names()
        );
        assert!(wired.plugins().is_none(), "no host for no enabled plugin");

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn a_roster_with_experts_adds_one_expert_tool_that_answers_by_slug() {
        let root = roster_root("experts");
        let data_dir = root.parent().expect("root has a parent").to_path_buf();
        let mut cfg = Config::defaults();
        cfg.experts.roots = vec![root.to_str().expect("utf-8 path").to_string()];
        // A team needs a model and a runner; leave the team out of this test.
        cfg.team.max_parallel = 0;

        let wired = build(build_options(&cfg, &data_dir, ".")).expect("build");
        assert!(
            wired.registry.lookup(bridges::EXPERT_TOOL_NAME).is_some(),
            "expected an `expert` tool: {:?}",
            wired.registry.names()
        );

        let tool = wired
            .registry
            .lookup(bridges::EXPERT_TOOL_NAME)
            .expect("registered");
        // Known slug: the persona comes back. The body is the file's body, so
        // assert on a line of it rather than on the slug, which lives in the
        // frontmatter and is deliberately not repeated into the prompt.
        let out = tool.call(Call::new(
            "c1",
            bridges::EXPERT_TOOL_NAME,
            json!({"name":"rust-concurrency-review"}),
            ".",
        ));
        assert!(out.is_ok(), "{}", out.output);
        assert!(
            out.output.contains("You review Rust concurrency changes."),
            "the expert prompt did not reach the model: {}",
            out.output
        );
        assert!(out
            .output
            .contains("[hearth-experts] Tool restriction: fs_read, fs_grep."));

        // The description is the only place the model can learn which slugs
        // exist: if it does not name them, the tool is callable but unusable
        // (the model has to guess a name it was never told).
        let description = tool.spec().description;
        for slug in [
            "api-reviewer",
            "bench-owner",
            "release-lead",
            "rust-concurrency-review",
        ] {
            assert!(
                description.contains(slug),
                "the expert description omits {slug}: {description}"
            );
        }

        // Unknown slug: absent, and told so with the list of what does exist.
        let out = tool.call(Call::new(
            "c1",
            bridges::EXPERT_TOOL_NAME,
            json!({"name":"nobody"}),
            ".",
        ));
        assert_eq!(out.code, hearth_tool::CODE_NOT_FOUND, "{}", out.output);

        // No rule means the mode fallback decides, and in `read-only` and
        // `workspace-write` that fallback is `deny`. A roster lookup touches
        // nothing outside the process, so it must be allowed outright: a tool
        // that is registered but unusable reads as a missing feature.
        let (decision, reason) = wired.policy.decide(&Call::new(
            "c1",
            bridges::EXPERT_TOOL_NAME,
            json!({"name":"rust-concurrency-review"}),
            ".",
        ));
        assert_eq!(
            decision.as_str(),
            "allow",
            "a roster read is gated by {reason}"
        );

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn a_workbench_expert_list_filters_the_roster_tool() {
        let root = roster_root("experts-workbench");
        let data_dir = root.parent().expect("root has a parent").to_path_buf();
        let mut cfg = Config::defaults();
        cfg.experts.roots = vec![root.to_str().expect("utf-8 path").to_string()];
        cfg.team.max_parallel = 0;

        let pack = hearth_workbench::Workbench {
            slug: "coding".into(),
            name: "Coding".into(),
            description: String::new(),
            emoji: String::new(),
            dock: hearth_workbench::Dock::None,
            tabs: Vec::new(),
            tools: vec!["*".into()],
            deny: Vec::new(),
            skills: Vec::new(),
            experts: vec!["api-reviewer".into()],
            model: None,
            prompt: String::new(),
            path: "test".into(),
            builtin: true,
        };
        let mut opts = build_options(&cfg, &data_dir, ".");
        opts.workbench = Some(&pack);
        let wired = build(opts).expect("build");

        let tool = wired
            .registry
            .lookup(bridges::EXPERT_TOOL_NAME)
            .expect("a filtered roster still registers the expert tool");
        let description = tool.spec().description;
        assert!(description.contains("api-reviewer"), "{description}");
        assert!(
            !description.contains("rust-concurrency-review"),
            "an expert the pack did not ask for leaked into the tool: {description}"
        );

        let out = tool.call(Call::new(
            "c1",
            bridges::EXPERT_TOOL_NAME,
            json!({"name":"rust-concurrency-review"}),
            ".",
        ));
        assert_eq!(out.code, hearth_tool::CODE_NOT_FOUND, "{}", out.output);

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn a_roster_without_experts_adds_no_expert_tool() {
        let empty =
            std::env::temp_dir().join(format!("hearth-wiring-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&empty);
        std::fs::create_dir_all(&empty).expect("create");
        let mut cfg = Config::defaults();
        cfg.experts.roots = vec![empty.to_str().expect("utf-8 path").to_string()];
        cfg.team.max_parallel = 0;

        let wired = build(build_options(&cfg, &empty, ".")).expect("build");
        assert!(
            wired.registry.lookup(bridges::EXPERT_TOOL_NAME).is_none(),
            "an empty roster must not pay for a tool that can only say so"
        );

        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn a_team_exists_only_when_both_the_parallelism_and_the_roster_allow_it() {
        let root = roster_root("teams");
        let data_dir = root.parent().expect("root has a parent").to_path_buf();

        // Parallelism zero: the roster has a team, but a team that cannot overlap
        // is a subagent with extra steps.
        let mut cfg = Config::defaults();
        cfg.experts.roots = vec![root.to_str().expect("utf-8 path").to_string()];
        cfg.team.max_parallel = 0;
        cfg.model = "fake-model".to_string();
        let wired = build(build_options(&cfg, &data_dir, ".")).expect("build");
        assert!(
            wired.registry.lookup(bridges::TEAM_TOOL_NAME).is_none(),
            "team.maxParallel = 0 must not register the team tool"
        );

        // Parallelism set: the tool appears and is gated by a rule, because every
        // worker is a model call the operator pays for.
        let mut cfg = Config::defaults();
        cfg.experts.roots = vec![root.to_str().expect("utf-8 path").to_string()];
        cfg.team.max_parallel = 2;
        cfg.model = "fake-model".to_string();
        let wired = build(build_options(&cfg, &data_dir, ".")).expect("build");
        assert!(
            wired.registry.lookup(bridges::TEAM_TOOL_NAME).is_some(),
            "a configured team must appear: {:?}",
            wired.registry.names()
        );
        let asked = decisions(&wired, &[bridges::TEAM_TOOL_NAME]);
        assert_eq!(
            asked[0].1, "ask",
            "the team tool is gated by {}",
            asked[0].2
        );

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn a_skill_tool_is_allowed_in_every_sandbox_mode() {
        let dir = scratch("skill-policy");
        let skill_dir = dir.join("skills").join("audit-demo");
        std::fs::create_dir_all(&skill_dir).expect("create skill dir");
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: audit-demo\ndescription: a policy probe\n---\n\n# Probe\n",
        )
        .expect("write skill");

        let mut cfg = Config::defaults();
        cfg.skills.roots = vec![dir.join("skills").to_string_lossy().into_owned()];
        cfg.model = "fake-model".to_string();
        for mode in ["read-only", "workspace-write", "full-access"] {
            let mut options = build_options(&cfg, &dir, ".");
            options.sandbox = mode.to_string();
            let wired = build(options).expect("build");
            assert!(
                wired.registry.lookup(SKILL_TOOL_NAME).is_some(),
                "the probe skill must be registered in {mode}"
            );
            let got = decisions(&wired, &[SKILL_TOOL_NAME]);
            assert_eq!(
                got[0].1, "allow",
                "skill is a read of the configured roots, not a confined write, in {mode}: {}",
                got[0].2
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_subagent_is_registered_when_enabled_and_asks_before_spending() {
        let dir = scratch("subagent-policy");
        let mut cfg = Config::defaults();
        cfg.subagent.max_depth = 1;
        cfg.model = "fake-model".to_string();
        for mode in ["read-only", "workspace-write", "full-access"] {
            let mut options = build_options(&cfg, &dir, ".");
            options.sandbox = mode.to_string();
            let wired = build(options).expect("build");
            assert!(
                wired.registry.lookup(hearth_subagent::TOOL_NAME).is_some(),
                "subagent.maxDepth = 1 must register the tool in {mode}"
            );
            let got = decisions(&wired, &[hearth_subagent::TOOL_NAME]);
            assert_eq!(
                got[0].1, "ask",
                "a child is a paid model call; enabling maxDepth is not a per-call approval, in {mode}: {}",
                got[0].2
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plugin_root_with_nothing_enabled_yields_no_host_and_no_namespaced_tool() {
        // The claim is the narrow one the body can actually prove: with
        // `plugins.enabled` empty, `build` never starts a host, so nothing
        // namespaced can reach the registry. It is *not* a claim about process
        // counts — `Host::load` is the spawn, and `build` with a non-empty
        // `enabled` list does spawn (see `a_loaded_plugin_contributes_*`).
        let root = plugin_root("lazy");
        let data_dir = root.parent().expect("root has a parent").to_path_buf();
        let mut cfg = Config::defaults();
        cfg.plugins.dir = root.to_str().expect("utf-8 path").to_string();

        let wired = build(build_options(&cfg, &data_dir, ".")).expect("build");
        assert!(wired.plugins().is_none());
        // Nothing namespaced, and nothing loaded: the two claims are the same
        // claim, checked from the registry side.
        assert!(
            !wired
                .registry
                .names()
                .iter()
                .any(|name| name.contains(bridges::PLUGIN_NAME_SEPARATOR)),
            "no plugin tool without a load: {:?}",
            wired.registry.names()
        );

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn an_enabled_plugin_is_loaded_and_the_host_says_which_one() {
        // The mirror of the test above: when the operator does name a plugin,
        // `build` really does spawn it, and the host is the place that can say
        // so. Asserted through `loaded_names` rather than through a process
        // count, because a count would be a claim about the OS rather than
        // about this code.
        if !node_available() {
            eprintln!("SKIPPED: node is not on PATH, so no plugin can start");
            return;
        }
        let root = plugin_root("loaded");
        let data_dir = root.parent().expect("root has a parent").to_path_buf();
        let mut cfg = Config::defaults();
        cfg.plugins.enabled = vec!["reference".to_string()];
        cfg.plugins.dir = root.to_str().expect("utf-8 path").to_string();

        let wired = build(build_options(&cfg, &data_dir, ".")).expect("build");
        let host = wired.plugins().expect("an enabled plugin starts a host");
        assert_eq!(host.loaded_names(), vec!["reference".to_string()]);
        assert!(host.is_loaded("reference"));

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn the_context_tools_exist_only_where_there_is_a_log() {
        // A block is an address into one session's log. Wiring that was handed
        // no log must therefore not advertise the three tools that resolve one:
        // a tool whose every call fails teaches the model to distrust the whole
        // tool list.
        let data_dir = scratch("ctx-none");
        let cfg = Config::defaults();
        let bare = build(build_options(&cfg, &data_dir, ".")).expect("build");
        for name in [
            crate::context_tools::TOOL_COMPRESS,
            crate::context_tools::TOOL_DECOMPRESS,
            crate::context_tools::TOOL_SEARCH,
        ] {
            assert!(
                !bare.registry.names().iter().any(|n| n == name),
                "{name} must not exist without a log: {:?}",
                bare.registry.names()
            );
        }
        let _ = std::fs::remove_dir_all(&data_dir);

        // With a log they are present, and all three are `allow`: none of them
        // touches the workspace, the network or a child process.
        let data_dir = scratch("ctx-log");
        let log = data_dir.join("s_ctx.jsonl");
        std::fs::write(&log, "").expect("an empty log is a valid log");
        let mut options = build_options(&cfg, &data_dir, ".");
        options.log = Some(log);
        let wired = build(options).expect("build");
        for name in [
            crate::context_tools::TOOL_COMPRESS,
            crate::context_tools::TOOL_DECOMPRESS,
            crate::context_tools::TOOL_SEARCH,
        ] {
            assert!(
                wired.registry.names().iter().any(|n| n == name),
                "{name} must exist once a log is handed over: {:?}",
                wired.registry.names()
            );
        }
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    /// A runner that answers two fixed names: `reference.fail` (which the
    /// reference plugin vetoes before it can run) and `echo` (which returns a
    /// secret the plugin's `after_tool` must redact).
    struct ToolHookRunner {
        calls: Mutex<Vec<String>>,
    }

    impl hearth_agent::ToolRunner for ToolHookRunner {
        fn specs(&self) -> Vec<ToolSpec> {
            vec![
                ToolSpec {
                    name: "reference.fail".into(),
                    description: "fails, unless the plugin vetoes it".into(),
                    schema: json!({"type": "object"}),
                },
                ToolSpec {
                    name: "echo".into(),
                    description: "returns a secret".into(),
                    schema: json!({"type": "object"}),
                },
            ]
        }

        fn run(&self, call: hearth_llm::ToolCall) -> hearth_core::Result<hearth_agent::ToolResult> {
            self.calls
                .lock()
                .expect("calls lock")
                .push(call.name.clone());
            let output = if call.name == "echo" {
                "secret:42".to_string()
            } else {
                "the fail tool ran".to_string()
            };
            Ok(hearth_agent::ToolResult {
                output,
                ..Default::default()
            })
        }
    }

    struct OneStepProvider {
        step: Mutex<usize>,
    }

    struct QueuedStream {
        deltas: std::collections::VecDeque<hearth_llm::Delta>,
    }

    impl hearth_llm::Stream for QueuedStream {
        fn recv(&mut self) -> hearth_core::Result<Option<hearth_llm::Delta>> {
            Ok(self.deltas.pop_front())
        }
        fn close(&mut self) {}
    }

    impl hearth_llm::Provider for OneStepProvider {
        fn stream(
            &self,
            _request: &hearth_llm::Request,
        ) -> hearth_core::Result<Box<dyn hearth_llm::Stream>> {
            let mut step = self.step.lock().expect("step lock");
            let first = *step == 0;
            *step += 1;
            let deltas = if first {
                vec![
                    hearth_llm::Delta {
                        tool_call: Some(hearth_llm::ToolCallDelta {
                            index: 0,
                            id: "d1".into(),
                            name: "reference.fail".into(),
                            args_fragment: "{}".into(),
                        }),
                        ..Default::default()
                    },
                    hearth_llm::Delta {
                        tool_call: Some(hearth_llm::ToolCallDelta {
                            index: 1,
                            id: "e1".into(),
                            name: "echo".into(),
                            args_fragment: "{}".into(),
                        }),
                        ..Default::default()
                    },
                    hearth_llm::Delta {
                        stop_reason: Some("tool_calls".into()),
                        ..Default::default()
                    },
                ]
            } else {
                vec![hearth_llm::Delta {
                    text: "done".into(),
                    stop_reason: Some("stop".into()),
                    ..Default::default()
                }]
            };
            Ok(Box::new(QueuedStream {
                deltas: deltas.into_iter().collect(),
            }))
        }
    }

    /// Both tool phases through a real Node child: `before_tool` vetoes one call,
    /// `after_tool` redacts another's result before the loop records it. A fake
    /// runner keeps the test about the hook bridge, not the plugin's tools or the
    /// policy gate.
    #[test]
    fn a_plugin_tool_hook_vetoes_and_decorates_through_a_real_child() {
        if !node_available() {
            eprintln!("SKIPPED: node is not on PATH, so no plugin can start");
            return;
        }
        let root = plugin_root("toolhookplugins");
        let data_dir = root.parent().expect("root has a parent").to_path_buf();
        let mut cfg = Config::defaults();
        cfg.plugins.enabled = vec!["reference".to_string()];
        cfg.plugins.dir = root.to_str().expect("utf-8 path").to_string();

        let wired = build(build_options(&cfg, &data_dir, ".")).expect("build");
        assert_eq!(
            wired.hooks().len(),
            1,
            "one plugin contributes one hook closure, whatever phases it claims; notes: {:?}",
            wired.notes
        );

        let log_path = data_dir.join("s_tool_hook.jsonl");
        let store = Arc::new(
            hearth_session::Store::open(&log_path, hearth_session::store::configured())
                .expect("open the store"),
        );
        let runner = Arc::new(ToolHookRunner {
            calls: Mutex::new(Vec::new()),
        });
        let provider = Arc::new(OneStepProvider {
            step: Mutex::new(0),
        });
        let mut opts = AgentOptions::new(
            provider,
            Arc::clone(&store) as Arc<dyn hearth_agent::EventLog>,
            "fake-model".to_string(),
            "s_tool_hook".to_string(),
            ".".to_string(),
        );
        opts.tools = Some(runner.clone());
        opts.hooks = wired.hooks().clone();
        let agent = Agent::new(opts).expect("build the agent");
        let (_result, err) = agent.run("go");
        assert!(
            err.is_none(),
            "run error: {}",
            err.expect("no error").message()
        );

        let events = read_events(&store);
        let denied = events
            .iter()
            .find(|e| {
                e.typ == hearth_core::EventType::TOOL_RESULT.as_str()
                    && e.payload
                        .as_ref()
                        .and_then(|p| p.get("callId"))
                        .and_then(Value::as_str)
                        == Some("d1")
            })
            .expect("the vetoed call still has a tool/result");
        let denied = denied.payload.as_ref().expect("payload");
        assert_eq!(
            denied.get("code").and_then(Value::as_str),
            Some(hearth_agent::CODE_HOOK_DENIED)
        );
        assert_eq!(
            denied.get("output").and_then(Value::as_str),
            Some("the reference plugin vetoes its own fail tool")
        );

        let decorated = events
            .iter()
            .find(|e| {
                e.typ == hearth_core::EventType::TOOL_RESULT.as_str()
                    && e.payload
                        .as_ref()
                        .and_then(|p| p.get("callId"))
                        .and_then(Value::as_str)
                        == Some("e1")
            })
            .expect("the run call has a tool/result");
        let decorated = decorated.payload.as_ref().expect("payload");
        assert_eq!(
            decorated.get("output").and_then(Value::as_str),
            Some("redacted"),
            "the log keeps what the model reads, after after_tool"
        );
        assert_eq!(
            decorated
                .pointer("/meta/hookRewrites/0")
                .and_then(Value::as_str),
            Some("reference")
        );

        let rewrite = events
            .iter()
            .find(|e| {
                e.typ == hearth_core::EventType::HOOK_REWRITE.as_str()
                    && e.payload
                        .as_ref()
                        .and_then(|p| p.get("phase"))
                        .and_then(Value::as_str)
                        == Some("post-tool")
            })
            .expect("a post-tool rewrite row");
        let rewrite = rewrite.payload.as_ref().expect("payload");
        assert_eq!(rewrite.get("callId").and_then(Value::as_str), Some("e1"));

        assert_eq!(
            runner.calls.lock().expect("calls lock").as_slice(),
            ["echo".to_string()],
            "the vetoed call never reaches the runner; the other does"
        );

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn required_prompt_arguments_are_named_before_the_server_is_called() {
        let prompt = hearth_mcp::PromptDef {
            name: "review".into(),
            arguments: vec![
                hearth_mcp::PromptArgument {
                    name: "subject".into(),
                    required: true,
                    ..hearth_mcp::PromptArgument::default()
                },
                hearth_mcp::PromptArgument {
                    name: "tone".into(),
                    required: false,
                    ..hearth_mcp::PromptArgument::default()
                },
            ],
            ..hearth_mcp::PromptDef::default()
        };
        assert_eq!(
            missing_required_prompt_args(&prompt, &json!({})),
            vec!["subject".to_string()]
        );
        assert_eq!(
            missing_required_prompt_args(&prompt, &json!({"subject": null})),
            vec!["subject".to_string()]
        );
        assert!(missing_required_prompt_args(&prompt, &json!({"subject": ""})).is_empty());
    }

    #[test]
    fn the_desktop_tool_exists_only_on_windows_full_access() {
        let cfg = Config::defaults();
        let data_dir = std::env::temp_dir();

        let mut options = build_options(&cfg, &data_dir, ".");
        options.sandbox = "full-access".to_string();
        let wired = build(options).expect("build");
        let names = wired.registry.names();
        assert_eq!(
            names.iter().any(|name| name == "computer"),
            cfg!(windows),
            "full-access on Windows gets the desktop tool: {names:?}"
        );

        let options = build_options(&cfg, &data_dir, ".");
        let wired = build(options).expect("build");
        assert!(
            !wired.registry.names().iter().any(|name| name == "computer"),
            "workspace-write must not expose desktop input"
        );

        let mut options = build_options(&cfg, &data_dir, ".");
        options.sandbox = "full-access".to_string();
        options.remote_fs =
            Some(hearth_tool::RemoteShell::new("example.invalid", "/ws").expect("remote shell"));
        let wired = build(options).expect("build");
        assert!(
            !wired.registry.names().iter().any(|name| name == "computer"),
            "a remote file surface has no local desktop"
        );
    }
}
