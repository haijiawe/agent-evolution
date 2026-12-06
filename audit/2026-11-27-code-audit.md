# agent-evolution 代码审查与架构评估报告

- 审计对象：`E:\GitHub\我的项目\agent-evolution-master`（本地 git，`master`，无 remote）
- 审计日期：2026-11-27
- 审计方式：只读代码审查 + 本机真实门禁复跑 + 静态扫描 + 基准推算；**审计阶段未改动仓库内任何源码**（修复在审计后另行进行，见 `audit/2026-11-27-fix-log.md`）
- 配套台账：`audit/2026-11-27-findings.csv`（逐条 ID、位置、证据、建议、验证方式）
- 修复进展（2026-11-28，结案后补齐）：24 条全部处置完成，0 条保持、0 条未做；24 条已修复或已拍板（M-09 的最终决策是“CLI 暴露 schema、HTTP 明确不暴露”，不是漏做；L-05 用懒加载与源码级首屏测试收口；L-08 已把 `server.rs` 从 5053 行拆到 830 行）。逐条证据与门禁在 `audit/2026-11-27-fix-log.md` §14–§20。另在真实浏览器复验中修掉 M-04 抽屉在 `<1280px` 被 Morrow 媒体查询隐藏的遮挡缺陷（§20），不改变 24 条台账计数。**本报告正文保留下文“审计时快照”的结论，不随修复回写。**

## 0. 结论摘要

**总体判断：这是一棵工程纪律很强、边界清楚的 pre-1.0 代码树。主要风险不在 lint 或测试，而在“日志读写路径没有复用 `agent-evolution-session` 已经写好的高效原语”，以及“契约声明、实现、文档之间缺少自动对账”。**

综合评分 **8.0/10**；架构边界 **8.6/10**，可维护性 **6.8/10**。

五个高优先级问题：

1. **server 的 fold / events 路径绕过 v2 版本门禁**：同一进程里三种读法对 `v != 1` 的处理互相矛盾，违反 AGENTS 法则 2。
2. **每个事件 append 都重新 `Store::open` 并全量扫描日志**，还持有全局 append 锁；10k 事件下每事件至少 66 ms，100k 时源码自述 1.8 s。
3. **WebSocket 每 25 ms 全量 `read_to_string` + parse**：打开一个长会话页签就能打满一个核，而且永远追不上写入。
4. **跨进程写同一日志没有锁**：`goal` 的 CAS 是“读—判断—写”的 TOCTOU，现有测试是顺序执行而不是并发，文档“两个 CLI 进程只有一个赢”的声明不成立。
5. **“记忆”没有接进模型**：只有手写笔记本、HTTP 路由和一个 Morrow 面板；`agent` / `tool` / `cli` 对 memory 零引用，模型既没有工具也没有 prompt 注入。

一句话：**不是缺功能，而是已有能力没有接到正确路径，或者没有兑现对外承诺。**

## 1. 审计范围与证据

### 1.1 规模

| 项 | 实测 |
| --- | --- |
| crate | 25 个（L0 2、L1 7、L2 14、L3 2） |
| Rust | 301 个 `.rs`，123,399 行（含测试） |
| Web | 323 个 `.ts/.tsx`，62,290 行 |
| 桌面壳 | `apps/desktop` 独立 workspace；`src/main.rs` 482 行 |
| 最大单文件 | `crates/server/src/server.rs` 5,053 行 |

