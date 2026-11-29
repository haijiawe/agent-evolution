---
dir: crates/tool
layer: L2
role: registry, executor, policy, approvals and the builtin tools
public: [Tool, Call, Result, Limits, DefaultLimits, Registry, Executor, Policy, Rule, Rules, Decision, Approver, ApprovalRequest, AllowAll, Dangerous, builtin, Options, names, WebFetchTool, WebSearchTool, SearchConfig, WorktreeTool, RemoteWorktreeTool, PresentTool, ReadImageTool, GoalEndTool, BrowserCheck, BrowserSessionTool, CheckpointTool, RepoMapTool, LspTool, PtyTool, LspServer, GOAL_META_KEY, MAX_IMAGE_BYTES, ALLOWED_MEDIA_TYPES]
may_import: [hearth-core, hearth-exec, hearth-llm, hearth-net]
must_not:
  - import a crate from a higher layer
  - write event-log or approval events; session owns the log
  - claim behaviour that does not exist yet
gate: cargo run -q -p archcheck --offline
---

## 做什么

工具系统：`Tool` trait、注册表、一个在真正执行之前先落实策略与审批的执行器，以及内建工具。有十四个在本地永远注册（`fs_read`、`fs_write`、`fs_edit`、`fs_apply_patch`、`fs_glob`、`fs_grep`、`read_image`、`shell`、`todo_write`、`environment`、`worktree`、`present`、`checkpoint`、`repo_map`）；`session_trace` 在有会话日志时注册，`goal_end` 在目标循环里注册；平台工具只在对应能力被配置时才出现——`web_fetch` 需要一个网络客户端，`web_search` 还要再加一个端点，`browser_check` 需要 Node 22 和本机 Edge/Chrome/Chromium，由 `BrowserCheck::available()` 在启动时探测；`lsp` 需要操作者配置 `lsp.servers`，`pty` 只在 Windows `full-access` 注册。`browser_session` 是同一 helper 的 `--serve` 模式：一个进程最多一个持久页面，动作 `start`/`navigate`/`snapshot`/`click`/`type`/`press`/`screenshot`/`status`/`close`，URL 与截图路径规则相同，进程重启即失。`browser_check` 用无头浏览器打开一个默认只允许 loopback `http(s)` 或工作区内 `file://` 的页面；显式 `allowRemote:true` 时才接受普通 `http(s)`，最终重定向仍必须是无 userinfo 的 `http(s)`。它核对 selector / 文本 / wait·click·type·press 动作、截一张工作区内的 PNG，并读控制台错误；它在 shell 沙箱之外启动浏览器，所以受限模式下策略是 `ask`。`goal_end` 只在设置了 `Options.goal` 时注册，因为它的唯一读者就是开启这一轮的那个循环。`environment` 只读 `.hearth/environment.json`，把 setup / maintenance / verify 命令作为声明交给模型；它自己不执行任何一条命令，执行仍走 `shell` 和沙箱。`shell` 可以带 `escalate:true` 请求一次无沙箱执行；策略把它变成一次 `ask`，执行器只在操作者同意后给这一次 `Call` 盖上内部证明（`approved_escalation`，不参与反序列化），没有证明的工具调用不会启动进程。`Options.remote` 被设置时，`shell` 把同一条命令交给 OpenSSH（`BatchMode=yes`、`StrictHostKeyChecking=yes`，目标与工作区由 `RemoteShell` 校验），在远端 `cd <workspace> && /bin/sh -lc <command>` 执行；结果 meta 记 `sandbox:"ssh"`、`remoteTarget`、`remoteWorkspace`，`escalate` 在远端模式下被拒绝。默认远端账户是边界；`--ssh-sandbox` 是显式 bubblewrap opt-in，探测失败即拒绝执行。`Options.remote_fs` 被设置时，五个 `fs_*` 工具换成 `RemoteFsRead`/`RemoteFsWrite`/`RemoteFsEdit`/`RemoteFsGlob`/`RemoteFsGrep`，直接操作同一 SSH 工作区；`read_image` 换成远端实现（8 MiB 上限、返回 image part），`environment` 读远端 `.hearth/environment.json`，`present` 校验远端常规文件后把 `host:/workspace/...` 路径与 `remote` 元数据追加到本地 `presented.jsonl`，`worktree` 用远端 `git` 做 create/list/remove，`browser_check` 在远端 Node 22 + Chromium 探测通过时注册为第十二个工具（helper 与截图留在远端）。本地同名工具不注册。远端 `worktree` 的 checkout 不改变 `fs_*` 的活动根，模型要用 `shell` `cd` 进它。同一个 `RemoteFs` 还实现 `list`/`read`/`write_atomic`/`git`/`sha256`/`search_substring`，供 `hearth web --ssh-fs` 的 `WorkspaceBackend` 使用，所以浏览器文件面不是第二套 SSH 代码。远端图像的历史钩子用同一个 `RemoteFs` 按相对路径重读，因此下一轮不会从本地工作区找图。远端脚本用 `realpath` 检查 workspace 边界，写路径逐段创建父目录；默认远端账户是边界，`--ssh-sandbox` 是显式 bubblewrap opt-in，探测失败即拒绝。`fs_*` 与本地 `read_image` 也在 `workspace-write` 下用同一个证明打开一次工作区外路径；`full-access` 下执行器在策略允许后直接给这六种路径工具无界证明，和 `shell` 一样不再保留第二道 containment。本地 `read_image` 获批后会留下绝对 `imagePath` 与 `outsideWorkspace` 标记，供下一轮重读；远端 `read_image` 不接受 `escalate`，记录相对 `imagePath`。执行器从不写事件；循环从 `Call` 和 `Result` 值里记录这次调用与结果。`Result.parts` 是唯一不进日志的字段：在每一种线格式上，工具结果都是一条文本消息，所以产出像素的工具（`read_image`）把像素放在这里返回，由循环把它们作为后续的 user 消息转发出去。

