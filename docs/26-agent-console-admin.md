# 26 Agent 控制台：管理面缺口与第一批实施

**状态：第一批已实现（2026-12-02）；其余缺口待做**

[25 号任务书](25-agent-console.md) 把 `web/` 从单会话监督台补成了 Agent 控制台，
但它把范围锁在“派活、监督、验收、控制、复用”五个闭环里。随后对前端与后端的
审计回答了另一个问题：**作为单机本地 Agent 控制台，核心闭环完整；作为全功能
Agent 产品，不完整。** 这篇不是把审计结论再抄一遍，而是把缺口变成一张有先后、
有边界、有验收办法的施工图，并记录第一批已经落地的两条写路径。

判断标准只有一句：**界面上的每个按钮，都必须对应一条服务端已经证明的写路径或
一份已经存在的持久状态。** 没有路由就不画按钮，没有持久化就不假装它会被记住。

## 1. 缺口矩阵

| 缺口 | 现在有什么 | 本批 | 为什么 |
| --- | --- | --- | --- |
| 目标创建 / 结束 | `GET /api/sessions/{id}/goal` 只读；`hearth goal start/end` 能写日志 | **做** | 目标本来就是 `goal/*` 事件，写路径可以复用日志锁与现有折叠，不需要新的信任边界 |
| 定时任务创建 / 删除 | `GET /api/schedules` 只读；`hearth schedule add/remove` 能写注册表 | **做** | 注册表是 `hearth-schedule` 已有的 `tasks.json`，读写同一份数据，失败可回滚 |
| Provider / 模型账号管理 | CLI 有登录、密钥、OAuth；设置页只读 | 不做 | 浏览器收 API key、跑 OAuth 回调、落 OS keychain 是三件新的安全工程；没有设计前不做“看起来能登录”的表单 |
| Skills / MCP 安装与启停 | 有发现与运行时接入；设置页只读 | 不做 | 没有写接口；安装要处理来源、版本、校验与卸载，属于市场/插件协议 |
| PR / CI / review queue | `hearth pr`、`hearth verify` 在 CLI 有 | 不做 | 浏览器不能直接调用 CLI；要新增 GitHub 凭据、任务状态与 review 存储 |
| 每会话 worktree | `worktree` 工具可由 agent 调用 | 不做 | 创建、列出、合并、回收需要会话级 worktree 路由与容量/排队协议 |
| Team 控制 | `GET /api/teams`、`GET /api/teams/{board}` 只读 | 不做 | 工作板可读；派工与停止要接 `team run` 的 worker 生命周期，不能只加一个按钮 |
| Checkpoint / 文件级回滚 | `checkpoint` 工具写 `.hearth/checkpoints`；`/fork` 是会话级 | 不做 | 快照格式与恢复逻辑在 `hearth-tool`，要先把“列出/恢复”抽成服务端可用的边界 |
| Memory / 子代理控制 | 记忆读写路由已有；子代理只有只读树 | 不做 | 记忆面板已在预览壳；子代理派发/中断需要 runner 协议，不能在浏览器里伪造 |
| 消息队列界面 | `steer` 与持久 inbox 有 | 不做 | 没有队列查看、排序、暂停的路由；`steer` 不是 durable queue |

## 2. 第一批：目标与定时任务

### 2.1 目标

目标不是服务器状态，而是会话日志里的三行事件：`goal/created`、`goal/continued`、
`goal/ended`。本批新增两条写路由，仍然只追加事件，不重写日志：

| 方法 | 路径 | 请求 | 成功 | 失败 |
| --- | --- | --- | --- | --- |
| `POST` | `/api/sessions/{id}/goal` | `{ "text": "...", "maxRounds": 10 }`（`maxRounds` 可省，默认 10） | `201` + `{ "goal": {...} }` | 404 会话不存在；409 已有进行中的目标；422 文本为空、轮数为 0 或没有正文；400 文本超限或缺少 `text` 成员 |
| `POST` | `/api/sessions/{id}/goal/end` | `{ "reason": "complete" \| "blocked" \| "cancelled", "note": "..." }`（`note` 可省） | `200` + `{ "goal": {...} }` | 404 会话不存在；409 没有进行中的目标；422 原因不认识；400 备注超限 |

规则：

1. **一次只开一个目标。** 已经有 `active` 目标时，第二次创建是 409，不是悄悄把
   前一个目标覆盖掉。目标结束后可以再开一个新目标；折叠取最近的 `goal/created`。
