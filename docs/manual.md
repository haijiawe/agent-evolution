# hearth 说明书

> 本文档面向使用者和维护者，说明 hearth 的定位、技术栈、运行方式、能力边界与验证方法。
> 它不是决策记录（`docs/08`–`docs/16`），也不是交接文档（[13-handover.md](13-handover.md)）。
> 当本文档与代码、契约或实测结果不一致时，以代码、契约和实测为准，并将差异视为文档缺陷。

## 1. 概述

`hearth` 是一个本地编程 Agent 宿主：一个可执行文件、一条只追加的事件日志、一个只监听
loopback 的 HTTP/WebSocket 服务，以及一层可选的图形外壳。工具跑在沙箱里，每个动作先过策略、
需要时过审批；会话可以中断、恢复、分叉、压缩、导入和检索，也可以派生子代理。

| 事实 | 取值（2026-12-02 本机实测） |
| --- | --- |
| 语言与工具链 | Rust，MSVC，最低 rustc 1.100.1，离线构建 |
| Web 构建 | Node 26.14.0 LTS；浏览器 helper 的运行时下限仍是 Node 22+ |
| 产品 crate | 26 个（分层见第 8 节），另有 2 个门禁 crate |
| 版本 | `hearth --version` → `hearth 0.0.0-dev ... windows/amd64 rustc 1.100.1` |
| 跟踪文件 / 提交 | 1508 个文件；提交数随 `sync.cjs` 同步变化，以 `git rev-list --count HEAD` 为准 |
| 出身 | Go 树 `forge-go` 的 Rust 重写；Go 树于 2026-11-17 删除，行为判据冻结在 `tests/` 与 `docs/contracts/` |

### 1.1 技术栈

| 层 | 选型 | 说明 |
| --- | --- | --- |
| 核心语言 | Rust 2021，MSRV 1.100.1，MSVC，离线构建 | 同步阻塞模型；不引入 async runtime |
| 服务端 | 内置 HTTP/1.1 + WebSocket 服务 | 只监听 loopback；每连接一个线程 |
| 数据层 | 只追加 JSONL 事件日志；可重建 SQLite 索引（FTS5） | 日志是唯一真相；索引删除后可重建 |
| 模型接入 | OpenAI-compatible、Anthropic Messages、Gemini、Responses；SSE 流式 | provider 契约集中在 `hearth-llm` |
| Web 前端 | React 19.3.1、TypeScript 7.0.2、Vite 8.3.8、Vitest 5.1.0 | 不使用 UI/CSS 框架；自研虚拟列表；Monaco 编辑器 |
| 桌面壳 | Tauri 2 | 独立 Cargo workspace；不进入 `check.ps1` |
| 沙箱 | Windows Job Object + AppContainer；Linux Landlock；macOS `sandbox-exec` | 约束不足时 fail closed |
| 构建与 CI | Cargo/MSVC/offline；Node 26.14.0；GitHub Actions | Rust 1.100.1 为最低工具链 |

选型遵循三条约束：单机运行、可离线构建、可审计。事件日志是唯一真相，SQLite 只做可重建索引；服务端保持同步阻塞模型，不引入 async runtime；前端不引入 UI/CSS 框架，构建产物在编译期嵌入二进制。

## 2. 快速开始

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
| proxy | 有没有走代理（`HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY`；`hearth_net` 会自动读取） |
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
| `--continue` | 继续当前工作区里最新的会话，省去复制 id |
| `--cache-friendly` | 跳过日志压缩，并在发送前报告系统/工具前缀是否漂移；常与 `--continue` 连用 |
| `--workbench <slug>` | 换能力包（默认 `general`；日志里记下之后以日志为准） |
| `--sandbox <mode>` | `read-only` / `workspace-write` / `full-access` |
| `--approve <mode>` | `never` / `always` / `prompt`（chat 默认 `never`） |
| `--goal <text>` + `--max-rounds <n>` | 持续追一个目标，直到它结束或轮数用尽 |
| `--no-tools` | 不给任何工具 |
| `--json` | 输出一份结构化报告而不是正文 |
| `--no-compact` | 不在 200 事件处压缩日志 |

`--cache-friendly` 不会改变上游的缓存模式，也不会替你选会话；它只做两件本地事：跳过会重写历史的日志压缩，在请求发出前把 `systemFingerprint` 和 `toolsFingerprint` 与上一条 `request/context` 对比并报告漂移。要复用同一会话，和 `--continue` 或 `--resume` 连用。缓存 TTL 仍由线路决定，`hearth cache probe` 测到的才是这一条线路的真实下界。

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
- 线路：`HEARTH_BASE_URL`（默认 OpenAI 官方地址）、`HEARTH_API_KEY`；
  `HEARTH_PROVIDER` 把同一个客户端切到别的线格式：
  `anthropic`（或 `claude`）→ `POST <base>/messages`，`x-api-key` + `anthropic-version: 2023-06-01`；
  `gemini`（或 `google`）→ `POST <base>/models/{model}:streamGenerateContent?alt=sse`，`x-goog-api-key`；
  `responses`（或 `openai-responses`）→ `POST <base>/responses`，Bearer。
  不设就是 OpenAI 兼容 `/chat/completions`。四条线路共用同一套传输、取消、缓存读数与日志字段。
  同一个选择也能写进 `config.json` 的 `provider`（`openai`、`anthropic`、`gemini`、
  `responses`、`codex`，或订阅目录里的任意 id）；配置里非空时优先于
  `HEARTH_PROVIDER`。`baseUrl` 非空时覆盖预设与默认端点，否则 `HEARTH_BASE_URL` 仍优先于预设。
  `caFile` 现在同时作用于 LLM 客户端与工具 HTTP 客户端，私有 CA 前置的端点不再需要关闭校验。
