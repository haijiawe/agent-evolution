# 前端样式分片

`web/src/styles/` 放生产界面的分片 CSS；真正的全局入口是上一级的
`web/src/styles.css`，它和 `main.tsx` 的加载顺序一起决定覆盖关系，不要搬走。

## 目录

```text
styles/
├─ base/     tokens（颜色/字号/圆角）、typography（字号接线）、studio（纸面/双区布局）
├─ shell/    nav、header、taskbar、session-footer、dock
├─ chat/     chat、chat-bridge、chat-user-images、composer、transcript
└─ panels/   browser、command、goal-panel、manuscript、plan、
             session-utilities、settings、subagent-window
```

## 边界

| 目录 | 拥有 | 不放在这里 |
| --- | --- | --- |
| `base/` | 设计令牌、全局字号、应用壳的整体纸面与布局 | 单个面板的局部规则 |
| `shell/` | 侧栏、页头、任务栏、会话页脚、停靠栏 | 中列消息流 |
| `chat/` | 中列对话、桥接令牌、用户图片、输入区、转录行 | 右栏面板 |
| `panels/` | 右栏与弹层：浏览器、命令面板、目标/计划、手稿、设置、工具面板、子代理窗 | 全局 token |

## 规则

1. `styles/` 根下不放散 CSS。新分片先选目录；`session-footer.test.ts` 这类测试跟着 CSS 走。
2. `styles.css` 是共享全局文件，默认不动；确需改它时，先确认 `main.tsx` 的加载顺序和覆盖关系。
3. 新分片用 kebab-case；不要新增 `@import`，加载顺序统一由 `main.tsx` 或组件 owner 决定。
4. 变量只在 `base/tokens.css` 定义；面板分片只消费变量，不另起一套配色。
5. 需要覆盖 `styles.css` 的规则，必须由 `main.tsx` 在它之后引入；放进组件里会更早求值，覆盖会静默失效。
