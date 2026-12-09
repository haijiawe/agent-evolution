# 29 Agent 可视化执行：把事件流折成回合、步骤与调用

**状态：前端 MVP 与节点定位已实现（2026-12-09）；服务端投影未开工**

这篇回答四件事：执行页到底画什么、它凭什么能画、哪些边界刻意没跨、
以及什么证据算做完。

## 1. 为什么不复用聊天记录

聊天记录按「消息」排，适合读结论，不适合回答「这一轮到底干了什么」。同一条
工具调用在聊天里是一张卡，在排障时却要同时看见它属于哪个回合、第几步、有没有
等审批、审批是谁拒的、跑了多久、是不是子代理派出去的。把这些关系塞回消息气泡
只会让两边都变差。

执行页因此按日志的因果结构排：

```
回合 turn
└─ 步骤 step
   ├─ 模型调用 llm/call
   ├─ 回复 assistant/message
   └─ 工具 tool/call
      ├─ 审批 approval/request → approval/decision
      ├─ 结果 tool/result
      └─ 子代理 subagent/catalog → 子会话
```

它是日志的一种只读视图，不是第二份状态。刷新页面后从同一批 durable 事件重建，
不会出现「界面说跑过、日志里没有」的节点。

## 2. 数据从哪来

MVP 不新增接口。`SessionStore` 已经把当前会话窗口的事件放在
`machine.state.events` 里，执行图就在这上面折：

- `buildExecutionGraph(events)` 是纯函数，输入事件数组，输出 `ExecutionGraph`。
- 折叠按 `seq` 排序；只有发现乱序时才复制排序，正常日志不付这份成本。
- 重复 `seq` 只计一次，回放同一页不会把节点翻倍。
- 已知但不属于执行树的类型（`session/start`、压缩、终端等）直接跳过；
  真正未知的类型只累加 `unknownEvents`，界面提示「有 N 条没认出来」，
  不猜它的语义。
- 日志坏行在进入这一层之前已被流层丢弃；这里不抛异常，缺字段按缺字段画。

`SessionStore.flush()` 把图放进 `SessionViewState.execution`，与 `rows`、
`turnChanges`、`toolNames` 同一帧发布。折叠结果按「事件条数 + 首 seq + 末 seq」
缓存，流式输出时每个动画帧不会重走整段日志；重载或分叉后键变了，自然重建。

## 3. 节点怎么折

| 事件 | 节点 | 状态与细节 |
| --- | --- | --- |
| `turn/start` / `turn/end` | 回合泳道 | 结束原因 `error` 为失败，`cancelled`/`interrupted` 为已取消，其余完成 |
| `step/start` / `step/end` | 步骤 | 以 `payload.index`（0 基）归并；封套的 `step` 是 1 基，只作为缺行时的回退。结束原因决定完成/失败/取消 |
| `user/message` | 输入 | 文本预览；标注 steering、仅查看、附件数量 |
| `llm/call` | 模型调用 | 模型名、消息数、工具数；等待回复时为进行中 |
| `assistant/message` | 回复 | 优先回填当前步骤最近的进行中模型节点；写入用量、耗时与结束原因 |
| `tool/call` | 工具 | 参数预览；有调用无结果时保持进行中，不伪造完成 |
| `tool/result` | 工具结果 | **只有 `ok === true` 才算成功**；否则失败，并保留退出码、截断标记与耗时 |
| `approval/request` | 审批 | 等待中；`kind === 'question'` 显示「等待回答」；优先挂到对应工具下 |
| `approval/decision` | 审批结论 | `deny` 为已拒绝，其余为完成；备注写入详情 |
| `subagent/catalog` | 子代理 | 记录子会话 id、名字与模式；优先挂到当前步骤的 `subagent` 工具下 |
| `error` | 错误 | 错误消息进详情 |

两条防御规则值得单独说：

1. **孤儿结果不丢。** `tool/result` 找不到对应 `tool/call` 时仍生成节点，
   详情写明「没有对应的 tool/call」。日志被截断或从中间载入时，读者需要看见
   这条事实，而不是看见一个被静默吞掉的结果。
