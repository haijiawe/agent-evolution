# hearth 说明书

> 这份文档回答两件事：**这个项目是什么**，以及**它的 agent 能做什么**。
> 它不是决策记录（`docs/08`–`docs/16`），也不是交接（[13-handover.md](13-handover.md)）；
> 它是一份面向使用者的导览。当这份文档和代码、契约、实测不一致时，以那三者为事实来源，
> 并把不一致当成这份文档的 bug。

## 1. 一句话

`hearth` 是一个本地编程 Agent 宿主：一个可执行文件、一条只追加的事件日志、一个只监听
loopback 的 HTTP/WebSocket 服务，以及一层可选的图形外壳。工具跑在沙箱里，每个动作先过策略、
需要时过审批；会话可以中断、恢复、分叉、压缩、导入和检索，也可以派生子代理。

| 事实 | 取值（2026-11-23 本机实测） |
| --- | --- |
| 语言与工具链 | Rust，MSVC，最低 rustc 1.89，离线构建 |
| 产品 crate | 25 个（分层见第 8 节），另有 2 个门禁 crate |
| 版本 | `hearth --version` → `hearth 0.0.0-dev ... windows/amd64 rustc 1.96.0` |
| 跟踪文件 / 提交 | 862 个文件、128 个提交 |
| 出身 | Go 树 `forge-go` 的 Rust 重写；Go 树于 2026-11-17 删除，行为判据冻结在 `tests/` 与 `docs/contracts/` |

## 2. 五分钟上手

### 2.1 构建

```powershell
cargo build --release -p hearth-cli --offline
```

- `bin/hearth.exe` **不是** cargo 产物，是手工重建的发布件（内嵌 `web/dist`），见 [bin/README.md](../bin/README.md)。
- 重新出一次发布件：

  ```powershell
  cd web; npx vite build; cd ..
  cargo build --release -p hearth-cli --offline
  Copy-Item target\release\hearth.exe bin\hearth.exe
  ```

  完成后核对两个文件的 SHA-256 一致，再拿它做任何真机验证。
- 三条硬约束（都是实测出来的，见 [../README.md](../README.md) 的「工具链约束」）：
  构建路径必须全 ASCII；只能用 MSVC；必须 `--offline`（crates 来自 rsproxy 镜像）。

### 2.2 检查环境

```powershell
hearth doctor
```

11 项检查，每项给 `OK` / `WARN` / `SKIP` 和一句解释。**`SKIP` 不是 `OK`**：它说的是
「这项没验」，不是「这项没问题」。

| 检查 | 回答什么 |
| --- | --- |
| config | 用的是默认配置还是某个 `config.json` |
| data dir | 数据目录在哪、可写不可写 |
| workspace | 当前工作区路径、是不是 git 仓库 |
| git | 找到的 git 可执行文件 |
| sandbox | 这台机器上的遏制由什么提供（Windows 是 job object + AppContainer） |
| disk | 数据目录所在卷的剩余空间 |
| model | 有没有配置模型（没配会 `SKIP`，并且 `hearth web` 会因此拒绝启动） |
| mcp | 配了哪些 MCP 服务器 |
| proxy | 有没有走代理（会影响 `web_fetch` 的观感） |
| pty | shell 走管道还是 pty（当前是管道：交互式程序不会渲染） |
| office | docx/xlsx/pptx/转换各自可用不可用 |

### 2.3 跑一轮

```powershell
hearth "解释一下工作区里策略默认拒绝的那条规则"
```

`hearth "<prompt>"` 是 `hearth chat` 的简写。常用旗标：

| 旗标 | 作用 |
| --- | --- |
| `--model <name>` | 指定模型（否则用配置里的 `model`） |
| `--session <id>` / `--resume <id>` / `--fork <id>` | 新开 / 继续 / 在最后一个完成回合处分叉 |
| `--workbench <slug>` | 换能力包（默认 `general`；日志里记下之后以日志为准） |
| `--sandbox <mode>` | `read-only` / `workspace-write` / `full-access` |
| `--approve <mode>` | `never` / `always` / `prompt`（chat 默认 `never`） |
| `--goal <text>` + `--max-rounds <n>` | 持续追一个目标，直到它结束或轮数用尽 |
| `--no-tools` | 不给任何工具 |
| `--json` | 输出一份结构化报告而不是正文 |
| `--no-compact` | 不在 200 事件处压缩日志 |

不带 prompt 时从 stdin 读到 EOF，所以 `echo hi | hearth chat` 可用。
退出码：0 完成、1 错误、2 用法、130 取消。

### 2.4 开界面

```powershell
hearth web --workspace D:\proj --model <name> --sandbox workspace-write --approve web
```

- **必须给 `--model`**，否则进程打印
  `hearth web: no model configured: pass --model <name> or set "model" in config.json` 并退出 1。
- 只监听 loopback（默认 `127.0.0.1:8420`）；启动后打印一个带 token 的 URL，
  打开之后 token 被应用收进内存，地址栏里就看不到了。
- 其它旗标：`--addr`、`--workbench`、`--no-browser`。`--ssh <target> --ssh-workspace <dir>
  --sandbox full-access` 把 `shell` 与终端发到远端；再加 `--ssh-fs` 会把文件树、编辑器保存/
  还原、diff、搜索与终端一起接到同一棵远端树（见 §5）；`--ssh-sandbox` 再加一层远端
  `bubblewrap` 的 workspace-write 约束与远端超时（见 §5）。

### 2.5 配置与数据目录

- home 目录：`$HEARTH_HOME`，没设就是 `~/.hearth`。
- 配置：`<home>/config.json`。顶层键：
  `profile`、`model`、`ca_file`、`data_dir`、`sandbox`、`debug`、`mcp`、`skills`、
  `subagent`、`sandbox_access`、`search`、`plugins`、`experts`、`workbench`、`team`、
  `store`、`endpoint`、`key`。
