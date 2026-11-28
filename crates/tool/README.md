---
dir: crates/tool
layer: L2
role: registry, executor, policy, approvals and the builtin tools
public: [Tool, Call, Result, Limits, DefaultLimits, Registry, Executor, Policy, Rule, Rules, Decision, Approver, ApprovalRequest, AllowAll, Dangerous, builtin, Options, names, WebFetchTool, WebSearchTool, SearchConfig, WorktreeTool, RemoteWorktreeTool, PresentTool, ReadImageTool, GoalEndTool, BrowserCheck, GOAL_META_KEY, MAX_IMAGE_BYTES, ALLOWED_MEDIA_TYPES]
may_import: [hearth-core, hearth-exec, hearth-llm, hearth-net]
must_not:
  - import a crate from a higher layer
  - write event-log or approval events; session owns the log
  - claim behaviour that does not exist yet
gate: cargo run -q -p archcheck --offline
---

## 做什么

工具系统：`Tool` trait、注册表、一个在真正执行之前先落实策略与审批的执行器，以及内建工具。有十一个永远注册（`fs_read`、`fs_write`、`fs_edit`、`fs_glob`、`fs_grep`、`read_image`、`shell`、`todo_write`、`environment`、`worktree`、`present`）；平台工具只在对应能力被配置时才出现——`web_fetch` 需要一个网络客户端，`web_search` 还要再加一个端点，`browser_check` 需要 Node 22 和本机 Edge/Chrome/Chromium，由 `BrowserCheck::available()` 在启动时探测。`browser_check` 用无头浏览器打开一个默认只允许 loopback `http(s)` 或工作区内 `file://` 的页面；显式 `allowRemote:true` 时才接受普通 `http(s)`，最终重定向仍必须是无 userinfo 的 `http(s)`。它核对 selector / 文本 / wait·click·type·press 动作、截一张工作区内的 PNG，并读控制台错误；它在 shell 沙箱之外启动浏览器，所以受限模式下策略是 `ask`。`goal_end` 只在设置了 `Options.goal` 时注册，因为它的唯一读者就是开启这一轮的那个循环。`environment` 只读 `.hearth/environment.json`，把 setup / maintenance / verify 命令作为声明交给模型；它自己不执行任何一条命令，执行仍走 `shell` 和沙箱。`shell` 可以带 `escalate:true` 请求一次无沙箱执行；策略把它变成一次 `ask`，执行器只在操作者同意后给这一次 `Call` 盖上内部证明（`approved_escalation`，不参与反序列化），没有证明的工具调用不会启动进程。`Options.remote` 被设置时，`shell` 把同一条命令交给 OpenSSH（`BatchMode=yes`、`StrictHostKeyChecking=yes`，目标与工作区由 `RemoteShell` 校验），在远端 `cd <workspace> && /bin/sh -lc <command>` 执行；结果 meta 记 `sandbox:"ssh"`、`remoteTarget`、`remoteWorkspace`，`escalate` 在远端模式下被拒绝。默认远端账户是边界；`--ssh-sandbox` 是显式 bubblewrap opt-in，探测失败即拒绝执行。`Options.remote_fs` 被设置时，五个 `fs_*` 工具换成 `RemoteFsRead`/`RemoteFsWrite`/`RemoteFsEdit`/`RemoteFsGlob`/`RemoteFsGrep`，直接操作同一 SSH 工作区；`read_image` 换成远端实现（8 MiB 上限、返回 image part），`environment` 读远端 `.hearth/environment.json`，`present` 校验远端常规文件后把 `host:/workspace/...` 路径与 `remote` 元数据追加到本地 `presented.jsonl`，`worktree` 用远端 `git` 做 create/list/remove，`browser_check` 在远端 Node 22 + Chromium 探测通过时注册为第十二个工具（helper 与截图留在远端）。本地同名工具不注册。远端 `worktree` 的 checkout 不改变 `fs_*` 的活动根，模型要用 `shell` `cd` 进它。同一个 `RemoteFs` 还实现 `list`/`read`/`write_atomic`/`git`/`sha256`/`search_substring`，供 `hearth web --ssh-fs` 的 `WorkspaceBackend` 使用，所以浏览器文件面不是第二套 SSH 代码。远端图像的历史钩子用同一个 `RemoteFs` 按相对路径重读，因此下一轮不会从本地工作区找图。远端脚本用 `realpath` 检查 workspace 边界，写路径逐段创建父目录；默认远端账户是边界，`--ssh-sandbox` 是显式 bubblewrap opt-in，探测失败即拒绝。`fs_*` 与本地 `read_image` 也在 `workspace-write` 下用同一个证明打开一次工作区外路径；`full-access` 下执行器在策略允许后直接给这六种路径工具无界证明，和 `shell` 一样不再保留第二道 containment。本地 `read_image` 获批后会留下绝对 `imagePath` 与 `outsideWorkspace` 标记，供下一轮重读；远端 `read_image` 不接受 `escalate`，记录相对 `imagePath`。执行器从不写事件；循环从 `Call` 和 `Result` 值里记录这次调用与结果。`Result.parts` 是唯一不进日志的字段：在每一种线格式上，工具结果都是一条文本消息，所以产出像素的工具（`read_image`）把像素放在这里返回，由循环把它们作为后续的 user 消息转发出去。

## 公开面

`Tool`、`Call`、`Result`、`Limits`、`DefaultLimits`、`Registry`、`Executor`、`ExecutorOptions`、`Policy`、`PolicyFunc`、`Rule`、`Rules`、`Decision`、`Approver`、`ApprovalRequest`、`AllowAll`、`RemoteShell`、`RemoteSandbox`、路径助手、截断助手、`Dangerous`，以及 `builtin` 模块的 `all(&Options)`、`names(&Options)`、`Options`、`BrowserCheck`/`RemoteBrowserCheck` 等平台工具和 `SearchConfig`。

## 依赖与边界

不要让执行器自己决定策略。策略是数据（`Rule`），由调用方合并进来；一个把 shell 硬编码成 `ask` 的执行器，离开 shell 就没法测试。shell 与 worktree 命令只用 `hearth-exec`。文件系统路径一律在调用方给出的 workspace 下解析，绝不从进程 CWD 推断。

网络访问是 `hearth-net` 的职责，不是本 crate 的：一个自己伸手够网的工具，等于第二套 TLS 栈，还自带一套关于信任根、deadline 和重定向的看法。需要网络的工具接收一个 `Arc<hearth_net::Client>`，调用方没有它时这个工具就不注册，于是「没有网络」在工具列表里就能看见，而不是一次一次调用地失败。

## 不要做

- 不要导入 `hearth-session`、`hearth-agent`、`hearth-server` 或任何更高层。
- 不要在工具真正允许执行之前先跑它；需要审批时，也要先拿到审批人的同意。
- 不要产出无界输出；每个工具结果都要经过 `truncate`。
- 不要在没有对应能力时注册平台工具。一个总是失败的工具比一个不存在的工具更糟，因为模型会一直去试它。