# styles/ —— 先读 README.md

生产界面的分片 CSS。`web/src/styles.css` 是共享全局入口，不要搬进这里。完整目录见 `README.md`。

四条硬规矩：

1. `styles/` 根下只放 `README.md`、`AGENTS.md` 和 4 个功能目录；新分片先选目录，测试跟着 CSS 走。
2. 不要新增 `@import`；加载顺序由 `main.tsx` 或组件 owner 决定，覆盖 `styles.css` 的规则必须排在它之后。
3. 设计变量只在 `base/tokens.css` 定义；其他分片只消费，不另起一套配色。
4. 新分片用 kebab-case；不要为了“看起来独立”把全局纸面复制一份。
