//! Control of a running child or a team dispatch.
//!
//! Two actions cross a process boundary:
//!
//! * prompting an existing continuable child (`agent-evolution subagent prompt`), and
//! * dispatching or stopping `agent-evolution team run`.
//!
//! The server owns the HTTP shape and the policy checks it can make from the
//! logs; the CLI owns the process runner because this crate must not depend on
//! the provider or on `agent-evolution-exec`. A server embedded without a CLI answers
//! `501` rather than pretending it can start a model.
//!
//! Interrupt is the exception: the cancel file is written directly in
//! [`crate::server`] after the parent/child relation is checked here, because
//! that is a file write, not a process start.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// A prompt for an existing continuable child.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptRequest {
    pub text: String,
}

/// The accepted answer to `POST .../subagents/{child}/prompt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptReply {
    pub child: String,
    pub accepted: bool,
}

/// `POST /api/teams`: dispatch one roster team over a fresh board.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamDispatchRequest {
    pub team: String,
    #[serde(default)]
    pub max_parallel: Option<usize>,
}

/// The accepted answer to a team dispatch. The board appears under
/// `<dataDir>/teams/<board>`; the caller polls `GET /api/teams` for its rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamDispatchReply {
    pub team: String,
    pub board: String,
    pub pid: u32,
    pub log: String,
}

/// The answer to `POST /api/teams/{board}/stop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamStopReply {
    pub board: String,
    /// The process this server owns is gone. `false` with `requested:true`
    /// means the cancellation file was written for a run owned by another
    /// process, which is the only safe thing a restarted server can do.
    pub stopped: bool,
    /// A cancellation was requested, whether or not this process could observe
    /// the exit. A runner started with `--cancel-file` honours it at the next
    /// worker boundary.
    #[serde(default)]
    pub requested: bool,
}

/// One team in the CLI-owned roster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamRosterEntry {
    pub slug: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub members: Vec<String>,
}

/// `GET /api/teams/roster`. The roots are display-only; the browser never
/// writes them or uses them as paths.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamRoster {
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub teams: Vec<TeamRosterEntry>,
}

/// `GET /api/teams/{board}/log`. `truncated` means the file was larger than
/// the route's read bound and the operator should open it locally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamLog {
    pub board: String,
    pub log: String,
    pub truncated: bool,
}

/// Why a control action could not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// No CLI behind this server, or no process runner.
    Unavailable(String),
    NotFound,
    /// The action is not legal in the current state (already finished, wrong
    /// child mode, or two prompts racing).
    Conflict(String),
    /// The request itself is malformed.
    Invalid(String),
    /// The action was attempted and failed at the process or log layer.
    Io(String),
}

impl Problem {
    pub fn status(&self) -> u16 {
        match self {
            Self::Unavailable(_) => 501,
            Self::NotFound => 404,
            Self::Conflict(_) => 409,
            Self::Invalid(_) => 422,
            Self::Io(_) => 500,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Unavailable(message)
            | Self::Conflict(message)
            | Self::Invalid(message)
            | Self::Io(message) => message,
            Self::NotFound => "no such child or board",
        }
    }
}

/// `POST /api/sessions/{id}/pr/publish`: start `agent-evolution pr --publish` in the
/// background. An empty `token` means "use the one saved in the system
/// credential store"; a non-empty token is request-only and travels over the
/// child's stdin. Neither form is written to config, argv, the log or the
/// report.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrPublishRequest {
    pub repo: String,
    pub base: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub draft: bool,
}

/// What the browser may know about the saved GitHub token. There is no token
/// field by construction: a status route that could echo the secret would undo
/// the store it reports on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubCredentialStatus {
    pub available: bool,
    pub saved: bool,
    pub backend: String,
    pub note: String,
}

/// `POST /api/github/credential`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubCredentialRequest {
    #[serde(default)]
    pub token: String,
}

/// What the browser gets once the publisher process has started.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrPublishReply {
    pub session: String,
    pub accepted: bool,
    /// Path of the publisher's stdout/stderr log.
    pub log: String,
}

/// `POST /api/sessions/{id}/subagents`: create one new child session.
///
/// The child runs without tools (`agent-evolution subagent start`), because this process
/// cannot assemble a per-session executor for another process. The reply says
/// what was started; the tree route shows the child and its own log.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentSpawnRequest {
    pub prompt: String,
    #[serde(default)]
    pub label: String,
}

/// What the browser gets once the child process has started.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentSpawnReply {
    pub session: String,
    pub child: String,
    pub name: String,
    pub accepted: bool,
    pub log: String,
}

/// One skill the scanner or the disabled scan found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillEntry {
    pub name: String,
    pub description: String,
    pub root: String,
    pub dir: String,
    pub path: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillsReport {
    pub roots: Vec<String>,
    pub skills: Vec<SkillEntry>,
}

