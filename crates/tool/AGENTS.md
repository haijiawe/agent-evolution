# Tool 目录规则

`crates/tool` 是 L2 工具层：`Tool` trait、注册表、执行器、策略、审批和内建工具。它不写事件日志，也不依赖 agent/server/session。

## 放置

- 内建工具先选 `src/builtin/files/`、`src/builtin/runtime/`、`src/builtin/media/`、`src/builtin/web/`、`src/builtin/workspace/`、`src/builtin/session/` 中的一个。
- `src/builtin/mod.rs` 只保留模块清单、`Options`、`all()` 和跨工具的 re-export；不要往 `builtin/` 根新增实现文件。
- 多个工具共用的纯 helper 放在被最多工具使用的目录，或 `src/` 根的 `path`/`truncate`/`receipt`；不要为了“共享”把它放进 `builtin/` 根。
- 测试跟源文件放在同一个文件；跨工具集成测试留在 `crates/tool/tests/`。

## 模块路径

- 每个模块在 `src/builtin/mod.rs` 用 `#[path = "<dir>/<file>.rs"]` 指向实现，模块名仍在 `builtin` 下，例如 `pub mod fs;`。
- 不要改 `crate::builtin::fs`、`crate::builtin::browser` 等调用路径；`super::*` 和 `crate::builtin::...` 都依赖这个平面命名。
- `browser_helper.mjs` 与 `browser.rs`、`browser_session.rs` 同目录，`include_str!("browser_helper.mjs")` 才能直接工作。

## 边界

- 新增工具要同时在 `src/policy.rs` 里给规则；没被点名的工具会被兜底规则拒绝。
- 工具结果必须经过 `truncate`；不要产出无界输出。
- 没有对应能力时不要注册平台工具：缺一个工具是可发现的，一个永远失败的工具不是。
- 门禁：`cargo test -p agent-evolution-tool`、`cargo clippy -p agent-evolution-tool -- -D warnings`、`cargo run -q -p archcheck --offline`。
