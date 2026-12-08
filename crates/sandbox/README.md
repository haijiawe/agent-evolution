---
dir: crates/sandbox
layer: L1
role: containment enforcers for job objects plus write-restricted tokens, Landlock, and sandbox-exec
public: [Mode, Spec, Support, Enforcer, Logger, NoopLogger, UnavailableError, new, available, windows_acl_available, appcontainer_available, prune_appcontainer_profiles, maybe_exec_helper, mode_from_str]
may_import: [agent-evolution-core]
must_not: [agent-evolution-exec, agent-evolution-session, agent-evolution-llm, agent-evolution-tool, agent-evolution-protocol, agent-evolution-server, agent-evolution-cli]
gate: make arch
---

# agent-evolution-sandbox

## 做什么

`agent-evolution-sandbox` 决定“这台机器能限制什么”，并安装对应的执行器。它有三种模式：
`read-only`、`workspace-write`、`full-access`。`full-access` 是一个明确声明的
空操作（`enforced=false`）；其余模式必须真的执行，做不到就拒绝，绝不静默降级。

能力矩阵按平台实现：Windows 是两层环——Job Object 管进程树、进程/作业内存和进程数，
写受限令牌（`WRITE_RESTRICTED`）管写权限：只有 workspace 和每次运行私有的临时目录
能写，读、网络和进程可见性不限制，`Support` 必须如实这样说；Linux 用 Landlock
（必要时把 harness 自己 re-exec 成限制器）；macOS 用 `sandbox-exec` 的 Seatbelt
profile。没有实现的平台一律拒绝非 full-access。

Windows 的后端照 DSH（DeepSeek Harness）的 `windows-acl` 实现：用
`CreateRestrictedToken(WRITE_RESTRICTED | DISABLE_MAX_PRIVILEGE)` 把
logon SID、`Everyone`、workspace SID（以及 workspace-write 时的 temp SID）放进
restricting list，再把令牌降到 Low integrity；授权是在目录 DACL 上加一条 capability
SID 的写 ACE、一条 `Everyone` 的 `FILE_DELETE_CHILD` deny ACE，再加一条 Low
no-write-up 标签，最后用 `CreateProcessAsUserW` 启动子进程。关键取舍和 DSH 一致：
**这不是完整的文件系统/网络安全边界**，只限制写；需要真隔离时应使用容器、microVM
或远程执行器，而不是把本地令牌说成“沙箱”。

## 目录

`src/lib.rs` 保留 `Mode`/`Spec`/`Support`/`Enforcer` 这些公开面和 fail-closed 装配；实现按“平台执行器、策略解析”分目录。

| 目录 | 负责什么 |
| --- | --- |
| `src/platform/` | Windows Job Object + write-restricted token、Linux Landlock、macOS Seatbelt、no-op 和不支持平台 |
| `src/policy/` | 把配置里的模式与路径解析成一个可安装的 `Spec` |

平台文件用 `cfg(target_os)` 选一个；不要在 `lib.rs` 之外按平台写 `match`，也不要把某个平台的细节泄漏到公开面。

## 公开面

- `Mode`：`ReadOnly` / `WorkspaceWrite` / `FullAccess`；`as_str()` 返回配置拼写
  `"read-only"` / `"workspace-write"` / `"full-access"`；`mode_from_str()` 只认
  这三个拼写。