- `store.fsync`：`turn`（默认）或 `every`。`turn` 把写盘攒成每 64 条一次、并且每轮
  结束必落一次；`every` 每条都落。差别只在**未完成**的一轮遇到蓝屏/掉电时能丢多少，
  进程自己崩了不丢（字节已在页缓存里）。本机实测两者 append 吞吐差约 15 倍
  （[bench.md](bench.md)）。
- 数据目录默认就是 home，典型内容：

  ```
  sessions/<id>.jsonl   会话日志，只追加
  index.db              SQLite 派生索引，删了能重建
  token                 界面用的 bearer token
  plugins/  skills/  experts/  workbenches/   各类扩展的扫描根
  ```

## 3. 数据：事件日志是唯一的真相

三条法则（[../AGENTS.md](../AGENTS.md)）：

1. 关于一个会话的每个事实，都是 `<dataDir>/sessions/<id>.jsonl` 里按顺序追加的一行，永不重写。
2. 未知的事件**类型**是数据（跳过并计数）；未知的**版本**是错误（拒绝这个文件）。
3. 该 fail closed 的地方就 fail closed，并说清你没做什么。

落盘时机是这条法则的一部分：一条记录在被 `write` 之后就在文件里、任何读者都读得到，
但「在设备上」是另一个时刻。出厂策略把落盘攒到一轮结束——所以一轮被报告为完成时它
已经持久，而掉电只能拿走**还没完成**的那一轮（`store.fsync` 可改回每条一落）。

当前构建认识 36 种事件（契约 [contracts/events-v1.md](contracts/events-v1.md)）：

| 用途 | 事件 |
| --- | --- |
| 会话 | `session/start`、`session/end`、`session/archived` |
| 轮与步 | `turn/start`、`turn/end`、`step/start`、`step/end` |
| 消息 | `user/message`、`assistant/message`、`assistant/attempt` |
| 模型调用 | `llm/call`、`request/header`、`request/context` |
| 工具与文件 | `tool/call`、`tool/result`、`file/write`、`file/revert` |
| 审批 | `approval/request`、`approval/decision` |
| 压缩 | `compaction/start`、`compaction/end`、`compaction/summary`、`compaction/summary-error`、`context/compressed` |
| 钩子 | `hook/rewrite` |
| 目标 | `goal/created`、`goal/continued`、`goal/ended` |
| 子代理与收件箱 | `subagent/catalog`、`subagent/descriptor`、`agent/inbox`、`agent/status` |
| 终端 | `terminal/run`、`terminal/end` |
| 工作台 | `workbench/switch` |
| 其它 | `error` |

加一个事件类型要同时改五处（`EventType::ALL`、契约的目录行与 §4 小节、一致性用例、
用例计数、`docs/README.md` 的语料计数），少一处就有一条谎——`crates/core/tests/contract.rs`
会替你核对表格与计数。

`index.db` 是派生数据：删掉什么都不会丢，`hearth index --rebuild` 从日志重新推导。

## 4. agent 的一轮里发生什么

1. **组装上下文**：工作台系统提示词 + 收窄后的工具表 + 日志投影（含压缩块）+ 技能与专家名册 + 目标。
2. **调模型**：`llm/call`，流式回包；请求头与上下文摘要记成 `request/header`、`request/context`。
3. **决断**：写 `assistant/message`。没有工具调用就 `turn/end`；有就走下一步。
4. **过策略**：`crates/tool/src/policy.rs` 是点名制——没被点名的工具会被兜底规则静默拒绝。
   命中危险清单的（`rm`、`del`、`format`、`mkfs`、`shutdown`、`curl`、`bash` 之类）转成待批。
5. **执行**：在沙箱里跑，产生 `tool/call` → `tool/result`；输出受截断限制，超限内容溢写到文件。
6. **回到第 2 步**，直到这一轮没有更多工具调用。

轮次之间可以：

- **取消**（`POST .../cancel`）——打断正在跑的这一轮；
- **转向**（`POST .../steer`）——给下一步排队一条消息，不打断当前步，记 `agent/inbox`；
- **压缩**（默认 200 事件触发）——把旧区间折成带名字、可还原、可搜索的块；
- **分叉**（`hearth session fork`）——在某个 seq 处复制成新会话，默认停在最后一个完成的回合，
  不会带着一个开着的轮次走。

两个改写缝与一个决策缝的设计理由在 [11-adr-agent-hooks.md](11-adr-agent-hooks.md)。

## 5. 能力清单

### 5.1 内置工具

本构建在本地无条件注册的固定十四件（`GET /api/capabilities` 返回这份无条件清单）；`--ssh-fs` 把文件工具换成远端实现，成员另算：

| 工具 | 做什么 |
| --- | --- |
| `fs_read` | 读工作区里的文件；可对一次工作区外读取请求审批 |
| `fs_write` | 写工作区里的文件；可对一次工作区外写入请求审批；写盘前自动快照 |
| `fs_edit` | 按精确匹配替换文件里的一段文字；可对一次工作区外修改请求审批；写盘前自动快照 |
| `fs_apply_patch` | 用 Codex 风格补丁协调地改多个文件；先试应用，全部通过才写盘；路径必须留在工作区；写盘前自动快照 |
| `fs_glob` | 按通配符找文件；可对一次工作区外搜索请求审批 |
| `fs_grep` | 按正则搜索文件内容；可对一次工作区外搜索请求审批 |
| `read_image` | 把一张图片读进对话；可对一次工作区外读取请求审批 |
| `shell` | 在工作区里跑一条命令；可请求一次审批后的无沙箱执行，输出受截断限制 |
| `todo_write` | 维护本轮的任务清单 |
| `environment` | 读 `.hearth/environment.json` 里声明的 setup / maintenance / verify 命令，只读不执行 |
| `present` | 把一个文件交给操作者（登记路径，不改内容） |
| `worktree` | 在 git 里建、列、删工作树 |
| `checkpoint` | 在 `.hearth/checkpoints/` 里建/列/恢复/丢弃工作区快照；文件工具写盘前自动调用，恢复是破坏性动作 |
| `repo_map` | 只读地把工作区的定义与文件排成一张有预算的结构图；启发式，不是编译器索引 |