- 配置里的 `fallback` 是一串有序线路：`chat`、`web`、`team`、`subagent` 都走它。下一条会在两种情况接手：
  当前线路的流**打开失败**，或流已打开但**还没有发出任何 delta** 就失败；一旦已经发出内容，中途失败不会重放，
  因为消费者已经看到了半句话。每条可写 `name`、`provider`、`model`、`baseUrl`、`apiKeyEnv`；`apiKeyEnv`
  缺失时启动即失败，并指出是哪一条。线路自己的 `baseUrl` 或与 primary 不同的 `provider` 会清掉
  primary 的 OAuth 与 primary base URL，避免把 A 的 token 或端点当成 B 的。换 provider 的路由
  要用 `apiKeyEnv` 提供自己的凭据（或端点本身不要求认证），否则请求会失败，而不是偷用 primary
  的 token。`provider_name` 仍只标 primary，不把实际切换过的线路说成 primary。
- 可观测性默认关闭。设 `HEARTH_OTEL_FILE=<path>` 后，每个回合结束追加一行
  OpenTelemetry 形状的 JSON（`hearth.turn`，含 `gen_ai.*` token 与 `hearth.turn.*`）；
  collector 的 filelog receiver 或 `jq` 都能读。要成本数字再设
  `HEARTH_PRICE_INPUT_PER_M`、`HEARTH_PRICE_OUTPUT_PER_M`、`HEARTH_PRICE_CACHED_PER_M`
  （USD/百万 token）；没设价格时 span 写 `hearth.cost.priced=false`，不编一个 0 美元。
- 订阅线路由 `crates/config/src/subscription.rs` 的目录驱动：`provider` 或
  `oauth.preset` 都可以直接写线路 id，目录同时决定 wire 协议、默认 `baseUrl` 和认证方式。
  已有 OAuth 预置：`anthropic`（Claude 订阅）、`openai-codex`（ChatGPT/Codex）、`kimi`、
  `xai`、`openrouter`、`github-copilot`。已经迁进 hearth 的订阅：`workbuddy`；以及
  API-key 线路 `relayone`、`opencode-zen`、`claude-api`、`cline-pass`、`command-code`、
  `opendesign`、`qianwen-token-plan`、`alibaba-token-plan`、`tencent-tokenhub`、
  `xiaomi-mimo`、`volcengine-ark`、`qianfan-token-plan`、`longcat`、`opencode-go`、
  `ollama`、`step-code`。地区/套餐变体用后缀区分，例如
  `alibaba-token-plan-intl`、`xiaomi-mimo-sgp`、`volcengine-ark-agent`、
  `step-code-oversea`。别名（`qwen-token-plan`、`bailian-token-plan`、`ark`、
  `step-plan`、`opencode`、`codex-chatgpt` 等）会归一到目录里的规范 id。
- API-key 线路：key 先放 `HEARTH_API_KEY`，在 `oauth.preset` 选同名预置后执行
  `hearth auth login`，key 会写入 hearth 自己的 token 文件（Windows 上是 DPAPI），
  之后启动不再需要这个环境变量。`claude-api` 走 Anthropic Messages；其余 API-key
  线路走 OpenAI Chat，`opencode-zen` 走 Responses。`workbuddy` 走 OpenAI Chat，
  默认 CN 端点是 `https://copilot.tencent.com/v2`；`hearth auth login` 会打开它的
  浏览器授权页并轮询插件端点，token 与刷新都在 hearth 内完成。WorkBuddy 的 chat
  路径是 `<backend>/v2/chat/completions`，不是 `/v1`。GLM Coding Plan 用
  `glm-coding-plan`（国区）/`glm-coding-plan-intl`（国际区）：登录先向
  `https://zcode.z.ai/api/v1/oauth/cli/init` 开一个 flow，打开返回的授权页，轮询
  `.../poll/{flow_id}` 拿到 OAuth token，再在业务面换出一把
  `hearth-glm-coding-plan` 的 Coding Plan key，全部写入 hearth 的 token 文件。
  不想走浏览器时可用 `glm-coding-plan-key`/`-key-intl`，把 BigModel/Z.ai 的
  Coding Plan key 放进 `HEARTH_API_KEY`。MiniMax Code 用 `minimax-code`（CN）/
  `minimax-code-global` 的 RFC 8628 设备码，客户端是公开的 `mcode-public`，
  设备请求带 PKCE S256；模型面是 Anthropic Messages，base 为
  `https://agent.minimax.cn/mavis/api/v1/llm/v1`。Qoder、Antigravity、AWS Quick
  仍依赖各自的浏览器授权或本机登录态：Qoder 的推理面是 COSY 签名私有协议，
  hearth 目前没有对应的 wire 客户端，不能只靠 `HEARTH_API_KEY` 启动。
- 配置：`<home>/config.json`。顶层键：
  `profile`、`model`、`provider`、`baseUrl`、`caFile`、`dataDir`、`sandbox`、`debug`、`mcp`、`skills`、
  `subagent`、`sandboxAccess`、`search`、`plugins`、`experts`、`workbench`、`team`、
  `store`、`cache`、`verify`、`context`、`oauth`、`fallback`、`endpoint`、`key`。
