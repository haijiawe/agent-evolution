# import/src 的放置规则

这是单向导入：旧格式只在这里被认识，产物一定是一份当前版本能直接折叠的 v1 日志。

- `detect/`：只读旧目录，回答“这是不是旧 session、版本是多少”。不创建、不修改任何文件。
- `mapping/`：纯映射，产出 `Plan`；不落盘。映射不过去就报 `ERR_PLAN_STALE`/`ERR_BAD_LOG`，不要猜。
- `write/`：唯一有副作用的一步；写新日志前先确认目标不存在，写完保持原子性。不要把写逻辑塞进 `mapping`。
- `support/`：`error` 是公开错误码，`jsonx` 是旧格式的宽松 JSON 读取；两者都不认识 session 业务字段。

旧格式字段只在这一个 crate 里出现；`session` reader 不应该知道它从哪来。