### 1.2 门禁实测（本机 Windows，真实运行）

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --workspace --all-targets --offline -- -D warnings` | **0 warning，exit 0** |
| `cargo test --workspace --offline --no-fail-fast` | **1761 passed / 0 failed / 0 ignored**，132 个 test result 行，exit 0 |
| `cargo run -q -p archcheck --offline --` | `archcheck: ok (.)` |
| `node scripts/check-translations.cjs` | `check 3 translation pair(s)`，结构匹配，exit 0 |
| `node scripts/check-links.cjs` | **exit 1**：`fatal: not a git repository`（脚本内部跑 `git ls-files`） |
| `web: npm run typecheck` | exit 0 |
| `web: npx vitest run` | **108 files / 1047 tests passed**，114.33 s，environment 67% |
| `web: npm run build` | exit 0，4.35 s（rolldown 警告 Monaco chunk > 500 KB） |
| `web: node scripts/bundle-budget.cjs` | exit 0：eager **197,036 gzip**（cap 614,400），total **1,451,501 gzip**（cap 1,638,400） |
| `agent-evolution --version` | `agent-evolution 0.0.0-dev (unknown) windows/amd64`（无 git，版本号 unknown） |
| `agent-evolution doctor` | 11 checks / 404 ms：见下 |

`agent-evolution doctor` 的关键行：

- `config` OK，data dir `C:\Users\MSUser\.agent-evolution` 可写
- `workspace` **WARN not a git repo**（"undo/diff features need it"）
- `git` OK `D:\Dev\Git\cmd\git.exe`
- `sandbox` OK：Windows AppContainer + job object，无出网 socket，1 GiB 进程 / 2 GiB job 内存，64 进程
- `disk` 73.9 GiB free
- `model` SKIP no model configured
- `mcp` SKIP
- `pty` SKIP（管道不是 pty，交互式程序不渲染）
- `office` WARN（docx / xlsx / pptx / convert 全 missing）

### 1.3 证据等级

| 等级 | 含义 | 本报告中的例子 |
| --- | --- | --- |
| confirmed | 读过具体代码，且能由现有测试/命令/契约用例交叉证明 | v2 绕过、三套 fold、协议漂移、死代码、文档数字 |
| inferred | 由已测基线 + 代码路径推算，未跑目标规模端到端 | 10k/100k 每事件 66 ms / 1.8 s、单连接 CPU 打满 |
| unknown | 没有证据，报告明确不结论 | 100k 端到端、RSS 峰值、覆盖率、桌面壳构建、macOS/Linux 沙箱 |

### 1.4 审计限制

- 该目录**没有 `.git`**（`Test-Path .git` = False），所以无法给出 revision、diff、提交归因；`scripts/check-links.cjs` 也因此失败。这是工作树快照的完整性缺陷，不是代码缺陷。
- `apps/desktop` 不在根 workspace（刻意，CI 不装 webkit2gtk），本次未构建桌面壳；桌面桥结论只基于源码与 IPC 注册表。
- 本机没有配置模型，未跑真实 turn；所有性能数字都来自 `scripts/bench/baseline.json` 与源码注释，不冒充端到端实测。
- 未创建 10 万事件 fixture，未测 100k 端到端延迟与 RSS；相关数字标为 inferred。

## 2. 现存的不足与待完善点

### 2.1 高优先级

#### H-01 server 的 fold / events 路径绕过 v2 版本门禁

**位置**：`crates/server/src/server.rs:1691-1693`、`:2605-2620`、`:2625-2641`；对照 `crates/session/src/store.rs:305-315`、`crates/server/src/search_route.rs:237-246`。

**证据**：

- `server.rs:1691-1693` 的注释写着 "A torn or foreign line is data we do not understand... Skipping is forward compatible"，随后 `if let Ok(event) = Event::parse_line(line)` 把 `UnsupportedVersion` 和其它解析错误一起静默跳过。
- `read_raw_events`（`server.rs:2605-2620`）只做 `serde_json::from_str::<Value>`，只检查 `seq`，**从不检查 `v`**；`read_raw_events_before`（`:2625-2641`）同样。
- `Store::open` 在 `store.rs:305-315` 对 `v != 1` 返回 `UnsupportedVersion` 并拒绝整份文件；`search_route.rs:237-246` 也明确注释 "Law 2: an unknown version is an error"，返回错误。
- 契约用例 `tests/conformance/cases/events/error_version_2.json` 的 `expect` 是 `error`，`errorContains` 是 `"unsupported event version"`。
- `docs/contracts/events-v1.md:1064-1065` 要求 "fail closed: refuse the record... do not partially apply it"；`:1072-1076` 进一步说明实现会整份文件拒绝。

**影响**：同一进程内，`GET /api/sessions`、fold、`GET /events`、WebSocket 会把 v2 日志当成“若干坏行”部分应用，`/api/search` 却返回错误。结果是列表按 v1 前缀折出半截会话（或整份被静默省略）、事件流把 v2 记录原样发给客户端、搜索与列表对同一份文件给出不同答案。这违反 AGENTS.md 法则 2，也违反冻结契约。

**修复**：在 `agent-evolution-session` 暴露**唯一**的读入口（`read_all` / `read_after`），遇到 `UnsupportedVersion` 一律返回错误；server 的 fold、list、events、WS 全部改走这个入口；新增集成测试：写入一条 `v:2` 前缀后，`GET /api/sessions` 必须返回契约已有的读失败错误（`500 log_read_failed`，或契约新增的 unsupported 状态），而不是 200 半截会话。

#### H-02 每个事件 append 都重新 `Store::open` 全量扫描，并持全局 append 锁

**位置**：`crates/server/src/server.rs:3876-3888`、`:830`、`:3891-3893`；`crates/session/src/store.rs:43-59`、`:153-202`。

**证据**：

- `append_locked` 每次都 `Store::open(path, default)`，而 `Store::open` 调 `scan_log`；`scan_log`（`store.rs:268-357`）`read_to_end` 整个文件并逐行 `serde_json::from_str` 求 `last_seq`。
- `append_lock` 是 `Shared` 上的**一个全局 `Mutex<()>`**（`server.rs:830`），所有 session 的 append 串行化；`accept_message` 在持锁期间还要先 `fold_session`（`:2968-2969`），再一次 turn_start + 一次 user_message（`:3032`、`:3042`）。
- `Store::read_after`（`store.rs:153-202`）已经存在，注释明确说 "A resident process that folds the log once per turn needs only the tail, and at 100k events the difference is 1.8 s of work"；server 没有用它。
- 基线：Windows `session_replay_10k` = **148,230 events/s**（`scripts/bench/baseline.json:100-106`），10,000 × 3,800 字节（`docs/bench.md:29`）≈ **67 ms/次全量扫描**；`session_append_fsync` = **4,353/s**（≈0.23 ms/次，同一 Store 句柄）。
- 按 30 个事件/回合估算：10k 事件时 30 × 67 ms ≈ **2.0 s** 纯 I/O；100k 时按源码自述 1.8 s/次 ≈ **54 s/回合**。同一 Store 追加是 0.23 ms，reopen 路径慢 **约 300 倍**（10k 时 67/0.23）。
- 因为锁是全局的，一个长会话的每次 append 都会阻塞其它所有会话的 append；不是“这个会话慢”，是“整个进程慢”。

**影响**：会话越长越慢，呈 O(n²)（每个事件都扫一遍全日志）；多会话互相拖死；100k 事件日志单次请求峰值至少读取 380 MB。

**修复**：server 内按 session 缓存一个 `Store` 与 `last_seq`，append 只 `store.append(event)`，不再 `open`；读尾部用 `read_after(cursor)`；把 `append_lock` 改为每 session 一把锁（或 `DashMap` 式分片）；跨进程再用文件锁（见 H-04）。基准新增 `server_turn_10k` / `server_stream_tail_10k`，断言每回合 `Store::open` 调用次数为 0（warm 后）。

#### H-03 WebSocket 每 25 ms 全量重读日志

**位置**：`crates/server/src/api.rs:206`（`poll_interval = 25ms`）、`crates/server/src/server.rs:4702`、`:4768`、`:2606`、`:2625-2641`。

**证据**：

- `run_stream` 连接建立时 `read_raw_events(&state.path, after, usize::MAX)` 把 `after` 之后的**全部**事件逐帧发完（`server.rs:4702-4715`）；`after=0` 时就是整份日志。
- 之后每 25 ms 循环顶部 `read_raw_events(&state.path, cursor, usize::MAX)`（`:4768`），每次 `fs::read_to_string` 整份文件并逐行 parse（`:2606-2620`）。
- 10k × 3.8 KB = 38 MB，一次读 67 ms > 25 ms 的轮询预算；100k 时 380 MB / 1.8 s，单连接就是持续满核，且每次读到的“新事件”相对于读取成本可以忽略。
- `read_raw_events_before`（`:2625-2641`）先解析**全部** `seq < before` 的事件，再 `split_off` 保留最后 `limit` 条；每次“加载更早”都分配整份历史。

**影响**：打开一个长会话页签，后台一个线程持续 100% CPU；多个页签叠加；WS 延迟随时间线性变差；连接风暴时服务端不可用。`GET /events` 的 older 分页同样是 O(file)。

**修复**：连接持有（或按 session 缓存）`Store`，用 `read_after(cursor_offset)` 只读新增字节；`after=0` 只发最近一页，历史让客户端走 `GET /events?before=`；把 25 ms 轮询换成 append 后的 `Condvar`/channel 通知（仍可保留低频 poll 作为跨进程兜底）；给 WS 发送加每连接批量上限与背压。

#### H-04 跨进程写同一日志没有锁，CAS 测试是顺序执行

**位置**：`crates/server/src/api.rs:218-225`、`crates/server/src/server.rs:3883-3888`；`crates/cli/src/goalcmd.rs:10-12`、`:252-275`、`:766-776`；`crates/session/src/store.rs:48-59`；`docs/10-agent-parity.md:161`。

**证据**：

- `api.rs:218-225` 只声明 "The one writer of every session log **served by this process**"；server 与 `agent-evolution goal` / `agent-evolution chat` 是不同进程，各自 `Store::open` 后 append。
- `goalcmd.rs:10-12` 写 "The turn loop is the only long-lived writer"，但 server 也是一个 long-lived writer；`append_continued_if_current`（`:252-275`）的流程是：`read_from(0)` 读全日志 → fold → 比较 revision → `store.append(...)`，这四步没有跨进程互斥。
- `two_entrants_at_one_revision_only_the_first_writes`（`:760-796`）先让 A 完成 CAS，再让 B 调用；B 重新读到了 revision 1。它是**顺序**测试，不是两个读—判断—写重叠的并发测试，证明不了注释里说的 "two independent handles" 竞争。
- `docs/10-agent-parity.md:161` 声称 "两个 CLI 进程同时对一个 goal 续跑 → 只有一个写进 `goal/continued`，另一个因 CAS 失败退出"；按上面的 TOCTOU，这个声明不成立。
- 更危险的是 `Store::open`（`store.rs:48-59`）在每次 open 时会把最后一个不完整行 `set_len` 截掉。两个进程同时写时，A 刚写了一半，B open 可能把半行截掉，A 后续写入落在被截断的偏移上。

**影响**：重复 `seq`、日志被截断、goal 双跑；现有单 Store 多线程测试（`crates/session/tests/session_tests.rs:487`）覆盖不到跨 Store/跨进程。

**修复**：在 `<log>.lock` 上用 OS 文件锁（当前 rustc 1.100 已验证 `std::fs::File::try_lock` 存在；若 MSRV 1.89 尚未稳定该 API，再用 `fs2` 并记录预算），open-for-write 的生命周期持有排它锁；拿不到锁的 CLI 明确报 "another process is writing this session"，不要静默截断。CAS 必须在锁内完成；新增两个真正并发的进程/句柄 barrier 测试。

#### H-05 “记忆”没有接进模型

**位置**：`crates/server/src/memory_route.rs:85`、`:118`、`:168`；`crates/protocol/src/protocol.rs:643-698`；`web/src/morrow/MorrowMemory.tsx:5-6`、`:112`、`:149`；`web/src/morrow/MorrowShell.tsx:345-346`。

**证据**：

- 服务端有 `GET /api/memory`、`POST /api/memory`、`POST /api/memory/forget`，存储是 `<dataDir>/memory/memory.jsonl` 的追加日志；协议有 `MemoryEntry/List/RememberRequest/ForgetRequest`。
- UI 只有 Morrow 预览壳的 `MorrowMemory`；生产壳没有入口。
- 全仓搜索 `memory|remember|recall`：`crates/agent`、`crates/tool`、`crates/cli` 没有消费者；`crates/tool/src/builtin/image.rs:66` 的 "remember it" 只是给模型的英文提示，不是记忆工具。
- 没有 system prompt 注入，也没有 `memory` 工具；模型看不到这份文件。

**影响**：UI 叫“记忆”，实际是“手动笔记本”；跨会话“值得记住的事”对模型不生效。用户会以为 agent 记得，实际不会。`MorrowMemory.tsx:5-6` 诚实写了“没有向量检索、没有演化建议”，但它没有写“模型根本读不到”。

**修复（二选一）**：

1. 接线：新增 `memory` 工具（remember/recall/forget），在 system prompt 里按 scope + token budget 注入最近/最相关条目；与会话日志一样只追加，忘记写 forget 行；补“模型确实看到”的集成测试。
2. 改名：在接线前把 UI 文案改成“笔记 / Notebook”，不要让产品名承诺一个不存在的能力。

### 2.2 中优先级

| ID | 位置 | 问题与证据 | 影响与建议 |
| --- | --- | --- | --- |
| M-01 | `crates/session/src/projection.rs:415`；`crates/server/src/server.rs:1493`；`crates/store/src/rebuild.rs:162`、`:308`；`crates/store/src/store.rs:146`；`crates/server/src/server.rs:1409` | 三套事件折叠器并存：canonical `Projection::apply`、server 自建 151 行 `SessionState::apply`、store 索引 `apply_extras`；标题截断也有 `clip_title` 和 `session_title` 两份，`server.rs:1406-1408` 的注释点名“两份实现迟早会分叉”，并用 `crates/server/tests/search_route.rs` 守住 | 三处对 title/status/ended/pending 的语义容易分叉；同一日志在不同读者眼里不同。抽一个 `SessionView`（session crate）供三者共用，删掉另外两份 fold 与一份 title 截断；用 10 份 fixture 做跨读者 golden |
| M-02 | `crates/server/src/server.rs:1717-1735`、`:2969`、`:3915-3919` | `list_sessions` 对每个 `.jsonl` 调 `fold_session`；几乎每个路由（发消息、取消、改名、归档、删除、fork、审批、工作台切换）都先 `fold_session` 全量读；`EventWriter::last_seq` 也 fold 整份日志。没有缓存 | 会话多/日志大时，首屏和每次操作都线性变慢；`GET /api/sessions` 在 `web/src/App.tsx:197` 挂载即调用。做 per-session `SessionState` 缓存 + append 时增量 apply + mtime/size 失效；list 用缓存/索引 |
| M-03 | `crates/protocol/src/protocol.rs` vs `web/src/api/protocol.ts`；`web/src/api/client.ts:55-68`；`web/src/api/types.ts:5-12`；`web/src/state/plan.ts:12-22` | Rust 57 个 pub struct/enum，TS 53 个；缺 14 个：Activity、ActivityCall、AttachmentRef、FileRevertRequest、FileWriteRequest、MemoryEntry、MemoryForgetRequest、MemoryForgetRow、MemoryList、MemoryRememberRequest、Plan、PlanItem、SearchHit、SearchReport。这些被散落在 `client.ts:58-79/151/199/205/345/362`、`events.ts:139`；`client.ts:55-57` 自己写着 "protocol.rs 里已有同名类型，但 protocol.ts 这一版还没跟进"；`types.ts:5-12` 又规定“任何地方不得重述协议形状”。`protocol` crate 只有 5 个 `#[test]` | 冻结契约出现第二/第三份真相；改 Rust 字段 TS 不会红。加一个 scripts/check-protocol.cjs 门禁（名字 + camelCase 字段集合）或生成器；把 14 个类型搬回 protocol.ts，删掉 client.ts/state/plan.ts 的重复；给 57 个类型加表驱动 round-trip |
| M-04 | `web/src/App.tsx:33-39`、`:72-73`；`web/src/morrow`（84 文件、62 个 TS/TSX、约 1.15 万行）；`web/src/morrow/agent-evolutionAdapter.ts:630`；`web/src/morrow/MorrowFind.tsx:15`、`:47`；`web/src/components` | 默认生产壳没有改名、没有跨会话全局查找、没有记忆面板、没有定时任务面板；这些只在 `#/morrow` 预览壳。生产 `components/` 里 `rename` / `Rename` / `改名` 只命中 DiffList 注释与 `SessionView.test.tsx:108` 的 mock；`searchAll` 只在 client/morrow；`MorrowPreviewPage` chunk 120.6 KB | 用户打开默认 UI 得不到预览壳已有的能力；两套壳持续分叉、双份维护。决定：要么把 Morrow 面板提升为生产路由并删旧组件，要么明确预览定位并停止在生产壳补同类能力；不要两套都长 |
| M-05 | `crates/server/tests/*`；17 个文件含 `Server::new` / `serve` 启动样板 | `activity_route.rs:64`、`archive_route.rs:54`、`delete_route.rs:55`、`fork_id.rs:54`、`goal_route.rs:63`、`memory_route.rs:60` 等 17 个文件各自复制同一段“起 server + 发 HTTP + 解析”样板；没有 tests/common 这个共享模块 | 测试维护成本高，改一个 API 要改 17 处。建 common harness（spawn_server、get、post、ws），17 个文件改为 import；这是纯测试重构，不改产品代码 |
| M-06 | `README.md:14`、`:32`；`Cargo.toml:1`；`README.md:378`、`:384`；`docs/README.md:9`、`:34-35`；`docs/manual.md:475` vs `docs/15-workbenches.md:88`；`docs/15-workbenches.md:88` vs `web/src/api/stream.ts:77`；`docs/agent-gaps.md:258` vs `crates/core/src/event.rs:232-272` | 文档与代码多处不一致：README 写“二十四个产品 crate”，实际 25；`Cargo.toml:1` 写 "ten crates"；README:378 写 `check.ps1` “同样的五步”，实际 6 步且不含 web（`check.ps1:53-60`）；README:384 写 "`src/` 里没有 `unsafe`（每个 crate 都 deny 它）"，实际约 82 处 unsafe、`exec`/`mcp` 没有 crate 级策略；`docs/README.md:9` 写 `ls docs` 17 个文件名，实际 23 个 md；`docs/README.md:34-35` 写 Morrow “尚未开工/可开工”，实际已有 84 文件；`manual.md:475` 写工作台前端只到阶段一，`15-workbenches.md:88` 写阶段一/二已进；`15:88` 写 older 分页未做，`web/src/api/stream.ts:77/166/316` 已实现；`agent-gaps.md:258` 写 EventType::ALL 29 项，实际 39 | 文档是这棵树的主要交接面；这些不是笔误，是“读完文档会做错决定”的漂移。做一次 truth pass；把 crate 数/事件数/文档数/用例数改成脚本生成或 CI 校验（scripts/check-doc-counts.cjs 脚本） |
| M-07 | `.git` 缺失；`scripts/check-links.cjs`；`bin/`；`check.ps1:53-60`；`Makefile:32`；`README.md:378` | 无 `.git` 导致 `check-links.cjs` 直接抛 `fatal: not a git repository`；`agent-evolution --version` 显示 `(unknown)`；`bin/` 只有 README，没有发布二进制；`check.ps1` 不含 web 的 tsc/vitest/build/budget，`Makefile:32` 的 `check` 目标也不含（CI 的 `web` job 有，`.github/workflows/ci.yml:253-293`） | 本地门禁可以全绿而 web 已坏；版本无法归因；发布物需手工重建。把 web 四步纳入 `check.ps1`/`make check`；在无 git 时让 `check-links` 退化为目录遍历并明确提示，而不是抛栈；CI 已有 web job，保持 |
| M-08 | 见第 6 节 | 25 个零引用 pub 项、1 个 `#[allow(dead_code)]` 函数、11 个 Web 零引用导出、3 个直接依赖未使用、`core/pairing.rs` 251 行整模块无消费者 | 公共 API 表面的“僵尸”会误导调用方，也增加重构恐惧。按第 6 节分级删除/接线 |
| M-09 | `crates/core/src/pairing.rs:63`；`web/src/api/desktop.ts:35`、`:53`、`:57`、`:61`；`apps/desktop/src/main.rs:83`；`docs/09-platform-tier.md:469` | `core/pairing.rs` 251 行 MORROWPAIR1 解析，除自身测试外 0 引用，无 HTTP/CLI/UI；`desktop.ts` 4 个导出全仓 0 import，但 Tauri 侧确实注册了 `browser_open/browser_close/browser_navigate`；插件工具 schema 面板按 docs 09 明确没做 | 三条“半截功能”：解析器没有入口、桌面桥没有按钮、插件 schema 没有路由。要么接线并补端到端，要么删除并写进“未做”；不要保留看起来可用、实际无入口的代码 |（修复后已删除）
| M-10 | `crates/server/src/server.rs:91`、`:104`、`:143`、`:167`；`crates/llm/src/openai.rs:1099`；`crates/session/src/store.rs:360`、`fork.rs:178`、`server.rs:268`、`team/src/lib.rs:141`；`crates/server/src/server.rs:4636`、`workspace_route.rs:957`、`store/src/store.rs:138`、`store/src/search.rs:55`、`agent/src/payload.rs:92`、`context/src/prune.rs:90`、`import/src/jsonx.rs:99`、`session/src/compact.rs:662`；`crates/cli/src/expertcmd.rs:92`、`marketcmd.rs:107`、`plugincmd.rs:123` | 同一原语多份实现：base64 在 server 有 4 个函数、llm 有 1 个；`now_millis` 4 份（错误行为还不一致：session 返回 `Result`，其余直接返回）；UTF-8 安全截断循环 8 处；CLI 的 `parse` 样板在 expert/market/plugin 三个命令里逐行重复（生产代码 6 行窗口重复率 2.0%，最大簇就是这三处） | 复制件会分叉出不同边界行为（尤其 now_millis 的错误处理、base64 的 padding）。抽 `agent-evolution-core` 的 `text::{truncate_utf8, now_millis}` 与 codec；base64 用已缓存的 `base64` crate（core 已依赖），删手写；CLI 抽 `args::FlagParser` |