- `search.provider`：空 或 `json` 时，`search.endpoint` 是 JSON POST 地址；`duckduckgo`
  （或 `ddg`）使用内置的免 key DuckDuckGo HTML 结果页；`bing` 使用免 key 的 Bing
  HTML 结果页，`endpoint` 都可覆盖 URL。默认仍是“没配就没有 `web_search`”——查询会
  离开本机，不应由默认值替操作者决定。写一个空的 `"search": {}` 表示选择内置
  DuckDuckGo；完全不写这个段才没有工具。`provider:"json"` 却没有 `endpoint` 会在
  加载时报错，避免拼写错误静默变成“无搜索”。
- `oauth`：`preset` 可选订阅目录里的任意 id；OAuth 预置会填入该订阅登录的公开端点
  与厂商公开客户端 ID，API-key 预置只记录线路名与 base，不发起 OAuth。也可以不用预设，自己填
  `clientId`、`tokenUrl`、`authorizeUrl`（回环授权码 + PKCE）或
  `deviceAuthorizationUrl`（设备码）、可选 `clientSecret`、`scope`、`audience`、
  `redirectUri`、`tokenFile`、`tokenStyle`（`form` 或 `json`）。预置只负责协议，
  不包含任何账号凭据；登录仍要操作者在浏览器里完成。显式字段覆盖预置，方便把
  预置指向本地测试服务。API-key 预置：先设 `HEARTH_API_KEY`，`hearth auth login`
  只把它写入 token 文件，不发起 OAuth；之后请求优先用 token 文件里的 key，
  没有配置预置时才回退到环境变量。`claude-api` 不会带 Claude Code 的 OAuth
  身份头，只有 `anthropic` 订阅预置才带。
  `workbuddy` 没有 OAuth client id 与 RFC 8628 token URL：`region` 选 `cn`（默认）
  或 `intl`，登录时 `POST <backend>/v2/plugin/auth/state?platform=cli` 拿 state 与
  authUrl，再轮询 `GET <backend>/v2/plugin/auth/token?platform=cli&state=...`，刷新走
  `POST <backend>/v2/plugin/auth/token/refresh`，带 `x-refresh-token` 和
  `x-auth-refresh-source`（CN 为 `plugin`，`.workbuddy.ai` 为 `workbuddy`）。
  token 文件额外保存 `domain` 与 `backend`；chat 请求带 `x-domain`、`x-product: SaaS`、
  `x-ide-name: CodeBuddyIDE`、`x-requested-with` 和 CodeBuddy CLI 的 user-agent。
  `intl` 端点还要求 `x-conversation-id`、`x-conversation-request-id`、
  `x-conversation-message-id`、`x-request-id`、`acp-connection-id` 这一组请求头，
  hearth 会在构造客户端时生成。
  `glm-coding-plan` 也不是 RFC 6749：`region` 只用来选 `zai`（国际区）或
  `bigmodel`（国区）provider；`hearth auth login` 自己开 flow、打印授权页、
  轮询 flow、换 Coding Plan key，token 文件的 access token 是换出来的
  `{apiKeyId}.{secretKey}`。`minimax-code` 用标准设备码，但设备请求额外带
  PKCE S256 challenge，轮询带同一个 verifier；两个预置都不需要客户自己注册应用。
  `hearth auth login --manual-code` 为 Anthropic 这类使用远程 copy-code 回调的提供方
  提供手动路径：打印授权 URL，然后从 stdin 读浏览器给出的 `code#state`，不绑回环端口。
  `hearth auth login` 写入 token，`hearth auth status/logout` 查看或删除；访问 token
  在每次 LLM 请求前按需刷新，同一进程内用互斥锁、跨进程用 `<token>.lock` 文件锁
  串行化。Windows 上 token 文件用当前用户的 DPAPI 加密（文件前缀
  `HEARTH-DPAPI-1`），Unix 上是 `0600`；旧明文 JSON 仍可读。
  `anthropic` 预置在请求上补 Claude Code 身份头与 system 前缀；`openai-codex`
  用 ChatGPT 后端 `/backend-api/codex/responses`，并从 access token 的
  `https://api.openai.com/auth.chatgpt_account_id` 取账户头发
  `chatgpt-account-id`，body 带 `store:false`。`openrouter` 换回的是永久 API key，
  没有刷新；API-key 目录里的线路只保存静态 key，同样没有刷新；`workbuddy`
  用浏览器 state/poll 登录并按 `x-refresh-token` 刷新；其余 OAuth 预置按 refresh token 刷新。
  `github-copilot` 先用 GitHub 设备码拿
  GitHub access token，再换短期 Copilot token；GitHub token 作为 refresh token 保存，
  `proxy-ep` 决定动态 API host，显式 `baseUrl`/`HEARTH_BASE_URL` 会覆盖它。
  设备码流程要求 `github.com:443` 可达；如果 `api.github.com` 能通而 `github.com`
  超时，`auth login` 会在设备码轮询处报连接超时，这不是 token 交换代码的问题。
  需要走代理时设置 `HTTPS_PROXY=http://host:port`（也认 `HTTP_PROXY`/`ALL_PROXY`）；
  只支持 `http://` 代理，不读取 Windows 的 WinHTTP/WinINET 系统代理设置，
  `https://` 代理会被明确拒绝而不是降级。环境代理自动绕过 loopback 并遵守
  `NO_PROXY`。
- `store.fsync`：`turn`（默认）或 `every`。`turn` 把写盘攒成每 64 条一次、并且每轮
  结束必落一次；`every` 每条都落。差别只在**未完成**的一轮遇到蓝屏/掉电时能丢多少，
  进程自己崩了不丢（字节已在页缓存里）。本机实测两者 append 吞吐差约 15 倍
  （[bench.md](bench.md)）。