`fs_apply_patch` 接受 `*** Begin Patch` / `*** Add File` / `*** Update File` / `*** Delete File` / `*** End Patch` 的 Codex 风格补丁，把整份补丁和每个 hunk 先在内存里试应用；路径越界、文件缺失、非 UTF-8 或 hunk 不匹配都会在写盘前拒绝整份补丁。写盘阶段按文件顺序执行，跨文件不是事务：中途 I/O 失败会返回 `partial` 和已经写过的路径，不冒充原子。它没有单一路径参数，因此策略按模式放行或拒绝整件工具，路径 containment 由工具自己执行；远端 `--ssh-fs` 不注册它，远端多文件修改仍走 `RemoteFsEdit` 逐次编辑。

`job` 只在 `Options.sandbox` 存在且不是 `--ssh-fs` 时注册：后台命令必须和 `shell` 一样先过同一个 enforcer，不能成为绕过沙箱的第二条路。它用 `start` / `list` / `status` / `output` / `kill` 五个动作管理一张进程内作业表；每个作业是独立线程里的 `Pipe::run_with_cancel_capture`，stdout 与 stderr 合流写进 `<workspace>/.hearth/jobs/<id>.log`，超过 8 MiB 截断并标记，`output` 按字节偏移分页。作业表不写事件日志，也不会在 `hearth` 重启后恢复：`status` 对未知 id 直接说“本进程没有这个作业，重启不会保留”，`kill` 只发出取消请求，由 runner 在下一个轮询点杀进程树，不在发出请求时声称已经死掉。最多同时跟踪 64 个作业；`parallel_safe` 为 false，因为启动顺序和日志起点需要可解释。

`session_trace` 只在 `Options.session_log` 被设置时注册，读的就是这一份 append-only 日志，没有路径参数。它按序号、事件类型和轮次过滤，未知事件类型作为 `known:false` 的数据返回，未知版本则拒绝整份读取而不是解释一半；它从不改写日志。默认返回 30 条、最多 200 条，输出仍受 `Limits` 截断。