`checkpoint` 的自动快照最多 64 个文件、单文件 32 MiB、合计 128 MiB，保留最近 64 份；快照外置在
工作区里，但事件日志仍是唯一真相。`fs_write`/`fs_edit` 对“已批准的工作区外写”不快照，结果
`meta.checkpointSkipped` 写 `outside_workspace`，因为快照只存工作区相对路径。`repo_map` 扫描
源码扩展名，跳过 `.git`/`target`/`node_modules` 等目录，按引用计数与 `focus` 排序；`maxFiles`
是展示上限，不是提前停止扫描的文件数上限，扫描本身受 64 MiB / 20 秒预算约束。

`.hearth/environment.json` 是仓库自己的环境声明，不是可执行配置：

```json
{
  "version": 1,
  "setup": ["npm ci"],
  "maintenance": ["npm ci"],
  "verify": {
    "test": ["npm test"],
    "lint": ["npm run lint"],
    "build": ["npm run build"]
  },
  "notes": "Node 22; use npm."
}
```

`version` 必须是 `1`；未知版本会被拒绝，而不是被静默忽略。`environment` 工具只把这些
命令读给模型，执行仍走 `shell`，所以沙箱和审批规则照常生效。文件不存在是正常答案，
模型应当说“没有声明”，而不是猜 `npm test` 或 `pytest`。

操作者要让这些声明真的跑起来时用 `hearth verify`：它按 `test` → `lint` → `build` 的顺序
逐条启动进程，仍然经过 `shell` 的危险检查与同一个沙箱；非零退出或沙箱拒绝都算失败，所有
选中命令都会跑完再汇总。`--dry-run` 只列计划，`--json` 给机器读的报告；`--remote-check`
只跑共享树探测并退出（不要求清单，必须与 `--ssh`/`--ssh-workspace` 同用），适合在
CI 或挂载变更后先确认两边仍是同一棵活树。它不审批、不升级，因为命令是操作者主动要求
跑的；清单缺失或某段为空退 `1`，而不是假装通过。

`hearth pr --session <id>` 把同一份验证结果和会话、git 变更合成一份 PR 草稿：默认只读，
只读会话日志与 `git status`/`--stat`（可选 `--diff` 摘录）；带 `--verify` 时才启动进程，
且仍走上面的同一套沙箱。`--publish` 是显式的写入路径：工作树必须干净、`--base` 必须是
一个分支而不是 `HEAD`，token 来自 `GITHUB_PAT`/`GITHUB_TOKEN`/`GH_TOKEN` 或
`HEARTH_CREDENTIALS` 文件；同一个 token 也用于 HTTPS push（通过子进程的 Git
`http.extraheader`，不进 argv），它在 `HEAD` 处创建 `--branch`（不切换、不 commit、不 force），
推送后用 GitHub REST 创建 PR。验证失败或工作树脏都会在推送前停下；推送成功但 API 失败时
分支已在远端，报告会把两件事分开说。`--json` 的 `markdown` 字段就是那份草稿，`publish`
记录推送与 PR 结果。

另有若干**条件工具**，只有对应能力被配置时才注册——缺一个工具是可发现的，
一个永远失败的工具不是：

| 工具 | 出现的条件 |
| --- | --- |
| `job` | 本机有执行沙箱且不是远端文件模式 |
| `session_trace` | 这一轮有会话日志 |
| `ask_user` | 这一轮配置了提问通道 |
| `goal_end` | 会话在目标模式（目标模式下即使工作台白名单没写它，也会追加回来） |
| `browser_check` | 本机有 Node 22 与 Edge/Chrome/Chromium |
| `browser_session` | 同上；持久会话只在本机，进程重启即失 |
| `lsp` | 配置了 `lsp.servers` 且至少一个服务器的命令可找到 |
| `pty` | Windows + `full-access`（现有 enforcer 装不进 ConPTY 进程） |
| `web_fetch` | 配置了 `net` |
| `web_search` | 配置了搜索提供方 |
| 子代理桥（`subagent` / `team`） | 注册了 runner |

`browser_check` 是 Agent 可调用的浏览器验收，不是通用上网入口：默认只接受 loopback
`http(s)`（`localhost`、`127.0.0.1`、`[::1]`）或工作区内的 `file://` URL，默认模式下
远程 URL 在启动浏览器前就被拒绝；显式传 `allowRemote:true` 才接受普通 `http(s)` 站点，
`file://`、`data:` 等其它 scheme 仍然拒绝，重定向后的最终 URL 也必须是 `http(s)` 且
不带 userinfo。每次调用新建一个无头 Edge/Chrome 的一次性 profile，可以核对
`selectors` 是否可见、`text` 是否出现在 `document.body.innerText`，按顺序执行
`wait`/`click`/`type`/`press`，把截图写到工作区内的路径，并返回控制台错误；默认控制台
有一条 error 就失败，可用 `allowConsole` 放行已知噪声。它在 shell 沙箱之外启动浏览器，
所以在 `read-only` 与 `workspace-write` 下策略是 `ask`，`full-access` 才直接放行。
Node helper 嵌入在二进制里（`crates/tool/src/builtin/browser_helper.mjs`），不依赖
Playwright/Puppeteer；`check.ps1 -Browser` 会在 Hearth 自己的界面门禁之后再跑一次
`cargo run -p hearth-tool --example browser_check`，证明 Rust 包装、Node helper 与本机
浏览器真的能一起工作。设 `HEARTH_BROWSER_REMOTE_URL` 时同一条示例会额外打开一个真实
远程页面（门禁不会设置它，所以离线机器不受影响）。

