# schedule/src 的放置规则

这个 crate 不读时钟；所有“现在”都由调用方以 `now_ms` 传入。

- `rule/`：`rule/mod.rs` 只做 rrule 解析和按步数上限的日历推进；`rule/civil.rs` 只做公历与天数换算。两者都不碰文件。
- `registry/`：`registry/mod.rs` 负责一个 `tasks.json` 的原子读写（临时文件 + rename）；`registry/task.rs` 只放任务与 `Due` 的数据形状。
- `src/lib.rs`：模块清单与公开 re-export。`civil`/`task` 是 crate 内部路径，不要把它们变成公开 API，除非先改 README 的公开面。

新增规则能力先改 `rule/` 和 `tests/oracle.rs` 的表格，再改 registry；反过来会让持久化格式先于规则语义变化。