- `Spec { mode, workspace, allow_net, extra_write, extra_read, wrapper }`：workspace 必须是绝对
  路径、存在且是目录；文件系统根被拒绝（那等于 full-access）。`allow_net` 缺省为
  `false`，唯一来源是配置里的 `sandboxAccess.network`。在 Linux/macOS 上它是真的
  开关；**Windows 的受限令牌不限制网络**，所以这个字段在 Windows 上被忽略，
  `Support.network` 固定为 `false`。`wrapper` 是“`main` 第一句调用
  `maybe_exec_helper` 的可执行文件”，默认 `None` 表示本进程（`agent-evolution`
  自己）；把本 crate 当库嵌进别的宿主才需要设置它。
  `extra_read` 是“workspace 之外仍可读”的路径；Linux 的 Landlock 策略只管写、
  macOS 的 profile 已经 `allow file-read*`，Windows 的写受限令牌不限制读，所以这三个
  平台上它都是空操作。不存在的读路径会被跳过而不是拒绝：这份清单描述的是“这台机器
  通常有什么”，机器上没有 `~/.npmrc` 不该变成沙箱拒绝启动。
  `extra_write` 是额外的可写根。Windows 上每一条都会被授予 workspace SID；如果其中
  包含 `%TEMP%`，实现不会去改写共享的 `%TEMP%` 根，而是把子进程的 `TEMP`/`TMP`
  指向一个每次运行私有的 scratch 目录（`%LOCALAPPDATA%\agent-evolution-scratch\...`），
  只授权这个目录。`%TEMP%` 在本机带有数百条从 AppContainer profile 继承来的
  `S-1-15-2-*` ACE，Low 令牌即使拿到 `Everyone: FullControl` 也写不进去；这是它被
  排除在默认 scratch 根之外的原因。
  Windows 上工作区必须让当前用户拥有显式 `FullControl`：owner 的隐式权限只有
  `READ_CONTROL`/`WRITE_DAC`，不足以写 mandatory label（SACL）。`grant_write` 会在
  缺这条 ACE 时先补一条当前用户的全继承 `FILE_ALL_ACCESS`，同一次 DACL 调用里也带上
  capability 与 `Everyone` 的 `FILE_DELETE_CHILD` deny；DACL 会传播到已有子对象。
  Windows 不会在第二次 `SetNamedSecurityInfoW` 里把 Low 标签传播给已有子对象，所以
  首次授权还会用 `TreeSetNamedSecurityInfoW` 对整棵树做一次标签传播；完成后在
  `%LOCALAPPDATA%\agent-evolution-sandbox-labels` 写一个带根目录创建时间的 sidecar，
  后续启动不再遍历整棵树。目录被删除重建时创建时间变化，sidecar 自动失效。
  旧 AppContainer 后端留在工作区里的 `S-1-15-2-*` 包 SID ACE 会让 Low 令牌即使拿到
  `FullControl` 也读不了文件；`grant_write` 会在授权前检测根目录 DACL 里的这种 SID，
  直接以 `Refused` 拒绝并给出清理命令，而不是让子进程报一个没有上下文的
  `Access is denied`。迁移旧工作区时先清掉这些外来 ACE（见下方「不要做」）。
- `Support { filesystem, network, process_tree, enforced, detail }`：`detail` 必须
  说清楚缺什么。`available()` 报告能力但从不声称 `enforced`；
  `windows_acl_available()` 用无副作用的创建/关闭受限令牌探测“这台 Windows 能不能
  用这个后端”；`appcontainer_available()` 只保留给历史 profile 清理探测，运行时不再
  使用 AppContainer。
- `Enforcer`：`name()`、`support()`、`apply(&mut std::process::Command)`、
  `close()`，以及可选的 `abort_apply()` / `after_start(pid)`（Windows 的挂起
  启动与 adopt 需要后两者）。
- `new(spec, logger) -> Result<Box<dyn Enforcer>>`：唯一安装入口。失败语义：
  非法 spec → `ErrorKind::Invalid`；本机不支持或安装后无法执行 → `ErrorKind::Refused`；
  enforcer 已关闭 → `ErrorKind::Conflict`。
- `maybe_exec_helper()`：wrapper 子进程入口（Linux Landlock、Windows 写受限令牌），
  `main` 必须最先调用；其他平台为空操作。
- `prune_appcontainer_profiles() -> Result<PruneReport>`（Windows，历史维护）：删掉本
  工具早期版本在该用户下创建的 `agent-evolution.sandbox.*` 包身份，返回
  `{found, removed, failed, stopped_early}`。新后端不再创建 profile；这个入口只用于
  清掉旧版本留下的目录。profile 服务没有枚举 API，所以索引就是
  `%LOCALAPPDATA%\Packages` 里的目录名。服务会成段时间拒绝新名字，删除撞的是同一个
  限流，所以它只给第一个名字完整重试预算作探针，失败且一个都没删成就置
  `stopped_early` 并停手。

