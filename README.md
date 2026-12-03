# hearth

`hearth` 是一个本地编程 Agent 宿主：一个可执行文件、一条只追加的事件日志、一个只监听
loopback 的 HTTP/WebSocket 服务，以及一层可选的桌面外壳。工具跑在沙箱里，每个动作先过策略、
需要时过审批；会话可以中断、恢复、分叉、压缩、导入和检索，也可以派生子代理。

它是一个已退役 Go 实现（`forge-go`）的 Rust 重写。那棵 Go 树已于 **2026-11-17 删除**；行为判据
冻结在 `docs/contracts/` 与 `tests/` 里，构建和测试期间不读旧树。

## 这是什么

- **单机优先**：默认只监听 loopback，不需要外部数据库或消息队列。
- **日志是唯一真相**：每个会话的事实都按顺序追加到 `<dataDir>/sessions/<id>.jsonl`，永不重写。
- **边界是 crate**：二十六个产品 crate 分四层，`architecture.yaml` 与 `tools/archcheck` 守住依赖方向。
- **失败要大声**：约束不住的沙箱拒绝启动，跑不了的检查报 `SKIP`，没做完的工作不标成完成。

## 快速开始

在新开的 PowerShell 里：

```powershell
cargo build --release -p hearth-cli --offline
cargo test --offline
cargo run -q -p archcheck --offline
pwsh -File check.ps1
```

三条硬约束：构建路径必须是 ASCII；只能用 MSVC；必须带 `--offline`。如果 checkout 路径含中文，
先把 `$env:CARGO_TARGET_DIR` 指到一个 ASCII 目录。完整说明见
[概述与快速开始](docs/manual/overview.md#2-快速开始)。

构建出的二进制在 `target/release/hearth.exe`。`bin/hearth.exe` 是手工重建的发布件，不是
Cargo 产物。

## 技术栈

| 层 | 选型 | 为什么 |
| --- | --- | --- |
| 核心 | Rust 2021、MSVC、同步阻塞 | 单机、可离线构建、不引入 async runtime |
| 服务端 | 内置 HTTP/1.1 + WebSocket | 每连接一个线程，只监听 loopback |
| 数据 | 只追加 JSONL + 可重建 SQLite FTS5 索引 | 日志是真相，索引删了能重建 |
| 模型 | OpenAI-compatible、Anthropic、Gemini、Responses | 共用一套 SSE 传输、取消与日志字段 |
| 界面 | React + TypeScript + Vite | 不引入 UI/CSS 框架，构建产物嵌进二进制 |
| 桌面 | Tauri 2 | 独立 workspace，不进入默认门禁 |
| 沙箱 | Windows Job Object/AppContainer、Linux Landlock、macOS `sandbox-exec` | 约束不足时 fail closed |

精确版本（Rust、Node、React、Vite 等）只在
[技术栈与版本基线](docs/manual/overview.md#11-技术栈与版本基线) 维护，不在多处重复。

## 仓库结构

| 路径 | 放什么 |
| --- | --- |
| `crates/` | 二十六个产品 crate，按 L0–L3 分层；每个 crate 一份边界 README |
| `tests/` | 语言中立的判据：一致性用例、fixture、golden、e2e、WebSocket 语料 |
| `docs/` | 手册、决策、执行记录、对比、运维与冻结契约 |
| `web/` | React 界面，`web/dist` 在编译期嵌入二进制 |
| `apps/desktop/` | Tauri 2 桌面壳，独立 Cargo workspace |
| `skills/`、`workbenches/`、`examples/` | 技能、工作台与可运行样例，都是数据或独立扩展入口 |
| `tools/` | `archcheck`、`bench` 两个构建期门禁 |
| `scripts/` | `sync.cjs`、安装与文档检查脚本 |

更细的 crate 职责与“新东西该放哪”的表在
[架构与安全](docs/manual/architecture.md#81-26-个产品-crate四层) 与
[crates/README.md](crates/README.md)。

## 文档

| 文档 | 什么时候读 |
| --- | --- |
| [docs/manual.md](docs/manual.md) | 手册总览：按目标选择分册 |
| [概述与快速开始](docs/manual/overview.md) | 第一次构建、配置、跑一轮 |
| [使用与能力](docs/manual/using.md) | 查工具、沙箱、技能、子代理、界面 |
| [架构与安全](docs/manual/architecture.md) | 理解事件日志、执行流程、crate 分层 |
| [参考与运维](docs/manual/reference.md) | CLI、HTTP/WS、构建、发布、边界 |
| [验证记录与限制](docs/manual/verification.md) | 本机实测证据与明确不声称的能力 |
| [AGENTS.md](AGENTS.md) | 写代码之前必须遵守的规则 |
| [docs/README.md](docs/README.md) | `docs/` 全部文档的索引 |
| [docs/contracts/README.md](docs/contracts/README.md) | 冻结的事件、CLI、HTTP/WS 与 crate 表面 |

## 构建与验证

Windows 上的完整门禁：

```powershell
pwsh -File check.ps1
```

它依次跑 `fmt`、`clippy -D warnings`、`archcheck`、`cargo test`、文档链接与计数检查、
契约译文检查，以及前端的 typecheck、vitest、build 与 bundle budget。CI 在 Windows 与
Ubuntu 上跑同一套 Rust 测试，另有一个 macOS job 验证 `sandbox-exec`。细节见
[docs/ci.md](docs/ci.md)。

`make check` 只在装了 GNU make 的机器上可用；没有 make 时直接跑 `check.ps1`，不要声称
`make check` 通过。

## 边界

这些是产物的性质，不是隐藏的待办：

- Web 终端是“一次一条命令”的行式通路，不提供交互式 ConPTY；独立 `pty` 工具只在 Windows +
  `full-access` 注册。
- 交叉目标 release 构建只做编译检查，不链接；真正的原生产物由 CI 的对应 runner 产出。
- `https://` 与自定义 CA 路径已经对着脚本化服务器验证；四种 provider 的真实回合走过 loopback
  网关，但没有对每家厂商的 TLS 端点逐一验证。
- 还缺什么、优先级与代价在 [docs/agent-gaps.md](docs/agent-gaps.md)。

完整的验证证据与限制见
[验证记录与限制](docs/manual/verification.md)；接口与命令的边界见
[参考与运维](docs/manual/reference.md)。

## License

MIT。见 [LICENSE](LICENSE)。