2. **审批不是工具状态。** 工具失败可以由审批拒绝导致，也可以由执行失败导致；
   图里保留两条节点，避免把「谁拒的」和「为什么失败」混成一个红点。

## 4. 界面

右栏新增「执行」页，和计划、交付、详情并列；窄屏时随停靠栏一起收起。

- **汇总条**：回合、步骤、工具、审批、子代理、异常。异常只数 `error` 与
  `denied`；等待审批不算异常，单独由审批节点显示。
- **实时 / 已结束**：会话在跑或等审批时标「实时」，否则「已结束」。
- **回放**：选择「全部回合」或某一轮，只留那一轮的泳道；这是读日志，不是
  重新执行。
- **全部展开 / 全部收起**：一次改所有回合与节点的折叠状态。
- **只看异常**：筛出含失败、拒绝或等待节点的回合；筛空时给「显示全部」出口。
- **节点详情**：点任意节点，显示类型、标题、详情、状态、`seq` 范围、事件类型
  与 token 用量；子代理节点多一个「查看子会话」，复用现有子代理窗口。
- **在聊天中查看**：节点详情可直接跳到聊天里对应的工具行。标准档下工具行藏在
  收起的步骤过程组里，长过程组还有自己的滚动区；跳转会先展开该组、滚到组内的
  目标行，再对齐聊天主滚动区。精简档不渲染工具行，跳转会先把过程档位抬到标准，
  档位按钮同步变化，仍可手动切回。找不到对应行时退回该回合第一条可见记录，
  不假装定位成功。
- **部分加载**：历史还没取完时提示「只包含已载入的部分」，不把缺页说成完整。

## 5. 明确没做

| 看起来顺手的事 | 为什么没做 |
| --- | --- |
| 服务端 `ExecutionGraph` 投影与 `GET /api/sessions/{id}/execution` | MVP 的事件量在浏览器里折得起；等服务端需要按执行图做查询或大日志分页时再加，避免现在维护两套折叠规则 |
| 把执行图写回日志 | 它是读模型，不是事实。写回去就会产生第二真相 |
| 在图上直接重跑某一步 | 重跑是新的回合，必须走正常的发送与审批；图不提供绕过路径 |
| 把等待审批算异常 | 等待是正常状态；混进异常数会让「异常」失去意义 |
| 解释未知事件 | 未知类型只计数。猜错比留白更贵 |

## 6. 落点

| 文件 | 作用 |
| --- | --- |
| `web/src/state/execution/graph.ts` | 事件流折叠、状态映射、预览与计数 |
| `web/src/state/execution/graph.test.ts` | 完整回合、缺结果、拒绝、孤儿、子代理、乱序、未知类型、性能 |
| `web/src/components/session/execution/ExecutionPanel.tsx` | 执行页：汇总、回放、筛选、泳道、节点详情、跳到聊天 |
| `web/src/components/session/execution/ExecutionPanel.test.tsx` | 空态、汇总、节点详情、只看异常、打开子会话、跳到聊天的回调 |
| `web/src/state/transcript/chatEntries.ts` | `entryForSeq`：把节点 `seq` 映射到可滚动的聊天条目，找不到就返回空 |
| `web/src/vendor/chat/chat/use-chat-viewport.ts` | `scrollToEntry`：按行键定位；行被过程组收起时先展开，长过程组则先滚内部容器，再对齐主滚动区 |
| `web/src/vendor/chat/chat/use-chat-navigation.ts` | `navigateToEntry`：多帧重试后在必要时退回回合定位 |
| `web/src/components/transcript/ChatViewHost.tsx` | 优先用 `tool:<callId>` 精确到工具行，否则退回条目键 |
| `web/src/styles/shell/execution.css` | 执行页与右栏槽位样式 |
| `web/src/state/session/sessionStore.ts` | `SessionViewState.execution` 与按窗口缓存的折叠 |
| `web/src/App.tsx`、`web/src/components/session/SessionView.tsx` | 执行页签、槽位与 portal 接线 |
| `web/src/state/workspace/dock.ts`、`web/src/components/dock/DockPanel.tsx` | 全局页签顺序与内容入口 |
| `web/src/api/core/events.ts` | `subagent/catalog`、审批 `kind`、用户消息 `steering`/`plan` 的类型 |