- `cache.providers[]`：给内置表不认识的线路声明缓存行为，键是 host（忽略端口），
  一条声明**替换**该 host 的内置行：
  `{"host":"gateway.example.com","mode":"automatic|explicit|unknown",
  "scope":"shared|account|unknown","ttlMs":300000,"staticPrefix":true,
  "allowsHistoryRewrite":false}`。`allowsHistoryRewrite` 管的是「这条线路改历史之后
  还能命中吗」，默认 `false`——没量过就不要假定它宽容。`mode:"explicit"` 只在
  Anthropic Messages wire 上生效：system、最后一个工具、最后一条消息的最后一个内容块
  各打一个 `cache_control:{"type":"ephemeral"}` 断点；OpenAI 兼容、Gemini、Responses
  线路不会因为这一行多出任何字节。`api.anthropic.com` 内置为 `explicit`，其余私有的
  Messages 网关保持 `unknown`，要显式打开就自己声明并先量过。
- `cache.prune`：`{"enabled":false,"keepRecent":3,"maxOutputBytes":2048}`。开了以后
  每次请求会把**较旧**的工具结果截到 `maxOutputBytes` 字节，**只影响发出去的字节**，
  日志与 `tool/result` 一个字符都不改。线路声明 `allowsHistoryRewrite:false` 时它
  拒绝执行，并在 `request/context.pruneBlocked` 上写明；`hearth trace` 会出一条
  `prune blocked on N requests (policy forbids history rewrite)`。
- `context`：`{"contextWindowTokens":0,"compactAtTokens":0,"reserveOutputTokens":4096,
  "maxOutputTokens":0,"imageTokens":2048}`。`0` 表示未知/不启用。窗口已知且没有显式
  `compactAtTokens` 时按 `(窗口 - reserve) * 80%` 得到压缩点；`maxOutputTokens > 0`
  会随每次请求发给 provider。预算估算按 ASCII 3 字节/token、非 ASCII 1 字符/token、
  图片 2048 token、工具 schema 与 tool call 参数都计入；它是保守上界，不是账单。
  窗口未知时仍退回字节阈值 `compact_after_bytes`（默认 512 KiB）。
- 数据目录默认就是 home，典型内容：

  ```
  sessions/<id>.jsonl   会话日志，只追加
  index.db              SQLite 派生索引，删了能重建
  token                 界面用的 bearer token
  plugins/  skills/  experts/  workbenches/   各类扩展的扫描根
  ```

## 3. 数据模型：只追加事件日志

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

## 4. 单轮执行流程

1. **组装上下文**：工作台系统提示词 + 工作区根的 `AGENTS.md`（缺省回退 `CLAUDE.md`，
   上限 32 KiB，注入块带 `<!-- project instructions:AGENTS.md -->` 标记）+ 收窄后的
   工具表 + 日志投影（含压缩块）+ 技能与专家名册 + 目标。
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

本构建在本地无条件注册的固定十八件（`GET /api/capabilities` 返回这份无条件清单）；`--ssh-fs` 把文件工具换成远端实现，成员另算：

| 工具 | 做什么 |
| --- | --- |
| `fs_read` | 读工作区里的文件；可对一次工作区外读取请求审批 |
| `fs_write` | 写工作区里的文件；可对一次工作区外写入请求审批；写盘前自动快照 |
| `fs_edit` | 按精确匹配替换文件里的一段文字；可对一次工作区外修改请求审批；写盘前自动快照 |
| `fs_apply_patch` | 用 Codex 风格补丁协调地改多个文件；先试应用，全部通过才写盘；路径必须留在工作区；写盘前自动快照 |
| `fs_glob` | 按通配符找文件；可对一次工作区外搜索请求审批 |
| `fs_grep` | 按正则搜索文件内容；可对一次工作区外搜索请求审批 |
| `read_image` | 把一张图片读进对话；可对一次工作区外读取请求审批 |
| `read_pdf` | 提取 PDF 的文本层，可用 `pages` 选页、`max_chars` 限预算；加密文件拒绝，扫描件明确说没有文本；不做 OCR、解密或页面渲染 |
| `read_media` | 读音频/视频的容器、时长、编码与分辨率（WAV/MP3/FLAC/OGG/MP4/MOV/M4A）；`frames` 需操作者 ffmpeg（1–12 张，单帧 ≤8 MiB、合计 ≤16 MiB），`transcript` 需 `HEARTH_ASR_CMD`，缺引擎时明确报不可用，受限模式下这两个动作会 ask；`attach` 把整个文件（≤8 MiB）作为 Audio/Video part 交给支持的线路 |
| `shell` | 在工作区里跑一条命令；可请求一次审批后的无沙箱执行，输出受截断限制 |
| `todo_write` | 维护本轮的任务清单 |
| `progress` | 给操作者写一行长任务进展；只进会话日志，不进下一轮的模型历史 |
| `environment` | 读 `.hearth/environment.json` 里声明的 setup / maintenance / verify 命令，只读不执行 |
| `verify` | 真正运行 `.hearth/environment.json` 的 verify.test/lint/build；失败返回 `verify_failed`，声明存在但所选组没有命令返回 `verify_unavailable`，缺清单返回 `ok` 且 `meta.verified=false`，都不把“没声明”说成通过；`--ssh-fs` 下从远端读同一份清单并在远端执行 |
| `present` | 把一个文件交给操作者（登记路径，不改内容） |
| `worktree` | 在 git 里建、列、删、合并、回收工作树；`merge` 要求父/子树 clean，`reclaim` 只删已合并且 clean 的树；同时识别 `<dataDir>/worktrees` 下的子代理工作树，合并/回收按子树的真实分支名操作 |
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