2. **结束只写 `goal/ended`。** `complete`、`blocked`、`cancelled` 是操作者能说的
   三个词；`exhausted` 是循环自己的预算结论，不由界面代写。
3. **创建目标不会自动开一轮。** 它只记录“接下来要往哪走”；下一轮仍由用户发消息、
   CLI 的 goal 回合或既有 runner 触发。界面不把“记录”说成“已开始执行”。
4. **检查与追加在同一把会话锁里。** 两个并发的“开始目标”不能都看到“没有目标”
   然后各写一行；锁内读折叠、锁内追加，和 `rename` / `archive` 的写法一致。
5. **事件仍是唯一真相。** 成功响应里的 `goal` 是追加后重新折叠出来的，不是处理器
   自己拼的视图；刷新、重启、fork 后读者看到的都是同一份日志。

### 2.2 定时任务

定时任务注册表是 `<dataDir>/schedule/tasks.json`，CLI 与 HTTP 读写同一份文件。
本批新增：

| 方法 | 路径 | 请求 | 成功 | 失败 |
| --- | --- | --- | --- | --- |
| `POST` | `/api/schedules` | `{ "rule": "FREQ=DAILY;BYHOUR=9;BYMINUTE=0", "prompt": "...", "target": "s_..." }`（`target`、`startMs` 可省） | `201` + 完整 `GET /api/schedules` 报告 | 422 规则解析失败、规则或提示为空、`startMs` 为负；409 注册表拒绝；500 注册表读写失败 |
| `DELETE` | `/api/schedules/{id}` | 无 | `200` + 完整报告 | 404 没有这个任务；500 注册表读写失败 |

规则：

1. **先解析，再落盘。** 与 `hearth schedule add` 一样，规则解析失败时一个字节都不写；
   一条永远无法触发的规则比没有规则更糟。
2. **写后返回完整报告。** 创建/删除都复用只读路由的 `report()`，客户端不需要再发
   一次 GET，也不会看到“写成功但列表还是旧的”的中间态。
3. **`nextMs: null` 是事实。** 规则没有下一次触发时仍然是 `null`，不是错误；报告
   里的诊断行原样显示，不解析成 UI 状态。
4. **Web 只管理，不触发。** 触发仍由 `hearth schedule run`（或外部定时器）负责；
   本批不新增“立即运行”按钮，因为那需要一条会开启对话的 POST，超出“管理注册表”
   的边界。
5. **目标是可选的。** 界面默认把新任务指向当前会话；注册表本身允许没有 target，
   由 CLI 的 tick 决定新建会话还是继续已有会话。

## 3. 设计约束

1. **不新增秘密的落点。** 本批不读写 API key、OAuth token 或 provider 配置。
   浏览器已有的 token 只用于本地 API 鉴权，不进入任何新表单。
2. **写路径必须有 Origin / 协议头检查。** 两条 POST 与 DELETE 都走现有
   `prepare_post` 的同一套检查；没有绕过，也没有“本地所以不用检查”。
3. **错误要能分辨。** 409 是“状态冲突”（已有目标 / 没有目标），422 是“请求本身
   不成立”，500 是“磁盘或注册表坏了”。界面按状态给出不同的下一步，不把三者
   都写成“操作失败”。
4. **不抬高首屏预算。** 目标面板与定时任务表单都在现有懒加载的
   `SessionUtilities` chunk 里；不为两个表单新增 eager import 或 npm 依赖。
5. **测试用真实 HTTP。** 路由测试走 loopback 监听与真实 token，不直接调用处理器；
   组件测试只证明界面行为，不替代服务端契约。

## 4. 这一批明确不做

| 看起来顺手的事 | 为什么不做 |
| --- | --- |
| 在设置页填 API key / 点“登录” | 需要先决定密钥落在哪里（OS keychain / DPAPI）、OAuth 回调怎么把 code 交回本地进程、如何避免 CSRF 与日志泄漏；没有这些设计，表单只会制造新的明文秘密 |
| 从界面安装/删除 Skill 或 MCP | 需要来源校验、版本、卸载与失败回滚；当前只有发现与运行时接入 |
| PR / CI / review 面板 | CLI 已有 `hearth pr` / `verify`，但浏览器没有对应路由；先做只会是一个调用不了的按钮 |
| 每会话 worktree 管理 | 创建/合并/回收是 Git 与容量问题，不是前端状态问题 |
| 文件级 rewind | checkpoint 是工具侧快照，还没有“列出/恢复到某个 id”的 HTTP 契约 |
| Team 派工与停止 | 工作板可读，但 worker 生命周期没有控制路由 |
| 消息队列查看/暂停 | `steer` 是进程内注入，不是 durable queue |

