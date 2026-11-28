//! The built-in tools and their small helpers.
//!
//! Eleven of them are registered in every turn; `browser_check` joins them when
//! Node 22 and a Chromium browser are available; the rest depend on what the turn
//! can actually do — network access, a data directory, a process runner, an open
//! goal. A missing capability is a missing tool rather than a tool that fails at
//! call time, so the tool list is a truthful answer to "what can this turn do".

pub mod ask;
pub mod browser;
pub mod danger;
pub mod environment;
pub mod fs;
pub mod goal;
pub mod image;
pub mod lines;
pub mod present;
pub mod remote_fs;
pub mod shell;
pub mod todo;
pub mod web;
pub mod worktree;

use std::path::PathBuf;
use std::sync::Arc;

use hearth_exec::{Runner, Sandbox};

use crate::asker::Asker;
use crate::remote::RemoteShell;
use crate::truncate::Limits;
use crate::Tool;

pub use ask::{AskUserTool, ASK_CODE_UNANSWERED};
pub use browser::{
    BrowserCheck, RemoteBrowserCheck, CODE_BAD_URL, CODE_BROWSER_MISSING, CODE_CHECK_FAILED,
    CODE_RUNTIME_MISSING,
};
pub use danger::{dangerous, Dangerous};
pub use environment::{
    EnvironmentLoad, EnvironmentManifest, EnvironmentTool, RemoteEnvironmentTool,
    CODE_BAD_ENVIRONMENT, CODE_UNSUPPORTED_ENVIRONMENT, ENVIRONMENT_PATH,
};
pub use fs::{FsEdit, FsGlob, FsGrep, FsRead, FsWrite, CODE_AMBIGUOUS, CODE_BINARY};
pub use goal::{GoalEndTool, GOAL_META_KEY};
pub use image::{ReadImageTool, ALLOWED_MEDIA_TYPES, MAX_IMAGE_BYTES};
pub use present::{PresentTool, RemotePresentTool};
pub use remote_fs::{
    RemoteEntry, RemoteFs, RemoteFsEdit, RemoteFsError, RemoteFsGlob, RemoteFsGrep, RemoteFsRead,
    RemoteFsReadImage, RemoteFsWrite, RemoteGit, RemoteKind, RemoteSearch, RemoteSearchHit,
    RemoteStat,
};
pub use shell::{
    shell_invocation, ShellTool, SHELL_CODE_BLOCKED, SHELL_CODE_EMPTY_COMMAND,
    SHELL_CODE_EXEC_FAILED, SHELL_CODE_SANDBOX,
};
pub use todo::TodoWriteTool;
pub use web::{SearchConfig, WebFetchTool, WebSearchTool, WEB_CODE_BAD_CONTENT};
pub use worktree::{RemoteWorktreeTool, WorktreeTool};

/// Everything the builtin set needs that is not a limit.
///
/// Optional fields are capabilities: `None` means the corresponding tool is not
/// registered at all, which is how "no network configured" stays visible in the
/// tool list instead of becoming a runtime failure the model has to discover.
#[derive(Default)]
pub struct Options {
    pub limits: Limits,
    /// Network client. Without it, `web_fetch` and `web_search` are absent.
    pub net: Option<Arc<hearth_net::Client>>,
    /// Search endpoint and key. Both must be present for `web_search`.
    pub search: Option<SearchConfig>,
    /// Where `present` writes its manifest.
    pub data_dir: PathBuf,
    /// Process runner and sandbox for tools that shell out (`shell`, `worktree`).
    pub runner: Option<Arc<dyn Runner + Send + Sync>>,
    pub sandbox: Option<Arc<dyn Sandbox>>,
    /// When set, `shell` sends commands to this SSH host instead of starting
    /// them locally. File tools are unaffected: they still use the local
    /// workspace.
    pub remote: Option<RemoteShell>,
    /// When set, `fs_read`, `fs_write`, `fs_edit`, `fs_glob`, `fs_grep`,
    /// `read_image`, `environment`, `present` and `worktree` operate on this
    /// SSH host's workspace. `present` records a remote path in the local
    /// manifest the interface watches; `worktree` runs remote git and leaves the
    /// checkout for `shell` because `fs_*` cannot re-root. The local variants are
    /// not registered in that mode. `browser_check` is also remote when
    /// [`Options::remote_browser`] says the host has Node 22 and a browser;
    /// otherwise it is absent rather than silently local. `shell` remains the
    /// remote escape hatch.
    pub remote_fs: Option<RemoteShell>,
    /// When set, `browser_check` runs on this SSH host instead of this machine.
    /// Only meaningful together with `remote_fs`; the CLI probes the host before
    /// setting it, so a host without Node 22 and a browser simply has no tool.
    pub remote_browser: bool,
    /// Whether this turn belongs to an open goal. `goal_end` exists only then:
    /// a tool whose only effect is to be read by the loop that opened the round
    /// has nothing to say in a turn nobody is looping over, and offering it
    /// would let the model believe a sentence it wrote stopped something.
    pub goal: bool,
    /// Headless browser verification is available: the command found Node 22
    /// and a Chromium browser. Detection lives in [`BrowserCheck::available`]
    /// so the tool list says the truth instead of advertising a tool that can
    /// only fail.
    pub browser: bool,
    /// Somewhere a human can be reached. Without it ask_user is not registered:
    /// a question nobody can answer must be a missing tool, not a failing one.
    pub asker: Option<Arc<dyn Asker>>,
}