`verify.afterEdit=true` 时，`fs_write`、`fs_edit`、`fs_apply_patch` 成功后会再走一次同一个
`verify` 工具；`verify.only` 默认 `test`，可选 `all`/`test`/`lint`/`build`。验证输出附在编辑
结果后面，验证失败不会把已经成功的编辑改写成失败；没有 `.hearth/environment.json` 时只记
`meta.autoVerify.ran=false`，不制造一条“已通过”。子代理与 team worker 也继承这个行为，但只在
子代理自己的工具过滤结果里仍然有 `verify` 时；如果 persona/descriptor 没允许 `verify`，它不会
绕过过滤去跑。这是操作者显式打开的选项，默认关闭。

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
| `computer` | Windows + `full-access`；主屏抓屏、窗口枚举/聚焦与鼠标键盘输入 |
| `web_fetch` | 配置了 `net` |
| `web_search` | 配置了搜索提供方 |
| 子代理桥（`subagent` / `team`） | 注册了 runner |

`job` 默认仍是进程内的：manifest 与日志留在 `.hearth/jobs/`，harness 重启后只能把它们
读成 `orphaned`。要在命令之间保住活句柄，显式启动一个工作区宿主：

```text
hearth job daemon --workspace <dir> --sandbox <mode> [--detach]
hearth job stop --workspace <dir>
```

它在 `.hearth/jobs/daemon.json` 写 pid 与每秒心跳，并消费 `.hearth/jobs/requests/`
下的请求。只要 pid 活着、心跳不超过五秒，同一工作区、同一 sandbox 名的 `job`
start/kill 就提交给它，后续 harness 能看到 running→killed 的真实状态。它不会自动
启动，也没有崩溃重启；心跳过期或进程死了，job 又回到“只能读日志”的状态。
`hearth job stop` 写一个 `stop` 请求并最多等五秒看 pid 退出；超时会说明请求
可能之后仍被执行，不会谎称已经停下。
`--detach` 只在 Windows 实现。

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

`computer` 与 `pty` 同一道门：Windows + `full-access`，有一层远端文件面时不注册。动作是
`windows`/`focus`/`screenshot`/`move`/`click`/`scroll`/`type`/`key`；`windows` 列出可见顶层
窗口的 handle、标题、进程号、矩形与最小化状态（最多 200 条），`focus` 按 handle 尝试切前台，
Windows 拒绝时返回 `computer_failed` 而不是假装成功。`screenshot` 把主屏写成
`<workspace>/.hearth/screenshots/screen-<time>-<n>.bmp`（32 位 BMP），返回 `path` 与像素尺寸，
可用 `read_image` 读回。坐标是主屏物理像素；越界坐标在输入前拒绝。`click` 可选
`left`/`right`/`middle` 与 `double`，`scroll` 的 `amount` 是滚轮格数（正数向上，±100 内），
`key` 接受 `ENTER`、`TAB`、`ESC`、方向键、`F1`-`F12`、单字母/数字以及 `CTRL+S` 这类组合。
GDI 或 `SendInput` 失败会返回 `computer_failed`，不会静默当成成功。多显示器和按窗口截图
尚未实现。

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
`pr` 的 `verify.remote` 同样记录目标。**默认 `--ssh`** 下 `fs_*`、`read_image`、`read_media`、`read_pdf`、`worktree` 仍然只
操作本地工作区；因此远端目录必须是一棵**双方都可写、实时共享**的树：共享挂载（SMB/NFS/SSHFS/Docker
bind）或正在运行的双向同步，一次性 clone 不算。启动时（`verify --dry-run` 除外）会在两边 `.hearth/`
各写一个一次性标记并互相读回；任一方向看不见、或任一侧只读/不可写，就在第一轮前退 `1`，
只读远端树明确不被支持。`hearth verify --remote-check --ssh … --ssh-workspace …` 可以单独
做同一项探测并退出，不要求 environment 清单。接法与失败模式见
[19-adr-remote-workspace.md](19-adr-remote-workspace.md)。

`hearth chat --ssh-fs` 与 `hearth web --ssh-fs` 是另一种模式：`chat` 把 `fs_read`、`fs_write`、
`fs_edit`、`fs_glob`、`fs_grep` 五个工具换成远端后端，并补上远端 `read_image`、`read_media`、`environment`、
`present` 与 `worktree`，直接读写 `--ssh-workspace`，不再要求本地共享树；`web` 还把文件树、打开/保存/还原、
diff、搜索与浏览器终端接到同一棵远端树，所以面板里看到的文件就是模型 `fs_*` 改的文件。远端
`read_image` 读 8 MiB 内的图片，下一轮仍从远端按相对路径重读；远端 `read_media` 用同一套容器解析读远端文件
头尾，`attach` 可把 ≤8 MiB 整文件变成 audio/video part，但远端不跑 ffmpeg/ASR，`frames`/`transcript` 会明确拒绝；`present` 记录
`host:/workspace/...` 到本地 manifest，不复制字节；`worktree` 用远端 `git` 在
`.hearth/worktrees/<name>` 建 checkout，模型要用 `shell` `cd` 进去（`fs_*` 的活动根不变）。它要求
`--ssh`、`--ssh-workspace` 与 `--sandbox full-access`；启动时只检查远端目录可写
（`check_remote_workspace`），失败退 `1`。远端模式的工具集不注册本地 `fs_*`、`read_image`、`read_media`、`read_pdf`、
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