## 依赖与边界

只依赖 `agent-evolution-core` 和标准库；wrapper payload 用 workspace 的 serde/serde_json。
不得依赖 `agent-evolution-exec`：`apply` 接收的是 `std::process::Command`，由 exec 调用。
不得知道会话、LLM、工具或 HTTP。本 crate 只负责“安装限制”，进程树的日常终止
仍然由 `agent-evolution-exec` 负责；Windows 的 job object 与写受限令牌是额外两层限制。

## 不要做

- 不要在 `filesystem=false` 时声称文件系统被限制；`workspace-write` 的部分执行
  必须如实报告缺哪一维。
- 不要在无法执行时静默放行；拒绝比“看起来安全”的假象好。
- 不要在非 Linux 平台依赖 Landlock 代码，也不要在非 Windows 平台依赖 kernel32。
- 不要用 `windows-sys` 等新依赖；FFI 绑定必须手写在 `extern "system"` 块内并带
  安全性注释。
- 不要在 `wrap_command` 里 `env_clear()`，也不要指望 `creation_flags` 能读回来：
  前者让 wrapper 失去 `SystemRoot`（子进程报 203），后者没有 getter，所以
  `CREATE_SUSPENDED` 必须在包装完成之后再设。
- 不要在 Windows 上声称网络或读取被限制。`WRITE_RESTRICTED` 只做写交集；读、socket、
  进程枚举都照常。需要这些边界时换容器/microVM/远端执行器，并把 `Support` 改成
  对应的 true。
- 不要把 Windows 的临时目录固定到 `%TEMP%`。`%TEMP%` 下从 AppContainer profile 继承
  的 `S-1-15-2-*` ACE 会让 Low 受限令牌写失败；私有 scratch 放在
  `%LOCALAPPDATA%` 下，并在启动子进程前改写 `TEMP`/`TMP`。
- 不要把工作区里旧 AppContainer 留下的 `S-1-15-2-*` ACE 当成普通 ACL。它们会让
  Low 令牌读/写都失败；迁移旧工作区前，先用
  `icacls <workspace> /remove:g *S-1-15-2-<package> /T /C` 清掉，再让新后端授权。
- 不要在设置 mandatory label 前假定 owner 有写 SACL 的权限。先确认/补上当前用户的
  显式 `FullControl`，否则 `SetNamedSecurityInfoW` 返回 `ERROR_ACCESS_DENIED`。
- 不要把 macOS 说成 `unverified on this host`：`sandbox macos-latest` job 每次 push
  都在真实内核上跑 `crates/sandbox/tests/macos.rs` 的五个用例（模式矩阵、workspace
  内外写、read-only、`extra_write`、网络两向）。也不要走向另一个极端说"所有 macOS
  版本都验证过"——CI 只覆盖 `macos-latest` 的 Apple Silicon 主机。
- 不要把 `ERROR_ACCESS_DENIED` 一律当权限问题去改 ACL。进程的强制完整性级别取
  “父进程级别”和“自身镜像标签”中较低的那个：镜像放在打了 `Low` 标签的目录里
  （浏览器解压的下载常见），进程就以 Low 运行，而 Low 进程**写不了 `%LOCALAPPDATA%`**，
  profile 服务因此每次拒绝，连读 Medium 对象的 DACL 都会拒。本机栽过：项目树带
  `Low` 标签，于是 `bin\agent-evolution.exe` 全部失败而 `%TEMP%` 下的同一份二进制正常，还
  被误诊成“中文路径”。`integrity_rid()` 现在把这种情况写进拒绝文案并给出
  `icacls <dir> /setintegritylevel (OI)(CI)M /T /C`；`available()` 在这种进程里
  直接返回 false，不让严格模式声称它做不到的遏制。
