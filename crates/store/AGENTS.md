# store/src 的放置规则

这个 crate 是可重建的 SQLite 索引；日志仍是唯一真相，任何一行都必须能删掉重建。

- `index/`：`store` 持有连接、查询入口和 `Store`；`schema` 只放建表与触发器语句；`rebuild` 只从会话日志灌库。三者的顺序是 `schema` → `store` → `rebuild`，不要让 `schema` import `store` 以外的运行时状态。
- `search/`：`search` 只做 FTS5 查询与片段高亮；`cursor` 只做游标编解码。查询词必须继续被引用为字面量，不能把用户输入当 FTS5 语法。
- `src/lib.rs`：模块清单与公开 re-export。旧的 `crate::store` / `crate::schema` / `crate::rebuild` / `crate::cursor` 由 crate 内部别名保留。

改表结构时同时改 `schema`、`rebuild` 和一个能证明重建后查询一致的测试；只改 schema 会让已有索引在下次打开时静默缺列。