`fs_read`/`fs_write`/`fs_edit`/`fs_glob`/`fs_grep`/`read_image`/`read_media`/`read_pdf` 也接受 `escalate:true`，但只在
路径确实位于 workspace 外时才有意义：`workspace-write` 会把这一次调用变成一次审批，批准后只
打开命令行给出的那个路径；工作区内的路径带这个 flag 不会弹窗。`read-only` 不会因为升级而获得
写权限；`full-access` 不再给文件工具留第二道 containment——策略允许后执行器直接给这八种路径
工具无界证明，与 `shell` 的完全放开一致，也不会弹审批。界面在这一条审批上标“工作区外访问”。
没有审批证明时，工具返回 `escalation_requires_approval`，不读也不写。`read_image` 获批后读到的
外路径图片，下一轮仍能按日志里的绝对路径重新读出来；`read_pdf` 对工作区外 PDF 走同一份证明，
但不产生需要下一轮重读的像素。`read_media` 的元数据读取走同一份证明；抽帧/转写仍只运行操作者
配置的引擎，不因这次审批获得新的命令执行权；受限模式下这两个动作本身还会先触发一次 ask。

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
- **任务清单**：`todo_write` 只维护本轮清单，不进会话日志。进展更新不同：`progress`
  追加一条 `progress/update` 日志行，界面在阅读列画成细行，但**不**回放进模型历史——
  模型看到的只是工具结果本身。

### 5.5 技能、专家、MCP、插件、市场

| 能力 | 是什么 | 怎么用 |
| --- | --- | --- |
| 技能 | `SKILL.md`（frontmatter + 正文），**只在被要时才加载正文** | 随树发布的在 `skills/`；扫描根来自配置 |
| 专家 / 团队 | Markdown 写的名册，描述一个 persona 或一组 persona | `hearth expert list|show` |
| MCP | 外部工具服务器，stdio 与 Streamable HTTP 两种传输 | 配置 `mcp.servers` |
| 插件 | 目录 + `plugin.json`（`name`/`version`/`runtime`/`entry`），讲 stdio JSON-RPC | `hearth plugin new|list|start|stop|call|doctor`；协议见 `crates/plugin/PROTOCOL.md` |
| 市场 | 带摘要校验的安装、能发现篡改的卸载 | `hearth market ...`；版本要求写**精确版本或 `*`**，区间被故意拒绝 |

技能与插件都是**数据不是代码**：技能不许 import 任何 crate；插件不启动就不跑它的代码。

- **MCP 变更通知**：服务器声明 `resources.subscribe` 或任一 `listChanged` 时，会多一个
  `mcp__<server>__changes` 工具。`action=poll` 取走本进程排队的通知；`subscribe` /
  `unsubscribe` 只在 `resources.subscribe` 已声明时发出请求，否则是带 `resources.subscribe`
  名字的协议错误。通知队列有界（128 条，最旧先丢；单条参数超过 64 KiB 被替换成截断标记），只在本进程
  内存里。服务器声明任一 `listChanged` 时还会多一个 `mcp__<server>__refresh` 工具：
  `tools/list_changed`、`resources/list_changed`、`prompts/list_changed` 之后调用它，
  只重读声明过的那几张列表。新增的工具从**下一次模型请求**起进入工具表，撤下的工具立刻从
  注册表消失；已有工具的描述和 schema 一起更新。资源/提示词桥工具也按最新列表重建或移除
  （列表变空时桥工具消失），它们的枚举与描述从下一次请求起生效。没声明 `listChanged` 的
  面仍固定在启动时；一个都没声明的 server 不会有 refresh 工具——一个只能失败的按钮比少一个按钮更糟。
  HTTP 传输在服务器声明变更面时，初始化后会开一条常驻 GET SSE 流；读线程把流里的通知放进同一个队列，
  流结束或读超时后按退避重连。服务器拒绝 GET（405/404/非 SSE）时不再重试，
  这类服务器仍只收集当次 POST SSE 流里的通知；已经错过的通知不会重放。

- **MCP OAuth**：给 HTTP server 写 `"oauth": {}` 就表示按 RFC 9728/8414 自动发现端点；
  也可以显式填 `authorizationUrl`/`tokenUrl`/`registrationUrl`/`clientId`/`scopes`。
  然后运行 `hearth mcp login <server>`（`--no-browser` 只打印 URL；`--manual` 打印
  URL 后释放回环端口，从 stdin 读完整 redirect URL，必须带匹配的 `state`），
  `hearth mcp status <server>` 看是否已登录，`hearth mcp logout <server>` 删 token。
  没有 `clientId` 时走 RFC 7591 动态注册；授权码流用回环回调 + PKCE S256，
  token 写到 `<dataDir>/mcp-oauth/<server>.json`（Unix `0600`，Windows DPAPI），
  过期前自动 refresh；刷新读写持有 `<token>.lock`，并发线程/进程只轮转一次 refresh token。`wiring` 只把 access token 作为 `Authorization: Bearer` 注入，
  token 不写进 `config.json`；发现失败或没有 token 时该 server 会在 notes 里被跳过，
  不会静默变成匿名请求。OAuth 只支持 `http` transport，stdio 配了会在启动校验时报错。

  ```json
  {
    "mcp": {
      "servers": [
        {
          "name": "remote",
          "url": "https://mcp.example.test/mcp",
          "oauth": {}
        }
      ]
    }
  }
  ```

### 5.6 子代理与团队

