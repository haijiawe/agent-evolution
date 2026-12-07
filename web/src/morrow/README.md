# Morrow 预览壳

这是 `#/morrow` 的独立预览壳，派生自 `youyuwangzi0001/Morrow@1cc508d`（MIT，见
`LICENSE`）。它不是 Agent Evolution 的生产会话页；生产会话页在
`web/src/components/session/`，只复用这里的三个面板：`memory/MorrowMemory`、
`memory/MorrowSchedules`、`workspace/MorrowSearch`。

入口是 `shell/MorrowPreviewPage.tsx`，由 `web/src/App.tsx` 懒加载；`shell/MorrowShell.tsx`
只负责三栏布局，把各功能面板接起来。

## 目录

```text
morrow/
├─ shell/          预览入口与外壳：PreviewPage、Shell、Sidebar、Titlebar、
│                  ShellRightRail、ResizeHandle、canvasWidth、Find、Palette
│                  morrow.css、morrow-shell.css、morrow-tokens.css、
│                  morrow-primitives.css、morrow-find.css
├─ shared/         types、icons、inline、fonts、demo、agent-evolutionAdapter
├─ conversation/   MorrowConversation、MorrowComposer
│                  morrow-chat.css、morrow-composer.css
├─ workspace/      Projects、FileTree、Git、Terminal、Search、Checkpoints、
│                  Canvas、DocPage 及各自的 CSS
├─ work/           Goal、Todos、Progress、Boards、SuperAgent、Skills、
│                  Connectors 及各自的 CSS
├─ memory/         MorrowMemory、MorrowSchedules、morrow-memory.css
├─ delivery/       MorrowPresents
├─ LICENSE         Morrow 的 MIT 文本
├─ README.md       这张图
└─ AGENTS.md       给 agent 的硬规矩
```

## 边界

| 目录 | 拥有 | 不放在这里 |
| --- | --- | --- |
| `shell/` | 预览入口、三栏壳、标题栏、左栏、右轨、画布拖拽、全局搜索/命令面、基础 CSS | 具体业务面板 |
| `shared/` | 跨面板共享的类型、图标、inline 渲染、字体、demo、真实会话 adapter | 只被一个面板使用的组件 |
| `conversation/` | 中列对话流、输入区 | 会话页的生产 `Composer` |
| `workspace/` | 项目、文件树、Git、终端、工作区搜索、检查点、画布与文档页 | Agent Evolution 的生产工作台 `components/ide/` |
| `work/` | 目标、待办、进展、团队板、子代理、技能、连接器 | `crates/team`、`crates/subagent` 的运行时 |
| `memory/` | 记忆与定时任务 | `crates/schedule` 的规则引擎 |
| `delivery/` | 交付清单 | 生产交付面板 `components/delivery/` |

## 规则

1. 这是预览壳：面板只收 props，不直接读 `SessionStore`；真实数据由 `shared/agent-evolutionAdapter.ts` 折成 `MorrowShellModel`。
2. `morrow` 根下不再新增散文件。新组件先选目录；根目录只保留 `LICENSE`、`README.md`、`AGENTS.md` 和 7 个目录。
3. 测试与源文件同目录，`<Component>.test.tsx`；CSS 跟着 owner 走。`shell/morrow.css` 是唯一的样式汇总入口，顺序是 token → primitives → shell → conversation → workspace。
4. 派生文件头保留 `Derived from ... (MIT). See ../LICENSE.`；不要把上游 `vendor/` 的东西复制进来再改成本地名。
5. 生产壳只通过显式文件路径复用三个面板和 `shell/morrow.css`；不要为了复用把整个预览壳拉进首屏。