`browser_session` 是同一份 Node helper 的 `--serve` 模式：一个进程最多一个持久页面，
动作是 `start`/`navigate`/`snapshot`/`click`/`type`/`press`/`screenshot`/`status`/`close`。
URL 与截图路径沿用 `browser_check` 的规则；会话只活在当前 harness 进程里，`close` 或
进程退出会杀掉 helper 和浏览器。它同样只在本地注册（`--ssh-fs` 不注册），默认只接受
loopback 与工作区 `file://`，`allowRemote:true` 才放开普通 `http(s)`。

`lsp` 只来自操作者显式配置的 `lsp.servers`，从不扫 PATH 自动发现；命令找不到的服务器
在启动时被过滤并在 `doctor` 里警告。它只做只读动作：`symbols`、`definition`、
`references`、`hover`、`diagnostics`，位置是 1-based 行与 UTF-16 列；`read-only` 与
`workspace-write` 下策略是 `ask`，`full-access` 直接放行。`diagnostics` 只实现 pull
`textDocument/diagnostic`，服务器不支持时返回 `lsp_unsupported`，不会伪装成“没有诊断”。
语言服务器的 stderr 当前被丢弃，不进日志——这是本实现的已知缺口。

`pty` 是 Windows ConPTY 上的真实终端，不是管道模拟：`start`/`read`/`write`/`resize`/
`kill`/`status`/`list`，输出按字节偏移写到 `.hearth/pty/<id>.log`（8 MiB 封顶），最多
4 个会话。它只在 `full-access` 注册，因为 Windows enforcer 需要重写
`std::process::Command` 才能装 AppContainer，而 ConPTY 需要带 pseudoconsole 属性的
`CreateProcessW`；与其给一个未受约束却自称受约束的终端，不如让它缺席。Unix 上
`PtySession::start` 返回 typed unsupported，`doctor` 报 `skip`。

### 5.2 沙箱与审批

沙箱三档，进程级，工作台不能改它：

| 模式 | 含义 |
| --- | --- |
| `read-only` | 只能读；没有终端 |
| `workspace-write` | 可写工作区 |
| `full-access` | 不受限（只应在你信任这一轮时用） |

Windows 上实测的遏制是「AppContainer 套在 job object 里」：包 SID、对工作区读写、
**没有 capability 所以没有出站 socket**，job object 负责进程树（`KILL_ON_JOB_CLOSE`）、
进程内存 1 GiB、job 内存 2 GiB、活跃进程 64。Linux 用 Landlock，macOS 用 `sandbox-exec`。
一个无法约束的沙箱会**拒绝启动**，而不是安静地不受约束地启动。

审批三档：`web`（在界面里点）、`never`、`always`。命中危险清单、或策略要求人裁决的动作，
会先写 `approval/request` 再等人；`never` 下没人可等，于是这类动作直接拒绝。

`shell` 可以带 `escalate:true`，请求一次**沙箱之外**的执行。它不会把 `read-only` 的拒绝变成
允许：那种模式下仍然 deny。它只把一次本来 allow 的 `shell` 变成一次 `ask`，理由写明这条命令会
以操作者的权限运行。只有操作者点了允许，这一次调用才拿到内部审批证明；工具没有证明时返回
`escalation_requires_approval`，不启动进程。界面在这一条审批上会单独标出“无沙箱执行”。批准
只对那一次调用生效，结果里记 `escalated`、输出以 `[escalated]` 开头；下一条命令重新受沙箱约束，
要再升级就再问一次。

`shell` 也可以走 SSH：`hearth chat|web|verify --ssh <target> --ssh-workspace /abs/path
--sandbox full-access` 会把这一轮的命令交给 OpenSSH，在远端 `cd /abs/path && /bin/sh -lc
"<command>"` 执行，输出、退出码和超时仍回到同一条事件日志与同一份工具结果。端口与私钥可以
用 `--ssh-port <n>`、`--ssh-identity <path>` 显式给出，否则沿用 `~/.ssh/config`。OpenSSH 以
`BatchMode=yes`、`StrictHostKeyChecking=yes` 运行，认证与 host key 交给你的 `~/.ssh/config`
和 known_hosts；缺 key 或未知 host 是错误，不会变成交互提示。远端命令不在 Hearth 的本地沙箱
里，所以只接受 `full-access`，结果 meta 记 `sandbox:"ssh"`、`remoteTarget`、`remoteWorkspace`。
`hearth verify` 的每条命令走同一条 SSH 路径，`hearth pr --verify` 也把验证命令送远端；`verify`
的 JSON 报告在远端模式下带 `remote.target`/`remote.workspace`（以及可选的 `remote.port`），
`pr` 的 `verify.remote` 同样记录目标。**默认 `--ssh`** 下 `fs_*`、`read_image`、`worktree` 仍然只
操作本地工作区；因此远端目录必须是一棵**双方都可写、实时共享**的树：共享挂载（SMB/NFS/SSHFS/Docker
bind）或正在运行的双向同步，一次性 clone 不算。启动时（`verify --dry-run` 除外）会在两边 `.hearth/`
各写一个一次性标记并互相读回；任一方向看不见、或任一侧只读/不可写，就在第一轮前退 `1`，
只读远端树明确不被支持。`hearth verify --remote-check --ssh … --ssh-workspace …` 可以单独
做同一项探测并退出，不要求 environment 清单。接法与失败模式见
[19-adr-remote-workspace.md](19-adr-remote-workspace.md)。