### 2.3 低优先级

| ID | 位置 | 问题 | 建议 |
| --- | --- | --- | --- |
| L-01 | `crates/cli/src/chat.rs:1054`；`crates/exec/src/bin/agent-evolution-exec-helper.rs:71`；`crates/tool/src/registry.rs:34`、`:38` | 生产代码 2 处 `unwrap`（chat 那处有 `payload.is_none() continue` 守卫，实际安全；helper 是测试辅助二进制）；`Registry::register_arc` 对空名/重名直接 `panic!` | unwrap 可改 `let Some(...) else`；registry 可在启动时 fail-fast，但库 API 更应返回 `Result` 或在文档里写清 panic 条件。不是当前线上风险 |
| L-02 | `crates/runtime/src/wiring.rs:402-409` | `Tool::spec` 每次调用都 `serde_json::from_str(SKILL_TOOL_SCHEMA)`；`SKILL_TOOL_SCHEMA` 是常量，但每次工具枚举都重新解析 | 在 `WiredTools` 构建时 parse 一次并缓存 `Arc<Value>`；工具调用热路径可省一次分配/解析 |
| L-03 | `crates/mcp` 2.8%、`import` 5.1%、`skill` 5.5%、`store` 6.4%、`tool` 7.6%、`llm` 7.7%（行注释占比） | 注释密度最低的恰好是协议/存储/工具这些“读的人最需要为什么”的 crate；`protocol` 27.7%、`core` 24.6%、`goal` 20.0% 则很好 | 不要求全树均匀；至少在 `store.rs` 的 `scan_log`/`read_after`、`mcp` 的进程生命周期、`tool` 的策略拒绝路径补“为什么”，不要补“是什么” |
| L-04 | `web` vitest | 108 files / 1047 tests 用时 114.33 s，environment 67%；每个文件独立 worker 的环境搭建是主成本 | 调 `vitest.config` 的 `isolate:false`/pool 策略，目标 ~78 s；CI 缓存依赖；不影响正确性，低优先级 |
| L-05 | `web/dist/assets` | `editor.api` 2.48 MB、`monacoSetup` 1.07 MB、`index js` 493 KB、`index css` 292.5 KB、`MorrowPreviewPage` 120.6 KB；116 个 woff2 共约 6.0 MB，102 个 js 共 5.1 MB | Monaco 是懒加载，eager gzip 197 KB 仍远低于 600 KB 预算，不是首屏问题；若要让“第一次打开文件”更快，再评估 CodeMirror 或更小的 editor 子集；字体按 unicode-range 惰性取，保留 |
| L-06 | `crates/protocol` 5 个 `#[test]` / 57 个类型；无覆盖率门禁、无 HTTP/WS parser fuzz | 协议是冻结契约，但测试密度最低；`server.rs` 手写 HTTP/1.1 + WS，只有 8 个 WS conformance case | 加协议表驱动 round-trip（每个类型至少一例）；加 `cargo-fuzz` 或 property test 针对 `parse_line`/HTTP head/WS frame；覆盖率门禁可作为后续目标，当前 unknown |
| L-07 | `crates/server/src/server.rs:2881` vs `crates/protocol/src/protocol.rs:95-97` | 附件 kind 用字面量 `"file"` / `"image"` / `"diff"`，协议里已有 `attachment_kind`/`IMAGE` 常量却未用 | 用常量匹配；新增 kind 时只改一处，编译期就能发现遗漏 |
| L-08 | `crates/server/src/server.rs` 5,053 行；`crates/runtime/src/wiring.rs:747` `build` 555 行；`crates/cli/src/web.rs:819` `run_inner` 333 行；`session/projection.rs:415` `apply` 317 行；`server.rs:1766` `handle_api` 254 行 | 上帝文件/上帝函数，阅读与合并冲突成本高；`handle_api` 是一条 254 行的路由分支链 | 见第 7 节 R-01/R-06；这是可维护性扣分的主因，不是运行缺陷 |
| L-09 | `web/src/App.tsx:35` | 注释写“预览壳自己约 3.5 KB”，实际 `MorrowPreviewPage` chunk 120.6 KB | 更新注释或把 3.5 KB 限定为“入口壳自身”；代码注释里的数字也应可核对 |

