---
dir: crates/config
layer: L0
role: config file, home directory, defaults, and MCP entry validation warnings
public: [Config, SandboxAccessConfig, MCPServerConfig, MCPOAuthConfig, MCPConfig, MCPConfigError, SkillsConfig, SubagentConfig, SubagentProviderConfig, PluginsConfig, ExpertsConfig, TeamConfig, load, home_dir, default_path, plugin_root, expert_roots, subscription, SANDBOX_READ_ONLY, SANDBOX_WORKSPACE_WRITE, SANDBOX_FULL_ACCESS]
may_import: [agent-evolution-core]
must_not: [agent-evolution-exec, agent-evolution-sandbox, agent-evolution-session, agent-evolution-llm, agent-evolution-tool, agent-evolution-protocol, agent-evolution-server, agent-evolution-cli]
gate: make arch
---

# agent-evolution-config

## 做什么

`agent-evolution-config` 负责 `~/.agent-evolution/config.json`（或 `AGENT_EVOLUTION_HOME` 指向的目录）的读取、默认值与校验。
配置里的未知成员被忽略，这样更新的配置可以交给旧版本加载；缺失文件不是错误，直接返回默认值。
MCP 条目的错误不会让整份配置加载失败：坏条目被跳过并记录到 `warnings()`，其余服务器照常可用。
这个选择是刻意的——一个服务器的拼写错误不能阻止整个运行时启动。

## 公开面

- `Config`：`defaults()`, `load(&Path)`, `validate()`, `ensure_data_dir()`, `warnings()`,
  `mcp_warnings()`, `usable_mcp_servers()`, `skill_roots()`, `sandbox_allow_net()`；字段
  `profile`, `model`, `provider`, `ca_file`, `data_dir`, `sandbox`, `sandbox_access`, `debug`, `mcp`, `skills`,
  `subagent`, `verify`, `fallback`。
- `MCPServerConfig` / `MCPOAuthConfig` / `MCPConfig` / `SkillsConfig` / `SubagentConfig`：与 Go 配置相同的
  JSON 形状（`servers`, `roots`, `maxDepth`, `timeoutMs` 等）。`MCPOAuthConfig` 的
  `oauth` 为空对象时表示让 CLI 做发现；它只放端点、client 和 scope，token 不在配置里。
- `SandboxAccessConfig`：`sandboxAccess` 对象，三个成员 `read`、`write`、`network`。
  `read`/`write` 是对沙箱默认授权的整体替换（显式空列表表示“什么都不额外授权”）；
  `network` 是布尔值，决定沙箱子进程能不能用网络，缺省即 `false`。
  三个成员都是 `Option`，因为“没写”和“写了 false/空列表”必须可区分：
  前者落到默认值，后者是操作者的明确决定。`sandbox_allow_net()` 是读 `network` 的
  唯一入口——它把“缺省”和“显式 false”收敛成同一个有效答案 `false`。
- `CacheConfig` / `CacheProviderConfig` / `PruneConfig`：`cache` 段。前者是
  `providers`（按 host 覆盖内置缓存表）加 `prune`（请求级工具结果修剪，默认关）。
  这里只做**解析与校验**：`mode`/`scope` 只接受文档里的拼写，同一 host 不许声明两次，
  `maxOutputBytes` 为 0 且启用即报错。把段落翻成 `agent_evolution_llm::CachePolicy` 是
  `agent-evolution-cli` 的 `cachewire`——本 crate 是 L0，不能 import LLM crate。
- `VerifyConfig`：`verify` 段。`afterEdit` 默认 `false`；开启后 `agent-evolution-cli` 在
  `fs_write`/`fs_edit`/`fs_apply_patch` 成功后自动调用 `verify`。`only` 默认 `test`，
  接受空（all）、`all`、`test`、`lint`、`build`；其他拼写在 `validate()` 报错。
- `SearchConfig`：`provider`（空/`json`/`duckduckgo`/`bing`）、`endpoint`、`key`。
  `duckduckgo` 与 `bing` 是免 key 的内置 HTML 页面；它们不会因为没有 endpoint 而消失。
  空 provider + 空 endpoint 仍然表示“没有 `web_search`”，默认不会把查询发出去。
- `subscription`：内置订阅线路目录。每条线路固定 `id`、wire 协议、默认 base URL 和认证
  方式；`OAuthConfig::resolved()` 与 `agent-evolution auth login` 都读这一张表。API-key 线路不需要
  OAuth 注册，`agent-evolution auth login` 只把 `AGENT_EVOLUTION_API_KEY` 存进 token 文件。
  `glm-coding-plan` 与 `workbuddy` 是没有 RFC 6749 端点的浏览器流，`oauth.rs` 为它们各留
  一条分支；`minimax-code` 仍是标准设备码，只是设备请求多带 PKCE。
- `home_dir()` 与 `default_path()`：先看 `AGENT_EVOLUTION_HOME`，否则用户主目录下的 `.agent-evolution`。
- 沙箱模式常量 `SANDBOX_READ_ONLY`、`SANDBOX_WORKSPACE_WRITE`、`SANDBOX_FULL_ACCESS`。

## 依赖与边界

只依赖 `agent-evolution-core` 与标准库（外加 serde/serde_json），不得导入任何更高层的 crate。
配置层不知道沙箱如何安装、会话如何写日志，也不执行任何命令；`ensure_data_dir()` 只创建数据目录
并写入再删除一个探针文件，不修改配置本身。

## 不要做

- 不要把未知的 JSON 成员当作错误；旧版本必须能读新配置。
- 不要让一个坏 MCP 条目阻止整份配置加载。
- 不要在库代码里对 I/O 或解析结果使用 `unwrap()`/`expect()`。
- 不要把 `dataDir` 为空当作合法配置（回落到默认目录）。
- 不要把 `sandboxAccess.network` 写成裸 `bool` + `#[serde(default)]`：那样“没写”和
  “写了 false”会合并成同一个值，以后想改默认值就没有据可依了。
