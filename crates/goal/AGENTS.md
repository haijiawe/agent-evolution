# goal/src 的放置规则

目标状态完全由会话日志里的 `goal/*` 事件折叠出来。三个目录对应三层，不要混：

- `model/`：`domain` 只放目标结构和不变量；`events` 只放事件构造与 wire 形状。事件字段变了，`docs/contracts/events-v1.md` 和 `tests/conformance` 必须同一次改。
- `fold/`：把日志折成 `Goal`，并管理竞态围栏。这里不读文件、不起线程；输入是事件切片。
- `runtime/`：纯函数，回答“是否还要再来一轮”。不要在这里调用模型、写日志或持有锁。

`src/lib.rs` 只放模块清单和 re-export；旧的 `goal::domain`、`goal::events` 由重导出保留。