## 3. 当前版本缺失的核心功能与用户期望功能

| 功能 | 现状与证据 | 用户影响 | 优先级 | 建议 |
| --- | --- | --- | --- | --- |
| 记忆接进模型 | 见 H-05；`memory_route.rs` 有路由，`agent/tool/cli` 零消费，Morrow 面板只是笔记本 | “agent 记得我”不成立 | **高** | 加 memory 工具 + prompt 注入；或改名“笔记” |
| 检查点/回滚 | 全仓无 `checkpoint/rollback` 产品代码；`docs/18-morrow-shell-execution.md:824-826` 明确“真正该做但没做的只有 checkpoints：Agent Evolution 有 fork，没有回滚” | 改坏了只能 fork，不能回到操作前；这是能力缺口，不是界面缺口 | **高** | 在日志上做 `checkpoint` 事件 + 文件快照/工作区快照；`restore` 追加事件而不是重写日志；先做文件级，再做工作区级 |
| 生产壳改名/全局搜索/记忆/定时任务 | 默认 `App.tsx` 生产壳没有；只有 `#/morrow` 预览壳有 `agent-evolutionAdapter.ts:630` rename、`MorrowFind.tsx:15/47` searchAll、`MorrowMemory`、schedules 面板 | 用户打开默认 UI 得不到这些能力 | **中** | 提升 Morrow 面板为生产路由，或把四个入口移植到生产壳；不要两套并行 |
| 首次运行/模型配置 | `crates/cli/src/web.rs:902` 无模型直接退出 "no model configured: pass --model <name> or set \"model\" in config.json"；`web/src/components/settings` 只有 `CapabilityLists/ChoiceCard/FontSizeRow/PacksList/SectionShell`，没有模型/provider 表单；Morrow onboarding 519 行未做（`docs/18:821`） | 新用户必须手改 `config.json` 才能打开 UI；第一公里就断 | **高** | 做 onboarding：provider/model/key → 写入 config → 重启/热加载；settings 增加模型页；无模型时 UI 给出可执行向导而不是退出 |
| 远程/配对 | `agent-evolution web` 只接受 loopback（`web.rs:57` `127.0.0.1:8420`，`:1063` 非 loopback fail fast）；`core/pairing.rs` 251 行无消费者；Morrow pairing 353 行未做（`docs/18:821`） | 手机/第二设备无法接入；桌面配对流程不存在 | **中**（桌面产品）/ 低（纯本地） | 要么把 pairing 接到 server + 桌面 UI（MORROWPAIR1 → 一次性码 → token），要么删掉解析器并明确“无远程” |
| 插件工具 schema 面板 | `docs/09-platform-tier.md:469` 明确：“不显示插件自己的工具 schema，因为那不在能力快照里，也没有路由暴露它” | 用户看不到插件到底提供了哪些工具，只能看名字 | **中** | 加 `GET /api/plugins/{name}/tools` 或扩展现有 capabilities；这需要先定 wire 形状，不是补字段 |
| 工作台阶段二 | `docs/15-workbenches.md:88` 写“仍未做：中列对话的完整 DSH 重写、词条收编、长会话 older 分页”；`:93` 写“手稿页的连续性检查未做” | 写作工作台只有阶段一/二的一半；长文连续性没有工具 | **中** | 词条收编（把工作台词条变成可检索实体）+ 手稿连续性检查；older 分页已实现，先修文档 |
| Office 写出/转换 | `docs/09-platform-tier.md:441` 写“Office 与文档写出器没有开始”；doctor `office` WARN，docx/xlsx/pptx/convert 全 missing | 不能生成/转换 Office 文档；只能走外部技能 | **中/低** | 作为技能 + 程序探针（LibreOffice）接，不进内核；先做 docx 写出，再做 convert |
| 桌面内嵌浏览器入口 | `apps/desktop/src/main.rs:83` 注册了三个 IPC，`web/src/api/desktop.ts` 四个导出全仓 0 import | 桌面壳有第二 WebView 能力，但 UI 没有按钮；功能不可发现 | **中** | 在会话/浏览器页加“在桌面窗口打开”入口；或者删 IPC 与 bridge，别留半截 |（修复后已删除）
| 用量条（token/cost） | `docs/16-chat-ui-port.md:350` 写“用量条没有接”，因为 `usage.inputTokens` 是否含 cache read 未定 | 用户看不到本轮/会话成本 | **低** | 先把 cache read/write 语义写进契约，再接 `UsagePill`；不要先画一个猜的数字 |
| 交互式终端 / PTY | `docs/manual.md:473`、`docs/14-adr-terminal.md` 明确非目标；doctor `pty` SKIP | 交互式程序（vim/top/REPL）不能渲染 | **低（非目标）** | 保持不做；在 UI 上明确“一次性命令”边界，避免用户以为是终端 |
| 第三语言 | `docs/16-chat-ui-port.md` §7 第一条仍未拍板 | 非中文用户可用性受限 | **低（待决策）** | 先决定语言清单与回退策略，再动 i18n；不要零散加 |
| Morrow 参考壳未移植模块 | `docs/18:813-822` 的清单：studio 11,497、superagent 1,433、progress 794、browser 785、onboarding 519、island 456、pairing 353、sidechat 348、checkpoints 324、research 312 行 | 其中只有 checkpoints 是 Agent Evolution 的能力缺口；其余是 Morrow 产品能力/桌面壳特性 | **低/不计划** | 只做 checkpoints；studio/superagent 等不要照搬，除非产品决定要做创作工作台 |

