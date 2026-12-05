---
name: self-improvement
description: 用 Hearth 自己的评测失败驱动下一轮改进：读 `hearth eval --brief` 的简报，复现、做最小修复、补检查、再用同一张卡和 gate 复测；把重复两次的流程固化成新技能。任何“我变强了”的结论必须有前后证据，不能只凭一次跑通或口头声称。
---

# 自我改进循环

自我改进不是“再跑一次评测”，也不是“改个按钮”。一次可验收的改进至少有四段：

1. 一次失败留下了证据；
2. 有人（或 Agent）按证据复现了它；
3. 改的是原因，不是期望值；
4. 同一张卡和全量门禁都给出了前后对比。

任何一段缺失，就只能叫“尝试”，不能叫“提升”。

## 0. 先确认底座在

在改动任何东西之前，先跑只读探测，确认自己不是在猜：

    hearth eval --general
    hearth eval --general --live --list
    hearth skill list
    hearth doctor

- 离线 `hearth eval --general` 只证明卡、fixture 和检查器一致，不证明模型会做。
- `--live` 需要真实 provider；没有模型或额度时，停在离线层，明确说“没跑真实模型”，不要伪造通过。
- `hearth skill list` 显示模型实际被提供的技能；`hearth doctor` 显示环境能力。两者都可能为空，为空就说为空。

## 1. 让失败留下简报

用 `--brief` 把失败变成可带走的证据，而不是终端里滚掉的一行：

    hearth eval --general --live --repeat 3 \
      --model <model-id> \
      --history .hearth/eval-history \
      --brief .hearth/improvements \
      --keep

每次命令会在 `--brief` 下建一个独立运行目录，里面有 `index.md` 和每张失败卡一份 Markdown。卡简报含：失败检查、最终答复、token/工具计数、保留的工作区（带 `--keep` 时）、复现命令，以及“不要改期望值”的约束。没有失败也会写索引，空结果同样留痕。

先读 `index.md`。只选一个失败进入下一轮；不要同时改三张卡，否则无法归因。

## 2. 先分清“真失败”和“抖动”

同一张卡、同一个模型，按简报里的命令原样复现：

    hearth eval --general --live --task <id> --model <model-id> --keep

- 如果稳定失败：这是产品/卡的问题，继续第 3 步。
- 如果时好时坏：先按抖动处理。用 `--repeat 3` 再跑，找超时、临时目录、进程回收、网络重试一类原因；不要把检查改严来“消灭”抖动。
- 如果一次就过：不要立刻宣布修好了。至少再跑两次，并保留两次的 `--history` 记录。

## 3. 读证据，不读猜测

按这个顺序看：

1. 简报里的 `## What failed`：具体哪条检查、期望什么、实际什么。
2. 保留工作区里的真实文件：模型到底写了什么，缺了什么。
3. 任务卡 `tests/golden/general/<id>-*.json`：允许的工具、预算、检查规则。
4. 对应 runner/checker 代码：检查是否真的读文件，而不是读模型自述。

只改能解释失败的最小位置。不要为了让红变绿去改 `expected`、放宽检查、增加预算或删掉失败分支；如果期望本身错了，要单独说明理由，并把它当成一次契约变更，而不是一次修复。

## 4. 修完必须复测

如果想让机器把“读简报 → 在工作树里改 → 跑门禁 → 复测同一张卡”走完，先用
`hearth self repair`：

    hearth self repair <brief-dir> --dry-run
    hearth self repair <brief-dir> --model <model-id> --task <id>

它从当前 `HEAD` 开一个临时工作树，模型只改工作树；`repair.patch`、`verify.log` 和
`eval.log` 都留在运行目录。默认不合并，先人工读 patch 和日志；确认后才加 `--apply`。
没有检查真正跑过的修复不能被 `--apply`，所以不要用 `--no-verify` 绕过复测。

自动修复不替代判据：`eval: PASS` 才是同一张卡复测通过，`verify: PASS` 才是仓库门禁通过。
两者都绿之前，仍然只能叫“尝试”。

手工路径仍然是：

先单卡：

    hearth eval --general --live --task <id> --model <model-id> --keep

再全量：

    hearth eval --general
    hearth eval --general --live --gate --baseline <baseline.json>

再代码门禁（在 Hearth 仓库里）：

    powershell -File check.ps1

报告里要写清：改前是什么、改后是什么、哪条命令证明了它、还有哪些没覆盖。没有前后对比，就不要写“已提升”。

## 5. 把重复流程固化成技能

当同一套步骤连续两次成功，才值得把它变成技能；一次性的技巧留在会话里，事实性偏好写进 memory，不要塞进 SKILL.md。

技能目录至少要有 `SKILL.md`，开头是：

    ---
    name: <短名>
    description: <一句话说明何时加载；写触发场景，不写营销词>
    ---

正文写可执行步骤、命令、边界和失败处理。技能只描述流程，不能凭空授予新工具或新权限；需要新能力时，改代码或装插件，不要只在文档里声称有。

写完先装到临时 root 让同一个 scanner 验一遍：

    hearth skill install --from skills/<name> --root <tmp-skill-root>
    hearth skill list --root <tmp-skill-root>

扫描器拒绝时，按它给的原话修 frontmatter 或正文，不要绕过。确认可用后，再装到真实 root：

    hearth skill install --from skills/<name>

装完用 `hearth skill show <name>` 读回正文，确认模型看到的是你写的那份。

## 6. 停止条件

出现以下任一情况就停，不要用更多动作掩盖：

- 没有真实模型或额度，无法产生 live 证据；
- 复现三次仍不能稳定复现，且没有抓到日志/工作区证据；
- 修复需要改契约、权限或数据格式，但用户还没确认；
- 全量门禁有与本次无关的红色，且尚未分清是不是自己引入的。

停下来时，把“已经确认的事实”“还没确认的假设”“下一步需要谁做什么”分开写。诚实的未完成，比虚假的“已完成”有用。