## 7. 验收

2026-12-09 在本机跑过：

- `npm run typecheck`：通过。
- `npx vitest run`：135 个测试文件、1302 个用例全部通过。
- 定向测试：执行图 13、执行面板 6、聊天条目 20、停靠页 17、停靠面板 12、
  偏好 9，共 77 通过。
- `npm run build`：通过。
- `node scripts/bundle-budget.cjs`：eager 10 个文件、828,499 raw / 253,080 gzip，
  gzip 上限 614,400；总量 35 个文件、5,143,598 raw / 1,377,712 gzip。
- 文档检查：`check-doc-counts`、`check-links`、`check-translations`、
  `check-protocol` 全过。

真实浏览器验收（2026-12-09，1440×960，headless Chromium 连本机 8420）：

- 打开真实会话 `s_tcwbzbpmnxjg1aqsphy1a80xpg` 的「执行」页，汇总为
  **1 轮 / 3 步 / 3 次工具 / 3 次审批 / 1 个子代理**，共 14 个节点；
- 修复了两处只有真实日志才暴露的问题：封套 `step` 是 1 基而折叠按 0 基
  归并，曾多画出一个「第 4 步」；`request/header` 与 `session/system` 属于
  协议已知行，曾被误报成「未知事件」；
- 点工具节点能展开详情（状态、`seq` 范围、`tool/call`），执行面板在右栏
  高度 921 px 内滚动，无横向溢出；
- 通过 API 发一个真实回合（“只回复：执行图验收OK”）：图在 0.5 秒内出现
  输入、步骤、模型三层，步骤与模型都从「进行中」翻到「完成」，4.5 秒后
  「实时」变「已结束」；
- 另一个回合被会话租约拒绝（`already owned by another host`）：图把错误
  显示在回合下，不伪造一个从未发生的步骤。

节点跳转单独做了真实几何验收（长会话 `s_jk84gks9wb0p9w9v5dzszzd53w`，
1 轮 / 7 步 / 25 次工具）：

- 第一次只按「过程组条目」跳，实测只滚到组头，没有到具体工具行；改为优先用
  `tool:<callId>`，并在行高为 0 时自动展开过程组；
- 第二次只对齐聊天主滚动区，矩形算出来是 `top = 24`，但目标行被过程组自己的
  滚动区裁剪，截图里落到了无关正文；真实几何验收因此要求同时检查嵌套滚动容器，
  现在会先滚动过程组内部，再对齐主滚动区；
- 跳转前 `scrollTop` 为 0、`scrollHeight` 3581；跳转后 `scrollTop` 502、
  `scrollHeight` 3989，目标工具行
  `tool:chatcmpl-tool-99d88aaeaddad24c` 距滚动区顶部 22 px、行高 54，截图中
  位于聊天顶部，后续正文从它下面开始；
- 详情条仍显示 `#83 – #90` 与 `repo_map`，证明跳的是选中的那次调用，不是
  相邻节点或回合开头。

边界：只在本机 Chromium 上跑过；没有测 Firefox/Safari，也没有在真实流式
回合中途反复刷新。节点跳转在标准档和 `brief` 档都实测过：`brief` 下点击后
过程档位会变成「标准」，精确落到工具行；档位变化是可见的，不会静默改偏好。

## 8. 下一步

1. 若事件窗口经常超过前端一次能折的量，再做服务端投影；届时两边共用同一份
   规则表，前端只负责画。
2. 把执行图纳入诊断导出：出问题时不用让用户描述「第几步失败」，直接附一段
   可复核的图。