## 4. 代码质量评估

评分衡量的是**代码与工程纪律**，不衡量产品完整度；产品缺口见第 3 节。

| 维度 | 分数 | 依据 | 扣分点 |
| --- | --- | --- | --- |
| 规范遵循 | **9.0 / 10** | `cargo fmt` 通过；`clippy --all-targets -D warnings` 0 warning；0 个 `TODO/FIXME/HACK`；0 个 `unimplemented!/todo!`；1761 个 Rust 测试 + 1047 个 Web 测试；archcheck 绿 | 约 82 处 `unsafe` 没有统一 workspace 策略，`exec`/`mcp` 没有 crate 级声明；2 处 `unwrap`、2 处 `panic!`；base64/now_millis 等原语手写重复 |
| 可读性 | **8.2 / 10** | 模块级 `//!` 文档质量高，命名一致，错误种类有语义；复杂逻辑多写“为什么” | `server.rs` 5,053 行、`wiring.rs::build` 555 行、`web.rs::run_inner` 333 行、`handle_api` 254 行；中英混排；`client.ts:52` 把 `import` 与上一条 import 挤在同一行；`mcp` 注释密度 2.8% |
| 可维护性 | **6.8 / 10** | 分层清晰、crate 边界由 archcheck 强制；事件日志/投影/fork 设计自洽；测试纪律强 | 三套 fold + 两份 title；协议镜像 57 vs 53、14 个类型缺失；17 份 server 测试样板；25 个零引用 pub 项；3 个无用直接依赖；文档多处漂移；生产壳/Morrow 双壳分叉 |
| 注释完整性 | **8.4 / 10** | 关键决策（版本门禁、read_after、沙箱 fail-closed、why-not-async）都有注释；`Projection`/`store`/`server` 的“为什么”写得比“是什么”多 | 低密度集中在 `mcp/import/skill/store/tool/llm`；部分注释与代码/文档不一致（`App.tsx:35` 的 3.5 KB、`README:384` 的 unsafe、`server.rs:1406-1408` 点名两份 title 实现会分叉） |
| **综合** | **8.0 / 10** | 加权：规范 25%、可读 25%、可维护 30%、注释 20% | 工程纪律 A-，架构债务 B；债务集中在 server / 协议 / 双壳 |

补充：**架构边界 8.6/10**。25 个 crate、L0→L3 的依赖门禁是真跑过的；append-only 日志 + 投影 + fork + blob 外置是这棵树最好的设计。扣分在“中心读写路径没有收口”：server 自己造了第三套 fold，又绕开了 session 已有的 `read_after`。

## 5. 性能优化点

### 5.1 运行效率

| 问题 | 证据与量 | 优化 | 预期 |
| --- | --- | --- | --- |
| 每事件 append 重开 Store + 全量 scan | H-02；10k 事件 38 MB，67 ms/次；30 事件/回合 ≈ 2 s；100k 时源码自述 1.8 s/次；同一 Store 4,353 append/s | 每 session 缓存 `Store` + `last_seq`；用 `read_after`；per-session 锁 | append 回到 ~0.23 ms/次；回合 I/O 从秒级降到毫秒级；`Store::open` 热路径调用 0 |
| 全局 append 锁串行所有会话 | `server.rs:830` 一个 `Mutex<()>`；`accept_message` 持锁做 fold + 2 次 append | 每 session 锁；跨进程文件锁；锁内只做 append | 一个长会话不再阻塞其它会话；并发吞吐随会话数近似线性 |
| WS 25 ms 全量读 | H-03；10k 38 MB/次，25 ms 预算内要 1.5 GB/s；100k 1.8 s/次 | 持有 Store，`read_after(cursor_offset)`；只发增量；Condvar 通知；限制初始 backlog | 单连接空闲 CPU 从 100% 降到 ~0；长会话仍可实时 |
| 每路由 fold 全量日志 | M-02；`list_sessions` 每文件 fold；`GET /api/sessions` 首屏调用；100k 每会话 1.8 s | 缓存 `SessionState`，append 增量 apply；list 用缓存/索引 | 首屏从 O(会话×日志) 降到 O(会话) 元数据 |
| older 页全量读 | `read_raw_events_before` 先解析全部再截最后 N 条；100k 380 MB/次 | 反向读/字节偏移索引；或先按行数估算 seek | “加载更早”从秒级降到页大小 |
| `Tool::spec` 每次重解析 schema | `wiring.rs:402-409` | 构建时 parse 一次缓存 | 工具枚举热路径少一次 JSON 解析（低） |

