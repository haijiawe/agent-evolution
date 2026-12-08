# runtime/src 的放置规则

runtime 是“把下层能力装成一组工具”的装配层；它不拥有 CLI 参数，也不拥有会话循环。

- `bridges/`：每一种外部能力（MCP、插件、子代理）一个桥接实现。桥只做协议适配和工具描述，不要在这里读配置或决定策略。
- `context_tools/`：把上下文的压缩、检索能力暴露成模型可调用的工具。
- `wiring/`：`build` 与 `BuildOptions`/`WiredTools`。策略收窄（哪些工具可见）应集中在 `wiring`，不要散到各个桥里。
- `src/lib.rs`：模块清单和公开 re-export；保持 `build`、`BuildOptions`、`WiredTools` 的公开路径稳定。

新增一个可接线能力时，先加桥，再在 `wiring` 里显式点名；缺省关闭，缺少工具是 discoverable，永远不会成功的工具不是。
