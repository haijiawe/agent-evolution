# general/ — 通用 Agent 的五张最小任务卡

这五张卡回答的是 [docs/27](../../../docs/27-general-agent-roadmap.md) 的 Wave 0：
G1 研究、G2 文档、G3 操作、G4 数据、G5 长任务，各一条能独立验收的最小任务。

它们不是 `projection/` 那种逐字节日志 golden。每张卡包含：

| 字段 | 作用 |
| --- | --- |
| `id` / `title` / `kind` | `G1`–`G5`，以及这是哪类任务 |
| `prompt` 或 `prompts` | 给模型的任务文本；G5 有两轮 |
| `allowedTools` | 允许调用的工具名；live runner 在 `specs()` 里隐藏其余工具，越界调用会被拒绝并记失败 |
| `budget` | 步数与工具调用上限；live runner 用 `steps` 做 `max_steps`，用 `toolCalls` 拒绝超额调用 |
| `requires` | 任务真正依赖的能力名（如 `office.docx`、`shell`）；doctor 用 `general.*` 报告环境侧对应项，不是一一同名 |
| `seeds` | 任务开始前写入工作区的输入文件 |
| `fixture` | **离线自检用的答案**，不是模型产物；live 不写它 |
| `checks` | 验收规则；`liveOnly` 的规则只在 live 运行里检查 |

## 离线跑什么

`hearth eval --general` 默认只做离线自检：把 `seeds` 和 `fixture` 写进临时工作区，
再逐条执行 `checks`，跳过 `liveOnly`。它验证的是**卡、fixture 和检查器彼此一致**，不是
模型能力。输出会明确写 `agent=not-run`；不要把离线 `PASS` 读成“任务完成”。

## live 跑什么

`hearth eval --general --live` 用配置里的真实 provider 跑同一批卡：

- 工作区里只写 `seeds`，不写 `fixture`；`fixture` 是离线答案，写进去就成了作弊。
- 工具面收窄到 `allowedTools`；调用名单外的工具会得到一个 `tool_not_allowed` 工具错误，
  并让这张卡失败。
- `budget.toolCalls` 是硬上限；超出的调用得到 `tool_budget_exhausted` 错误，并让这张卡
  失败。
- 所有 `checks` 都执行，包括 `liveOnly`。
- G2 的 `liveOnly` 检查是 `kind: "docx"`：它用 `hearth office read` 的同一套 reader 读回
  `letter.docx`，断言 3 个正文段落、1 张表、3 行和关键文本都在文件里。`document.json`
  只是模型自报，不能替代这个检查。
- G5 的两轮在同一个工作区、同一份会话日志上跑；第二轮能从日志读到第一轮的历史。
- 工具预算跨轮共享；`steps` 是每一轮的 `max_steps`，不是两轮相加。

live 会花 token、会调用真实工具。它证明的是“这个模型在这台机器上这一轮做完了”，
不是模型排名。2026-12-04 的本机基线是 `5/5 live tasks passed`，模型
`auto/deepseek-v4.1-flash`；G1–G5 的步数/工具调用依次是 3/3、7/6、9/8、3/3、7/9。
G3 那一轮用了 83.6 秒和 8 次工具调用，接近预算上限，说明它是五张卡里最不稳定的一张。
模型有随机性：同一张卡早先的轮次曾在 G2 和 G3 失败，卡与 office 修复后的这一轮才是 5/5。

## 加一张卡

1. 先写 `requires`，再确认 `allowedTools` 里的每个名字都是真实注册的工具；
   `checkpoint` 这种内部机制不是工具名，放进去会被 live 预检拒绝。
2. 写 `seeds` 和 `fixture`，让 fixture 是“一个认真做完的答案”，不是空文件。
3. 写 `checks`，优先检查可复算的值和引用，不要只检查“文件存在”。
4. 跑 `hearth eval --general --task Gx` 和 `hearth eval --general --live --task Gx`；
   失败时先判断是卡错了、模型没做完，还是检查器错了。