### 5.2 资源占用

- **单次请求峰值与日志同阶**：`fs::read_to_string` + `serde_json::Value` 逐行；10k × 3.8 KB = **38 MB**，100k = **380 MB**。`Store::open` 的 `read_to_end` 同样。一次 fold/list/append 都可能分配这个量级；100k 多会话并发时 RSS 不可控。未测 RSS，标 unknown。
- **per-request 重建 `idem`**：`SessionState.idem` 在每次 fold 时重建，长会话每请求分配 O(messages) 个字符串；虽然是 transient，不是泄漏，但会放大 GC/alloc 压力。缓存 SessionState 后自然消失。
- **Web 端**：Monaco 3.55 MB（2.48+1.07）只在打开文件时加载；116 个 woff2 共 6.0 MB，按 unicode-range 惰性取；eager gzip 197 KB，预算内。内存主要来自 Monaco，未见泄漏证据。
- **测试进程**：vitest 每文件独立 worker，environment 67%；这是开发资源，不是产品资源。

### 5.3 加载速度

- `agent-evolution --version` Windows **6.37 ms**（`baseline.json:73-79`），Linux 0.92 ms；启动路径没问题。
- Web eager 8 个文件 **197,036 gzip**，低于 600 KiB 上限；total 1,451,501 gzip，低于 1.6 MiB 上限。首屏预算健康。
- 首次打开文件才拉 `editor.api` 2.48 MB + `monacoSetup` 1.07 MB；这是“第一次打开编辑器”的等待，不是首屏。若产品在意，可评估更小编辑器；否则保留 Monaco 的语法能力。
- `MorrowPreviewPage` chunk 120.6 KB（懒加载），但默认生产壳不受影响。

### 5.4 基准缺口

`scripts/bench/baseline.json` 只测 store 原语（append/fsync/replay/projection），**没有 server 路径**。因此 H-02/H-03 的量是从原语 + 代码推算，不是端到端。建议新增：

- `server_turn_10k`：起 server，对 10k 日志发一条消息，量“fold + append + 首批事件”耗时；目标 p95 < 50 ms（不含模型）。
- `server_list_100_sessions`：100 个会话各 10k 事件，量 `GET /api/sessions`；目标 p95 < 100 ms（缓存后）。
- `server_stream_tail_10k`：WS 连接后 1 分钟内空闲 CPU 与事件延迟；目标空闲 CPU < 5%。
- `server_rss_100k`：单会话 100k 事件，量 fold/append 峰值 RSS；先记录，不设硬上限。

## 6. 死代码检测

### 6.1 方法与边界

- `cargo clippy --workspace --all-targets -- -D warnings` 已通过；Rust 的 `dead_code` 是 warn-by-default，因此**私有**未使用函数/字段/变量基本为零，除非显式 `#[allow(dead_code)]`。下面列的是编译器不会报的**公共 API 表面**（`pub` 在 lib crate 里外部可达，rustc 不判死）与显式 allow 项。
- 判定方法：全仓 token 计数（定义之外 ≤1 次）+ 人工核对 `#[cfg]`/`#[path]`/bin target；对 9 个“孤立 .rs”已核对，**不是死文件**（`exec` 的 cmdline/tree 平台模块、`exec/plugin/sandbox` 的 `bin/*.rs`、`team/task-graph.rs` 都有 `#[cfg]`/`#[path]` 或独立 bin target）。

### 6.2 Rust 零引用公共项（25 个 + 1 个 allow）

| # | 位置 | 项 | 处理建议 |
| --- | --- | --- | --- |
| 1 | `crates/agent/src/inbox.rs:213` | `fold_store` | 删除；无调用方 |
| 2 | `crates/agent/src/summarizer.rs:82` | `with_max_bytes` | 删除；无调用方 |
| 3 | `crates/cli/src/attachments.rs:52` | `MEDIA_TYPE_META` | 删除或并入协议常量 |
| 4 | `crates/runtime/src/bridges.rs:597` | `plugin_tool_names` | 删除；无调用方 |
| 5 | `crates/cli/src/plugincmd.rs:813` | `root_for` | 删除；无调用方 |
| 6 | `crates/cli/src/plugincmd.rs:818` | `root_exists` | 删除；无调用方 |
| 7 | `crates/config/src/lib.rs:141` | `SubagentProviderConfig::is_complete` | 不要删逻辑：`validate` 在 `:531-535` 手写了同样判断，改为调用它 |
| 8 | `crates/core/src/ids.rs:83` | `into_string` | 删除；无调用方 |
| 9 | `crates/core/src/json.rs:33` | `canonical_line` | 删除或补测试使用 |
| 10 | `crates/market/src/lib.rs:81` | `open_tarball` | 删除；无调用方 |
| 11 | `crates/mcp/src/lib.rs:39` | `ErrServerGone` | Go 兼容别名；若公开契约要保留，标 `#[doc(hidden)]` 并写来历，否则删 |
| 12 | `crates/mcp/src/lib.rs:42` | `ErrProtocolVersion` | 同上 |
| 13 | `crates/net/src/client.rs:73` | `header_values` | 删除；无调用方 |
| 14 | `crates/net/src/http.rs:36` | `headers_named` | 删除；无调用方 |
| 15 | `crates/net/src/tls.rs:125` | `abort_handle` | 删除；无调用方 |
| 16 | `crates/plugin/src/connection.rs:253` | `ignored_messages` | 删除；无调用方 |
| 17 | `crates/plugin/src/host.rs:107` | `with_logger` | 删除；无调用方 |
| 18 | `crates/plugin/src/host.rs:139` | `set_protocol_version` | 删除；无调用方 |
| 19 | `crates/plugin/src/protocol.rs:43` | `INVALID_REQUEST` | 删除或让 JSON-RPC 错误路径使用它 |
| 20 | `crates/protocol/src/protocol.rs:95` | `attachment_kind` | 保留（协议词汇），让 `server.rs:2881` 用它 |
| 21 | `crates/protocol/src/protocol.rs:97` | `IMAGE` | 同上 |
| 22 | `crates/team/src/worker.rs:454` | `deadline_in` | 删除；无调用方 |
| 23 | `crates/tool/src/builtin/shell.rs:62` | `with_cancel` | 删除；无调用方（若外部 API 需保留，写文档） |
| 24 | `crates/tool/src/contract.rs:137` | `with_code` | 删除；无调用方 |
| 25 | `crates/subagent/tests/common/mod.rs:219` | `with_output` | 删除；测试辅助无调用 |
| 26 | `crates/cli/src/marketcmd.rs:804` | `read_index_file`（`#[allow(dead_code)]`） | 删除；注释说 tests/operator 会看，但全仓零调用 |

另有**有意保留**的 `#[allow(dead_code)]` 字段：`crates/import/src/detect.rs:51/54/56/69` 的 `OldHeader.origin/seeded/depth` 与 `OldRecord.seq`。这些是旧信封镜像，注释说明了来历；**不建议当死代码删**，除非同步改 `docs/import`。

### 6.3 孤立模块 / 半截功能

| 位置 | 规模 | 现状 | 建议 |
| --- | --- | --- | --- |
| `crates/core/src/pairing.rs` | 251 行 | `parse_pair_request` / `derive_code` 只在自身测试里出现；全仓无 HTTP/CLI/UI；`core/Cargo.toml:16-18` 的 `base64` 依赖只为它存在 | 接线（server + 桌面）或整模块删除并移除 `base64` 依赖；不要留在“冻结词汇”里 |（修复后已删除）
| `web/src/api/desktop.ts` | 64 行、4 个导出 | `desktopBrowserAvailable/browserOpen/browserClose/browserNavigate` 全仓 0 import；`apps/desktop/src/main.rs:83` 的 IPC 确实存在 | 要么在 UI 加入口，要么删 bridge + IPC；不要留“开发者手动 invoke 才能用”的功能 |（修复后已删除）
| `web/src/api/rename.ts` | 24 行、1 个导出 | `renameRefusal` 全仓 0 import，整个模块无消费者 | 删除；Morrow 的 rename 直接走 `AgentEvolutionClient.renameSession` |（修复后已删除）
| `web/src/state/dock.ts:215` | `dockStore` 单例 | 类 `DockStore` 有用，单例无消费者 | 删单例，保留类 |