/// One configured MCP server. `problem` is the config validator's own line when
/// this entry cannot be dialled; an entry with a problem stays listed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpEntry {
    pub name: String,
    pub transport: String,
    pub command: Vec<String>,
    pub url: String,
    pub enabled: bool,
    pub complete: bool,
    pub problem: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpReport {
    pub servers: Vec<McpEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MutationReply {
    pub name: String,
    pub enabled: bool,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillInstallRequest {
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub rename: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpInstallRequest {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub transport: String,
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
}

/// The process-spawning half of the control routes. Implemented by `agent-evolution-cli`.
pub trait Admin: Send + Sync {
    /// Append one turn to an existing continuable child. The call returns once
    /// the child process has been started, not when the model answers.
    fn prompt_child(&self, parent: &str, child: &str, text: &str) -> Result<PromptReply, Problem>;

    /// Start one new child of `parent`. The caller has already chosen and
    /// recorded the child id and name; the implementation must use both. The
    /// child has no tool runner: `agent-evolution subagent start` builds a conversation
    /// child, not a second coding agent.
    fn spawn_subagent(
        &self,
        parent: &str,
        child: &str,
        name: &str,
        request: &SubagentSpawnRequest,
    ) -> Result<SubagentSpawnReply, Problem>;

    /// Read the CLI-owned team roster. This is a scan of Markdown, not a
    /// process start; a server without a CLI still answers 501 rather than
    /// exposing a half roster.
    fn team_roster(&self) -> Result<TeamRoster, Problem>;

    /// Start `agent-evolution team run` on a fresh board and return before it finishes.
    fn dispatch_team(&self, request: &TeamDispatchRequest) -> Result<TeamDispatchReply, Problem>;

    /// Retry the pending tasks of an existing board with the same team. The
    /// completed tasks are skipped; a board this process cannot see is `NotFound`.
    fn retry_team(
        &self,
        board: &str,
        request: &TeamDispatchRequest,
    ) -> Result<TeamDispatchReply, Problem>;

    /// Stop a team run. A run owned by this process is signalled and, after a
    /// grace window, killed. A run owned by another process gets a cancellation
    /// file instead of a guessed pid; `stopped:false,requested:true` says so.
    fn stop_team(&self, board: &str) -> Result<TeamStopReply, Problem>;

    /// Start `agent-evolution pr --publish` for one session. An empty request token uses
    /// the saved system credential; either token is passed on the child's stdin,
    /// and the implementation must not put it in argv or the log.
    fn publish_pr(
        &self,
        session: &str,
        request: &PrPublishRequest,
    ) -> Result<PrPublishReply, Problem>;

    /// Whether a GitHub token is saved, without returning it.
    fn github_credential(&self) -> Result<GithubCredentialStatus, Problem>;

    /// Save or replace the GitHub token in the system credential store.
    fn set_github_credential(&self, token: &str) -> Result<GithubCredentialStatus, Problem>;

    /// Delete the saved GitHub token. The status reports what remains.
    fn remove_github_credential(&self) -> Result<GithubCredentialStatus, Problem>;

    /// Enabled and disabled skills under the configured roots.
    fn skills(&self) -> Result<SkillsReport, Problem>;

    /// Rename `SKILL.md` in either direction. Never deletes a skill.
    fn set_skill_enabled(&self, name: &str, enabled: bool) -> Result<MutationReply, Problem>;

    /// Copy one local directory into the first configured skill root.
    fn install_skill(&self, request: &SkillInstallRequest) -> Result<MutationReply, Problem>;

    /// Configured MCP servers, disabled ones included.
    fn mcp(&self) -> Result<McpReport, Problem>;

    /// Set `disabled` on one entry without deleting its command.
    fn set_mcp_enabled(&self, name: &str, enabled: bool) -> Result<MutationReply, Problem>;

    /// Add one server entry to `config.json`.
    fn install_mcp(&self, request: &McpInstallRequest) -> Result<MutationReply, Problem>;

    /// Delete one server entry.
    fn remove_mcp(&self, name: &str) -> Result<MutationReply, Problem>;
}

/// A shared handle stored on [`crate::api::Options`].
pub type AdminHandle = Arc<dyn Admin>;

/// The one child of `parent` with `child` as its id, using the parent's own
/// `subagent/catalog` rows. Missing is `NotFound`; an unreadable log is `Io`.
pub fn child_mode(
    data_dir: &std::path::Path,
    parent: &str,
    child: &str,
) -> Result<Option<agent_evolution_subagent::Mode>, Problem> {
    let nodes = agent_evolution_subagent::list::descendants(data_dir, parent)
        .map_err(|error| Problem::Io(error.message().to_string()))?;
    let mut stack = nodes;
    while let Some(node) = stack.pop() {
        if node.entry.child_id == child {
            return Ok(Some(node.entry.mode));
        }
        stack.extend(node.children);
    }
    Ok(None)
}

/// Flattened descendants, for the interrupt relation check.
pub fn is_descendant(
    data_dir: &std::path::Path,
    parent: &str,
    child: &str,
) -> Result<bool, Problem> {
    Ok(child_mode(data_dir, parent, child)?.is_some())
}