`hearth chat --ssh-fs` 与 `hearth web --ssh-fs` 是另一种模式：`chat` 把 `fs_read`、`fs_write`、
`fs_edit`、`fs_glob`、`fs_grep` 五个工具换成远端后端，并补上远端 `read_image`、`environment`、
`present` 与 `worktree`，直接读写 `--ssh-workspace`，不再要求本地共享树；`web` 还把文件树、打开/保存/还原、
diff、搜索与浏览器终端接到同一棵远端树，所以面板里看到的文件就是模型 `fs_*` 改的文件。远端
`read_image` 读 8 MiB 内的图片，下一轮仍从远端按相对路径重读；`present` 记录
`host:/workspace/...` 到本地 manifest，不复制字节；`worktree` 用远端 `git` 在
`.hearth/worktrees/<name>` 建 checkout，模型要用 `shell` `cd` 进去（`fs_*` 的活动根不变）。它要求
`--ssh`、`--ssh-workspace` 与 `--sandbox full-access`；启动时只检查远端目录可写
（`check_remote_workspace`），失败退 `1`。远端模式的工具集不注册本地 `fs_*`、`read_image`、
`environment`、`present`；它会在远端具备 Node 22 + Chromium 时注册远端 `browser_check`，
helper、浏览器和截图都留在远端，否则这个工具缺席并在启动时说明。远端路径脚本会用 `realpath`
检查 workspace 边界，并逐段创建父目录；具体边界与非目标见
[20-adr-remote-filesystem.md](20-adr-remote-filesystem.md)。`present` 把
`host:/workspace/...` 与 `remote {target, workspace}` 记进本地 manifest，交付面板据此把条目变成
workspace 相对路径，用同一棵远端文件面直接打开。`web` 保存的乐观并发用远端读返回的
`expectedSha256` 做比较，不匹配返回 `409`。
**默认不是 remote sandbox**：远端账户是边界，超时只结束本地 `ssh` 客户端。显式加
`--ssh-sandbox` 后，远端 `bubblewrap` 把 `shell` 约束为 workspace-write（只有 workspace 可写，
`HOME`/`/tmp` 私有），远端 `timeout` 是真正的截止点；探测失败时 `shell` 拒绝执行，不会静默退回
无约束。它不隔离网络，也不约束浏览器终端。

`shell` 的输出不是把字节直接当 UTF-8：纯 ASCII 与合法 UTF-8 原样通过，只有不可能为 UTF-8
的流才按控制台代码页解码。Windows 上会依次尝试控制台输出页、ANSI 页和 OEM 页，双字节页先于
单字节页；所以 `chcp 936 & type gbk.txt` 这类 GBK 程序输出会以“世界”而不是 `����` 进入 transcript
和事件日志。解码器在 `hearth-exec`，与终端的流式解码器分开：终端要跨管道读保留半个字符，`shell`
拿到的是一条已经结束的流。

`fs_read`/`fs_write`/`fs_edit`/`fs_glob`/`fs_grep`/`read_image` 也接受 `escalate:true`，但只在
路径确实位于 workspace 外时才有意义：`workspace-write` 会把这一次调用变成一次审批，批准后只
打开命令行给出的那个路径；工作区内的路径带这个 flag 不会弹窗。`read-only` 不会因为升级而获得
写权限；`full-access` 不再给文件工具留第二道 containment——策略允许后执行器直接给这六种路径
工具无界证明，与 `shell` 的完全放开一致，也不会弹审批。界面在这一条审批上标“工作区外访问”。
没有审批证明时，工具返回 `escalation_requires_approval`，不读也不写。`read_image` 获批后读到的
外路径图片，下一轮仍能按日志里的绝对路径重新读出来。

### 5.3 计划模式与斜杠命令

界面输入框里的斜杠命令是**界面自己的命令**，永远不会发给模型：

- `/plan`：切换计划模式。开启时这一回合只有读取、搜索与抓取。
- `/help`：列出可用命令。
- 以 `/` 开头但不是命令的一行会被**拒绝**而不是当成消息发出去；确实要以斜杠开头的消息，
  前面加一个空格。

### 5.4 目标、定时任务、任务清单

- **目标**：`hearth goal start|status|end`，或 `chat --goal`。目标是从日志折出来的状态，
  有轮数上限（默认 10）；结束时必须给 `--reason`（complete / blocked）。
- **定时任务**：`hearth schedule add|list|remove|next|run`，规则是 RFC 5545 的子集
  （`FREQ`、`INTERVAL`、`BYDAY`、`BYHOUR`、`BYMINUTE`、`COUNT`、`UNTIL`）。
  `run` 只打开**到期**的轮，`--dry-run` 先说会做什么。
- **任务清单**：`todo_write` 只维护本轮清单，不进会话日志。

### 5.5 技能、专家、MCP、插件、市场

| 能力 | 是什么 | 怎么用 |
| --- | --- | --- |
| 技能 | `SKILL.md`（frontmatter + 正文），**只在被要时才加载正文** | 随树发布的在 `skills/`；扫描根来自配置 |
| 专家 / 团队 | Markdown 写的名册，描述一个 persona 或一组 persona | `hearth expert list|show` |
| MCP | 外部工具服务器，stdio 与 Streamable HTTP 两种传输 | 配置 `mcp.servers` |
| 插件 | 目录 + `plugin.json`（`name`/`version`/`runtime`/`entry`），讲 stdio JSON-RPC | `hearth plugin new|list|start|stop|call|doctor`；协议见 `crates/plugin/PROTOCOL.md` |
| 市场 | 带摘要校验的安装、能发现篡改的卸载 | `hearth market ...`；版本要求写**精确版本或 `*`**，区间被故意拒绝 |

技能与插件都是**数据不是代码**：技能不许 import 任何 crate；插件不启动就不跑它的代码。

### 5.6 子代理与团队

- **子代理**：一次委派跑在全新的子日志上，有深度上限与并发上限。
  `hearth subagent list|tree|resolve|timing|prompt|interrupt`，
  也可以进程外 worker 模式。设计见 [12-subagent-port.md](12-subagent-port.md)。