### 6.4 Web 零引用导出（11 个）

| 位置 | 导出 | 建议 |
| --- | --- | --- |
| `web/src/api/desktop.ts:35` | `desktopBrowserAvailable` | 接线或随 bridge 一起删 |（修复后已删除）
| `web/src/api/desktop.ts:53` | `browserOpen` | 同上 |（修复后已删除）
| `web/src/api/desktop.ts:57` | `browserClose` | 同上 |（修复后已删除）
| `web/src/api/desktop.ts:61` | `browserNavigate` | 同上 |（修复后已删除）
| `web/src/api/events.ts:38` | `JsonObject` | 若只是内部别名，取消 export；若公共 API，补使用/文档 |
| `web/src/api/events.ts:379` | `isKnownEvent` | 同上；`isKnownEventType` 仍有用 |
| `web/src/api/rename.ts:20` | `renameRefusal` | 整文件删除 |（修复后已删除）
| `web/src/api/workbench.ts:109` | `setWorkbenchClient` | 删除；无调用方 |
| `web/src/morrow/icons.tsx:48` | `GhostIcon` | 删除；无调用方 |
| `web/src/morrow/MorrowPreviewPage.tsx:49` | `agent-evolutionPreviewHash` | 删除或让路由使用它 |
| `web/src/state/dock.ts:215` | `dockStore` | 删除单例 |

### 6.5 未使用的直接依赖（3 个）

| 位置 | 依赖 | 证据 | 建议 |
| --- | --- | --- | --- |
| `crates/context/Cargo.toml:10` | `serde.workspace = true` | `crates/context/src` 0 次 `serde/Serialize/Deserialize`；只用 `serde_json` | 删除直接 `serde`；`serde_json` 会带 transitive serde |
| `crates/goal/Cargo.toml:10` | `serde.workspace = true` | 同上 | 删除 |
| `crates/net/Cargo.toml:12` | `rustls-pki-types.workspace = true` | 源码只用 `rustls::pki_types`（`tls.rs:16-17`），没有直接 `use rustls_pki_types` | 删除直接依赖；`rustls` 已 re-export |

若删除 `core/pairing.rs`，`core/Cargo.toml:18` 的 `base64` 也变为未使用；若保留 pairing，则应让 server/llm 复用同一个 base64 实现，而不是继续手写。

### 6.6 可安全删除的顺序

1. 先删 `rename.ts`、`desktop.ts`（若决定不做桌面浏览器）、`dockStore`、`GhostIcon`、`agent-evolutionPreviewHash`、`setWorkbenchClient`、`JsonObject`、`isKnownEvent`。
2. 再删 25 个 Rust pub 项；`is_complete` 改为 `validate` 调用；`attachment_kind/IMAGE` 保留并接线；`mcp` 两个 Go 别名先确认公开契约再删。
3. 最后删 3 个无用依赖；`cargo check --workspace --all-targets --offline` + `clippy -D warnings` + `test` 必须全绿。
4. `pairing.rs` 与 desktop bridge 是“产品决定”而非纯死代码：先决定接线/删除，再动。

验证命令：

```powershell
$env:CARGO_TARGET_DIR='D:\agent-evolution-target\agent-evolution'
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test --workspace --offline --no-fail-fast
Set-Location web
npm run typecheck
npx vitest run
npm run build
node scripts/bundle-budget.cjs
```

## 7. 重构需求与实施建议

| ID | 模块 | 问题 | 重构方向 | 验收 |
| --- | --- | --- | --- | --- |
| R-01 | `crates/server/src/server.rs` 5,053 行 | HTTP 解析、WS 帧、路由、session fold、静态资源、base64/sha1 混在一个文件；`handle_api` 254 行 | 拆 `http.rs`（Request/Response/head/body）、`ws.rs`（upgrade/frame/run_stream）、`session_api.rs`（SessionState + fold + CRUD）、`event_stream.rs`（tail/backlog）、`static_assets.rs`、`codec.rs`；`server.rs` 只留 `Server` 生命周期 + 路由表，目标 < 1,200 行 | `server.rs` < 1,200 行；`cargo test -p agent-evolution-server` 全绿；archcheck 绿 |
| R-02 | 三套 fold | `Projection::apply` / `SessionState::apply` / `store::rebuild::apply_extras` 都回答 title/status/ended/pending；两份 title 截断 | 在 `agent-evolution-session` 定义唯一 `SessionView`（含 summary 字段），server/store 只消费；删除 server 151 行 `apply` 与 store `apply_extras` 的重复字段逻辑；`clip_title`/`session_title` 合成一个 | 10 份 fixture 在 session/server/store 三读者上 golden 一致；`cargo test -p agent-evolution-session -p agent-evolution-store -p agent-evolution-server` |
| R-03 | 日志读写路径 | 每 append `Store::open`；WS 全量读；fold 每请求全量 | 每 session 一个 `SessionWriter`（Store + last_seq + 文件锁）；append 不 reopen；tail 用 `read_after`；`SessionState` 增量 apply；per-session 锁替代全局锁 | 热路径 `Store::open` 调用 0；`server_turn_10k` p95 < 50 ms（不含模型）；`server_stream_tail_10k` 空闲 CPU < 5% |
| R-04 | 协议镜像 | `protocol.rs` 57 vs `protocol.ts` 53；14 个类型散落；`client.ts` 自述“没跟进”；`protocol` 只有 5 个测试 | 先加 scripts/check-protocol.cjs 门禁（类型名 + camelCase 字段）作为门禁；把 14 个类型搬回 `protocol.ts`；删 `client.ts:58-79/151/199/205/345/362` 与 `state/plan.ts` 的重复 wire 形状；57 个类型表驱动 round-trip | `node scripts/check-protocol.cjs` exit 0；`npx tsc --noEmit` exit 0；`cargo test -p agent-evolution-protocol` 覆盖 57 个类型 |
| R-05 | 双 UI 壳 | 生产壳缺 rename/search/memory/schedules；Morrow 84 文件、11.5k 行、120.6 KB chunk；`desktop.ts` 半截 | 做产品决定：A) 把 Morrow 面板提升为生产路由，删除生产壳重复组件；B) 保持预览，停止在生产壳补同类能力，并把 `#/morrow` 标成“参考实现”。无论 A/B，都删除 `rename.ts` 或无入口 bridge | 生产壳四个入口可用（或明确不存在）；`web/src/morrow` 不再是“第二产品”；`npx vitest run`/build/budget 绿 |
| R-06 | CLI | `wiring.rs::build` 555 行；`web.rs::run_inner` 333 行；expert/market/plugin 三份 `parse` 样板 | 抽 `cli::args::FlagParser`（`--k=v`、`--k v`、未知 flag、缺值统一）；`build` 拆成 config/tools/runner/server 四段；`run_inner` 拆 host/turn/approval | 三个 `parse` 函数删除；`cargo test -p agent-evolution-cli` 230 测试全绿；`agent-evolution` help 17 行不变 |
| R-07 | server 测试 | 17 个文件复制 server 启动/HTTP/WS 样板 | 建 tests/common 共享模块：`spawn_server`、`get`、`post`、`read_ws`、`seed_session`；17 个文件 import | 6 行窗口重复簇消失；`cargo test -p agent-evolution-server` 全绿 |
| R-08 | 公共原语 | base64 5 个实现、now_millis 4 份、UTF-8 截断 8 处、CLI parse 3 份 | `agent-evolution-core::text`（`truncate_utf8`、`now_millis` 统一错误）；base64 用 `base64` crate；SHA-1 留在 ws 模块并保留 RFC 6455 向量；删手写 | 每原语只剩 1 个实现；`cargo test` 全绿；`rg 'fn base64'`、`rg 'fn now_millis'`、`rg 'is_char_boundary'` 结果收敛 |
| R-09 | `core/pairing.rs` | 251 行冻结词汇里的 HTTP/配对逻辑；无消费者 | 移到 `agent-evolution-server`/`apps/desktop` 或新 crate；`core` 只留事件词汇；若不做远程，删除并移除 base64 | `core` 无 pairing/base64；`cargo test -p agent-evolution-core` 全绿；文档写清“无远程” |
| R-10 | 文档计数 | README/Cargo/docs 数字漂移 | scripts/check-doc-counts.cjs 脚本 从 `Cargo.toml`/`event.rs`/`docs`/`tests` 生成 25/39/23/38/55/8；CI `markdown` job 跑它；修所有已知漂移 | 脚本 exit 0；README 不再写 24/ten/five/unsafe |

