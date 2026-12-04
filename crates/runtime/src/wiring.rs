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

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use hearth_config::Config;
use hearth_llm::{Provider, ToolSpec};
#[cfg(test)]
use hearth_mcp::ToolDef;
#[cfg(test)]
use hearth_mcp::{CallResult, Content};
use hearth_mcp::{Client, Server as McpServer};
use hearth_skill::scan;
#[cfg(test)]
use hearth_skill::Set as SkillSet;
#[cfg(test)]
use hearth_skill::Skill;
use hearth_tool::{
    Call, Decision, Executor, ExecutorOptions, Limits, Policy, Registry, Rules, Tool, ACTION_ASK,
};
#[cfg(test)]
use hearth_tool::{CODE_NOT_FOUND, CODE_OUTSIDE_WORKSPACE, CODE_TIMEOUT, ERR_BAD_ARGS};

use serde_json::{json, Value};

use crate::bridges;

mod executor;
mod mcp;
mod skills;

pub use executor::NoteLogger;
use executor::{auto_verify_group, ExecutorRunner};
pub use mcp::{escape_mcp_name, mcp_tool_name};
use mcp::{
    mcp_change_surface, mcp_prompt_spec, mcp_resource_spec, mcp_spec, transport_of,
    McpNotificationTool, McpPromptTool, McpRefreshTool, McpResourceTool, McpSurfaces, McpTool,
};
#[cfg(test)]
use mcp::{missing_required_prompt_args, render_block};
use skills::{restrict_skills, skill_tool};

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

#[cfg(test)]
mod tests;