- **团队**：共享任务板 + 并行 worker，每个 worker 一个信箱；看板通过
  `GET /api/teams`、`GET /api/teams/{board}` 读。它不依赖某个 provider，也不依赖异步运行时。

### 5.7 上下文压缩

长会话会在 200 事件处压缩：旧区间变成一个有名字的块，块能还原、能按关键词搜到。
压缩失败会写 `compaction/summary-error`，而不是安静地留一段没人命名的区间。

### 5.8 工作台

一个工作台是一个 Markdown 能力包：一份提示词、一份工具要求、一份界面声明。会话跑在哪个包下
是**日志里的事实**（`workbench/switch`），重启之后还在。

内置三个：`general`、`coding`、`writing`（源文件在 `workbenches/<slug>/WORKBENCH.md`，
用 `include_str!` 编进二进制）。自定义包放进配置根（默认 `<dataDir>/workbenches/`）。

解析是**拒绝式**的：`tools` 必填（漏写等于完全不限制）、key 是闭集（`tool:` 这种 typo 会被拒，
而不是被忽略）、`slug` 必须等于目录名。

工具装配顺序：本构建注册的工具 → 按 `tools` 白名单收窄（`["*"]` 等于全量）→ 按 `deny` 减。
**deny 赢 allow**，过滤发生在子代理桥注册之前。包点名了本构建没有的工具时，这一轮**直接失败**。
**包只减工具，从不授权**——沙箱与审批仍是进程级的两个开关。

细节与未交付的部分（停靠 chrome、手稿页、完整设置页）见 [15-workbenches.md](15-workbenches.md)。

### 5.9 终端

终端是**一次一条命令**的行式通路，不是 shell 复用器：敲一行、跑、输出实时回传，结束就结束。
`read-only` 会话没有终端。为什么不逐命令审批、它的非目标是什么，见 [14-adr-terminal.md](14-adr-terminal.md)。
**交互式终端（ConPTY + 双向流）没有做**，理由在 [13-handover.md](13-handover.md)。

## 6. 对外接口

### 6.1 CLI

| 命令 | 做什么 |
| --- | --- |
| `hearth --version` | 打印版本（快速路径，不读配置） |
| `hearth chat [flags] [prompt]` | 跑一轮并把答案流到 stdout |
| `hearth web [flags]` | 在 loopback 上开浏览器界面 |
| `hearth session fork|archive` | 在某个 seq 处分叉；标记会话不再开新工作 |
| `hearth trace <sessionId>` | 只读汇总一份会话日志：工具、错误、token、序号缺口与时间线（`--json` / `--summary`） |
| `hearth eval [flags]` | 跑脚本化的确定性 agent 循环评测（`--json` / `--list` / `--task` / `--keep`） |
| `hearth verify [flags]` | 按 `.hearth/environment.json` 的 `verify.test|lint|build` 逐条跑验证命令，走沙箱；`--dry-run` 只列计划，`--json` 给稳定报告，`--remote-check` 只跑 SSH 共享树探测 |
| `hearth pr [flags]` | 从会话日志 + git status/stat 生成 PR 草稿；默认只读，`--verify` 跑验证，`--publish` 在干净工作树上推分支并创建 GitHub PR |
| `hearth import <old-dir>` | 只读导入上一代会话树（`--dry-run` 先出计划） |
| `hearth index` | 读或重建 SQLite 索引（`--rebuild` / `--stats` / `--search`） |
| `hearth goal start|status|end` | 记录、查看、结束目标 |
| `hearth schedule add|list|remove|next|run` | 定时任务 |
| `hearth plugin new|list|start|stop|call|doctor` | 插件 |
| `hearth expert list|show` | 专家名册 |
| `hearth skill list|show` | 模型实际被提供到的技能 |
| `hearth subagent ...` | 子代理树、计时、续跑、打断 |
| `hearth team ...` | 列团队或在共享板上跑一个 |
| `hearth market ...` | 安装 / 卸载插件包 |
| `hearth doctor` | 环境检查 |

用法文本本身是冻结契约：[contracts/cli.md](contracts/cli.md)。

### 6.2 HTTP 与 WebSocket

服务只监听 loopback。实测这一构建的路由：

| 分组 | 路由 |
| --- | --- |
| 能力与名录 | `GET /api/capabilities`、`GET /api/workbenches`、`GET /api/presents` |
| 会话 | `GET/POST /api/sessions`、`GET /api/sessions/{id}`、`POST .../messages`、`POST .../cancel`、`POST .../steer`、`POST .../workbench` |
| 事件 | `GET /api/sessions/{id}/events`、`GET .../stream`（WS） |
| 终端 | `GET /api/sessions/{id}/terminal`（WS；read-only 会话没有） |
| 审批 | `POST /api/sessions/{id}/approvals/{approvalId}` |
| 目标与子代理 | `GET .../goal`、`GET .../subagents` |
| 文件 | `GET .../files`、`GET .../file`、`PUT .../file`（可带 `expectedSha256`）、`POST .../revert` |
| 诊断与阅读 | `GET .../diff`（带 `?path=` 时给逐行 diff）、`GET .../search?q=`、`GET .../attachments/{attachmentId}` |
| 团队 | `GET /api/teams`、`GET /api/teams/{board}` |

路径、状态码与帧在 [contracts/api.md](contracts/api.md)（译文 [contracts/api.zh.md](contracts/api.zh.md)）。

### 6.3 协议与认证

- 除健康检查外的 API 要 `Authorization: Bearer <token>`。
- 部分端点（如 `/api/capabilities`）还要求 `X-Hearth-Protocol: 1` 与**同源** `Origin`，
  否则 400。
- WS 升级需要子协议或协议头。
- 访问本机端口时，如果机器上设了系统代理，命令行的 HTTP 客户端要显式绕过代理，
  否则会把 loopback 请求发给代理。

## 7. 界面

浏览器界面在 `web/`：React 19 + TypeScript + Vite，**没有 UI 框架、没有 CSS 框架**，
虚拟化自己写。构建产物 `web/dist` 被编进二进制。