### 实施批次

| 批次 | 内容 | 预计 | 退出条件 |
| --- | --- | --- | --- |
| 0 正确性 | H-01 版本门禁、H-04 文件锁 + CAS 并发测试 | 1–2 天 | v2 集成测试红→绿；两个进程/句柄 barrier 测试只一个写；`cargo test` 全绿 |
| 1 性能 | H-02 Store 缓存 + per-session 锁；H-03 WS tail；新增 bench | 3–5 天 | `server_turn_10k` p95 < 50 ms；WS 空闲 CPU < 5%；append 热路径 0 次 open |
| 2 结构 | R-02 fold 统一、R-01 server 拆分、R-04 协议门禁、R-07 测试 harness | 1–2 周 | 三读者 golden 一致；`server.rs` < 1,200 行；protocol parity 绿；17 文件共用 harness |
| 3 产品 | H-05 记忆接线、checkpoints、onboarding、生产壳四入口、pairing/desktop 决策 | 2–4 周 | 模型能看到记忆；回滚有测试；无模型首启有向导；默认 UI 四入口可用或明确不做 |

## 8. 架构评估

**优点**

- 25 个 crate 的 DAG 不是口号：`architecture.yaml` + `tools/archcheck` 在依赖边指向上层时真的让构建失败。
- append-only 事件日志是唯一真相；投影、fork、压缩、blob 外置（附件不进日志）都围绕这一条设计，重启不丢事实。
- 没有 async runtime；每连接一线程，符合“一个项目一个进程”的负载，避免把复杂度换成调度器。
- 沙箱 fail-closed 有真实平台实现（Windows AppContainer + job object；macOS/Linux 各自 enforcer），doctor 能报出“约束了什么、没约束什么”。
- 测试纪律强：1761 + 1047，0 TODO，clippy 全绿，冻结契约有语言中立语料。

**风险**

- **中心读写路径没有收口**：session crate 已经有 `read_after`/`last_seq`，server 却又造了 `read_raw_events` 和第三套 fold；这是 H-01/H-02/H-03 的共同根因。
- **单写者假设没有跨进程执行**：`api.rs` 的注释只覆盖“本进程”，但 CLI 命令是天然的第二写者；没有锁，CAS 也不是原子。
- **契约靠人肉同步**：Rust ↔ TS 没有生成器，也没有 parity 门禁；`protocol` 只有 5 个测试，漂移是必然。
- **双壳是产品债**：Morrow 预览 84 文件、11.5k 行，生产壳没有它的四个入口；两边继续长就会变成两个产品。
- **文档是主要交接面，但多处失真**：crate 数、unsafe、文档数、Morrow 状态、工作台阶段、older 分页、事件数都不一致；新人按文档做会做错。

**结论**：边界优秀，中心路径欠债。先修 H-01/H-04（正确性），再修 H-02/H-03（性能），然后做 R-02/R-04/R-01（结构），最后才是产品缺口。不要先做 checkpoints/studio 这类新功能，否则会在一个 O(n²) 的日志路径上再叠一层。

## 9. 未验证项与复跑命令

### 未验证

- **100k 端到端**：未创建 100k fixture，H-02 的“54 s/回合”是按源码注释 1.8 s/次 × 30 推算；不是实测。
- **RSS 峰值**：未测；38 MB/380 MB 是日志体积下限，不是进程峰值。
- **覆盖率**：仓库没有覆盖率门禁，未跑 `llvm-cov`；unknown。
- **桌面壳**：`apps/desktop` 未构建；桌面桥结论只基于源码/IPC 注册表。
- **macOS/Linux 沙箱**：本机 Windows，只跑了 Windows 的 doctor；macOS `sandbox-exec` 与 Linux Landlock 未在本机验证。
- **真实模型 turn**：本机无模型，未跑端到端对话；所有“模型看到/没看到”的结论来自代码路径与全仓搜索。
- **并发损坏复现**：为避免污染用户日志，未真的用两个进程写同一 `.jsonl`；H-04 是代码级 confirmed，不是复现实测。

### 复跑命令

```powershell
Set-Location 'E:\GitHub\我的项目\agent-evolution-master'
$env:CARGO_TARGET_DIR='D:\agent-evolution-target\agent-evolution'   # 路径含非 ASCII 时必须

cargo fmt --all -- --check
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test --workspace --offline --no-fail-fast
cargo run -q -p archcheck --offline --
node scripts/check-translations.cjs
node scripts/check-links.cjs        # 无 .git 时预期失败：fatal: not a git repository

Set-Location web
npm run typecheck
npx vitest run
npm run build
node scripts/bundle-budget.cjs
```

## 附录 A：责任闭合卡（跨组件结论）

### A1 记忆

| 环节 | 事实 |
| --- | --- |
| 触发 | `MorrowMemory` 的“新增/忘记”按钮 → `POST /api/memory` / `/forget` |
| 接线 | `crates/server/src/memory_route.rs:85/118/168`；`web/src/morrow/MorrowShell.tsx:345` |
| 执行者 | 手写 `memory.jsonl` 追加；无模型工具、无 prompt 注入 |
| 可观察结果 | UI 能读写；`agent`/`tool`/`cli` 全仓无 memory 消费 |
| 结论 | **confirmed absent**：能力只到“笔记本”，没到“模型记忆” |

### A2 桌面内嵌浏览器

| 环节 | 事实 |
| --- | --- |
| 触发 | 无 UI 入口；`web/src/api/desktop.ts` 4 个导出 0 import |（修复后已删除）
| 接线 | `apps/desktop/src/main.rs:83` 注册 `browser_open/browser_close/browser_navigate` |
| 执行者 | Tauri 第二 WebView 命令存在 |
| 可观察结果 | 只有 DevTools 手动 `invoke` 才能触发；正常用户看不到 |
| 结论 | **confirmed unreachable**：桥存在，产品路径不存在 |

### A3 跨进程写

| 环节 | 事实 |
| --- | --- |
| 触发 | server 运行中执行 `agent-evolution goal` / `agent-evolution chat`，或两个 CLI 进程同时续跑同一 goal |
| 接线 | `server.rs:3883` 与 `goalcmd.rs:285` 都 `Store::open` 后 append；无文件锁 |
| 执行者 | 两个独立的 `Store` 各自 scan 到同一 `last_seq` |
| 可观察结果 | 可能写重复 `seq`；`Store::open` 可能截掉对方半行；CAS 顺序测试不覆盖真并发 |
| 结论 | **confirmed by code, not reproduced**：单写者假设只在进程内成立；跨进程是数据完整性风险 |

### A4 v2 日志

| 环节 | 事实 |
| --- | --- |
| 触发 | 任意 `v:2` 行进入 `sessions/<id>.jsonl` |
| 接线 | `server.rs:1693` 跳过；`server.rs:2612` 只 parse JSON；`store.rs:305` 拒绝；`search_route.rs:237` 拒绝 |
| 执行者 | 同一进程三条读路径 |
| 可观察结果 | 列表/fold/WS 部分应用；search 报错；契约用例 `error_version_2` 期望 error |
| 结论 | **confirmed inconsistent**：不是“某一路写错”，是三条路没有共用同一读入口 |

## 附录 B：台账

逐条可执行清单见 `audit/2026-11-27-findings.csv`。CSV 字段：`ID,优先级,类别,位置,证据,影响,建议,验证,置信度`。报告中的 H/M/L 编号与 CSV 一一对应。