## 5. 下一批的顺序

按“能复用已有持久状态、且不引入新秘密”的原则排：

1. **Provider / 模型只读状态 + 切换已有线路。** 先让设置页说清当前 provider、
   model、认证方式和可用线路；写密钥仍留在 CLI，直到 keychain 与 OAuth 回调设计
   落地。
2. **Checkpoint 列表与恢复。** 把 `checkpoint::list/restore` 从工具 crate 抽到
   服务端可调用的边界，先做“列出 + 恢复一个快照”，再做文件级预览。
3. **Worktree 管理。** 在会话级路由里列出/创建/回收，先只支持本地 Git，再接远端。
4. **PR / verify 结果面板。** 先把 CLI 的 JSON 结果做成只读面板；创建 PR 仍由
   CLI 执行，直到凭据与审批边界确定。
5. **Team / 子代理 / 队列控制。** 这些都需要 runner 生命周期协议，放在最后，
   避免前端先画出无法停止的“运行中”。

## 6. 完成定义

- `POST /goal`、`POST /goal/end`、`POST /schedules`、`DELETE /schedules/{id}` 在
  `crates/server/src/routes.rs` 有行，`crates/server/tests/routes_table.rs` 全部能问到。
- 目标：空文本、0 轮、重复开始、无目标结束、未知原因都有测试；成功路径读回
  的事件与 `GET /goal` 一致。
- 定时任务：非法规则不落盘、创建后列表出现、删除后列表消失、删除不存在的 id
  是 404；注册表损坏仍是诊断而不是 500/空列表混淆。
- 前端：目标面板能创建/结束并刷新父级 chip；定时面板能创建/删除并刷新列表；
  失败显示服务端句子；没有目标/没有任务时各自说自己的话。
- `npm run typecheck`、`npx vitest run`、`npm run build`、相关 `cargo test`
  全绿；没跑过的门禁不写成通过。

## 7. 验收记录

### 2026-12-02 第一批

| 项 | 命令 | 结果 |
| --- | --- | --- |
| 文档计数 | `node scripts/check-doc-counts.cjs` | `ok (26 crates, 31 docs, 40 event types, 39/57/8 conformance files)` |
| 文档链接 | `node scripts/check-links.cjs` | `418 relative links and 1145 backticked paths in 139 files`，全部解析 |
| 译文结构 | `node scripts/check-translations.cjs` | 3 对译文结构一致 |
| 格式 | `cargo fmt --all --check` | 通过 |
| Clippy | `cargo clippy --offline --workspace --all-targets -- -D warnings` | 通过；本机需先设 `RUSTC_STAGE=1`，见下 |
| 服务端测试 | `cargo test --offline -p hearth-server --tests` | 24 个测试二进制、245 条测试，0 失败 |
| 新增路由测试 | `cargo test --offline -p hearth-server --test goal_route --test schedule_route --test routes_table --test http_conformance` | goal 12、schedule 8、routes 3、conformance 3 全过 |
| 前端测试 | `cd web; npx vitest run` | 118 个文件、1141 条测试全绿 |
| 前端类型与构建 | `npm run typecheck`、`npm run build`、`npm run audit:i18n` | 通过；eager 682819 raw / 213105 gzip，未超预算 |
| 浏览器门禁 | `node tests/browser/check.mjs --binary D:\hearth-target-p1\debug\hearth.exe` | 13/13 PASS，含 `goal panel open close` |

浏览器证据：`audit/browser-gate/browser-gate-2026-12-02_05-10-24-975-1440.png`
与 `...-700.png`；门禁在关闭目标面板之后截图，所以截图证明的是外壳与窄屏，
目标面板本身由 `PASS goal panel open close` 的文本断言证明。

**本机环境注记。** `proc-macro2 v1.0.107` 的构建脚本在当前 Windows 主机上清理
`OUT_DIR/probe` 时会报 `目录不是空的 (os error 145)`，全新 target 与已有 target 都
复现。设置 `RUSTC_STAGE=1` 让它的探测短路后，Clippy 与服务端全量测试都能跑完；
这不是仓库改动，也不改变 lint 或测试的判据。不设该变量时，不能把这两项写成通过。