- **子代理**：一次委派跑在全新的子日志上，有深度上限与并发上限。
  `hearth subagent list|tree|resolve|timing|prompt|interrupt`，
  也可以进程外 worker 模式。设计见 [12-subagent-port.md](12-subagent-port.md)。
- **团队**：共享任务板 + 并行 worker，每个 worker 一个信箱；看板通过
  `GET /api/teams`、`GET /api/teams/{board}` 读。它不依赖某个 provider，也不依赖异步运行时。

### 5.7 上下文压缩

长会话会在 200 事件处压缩：旧区间变成一个有名字的块，块能还原、能按关键词搜到。
压缩失败会写 `compaction/summary-error`，而不是安静地留一段没人命名的区间。

配置了 `context.contextWindowTokens` 时，轮次开始前还会按保守 token 估算判断一次：
超过 `compactAtTokens`（默认窗口的 80% 减输出预留）就压缩。token 模式开启后不再用
512 KiB 字节阈值，避免小窗口模型压得太晚、大窗口模型压得太早。估算与压缩都只在
轮次边界发生，步内不重建历史。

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
**Web 终端里的交互式终端（ConPTY + 双向流）没有做**，理由在 [13-handover.md](13-handover.md)；
独立的 `pty` 工具只在 Windows + `full-access` 提供（§5.1）。

### 5.10 前缀缓存：声明、读数与测量

前缀缓存不是开关，是一条要守住的不变量：同一会话里相邻两次请求的字节前缀尽量不变，变了要被记账。
分三步用：

**① 声明。** 内置表认识 `api.openai.com`、`api.deepseek.com` 与 `api.anthropic.com`，其余线路默认 `unknown`——也就是「不知道，因此不许可改历史」。
给自建网关写一条（`host` 忽略端口；一条声明**整体替换**该 host 的内置行）：

```json
{"cache":{"providers":[{"host":"127.0.0.1:3425","mode":"automatic","scope":"unknown","allowsHistoryRewrite":false}]}}
```

`mode` 是 `automatic|explicit|unknown`，`scope` 是 `shared|account|unknown`；`ttlMs` 只在厂商给了明确寿命时才写，别把「通常 5–10 分钟」写成数字。
`explicit` 只对 Messages 线路有意义：`api.anthropic.com` 已内置 `explicit/account`，请求会在 system、最后一个工具、最后一条消息的最后一个内容块各打一个 `{"type":"ephemeral"}` 断点（最多三个）；`automatic` 与 `unknown` 的请求字节不变。`ephemeral` 是短寿命缓存（默认 5 分钟），隔太久再发会冷，本树目前不发续热请求。
`allowsHistoryRewrite` 管的是「这条线路改历史之后还能命中吗」，默认 `false`；打开它之前，先用下面第 ③ 步量出来。

**② 读数。** `hearth trace <sessionId>` 里和缓存有关的四行：

```
tokens input=21453 output=9 cacheRead=13824 cacheWrite=0 uncachedInput=7629 hit=0.64
cache policy automatic/unknown (127.0.0.1:3425); history rewrite not allowed
prefix 0 breaks  compaction 0  requests 3
prune 0 requests trimmed 0 results
```

- `hit` 只在供应商报了缓存拆分时才算（`cacheRead/(cacheRead+uncachedInput)`）；没报就整段不显示，不拿 `inputTokens` 当分母猜。
- `cache policy` 优先读日志里记下的三个成员，所以换一台没装同一份 `config.json` 的机器，同一份日志的结论不变。
- `prefix N breaks` 只回答「哪一步、什么变了」，不修任何东西；第一次断裂通常是工具表变化（`tools +present`）。
- `prune` 是请求属性：裁了几条、省多少字节、被策略拒了几次；日志里的工具结果一个字节都没动。

界面里对应的是 composer 上方统计条右侧的**只读**徽标（`缓存 自动/未知 · 裁剪 N 条`），悬停给线路、改历史许可与字节数；它不提供任何能改策略的控件。

**②′ 让前缀别断。** 同一会话连跑用 `--continue`（或 `--resume <id>`）；要同时跳过压缩并看前缀报告，加 `--cache-friendly`：

```bash
hearth chat --continue --cache-friendly "继续上一件事"
```

`--cache-friendly` 不选会话，只跳过压缩并比较上一条 `request/context` 的 `systemFingerprint` / `toolsFingerprint`：没变打印 `cache: prefix unchanged`，变了打印 `cache: prefix drift` 和第一处动过的指纹。动态内容（`AGENTS.md`、memory）在 system 末尾，工具表在同一会话里保持同一份，这两条是代码已经守住的；`--cache-friendly` 只是把「压缩改写历史」这个最大的本地漂移源关掉，并在发请求前把漂移说出来。

**③ 测量。** 要打开 `allowsHistoryRewrite`、或想知道一条线路的缓存能活多久，先量：

```bash
hearth cache probe --model <name> --wait 25m,30m,35m --yes
```

它先发一个本轮唯一的前缀（保证基线是写入），再按绝对偏移重发，用 `cacheRead > 0` 判暖，最后只输出一个括号：`ttl between 25m and 35m` 或 `ttl >= 35m`。
只给括号不给中点——中点是穿了衣服的猜测。不带 `--yes` 只打印计划并退出 2，避免误花 token。
一条线路的数字不能搬到另一条线路上用。

## 6. 对外接口

### 6.1 CLI