`checkpoint` 在 `.hearth/checkpoints/<id>/` 写 `manifest.json` 与按索引命名的 blob，动作是 `create`/`list`/`restore`/`discard`。`fs_write`、`fs_edit`、`fs_apply_patch` 在写盘前调用 `before_write`；快照失败就不写。最多 64 个文件、单文件 32 MiB、合计 128 MiB、保留 64 份；恢复逐文件写，中途失败返回 `checkpoint_partial`，且恢复前不再自动快照，所以 restore 本身是破坏性动作。已批准的工作区外写不快照，meta 写 `checkpointSkipped: "outside_workspace"`，因为快照只表示工作区相对路径。

`repo_map` 是只读启发式结构图：按源码扩展名扫描，跳过 `.git`/`target`/`node_modules`/`bin`/`.hearth`/`dist`/`build`/`.cache`/`vendor`，跳过二进制与超过 1 MiB 的单文件；用 regex 抽定义，按引用计数与 `focus` 邻近度排序。`maxFiles` 只限制展示，不提前停止扫描；扫描总预算 64 MiB / 20 秒，输出在 `Limits` 之外再有 16 KiB 默认上限。策略在三种模式都 `allow`，声明 20 秒 deadline，`parallel_safe=true`。

`lsp` 的客户端在 `src/lsp/{protocol,client}.rs`：Content-Length 帧、initialize/initialized、同步请求、超时与 server 请求应答；`LspManager` 最多 4 个客户端、10 分钟空闲回收。`builtin/lsp.rs` 提供 `symbols`/`definition`/`references`/`hover`/`diagnostics`，位置是 1-based 行与 UTF-16 列。语言服务器只来自 `Options.lsp`（CLI 从 `lsp.servers` 的可用项构造），`read-only`/`workspace-write` 为 `ask`，`full-access` 为 `allow`；`diagnostics` 只走 pull，不支持就返回 `lsp_unsupported`。stderr 当前丢弃，不进日志。

`pty` 只在 `Options.pty`（CLI 仅在 Windows `full-access` 设置）注册，`hearth-exec` 的 ConPTY 会话提供 `start`/`write`/`resize`/`kill`/`status`。工具层维护最多 4 个进程内会话，输出写到 `<workspace>/.hearth/pty/<id>.log`，8 MiB 封顶并按字节偏移分页；`parallel_safe=false`、无 deadline。Unix 上 `PtySession::start` 返回 typed unsupported。Windows enforcer 无法装进 pseudoconsole 的 `CreateProcessW`，所以受限模式不注册它，策略里还显式 `deny`，避免手写包把它放回来。

## 公开面

`Tool`、`Call`、`Result`、`Limits`、`DefaultLimits`、`Registry`、`Executor`、`ExecutorOptions`、`Policy`、`PolicyFunc`、`Rule`、`Rules`、`Decision`、`Approver`、`ApprovalRequest`、`AllowAll`、`RemoteShell`、`RemoteSandbox`、路径助手、截断助手、`Dangerous`，以及 `builtin` 模块的 `all(&Options)`、`names(&Options)`、`Options`、`FsApplyPatch`、`SessionTrace`、`BrowserCheck`/`RemoteBrowserCheck` 等平台工具和 `SearchConfig`。

## 依赖与边界

不要让执行器自己决定策略。策略是数据（`Rule`），由调用方合并进来；一个把 shell 硬编码成 `ask` 的执行器，离开 shell 就没法测试。shell 与 worktree 命令只用 `hearth-exec`。文件系统路径一律在调用方给出的 workspace 下解析，绝不从进程 CWD 推断。

网络访问是 `hearth-net` 的职责，不是本 crate 的：一个自己伸手够网的工具，等于第二套 TLS 栈，还自带一套关于信任根、deadline 和重定向的看法。需要网络的工具接收一个 `Arc<hearth_net::Client>`，调用方没有它时这个工具就不注册，于是「没有网络」在工具列表里就能看见，而不是一次一次调用地失败。

## 不要做

- 不要导入 `hearth-session`、`hearth-agent`、`hearth-server` 或任何更高层。
- 不要在工具真正允许执行之前先跑它；需要审批时，也要先拿到审批人的同意。
- 不要产出无界输出；每个工具结果都要经过 `truncate`。
- 不要在没有对应能力时注册平台工具。一个总是失败的工具比一个不存在的工具更糟，因为模型会一直去试它。