| 面板 | 组件（`web/src/components/`） | 做什么 |
| --- | --- | --- |
| 左栏 | `ChatViewHost`、`SessionHeader` | 会话列表、新建、搜索 |
| 聊天流 | `ChatFlow`、`Transcript`、`ChatAssistantMessage`、`ChatProcessGroup` | 消息、思考要点、产物卡、虚拟滚动 |
| 工具卡 | `ToolCard` | 一次工具调用的输入、输出、截断提示 |
| 输入区 | `Composer` | 发消息、计划模式开关、附件、斜杠命令 |
| 审批 | `ApprovalDialog` | 对一次待批动作裁决 |
| 改动 | `TurnChanges`、`DiffList` | 按轮的改动；统一文本与左右两列可切换 |
| 编辑器 | `EditorPane`（Monaco，懒加载）、`FileTree`、`Tabs` | 读写文件、草稿、外部写盘提示 |
| 搜索 | `SearchPanel` | 整个工作区按子串搜，点命中跳到那一行并高亮 |
| 工作台 | `Workbench`、`WorkbenchPicker` | 切换能力包、标签页、停靠区 |
| 终端 | `TerminalPanel` | 一次一条命令 |
| 目标 / 子代理 / 团队 | `GoalPill`、`SubagentPanel`、`TeamBoards` | 目标状态、子代理树、共享任务板 |
| 交付物 | `Presents` | `present` 登记过的文件清单 |
| 设置 | `SettingsPage`、`CapabilityPanel` | 外观与本进程被配置成了什么 |
| 状态栏 | `StatusBar` | 连接状态、重新同步、统计 |

桌面壳在 `apps/desktop`：Tauri 2，自己的 cargo workspace，启动时拉起本机服务再装窗口。
它**谁都不许 import**，也**不进 `check.ps1`**（否则 Linux CI 要装 webkit2gtk）。

## 8. 项目构成

### 8.1 25 个产品 crate，四层

`architecture.yaml` 是权威；下面这张表是同一份信息，外加每个 crate 拥有什么。

| 层 | crate | 拥有什么 |
| --- | --- | --- |
| L0 | `core` | 事件信封、id、规范 JSON、错误种类、摘要 |
| L0 | `config` | 配置文件、home 目录、默认值、校验 |
| L1 | `exec` | 起进程、杀进程树、沙箱钩子 |
| L1 | `sandbox` | job object / AppContainer、Landlock、`sandbox-exec` |
| L1 | `mcp` | MCP 客户端：stdio 与 HTTP 两种传输 |
| L1 | `skill` | 技能发现、frontmatter、扫描 |
| L1 | `net` | HTTP GET/POST、TLS 根证书、HTML→文本 |
| L1 | `experts` | Markdown 写的专家/团队名册 |
| L2 | `session` | 日志存储、投影、压缩、fork、二进制块 |
| L2 | `llm` | provider 契约、SSE 客户端、内容分段 |
| L2 | `tool` | 注册表、执行器、策略、审批、内置工具 |
| L2 | `protocol` | 与界面共享的 wire 类型 |
| L2 | `agent` | 轮次循环、历史、钩子、收件箱 |
| L2 | `store` | SQLite 索引与它的检索 |
| L2 | `import` | 导入外来的会话日志 |
| L2 | `subagent` | 目录、描述符、后端、归档、权限 |
| L2 | `goal` | 目标的领域模型、事件、折叠、运行时认领 |
| L2 | `schedule` | rrule 子集与时刻表 |
| L2 | `market` | 索引、摘要校验的安装、能发现篡改的卸载 |
| L2 | `plugin` | 讲 stdio JSON-RPC 的插件宿主 |
| L2 | `team` | 共享工作板、并行 worker、任务图 |
| L2 | `context` | 压缩块、裁剪、账本 |
| L2 | `workbench` | 能力包的解析、工具收窄、日志里的归属 |
| L3 | `server` | HTTP/1.1 + WebSocket，全部路由 |
| L3 | `cli` | `hearth` 二进制与它的子命令 |

分层图不是建议：边指向上层时 `make arch` 让构建失败。一个 crate 就是一个边界。

### 8.2 其它目录

| 路径 | 是什么 | 规矩 |
| --- | --- | --- |
| `tests/` | 语言中立的判据：一致性用例、fixture、golden | 只读——永远不要改用例去让某个 reader 通过 |
| `tools/` | `archcheck`、`bench` | 只在构建期用，不进二进制 |
| `docs/` | 决策、记录、对比、运维 + 冻结契约 | 分类见 [README.md](README.md) |
| `web/` | React 界面，构建进 `web/dist` | 界面依赖为零；`web/src/api/protocol.ts` 必须与 `crates/protocol` 同一次提交里改 |
| `apps/` | 图形外壳 | 谁都不许 import 它 |
| `skills/` | 随树发布的技能 | 技能是数据不是代码 |
| `workbenches/` | 内置工作台的源文件 | 运行时扫描根在配置里，不是这里 |
| `examples/` | 能跑的样例（一个插件） | 要么一直能跑，要么删掉 |
| `scripts/` | `sync.cjs`、安装脚本 | 运行时不许依赖它们 |
| `bin/` | 发布二进制，手工重建 | 不是 cargo 产物 |

### 8.3 前端

`web/package.json`：React 19.3.1、Vite 8.3.8、vitest 5.1.0、Monaco 0.54、
`@tanstack/react-virtual`；依赖清单只有四项运行时依赖。界面“依赖为零”是一项决策，
不是疏忽：要加 npm 依赖得先有决策记录。

### 8.4 契约与语料

冻结的东西在 [contracts/](contracts/README.md)：v1 事件格式、CLI 文本、HTTP/WS 协议、
M4–M6 的 crate 接口面。守约的证明是 `tests/` 下的语料：38 个事件用例、34 个 HTTP 用例、
8 个 WS 用例、5 份 fixture 日志、3 个 golden，全部语言中立。