| 命令 | 做什么 |
| --- | --- |
| `hearth --version` | 打印版本（快速路径，不读配置） |
| `hearth chat [flags] [prompt]` | 跑一轮并把答案流到 stdout |
| `hearth web [flags]` | 在 loopback 上开浏览器界面 |
| `hearth session fork|archive` | 在某个 seq 处分叉；标记会话不再开新工作 |
| `hearth trace <sessionId>` | 只读汇总一份会话日志：工具、错误、token、序号缺口与时间线（`--json` / `--summary`） |
| `hearth cache probe` | 量一条线路的前缀缓存寿命：先发一个固定前缀，再按 `--wait 25m,30m,35m` 重发同一个前缀，用 `cacheRead` 判定冷暖，输出 `ttl between X and Y` 括号。**会真实花 token**，不带 `--yes` 只打印计划并退出 2 |
| `hearth eval [flags]` | 跑脚本化的确定性 agent 循环评测（`--json` / `--list` / `--task` / `--keep`）；`--live [--model <id>] [--live-task <n>]` 改用配置里的真实 provider 冒烟 |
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

`POST .../messages` 的 `attachments` 接受 `file`、`image`、`audio`、`video`、`diff`；后四类携带
base64 `data`，服务端解码后写进 `<dataDir>/blobs/`，事件只留引用。单附件解码后 ≤8 MiB
（编码后 ≤11 MiB 字符），整条消息合计 ≤8 MiB，请求体 ≤16 MiB。CLI 在重建这一轮时把
image/audio/video 还原成 `ContentPart`，`diff` 仍按文本引用处理。Web 的附件选择器接受
`image/*`、`audio/*`、`video/*` 与 `.diff`/`.patch`。

### 6.3 协议与认证

- 除健康检查外的 API 要 `Authorization: Bearer <token>`。
- 部分端点（如 `/api/capabilities`）还要求 `X-Hearth-Protocol: 1` 与**同源** `Origin`，
  否则 400。
- WS 升级需要子协议或协议头。
- `hearth_net` 从 `HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY` 读取的代理会自动绕过 loopback；
  只有显式传入的 `ClientOptions.proxy` 才会把 loopback 请求也交给代理。

## 7. 界面

浏览器界面在 `web/`：React 19 + TypeScript + Vite，**没有 UI 框架、没有 CSS 框架**，
虚拟化自己写。构建产物 `web/dist` 被编进二进制。

| 面板 | 组件（`web/src/components/`） | 做什么 |
| --- | --- | --- |
| 左栏 | `ChatViewHost`、`SessionHeader` | 会话列表、新建、搜索 |
| 聊天流 | `ChatFlow`、`Transcript`、`ChatAssistantMessage`、`ChatProcessGroup` | 消息、思考要点、产物卡、虚拟滚动 |
| 统计条 | `ChatStatsBar` | composer 上方的轮/步、模型与工具用时、token 用量与缓存命中；右侧一枚**只读**缓存徽标（策略、裁剪条数、被拒），悬停给线路、改历史许可与字节数 |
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

### 8.1 26 个产品 crate，四层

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
| L3 | `runtime` | 可复用装配层：桥、上下文工具与 tool wiring |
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

`web/package.json`：React 19.3.1、TypeScript 7.0.2、Vite 8.3.8、vitest 5.1.0、Monaco 0.54、`@tanstack/react-virtual`；除字体资源外只有四项功能依赖。界面不引入 UI 框架或 CSS 框架是一项决策，不是疏忽：要加功能依赖得先有决策记录。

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
| `cargo test --workspace --offline`（`check.ps1` 内） | 聚合 **2303 passed / 0 failed / 12 ignored** |
| `cd web; npx vitest run` | **112 files / 1086 tests passed** |
| `npx tsc --noEmit` | 干净 |
| `cargo build --release -p hearth-cli --offline` | 67.7s；`bin/hearth.exe` 与 `target/release/hearth.exe` SHA-256 一致 |

2026-12-02 把工具链抬到 Rust 1.100.1 / Node 26.14.0 后，重新跑了真实 home 下的 e2e：12/12；完整 `cargo test --workspace --offline --no-fail-fast` 的 151 个 test result 全部 `ok`、0 failed；`cargo fmt --check` 与 `cargo clippy --workspace --all-targets -- -D warnings` 通过。这是主动抬高 MSRV，不是依赖倒逼，依赖树里旧的 1.89/1.88 下限仍在。Rust 1.100.0 → 1.100.1 的 9 项 bench 各 3 轮（`event_roundtrip` 10 轮）没有可测提升，差异都在噪声内，也没有回退；测法与数据见 [bench.md](bench.md)。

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

- `ci.yml`：每次推送都跑；Windows 与 Ubuntu 上跑 1.100.1 这个下限，lint 跑当前 stable，web 跑 Node 26.14.0。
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

## 11. 边界与未实现项

这份说明书同样要说清**没做什么**：

- **Web 终端里的交互式终端**没有做。Web 终端只是一次一条命令；要 ConPTY + 双向流，而且一条能跑任意命令的
  UI 通路必须先过策略与审批。独立的 `pty` 工具见 §5.1，不是默认 shell。
- **工作台前端**已进阶段一/二：停靠 chrome、手稿页、设置页、计划条与改动页都已接线；仍未做的是中列对话的完整 DSH 重写与词条收编（[15-workbenches.md](15-workbenches.md) §8）。
- **纯 Rust 文档写出器**是 [09-platform-tier.md](09-platform-tier.md) 里刻意没做的非目标。
- **office 的格式转换**不可用（doctor 报 `convert=missing`），需要 LibreOffice。
- **pty** 只在 Windows + `full-access` 提供，不是默认 shell；受限模式没有交互式终端。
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
