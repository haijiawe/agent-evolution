# general/ — 通用 Agent 的五张最小任务卡

这五张卡回答的是 [docs/27](../../../docs/27-general-agent-roadmap.md) 的 Wave 0：
G1 研究、G2 文档、G3 操作、G4 数据、G5 长任务，各一条能独立验收的最小任务。

它们不是 `projection/` 那种逐字节日志 golden。每张卡包含：

| 字段 | 作用 |
| --- | --- |
| `id` / `title` / `kind` | `G1`–`G5`，以及这是哪类任务 |
| `prompt` 或 `prompts` | 给模型的任务文本；G5 有两轮 |
| `allowedTools` | 允许调用的工具名；越界由 live runner 拒绝（尚未实现） |
| `budget` | 步数与工具调用上限 |
| `requires` | 任务真正依赖的能力名（如 `office.docx`、`shell`、`checkpoint`）；doctor 用 `general.*` 报告环境侧对应项，不是一一同名 |
| `seeds` | 任务开始前写入工作区的输入文件 |
| `fixture` | **离线自检用的答案**，不是模型产物 |
| `checks` | 验收规则；`liveOnly` 的规则只在真实运行里检查 |

## 离线跑什么

`hearth eval --general` 默认只做离线自检：把 `seeds` 和 `fixture` 写进临时工作区，
再逐条执行 `checks`。它验证的是**卡、fixture 和检查器彼此一致**，不是模型能力。
输出会明确写 `agent=not-run`；不要把离线 `PASS` 读成“任务完成”。

真实模型运行（`--live`）尚未实现。它必须使用同一张卡、同一组 `checks`，并额外执行
`liveOnly` 规则；在它落地之前，Wave 0 只完成了一半，文档不会写成已完成。

## 加一张卡

1. 先写 `requires`，并在 `hearth doctor` 的通用能力段里给同一个名字一个来源。
2. 写 `seeds` 和 `fixture`，让 fixture 是“一个认真做完的答案”，不是空文件。
3. 写 `checks`，优先检查可复算的值和引用，不要只检查“文件存在”。
4. 跑 `hearth eval --general --task Gx`；失败时先判断是卡错了还是检查器错了。