## 9. 安全模型

按「最坏情况先假设」写：

- **fail closed**：约束不住的沙箱拒绝启动；跑不了的检查报 `SKIP`；没做完的一波不许标成做完。
- **点名制**：没被 `policy.rs` 点名的工具会被兜底规则**静默拒绝**——忘了点名是拒绝，不是放行。
- **危险清单**：删盘、格盘、关机、下载并执行、换 shell 之类的命令会被转成待批，而不是直接跑。
- **审批**：每个需要裁决的动作先写 `approval/request`，再等人；`never` 下直接拒绝。
- **收窄只减不加**：工作台只能减工具，不能授权；沙箱与审批是进程级的。
- **loopback + token**：服务只监听本机，API 要 bearer token，部分端点还要协议头与同源 Origin。
- **日志即审计**：`tool/call`、`tool/result`、`approval/decision`、`file/write` 全在日志里，
  重启后仍在。

## 10. 构建、验证、发布

本机实测（2026-11-23，`cargo clean` 之后从零全量）：

| 门禁 | 结果 |
| --- | --- |
| `pwsh .\check.ps1` | `check: ok`，215.4s，exit 0 |
| `cargo test --workspace --offline`（`check.ps1` 内） | 聚合 **1684 passed / 0 failed** |
| `cd web; npx vitest run` | **70 files / 764 tests passed** |
| `npx tsc --noEmit` | 干净 |
| `cargo build --release -p hearth-cli --offline` | 67.7s；`bin/hearth.exe` 与 `target/release/hearth.exe` SHA-256 一致 |

完整门禁的顺序（`make check` / `check.ps1` 与 CI 一致）：
`cargo fmt --check` → `cargo clippy -D warnings` → `archcheck` → `cargo test --offline` →
web 测试与类型检查 → `check-links.cjs`（文档链接与反引号里的仓库路径）→
`check-translations.cjs`（契约原文与译文的围栏代码块、标题层级、表格行数不走散）。

**浏览器验收门禁**是单独一条，不进默认 `check`（它要本机有 Chromium）：

```powershell
cargo build -p hearth-cli --offline
node tests/browser/check.mjs          # 或 make browser-check（本机无 make，未实测）
cargo run -q -p hearth-tool --offline --example browser_check
pwsh -File check.ps1 -Browser         # 全量门禁后再跑上面两条
```

它启动真实 `hearth web` 二进制，用 Edge/Chrome headless + CDP 断言 cookie、WebSocket
`101`/`hearth.v1`、三列外壳与窄窗抽屉；还会从输入框发一条消息到本地脚本化 provider，
并触发一次工作区外 `fs_write` 审批，核对 tool card、审批框和 tool result 回到模型。它把
1440×900 与 700×900 两张 PNG 落到 `audit/browser-gate/`。`browser_check` 示例再用内置
工具打开一张临时 `file://` 页面，核对 selector/文本/click/type、截图与控制台，证明 Rust
包装、Node helper 和本机浏览器在同一条 `Pipe` 路径上工作。找不到浏览器按失败退出，不按
跳过。细节见 [web-ui.md](web-ui.md) 与 [../tests/browser/README.md](../tests/browser/README.md)。

CI（`.github/workflows/`）：

- `ci.yml`：每次推送都跑；Windows 与 Ubuntu 上跑 1.89 这个下限，lint 与 web 跑当前 stable。
- `bench.yml`：手动触发。
- `release.yml`：打 tag 时跑，或 dry run；2026-11-20 演练过，产出三个平台的原生产物。

**推送**在这张网络上不能用 `git push`（github.com:443 被重置），`origin/master` 靠 REST API 维护：

```powershell
node scripts/sync.cjs --dry "提交信息"        # 先说会做什么，什么都不写
node scripts/sync.cjs "提交信息"              # 提交、推送、对齐
node scripts/sync.cjs --message-file note.txt # 多段式信息
node scripts/sync.cjs --no-commit             # 只推送并对齐当前 HEAD
```

排比一行标题长的信息一律用 `--message-file`：反引号、引号和空行在文件里能活下来。

## 11. 诚实的边界

这份说明书同样要说清**没做什么**：

- **交互式终端**没有做。终端只是一次一条命令；要 ConPTY + 双向流，而且一条能跑任意命令的
  UI 通路必须先过策略与审批。理由写在 [13-handover.md](13-handover.md)，不是忘了。
- **工作台前端**已进阶段一/二：停靠 chrome、手稿页、设置页、计划条与改动页都已接线；仍未做的是中列对话的完整 DSH 重写与词条收编（[15-workbenches.md](15-workbenches.md) §8）。
- **纯 Rust 文档写出器**是 [09-platform-tier.md](09-platform-tier.md) 里刻意没做的非目标。
- **office 的格式转换**不可用（doctor 报 `convert=missing`），需要 LibreOffice。
- **pty** 现在没有：`shell` 走管道，交互式程序不会渲染（doctor 会说明）。
- 还缺什么，账本在 [agent-gaps.md](agent-gaps.md)。

## 12. 延伸阅读

| 你想 | 读 |
| --- | --- |
| 从别人手里接过这棵树 | [13-handover.md](13-handover.md) |
| 知道一次改动必须守哪些规则 | [../AGENTS.md](../AGENTS.md) |
| 知道什么被冻结 | [contracts/README.md](contracts/README.md) |
| 理解 agent 执行层 | [agent-comparison.md](agent-comparison.md)、[agent-gaps.md](agent-gaps.md) |
| 看界面移植的取舍 | [16-chat-ui-port.md](16-chat-ui-port.md) |
| 看每个目录放什么 | [../README.md](../README.md)、[../crates/README.md](../crates/README.md) |