impl Options {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }
}

/// Construct the builtin set for these options.
pub fn all(options: &Options) -> Vec<Arc<dyn Tool>> {
    let limits = options.limits;
    // The shell tool starts child processes, so it is the tool a sandbox mode is
    // about. Handing it the enforcer here is what makes `--sandbox` describe the
    // kernel rather than the policy layer: without it the mode only decided which
    // calls were asked about, and an approved command ran unrestricted.
    let mut shell = ShellTool::new(limits);
    if let Some(sandbox) = &options.sandbox {
        shell = shell.with_sandbox(Arc::clone(sandbox));
    }
    if let Some(remote) = &options.remote {
        shell = shell.with_remote(remote.clone());
    }
    let mut tools: Vec<Arc<dyn Tool>> = if let Some(remote) = &options.remote_fs {
        let fs = RemoteFs::new(remote.clone());
        let mut remote_tools: Vec<Arc<dyn Tool>> = vec![
            Arc::new(RemoteFsRead::new(fs.clone())),
            Arc::new(RemoteFsWrite::new(fs.clone())),
            Arc::new(RemoteFsEdit::new(fs.clone())),
            Arc::new(RemoteFsGlob::new(fs.clone())),
            Arc::new(RemoteFsGrep::new(fs.clone())),
            Arc::new(RemoteFsReadImage::new(fs.clone())),
            Arc::new(RemoteEnvironmentTool::new(fs.clone())),
            Arc::new(RemotePresentTool::new(
                limits,
                options.data_dir.clone(),
                fs.clone(),
            )),
            Arc::new(RemoteWorktreeTool::new(limits, fs.clone())),
            Arc::new(shell),
            Arc::new(TodoWriteTool::new(limits)),
        ];
        if options.remote_browser {
            remote_tools.push(Arc::new(RemoteBrowserCheck::new(fs)));
        }
        remote_tools
    } else {
        vec![
            Arc::new(FsRead),
            Arc::new(FsWrite),
            Arc::new(FsEdit),
            Arc::new(FsGlob),
            Arc::new(FsGrep),
            Arc::new(ReadImageTool),
            Arc::new(shell),
            Arc::new(TodoWriteTool::new(limits)),
            Arc::new(EnvironmentTool),
        ]
    };

    // Only where a person is reachable. See `Options::asker`.
    if let Some(asker) = &options.asker {
        tools.push(Arc::new(AskUserTool::new(Arc::clone(asker))));
    }

    // Only while a loop is open. See `Options::goal`.
    if options.goal {
        tools.push(Arc::new(GoalEndTool::new(limits)));
    }

    if let Some(client) = &options.net {
        tools.push(Arc::new(WebFetchTool::new(limits, Arc::clone(client))));
        if let Some(search) = &options.search {
            tools.push(Arc::new(WebSearchTool::new(
                limits,
                Arc::clone(client),
                search.clone(),
            )));
        }
    }

    // Registered unconditionally in local mode: with no data directory the
    // tool falls back to `<workspace>/.hearth/presented.jsonl` and says so.
    // Remote mode omits it because its paths are local and the file tools
    // deliberately never write a local path.
    if options.remote_fs.is_none() {
        tools.push(Arc::new(PresentTool::new(limits, options.data_dir.clone())));
    }

    // A platform capability, not a turn capability: it depends on a browser and
    // a Node 22 runtime on this machine, and the prompt is its confinement
    // because it does not run inside the shell sandbox. It writes a local PNG,
    // so remote mode leaves it out.
    if options.browser && options.remote_fs.is_none() {
        tools.push(Arc::new(BrowserCheck::new()));
    }

    if options.remote_fs.is_none() {
        let mut worktree = WorktreeTool::new(limits);
        if let Some(runner) = &options.runner {
            worktree = worktree.with_runner(Arc::clone(runner));
        }
        if let Some(sandbox) = &options.sandbox {
            worktree = worktree.with_sandbox(Arc::clone(sandbox));
        }
        tools.push(Arc::new(worktree));
    }

    tools
}

/// The names in the tool list, sorted, for tests and documentation.
pub fn names(options: &Options) -> Vec<String> {
    all(options)
        .iter()
        .map(|tool| tool.spec().name)
        .collect::<Vec<_>>()
        .tap_sorted()
}

trait Sorted {
    fn tap_sorted(self) -> Self;
}

impl Sorted for Vec<String> {
    fn tap_sorted(mut self) -> Self {
        self.sort();
        self
    }
}
