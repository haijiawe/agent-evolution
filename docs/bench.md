# hearth-bench —— 性能测试台与基线门禁

已退役 Go 树里 `scripts/bench` 的 Rust 移植。那棵树在 2026-11-17 删掉了，但它的决策留了下来：指标名、单位、基线文档的形状和门禁策略都保留，只把 `goVersion` 改名为 `rustVersion`。2026-11-29 增加了两样东西：每个指标在独立子进程里测，以及给设备噪声指标加可选的绝对下限/上限（`floor` / `ceiling`）。

## 为什么要有第二个测试台

`cargo bench` 量的是一个 crate 里的函数。这个测试台量的是用户看得见的产品：`hearth` 可执行文件、磁盘上的会话日志、JSON 编解码器。它只写一份语言无关的文档，所以一次 Rust 运行和一次 Go 运行能在同一平台上比较，而不必共用一套 schema。

## 命令行开关

| 开关 | 默认值 | 含义 |
| --- | --- | --- |
| `-out <path>` | 空 | 把这次运行合并进 `<path>` 处的文档（仓库相对路径） |
| `-baseline <path>` | `scripts/bench/baseline.json` | 与这份文档比较；`""` 表示只记录不比较 |
| `-fail-over <pct>` | `10` | 某一行没有 `tolerance` 时的兜底容差 |
| `-strict` | 关 | 指标超出容差回退时退出码 1 |
| `-require-baseline` | 关 | 本平台没有记录时退出码 1 |
| `-append-profile` | 关 | 打印 no-fsync / 每 100 条 fsync / 每条 fsync 三段追加成本后退出；只诊断，不记录、不门禁 |
| `-metric <name>` | 空 | 只跑一个指标，向 stdout 打印一行 JSON；顶层运行用它把每个指标放进独立子进程 |
| `-h`、`-help` | — | 打印用法并退出 0 |

`-flag value`、`-flag=value`、`--flag value` 和 `--flag=value` 都能用，和 Go 的 `flag` 包一样。解析在第一个位置参数处停止。

## 指标

| 名称 | 单位 | 越大越好还是越小越好 | 负载 |
| --- | --- | --- | --- |
| `version_startup` | ms | 越小越好 | 1 次不记录的预热启动 + 20 次 `hearth --version`，每个阶段一次 |
| `session_append_fsync` | events/sec | 越大越好 | 200 次追加，每条事件一次 fsync，20 个阶段 |
| `session_append_batch` | events/sec | 越大越好 | 2,000 次追加，`sync_every=100`，20 个阶段 |
| `session_append_shipped` | events/sec | 越大越好 | 同上，但用 `Options::default()`——二进制真正出厂的那套策略 |
| `session_open_10k` | ms | 越小越好 | 同一份 10,000 × 3,800 字节日志重新打开一次（`Store::open`），20 个阶段 |
| `session_replay_10k` | events/sec | 越大越好 | 一份 10,000 × 3,800 字节的日志；重新打开并读回，20 个阶段 |
| `session_projection_10k` | events/sec | 越大越好 | 同一份日志用 `Projection::fold` 折叠，20 个阶段 |
| `event_roundtrip` | ns/op | 越小越好 | 20 个阶段 × 1,000 次对一条 4KB 事件的规范编组加解析 |

每个阶段产出一个样本。`value` 取最快的那个阶段（延迟类取最小值，吞吐类取最大值）；`p50`/`p95` 是最近秩百分位。低于中位数一半的样本在汇总前被丢弃，但只在还剩至少两个样本时才丢。数值保留四位小数。时钟没有前进的阶段最多重试六次；失败的阶段是错误，不是零。

**每个指标由两次独立的 `hearth-bench -metric <name>` 子进程测量，取两者中较好的一次。** 顶层父进程只负责找一次 `hearth` 二进制、按顺序启动子进程、收集 JSON 行。这样上一项写的页缓存、磁盘队列或分配器状态不会决定下一项的数字；一次被外部负载打断的测量也不会变成代码回退，真正的回退会在两次里都出现。整轮仍是一个 `-strict` 入口，60 秒预算也仍在父进程里计算，超时就跳过后续指标并写明一行。

容差**按行**存储：`session_append_fsync`、`session_append_batch`、`session_append_shipped` 和 `session_open_10k` 是 `0.35`（35%），其余四个是 `0.10`（10%）。只有在基线行写着 `tolerance == 0` 时才用 `-fail-over`。

设备噪声大的几行还可以在基线里写可选的绝对边界：

- `floor`：越大越好的指标的下限。当前 `session_append_batch = 25,000 events/sec`、`session_append_shipped = 20,000 events/sec`、`session_replay_10k = 100,000 events/sec`。有 `floor` 时，低于它才是回退；与历史值的百分比只打印出来作诊断，不再决定红绿。`shipped` 这一行的意义是：只有当有人把默认策略改回每条一 fsync 时它才会掉下去，而那正是它要抓的。
- `ceiling`：越小越好的指标的上限。当前 Windows 的 `version_startup = 12 ms`，以及所有平台的 `session_open_10k = 5 ms`。桌面被占用时 7–10 ms 是正常噪声；超过 12 ms 才是启动路径回退。打开一份 40 MiB 日志现在是 0.24 ms 量级，5 ms 这条线要抓的是「有人把全量扫描放回来了」，不是毫秒级抖动。

没有 `floor`/`ceiling` 的行仍按百分比容差比较。边界和容差一样是文档的一部分，不是命令行开关——改它要改基线并写清理由。

下面这段数字是字段形状的占位符，不是实测记录。真实的记录在 `scripts/bench/baseline.json` 里：windows/amd64 来自本机，linux/amd64 来自托管 runner，darwin/arm64 来自 macOS runner。只从稳定的构建里记录新行。

```json
{
  "version": 1,
  "baselines": [
    {
      "os": "windows",
      "arch": "amd64",
      "rustVersion": "rustc 1.85.0 (…)",
      "timestamp": "2026-01-01T00:00:00Z",
      "results": [
        {
          "name": "version_startup",
          "unit": "ms",
          "value": 0,
          "samples": 20,
          "p50": 0,
          "p95": 0,
          "tolerance": 0.1,
          "ceiling": 12
        }
      ]
    }
  ]
}
```

规则，全部在 `tools/bench/src/baseline.rs` 里有单元测试：

- version 必须是 1；集合必须非空；每条记录都要有 `os`、`arch` 和至少一个结果。顶层的旧的单份报告会被接受，并包成一个单记录集合。
- `floor`、`ceiling` 都是可选字段；缺省表示这一行仍按 `tolerance` 的百分比比较。记录新基线时，`hearth-bench` 会按指标名和平台自动写入当前边界，避免下一次 `-out` 悄悄丢掉它。
- 选择同时匹配 `os` **和** `arch`；最新的 RFC 3339 时间戳获胜，比较时考虑时区偏移。可解析的时间戳胜过不可解析的；并列时保留第一条记录。
- upsert 就地替换第一条匹配的记录，丢弃后面的重复项，平台不存在时追加一条新记录。写入器拒绝覆盖一份无法解析的文件。
- 编组用两空格缩进、只用 LF、字段顺序稳定、恰好一个结尾换行。

Rust 的架构名在文档里映射成 Go 的名字（`x86_64` → `amd64`、`aarch64` → `arm64`、`x86` → `386`），这样两个实现共用一套键空间。

## 门禁策略

1. `-baseline ""` → 只打印记录说明，不比较，退出 0。
2. `-baseline` 处没有文档 → 打印 `No baseline file at …`，没有可比较的东西；即使带 `-strict` 也退出 0，只有带 `-require-baseline` 才退出 1。
3. 文档存在但本平台没有记录 → 打印一行诚实的跳过说明，外加它确实记录了的那些平台；退出规则同 (2)。`-strict` 会追加一句说明：什么都没被门禁约束，以及为什么仍然退出 0。
4. 找到记录 → 按 `name` 比较行。`"events/sec"` 和 `"MB/s"` 是越大越好，其余单位都是越小越好。`pct = (current - baseline) / baseline * 100`，越大越好的指标反过来算；变差超过基线行容差就是 `REGRESSED`。基线值为零是 `SKIP`，永远不会是 `REGRESSED`。新增的行和被删掉的行会被报告，但永远不会导致失败。
5. 报告模式下回退也退出 0。只有 `-strict` 退出 1，并给出计数。
6. `rustVersion` 不同会被记录下来；门禁照常适用。

## Windows 记录，以及为什么要重测

`scripts/bench/baseline.json` 原本只有一条记录，2026-11-16 对着 M7 那棵树测的（7.5 MB 二进制、十个 crate）。现在这棵树是 8.5 MB，按设计多了六个 crate。记录在机器稳定下来之后于 2026-11-19 重测；这些差值写在这里，而不是悄悄吸收进容差里：

| 指标 | 2026-11-16 | 2026-11-19 | 差值 |
| --- | --- | --- | --- |
| version_startup | 5.14 ms | 6.37 ms | 慢了 24% |
| session_append_fsync | 4,501 /s | 4,354 /s | −3% |
| session_append_batch | 76,942 /s | 89,477 /s | 快了 16% |
| session_replay_10k | 159,766 /s | 148,230 /s | −7% |
| session_projection_10k | 92,313 /s | 84,630 /s | −8% |
| event_roundtrip | 2,843 ns/op | 2,849 ns/op | +0.2% |

`event_roundtrip` 相差在 0.2% 以内，说明机器和 release profile 就是当初产出旧记录的那一套；这并不能解释启动那一行的变化。新增的六个 crate 是最明显的候选，但这一点没有被隔离验证，而诚实的说法就是：没有验证。6.4 ms 的启动仍然低于已退役 Go 树的 7.2 ms，也远低于任何 JS harness。记录的作用是抓**今天**这棵树的回退；留一份过期记录，只会得到一个谁都不打算去修的红门禁。

## Linux 记录，以及为什么托管机器的数字只作参考

`linux/amd64` 于 2026-11-19 由 `bench.yml` 在 `ubuntu-latest` 上记录（rustc 1.100.0）。同一个 runner 标签上的同一个作业，隔一小时跑两次，I/O 指标差了不止两倍：

| 指标 | 运行 A | 运行 B |
| --- | --- | --- |
| session_append_batch | 77,828 /s | 37,756 /s |
| session_replay_10k | 77,310 /s | 135,271 /s |

提交进去的记录是运行 B，用单次构建的测试台测的。共享 runner 告诉你的是平台的形状，不是节拍器；正因为如此，工作流里的 `-strict` 那一步是 `continue-on-error`，而真正应该给 Linux 工作设门禁的，是你自己控制的机器上测出的 Linux 记录。

同一工作流产出的 `windows-latest` 产物没有提交：它的 `session_append_fsync` 是 368/s，而产出 Windows 记录的那台机器上是 4,354/s，后来一次手动触发测到 274/s。托管 Windows 的磁盘就是慢这么多，把两台机器塞进同一个 `windows/amd64` 键下，门禁就毫无意义了。

第三次触发（2026-11-20，run 44621655899）又产出了一份 Linux 记录——`session_append_batch` 35,322/s、`session_replay_10k` 125,059/s。它没有被采纳：每次触发都拿一份托管记录换掉另一份托管记录，只会把这个文件变成 runner 噪声的变更日志。运行 B 留着，因为上表描述的就是它。

## macOS 记录，以及它为什么存在

`macos/arm64` 于 2026-11-20 由 `bench.yml` 在 `macos-latest` 上记录（rustc 1.100.0，Apple Silicon）：

| 指标 | 数值 |
| --- | --- |
| version_startup | 4.79 ms |
| session_append_fsync | 1,715 /s |
| session_append_batch | 42,315 /s |
| session_replay_10k | 150,170 /s |
| session_projection_10k | 123,629 /s |
| event_roundtrip | 3,775 ns/op |

这是一个托管数字，上面每一条告诫它都继承——但它是**唯一**一份 macOS 记录，所以选择只有两个：要么拿一份摇摆的参考，要么在那个平台上完全没有门禁。它是因为第二个理由才被提交的，而 I/O 那几行的容差（35%）宽到足以吸收 Linux 那几次运行展示出来的摆动。

拿到它还要求把矩阵从 `macos-14` 改成 `macos-latest`：第一次触发要的是 `macos-14`，作业被取消且没有分配 runner（`runner_id: 0`、步骤为空），而前一天 `release.yml` 的 `macos-latest` 作业跑得好好的。这两个标签不能互换。

## 运行与集成

```powershell
$env:CARGO_TARGET_DIR = "D:\hearth-target\hearth"
cargo fmt -p hearth-bench -- --check
cargo clippy -p hearth-bench --all-targets --offline -- -D warnings
cargo test -p hearth-bench --offline
cargo run -q -p archcheck --offline

# 报告 / 门禁 / 有意记录（永远不要从吵闹的构建里记录）
cargo run --release -q -p hearth-bench --offline --
cargo run --release -q -p hearth-bench --offline -- -strict
cargo run --release -q -p hearth-bench --offline -- -out scripts/bench/baseline.json -baseline ""
```

`--release` 不是优化建议，它是计量单位的一部分。每个指标都在自己的子进程里测；debug 构建量的是 debug profile，比每条记录都低 4–15×（同一台机器上 `event_roundtrip` 在 debug 里是 91,792 ns/op，在 release 里是 2,840 ns/op）。`Makefile` 的 `bench-*` 目标与 `.github/workflows/bench.yml` 都会带上它；一个照着不加 `--release` 的命令去跑的运维，会看到每个指标都回退，而没有一个是真实的。

集成已经就位：`tools/bench` 是 workspace 成员，`Makefile` 有 `bench-run` / `bench-record` / `bench-check`，`bench.yml` 给每个 runner 记录一份产物。工作流是手动的（`workflow_dispatch`），所以记录永远不会搭上普通 push 的顺风车。

## 边界

这个 crate 只许 import `hearth-core` 和 `hearth-session`。别的都是 std 加上 workspace 已有的 `serde`/`serde_json`（基线文档和 4KB 载荷）。没有 CLI 框架，没有异步运行时，没有新的 workspace 依赖。这个工具从不编辑 `crates/**`、根 `Cargo.toml`、`Makefile`、`architecture.yaml` 或 `docs/08-rust-port.md`。

## 进程隔离与绝对边界：95k / 45k 的收口（2026-11-29）

先试了两件看起来更“科学”的事，结论都是不够：

- 写 500 MiB 不记录的预热，让 SSD 的 SLC 缓存先被填满：下一次 `session_append_batch` 仍然能从 46k 跳到 86k。
- 自适应预热，连续 8 个 16 MiB 块低于峰值 70% 才开测：冷机第一次仍测到 83k。

原因是这条指标的绝对值由设备决定，不是由 `crates/session` 决定；同一棵树的 45k 和 95k 都是真的。继续在测量协议里追一个固定数字，会把硬件状态误当成代码状态。

所以改成两层：

1. **进程隔离**：`hearth-bench -metric <name>` 只跑一项并打印 JSON；顶层父进程为每一项各起两个子进程，取较好的一次。上一项的页缓存、磁盘队列和分配器状态不再进入下一项；一次被外部负载打断的测量也不会单独决定红绿。
2. **绝对边界**：`session_append_batch` 用 `floor = 25,000 events/sec`，`session_replay_10k` 用 `floor = 100,000 events/sec`，Windows 的 `version_startup` 用 `ceiling = 12 ms`。边界内是环境噪声；越过边界才是回退。百分比仍然打印，但不再单独决定红绿。

2026-11-29 在同一台 Windows 开发机、同一棵树上连续四次 `-strict`：

| 指标 | 运行 1 | 运行 2 | 运行 3 | 运行 4 | 边界 |
| --- | --- | --- | --- | --- | --- |
| `version_startup` | 4.23 ms | 4.34 ms | 4.52 ms | 4.73 ms | ≤ 12 ms |
| `session_append_fsync` | 4,667 /s | 3,893 /s | 4,462 /s | 4,582 /s | 35% 相对 |
| `session_append_batch` | 78,833 /s | 72,206 /s | 45,761 /s | 47,456 /s | ≥ 25,000 /s |
| `session_replay_10k` | 140,589 /s | 137,935 /s | 140,068 /s | 142,011 /s | ≥ 100,000 /s |
| `session_projection_10k` | 87,010 /s | 85,899 /s | 85,709 /s | 87,071 /s | 10% 相对 |
| `event_roundtrip` | 2,667 ns | 2,691 ns | 2,672 ns | 2,668 ns | 10% 相对 |

四次全部 `exit 0`。`session_append_batch` 的极差仍有约 42%（45,761–78,833），但不再跨越门禁边界；`session_replay_10k` 的四次都在 137k 以上。`version_startup` 的四次都在 4.2–4.7 ms。

`scripts/bench/baseline.json` 的 Windows `session_append_batch` **仍然是 2026-11-19 的 89,477/s**，没有被慢状态改写成 45k；新增的是 `floor: 25000`。这样历史峰值还看得见，而门禁不再要求每台机器都复现一个冷缓存数字。其他平台的两行也补了同一个下限；它们的实测值（37,757 / 42,315）本来就高于它。

## `-append-profile`：`session_append_batch` 的 2026-11-29 归因

`session_append_batch` 在 Windows 开发机上曾从 89,477/s 掉到约 46,400/s，超过 35% 容差。没有归因就把容差调宽，等于把一次可能的回退变成永久噪声；所以先加了一个只诊断、不参与门禁的开关，用同一份 4KB 事件、同样“每阶段一个新文件”的方法，只改变刷盘频率：

```bash
cargo run --release -q -p hearth-bench -- -append-profile
```

在一台 Linux/amd64 云主机（rustc 1.100.1）上的实测：

| 阶段 | 值（events/sec） | p50 | p95 |
| --- | --- | --- | --- |
| `no-fsync`（不刷盘） | 180,240 | 175,122 | 180,022 |
| `batch100`（每 100 条一次 fsync） | 45,107 | 43,031 | 44,320 |
| `fsync1`（每条一次 fsync） | 1,559 | 1,475 | 1,542 |

三段之间的差距不是线性的：从 no-fsync 到每 100 条一次掉约 4 倍，从每 100 条一次到每条一次再掉约 29 倍。它说明这条指标的瓶颈在**设备刷盘延迟**，不在事件编码或分配；`no-fsync` 的 180k/s 是这台机器上存储层的上限，`batch100` 的 45k 是把 100 条摊到一次刷盘后的结果，`fsync1` 的 1.5k 是一次刷盘的真实成本。

同一棵树的六项指标连跑三次（2026-11-29，同一台云主机）：

| 指标 | 运行 1 | 运行 2 | 运行 3 |
| --- | --- | --- | --- |
| version_startup | 38.42 ms | 36.45 ms | 35.16 ms |
| session_append_fsync | 1,601 /s | 1,701 /s | 1,612 /s |
| session_append_batch | 49,768 /s | 46,233 /s | 49,373 /s |
| session_replay_10k | 25,053 /s | 24,906 /s | 24,867 /s |
| session_projection_10k | 57,294 /s | 56,992 /s | 56,695 /s |
| event_roundtrip | 4,370 ns/op | 4,277 ns/op | 4,327 ns/op |

这三次的 `session_append_batch` 极差约 7.6%，而同一平台的基线是 37,757/s；当前树在同一台机器上稳定高约 24–32%。所以这次的 Linux 数据不支持“代码回退”的结论。

Windows 开发机（rustc 1.100.0，windows/amd64）在同一天复测了同一个开关。第一次 `-append-profile` 是 `no-fsync` 129,965/s、`batch100` 77,349/s、`fsync1` 4,405/s；连续跑几轮后，三项一起掉到约 96k / 36k / 4.7k，说明机器的写路径进入慢状态，不是某个阶段的独立回退。等机器冷却后：

- 一次完整六项测得 `session_append_batch` 80,988/s；
- 一次 `-strict` 门禁测得 95,324/s，p50 81,047，**高于 89,477/s 的基线 6.5%**，六项全部 `ok`；
- 几分钟后、在同一条 `check.ps1` 之后，同一棵树的另一次 `-strict` 测得 45,320/s（-49.35%），同一指标失败。

三次数字来自同一棵树、同一个 release 二进制，代码没有任何变化。它证明的不是“46k 是代码回退”，而是**这条指标在当前 Windows 机器上会跨越 35% 容差来回摆**。因此：

- 46.4k 不能作为代码回退的证据；95.3k 也不能证明这条指标已经稳定。
- 在把这条指标变成可信门禁之前，先做测量隔离（每个指标独立进程 / 固定电源与杀软状态 / 冷却后再测），而不是继续调容差或改 `crates/session`。
- 判断办法仍是 `-append-profile`：先看 `no-fsync` 是否远高于 `batch100`；如果两者一起掉，瓶颈在整条机器写路径，不在事件编码。

用的步骤：

1. 在目标机器上先跑 `-append-profile`，看 `no-fsync` 是否远高于 `batch100`；如果是，瓶颈在设备刷盘。
2. 用 `-baseline ""` 连跑三次完整指标，记录极差；极差接近容差时，先冷却机器、固定电源/杀软/索引状态，再测一次，不要先改代码。
3. 只有 `no-fsync` 也显著低于基线时，才去查 `crates/session` 的编码/分配路径；`event.clone()` 与 `canonical()` 是首要候选，fsync 语义不动。

这个开关永远不写 `scripts/bench/baseline.json`，也不参与 `-strict`；它的输出是诊断证据，不是门禁数字。`scripts/bench/baseline.json` 的 Windows `session_append_batch` 保持 2026-11-19 的 89,477/s，没有被这一轮的慢状态覆盖；2026-11-29 只给它加了 `floor: 25000`，并把测量改成每指标独立进程。

## 出厂策略：分组提交与借用编码（2026-11-29）

上一节最后一句写的是「`event.clone()` 与 `canonical()` 是首要候选，fsync 语义不动」。这一轮把两件事都做了，其中 fsync 语义的改动是明确的取舍，不是顺手。

**分组提交。** `Options::default()` 以前是 `sync_every = 0`（每条一次 `sync_data`）。现在攒到 64 条、或距上次刷盘满 200 ms 就落一次，另外三个边界强制落盘：`turn/end` 之后（`EventLog::sync`）、HTTP 把一行回给客户端之前、`close`。`Options::every_append()` 保留旧语义。

丢什么、不丢什么：

| 情况 | 结果 |
| --- | --- |
| 进程 panic / Ctrl-C / 被杀 | 一条不丢：`write` 返回的字节在页缓存里，另一个进程打开同一文件就读得到 |
| 蓝屏 / 断电 / 内核 panic | 丢未完成那一轮的记录 + 长轮次最后 200 ms |
| 正常退出 | `close` 落盘 |

`store.fsync` 是回退开关：`turn`（默认）/ `every`。跑了 `hearth doctor` 验证两条路径——`every` 报 `OK config valid`，`sometimes` 报 `FAIL config: invalid store.fsync "sometimes" (want turn|every)`。

**借用编码。** `append_to` 原来先 `event.clone()`（连 payload 的 `Value` 树），再走 `canonical()` 里的 `to_value` 建第二棵树，再序列化成 `String`。现在 `RecordRef` 借用 `&str`/`&Value`，按 `canonical` 的键序手写序列化进 `Inner.line` 这个复用缓冲。`canonical` 的排序来自 `BTreeMap`，这里的排序是手写的，所以 `crates/core/src/event.rs` 里有一个测试逐个 `EventType` 比对两种编码的字节，另外覆盖三个省略成员（`turn`/`step`/`payload` 缺席而不是 null）。

同一台 Windows 开发机（rustc 1.100.0，release）：

| 指标 | 改动前 | 改动后 |
| --- | --- | --- |
| `session_append_fsync` | 3,893–4,667 /s | 3,110–4,663 /s（不变，语义未动） |
| `session_append_batch` | 45,761–78,833 /s | 38,127–47,931 /s |
| `session_append_shipped` | （不存在） | 48,110–75,073 /s |
| 纯编码（`-append-profile` 的 `no-fsync`） | 123,687 /s（8.1 µs） | 137,218 /s（7.3 µs） |
| `session_replay_10k` | 137,935–142,011 /s | 134,992–146,500 /s |
| `event_roundtrip` | 2,667–2,691 ns | 2,660–2,707 ns |

`shipped` 与 `fsync` 的比值是本轮真正的数字：**3,110 → 48,110，约 15 倍**。`batch` 一行的区间没有变窄，说明这条指标的抖动仍然来自设备；`shipped` 因此也给了 `floor = 20,000`，它要抓的是「默认值被改回每条一 fsync」，不是设备快慢。

**fat LTO 试过，退回了。** 构建 72.7 s → 115.4 s（+59%），`event_roundtrip` 4,703 → 4,562 ns、`session_replay_10k` 71,657 → 131,851 /s——方向相反，且两次都在本机当天 ±40% 的噪声里。测不出差别的优化不值得多付 59% 的构建时间，`lto` 保持 `thin`。

一行提醒下一个接手的人：这一小时里 `session_append_fsync` 单次测得 694.8 /s，十分钟后同一棵树的静默重跑是 3,438 /s。机器上有并发写就会掉到 1/6，这不是代码。

## 打开日志不再重读全文（2026-11-29，第二轮）

`session_replay_10k` 一直稳定在 135k–148k events/sec，看上去没有可动的地方。把它拆开才看到这个数字有一半不在解析上：`Store::open` 会把整个文件读进内存、逐行 `serde_json::from_str::<Value>`，只为了得到两个数——`last_seq` 和「最后一条完整记录的结束偏移」。在 10,000 × 4 KiB 的日志上，那是开一次 39–41 ms；而把它读回十个事件只要 45 ms。也就是说，「重新打开一份会话」有一半时间花在回答一个尾部一行就能回答的问题。

改动在 `crates/session/src/store.rs`：

- `scan_log` 先从文件末尾读一个 64 KiB 窗口，找最后一个完整行，用与从前完全相同的包封检查（版本、`seq`/`id`/`session`/`type`/`ts`）解析它，得到 `last_seq` 与 good 偏移。窗口装不下一整行（记录可以比 64 KiB 大）就翻倍，直到装下或者到达文件头。
- 尾部读不懂时回落到原来那份从头扫描的实现（`scan_from_the_front`），逐字节找最后一个好前缀。所以「被撕裂的尾行会被截断」这条语义没有变，`unsupported_version_in_the_middle_also_refuses` 也仍然在 open 时拒绝，而不是等到读的时候。
- 有一处行为确实变了，而且是变好：**损坏若发生在文件中间**，旧实现会从那一行起把后面的好记录全部截掉；现在 open 成功、`read_from` 在那一行报错，文件一个字节不动。旧行为是静默的数据删除，新行为是 fail closed，`a_damaged_record_in_the_middle_is_refused_not_silently_truncated` 钉着它。

同一台机器、同一份 40 MiB 日志（一次性探针，未进树）：

| 阶段 | 改动前 | 改动后 |
| --- | --- | --- |
| `Store::open` | 38.6–40.9 ms | 0.32–0.72 ms |
| `read_from` 每条 | 4.5–4.6 µs | 4.0–4.1 µs |

第二处改动在 `crates/core/src/event.rs`：`Event::parse_line` 先走一遍 `serde_json::from_str::<Event>`，成功且 `v` 对就直接返回；否则回落到原来的「先建 `Value` 再 `from_value`」——版本错误的 kind 与文案是契约的一部分，只有那条路能原样产出。4 KiB 记录上 1.64 → 0.92 µs（`from_slice` 口径）。

bench 自己在同一轮的对照（`cargo run --offline --release -q -p hearth-bench --`，rustc 1.100.0）：

| 指标 | 改动前 | 改动后 |
| --- | --- | --- |
| `session_replay_10k` | 148,230 /s | 342,758 /s（+131%） |
| `session_projection_10k` | 84,630 /s | 113,412 /s（+34%） |
| `event_roundtrip` | 2,849 ns | 2,170 ns（−24%） |
| `session_open_10k`（新） | （不存在） | 0.234–0.242 ms |

`session_replay_10k` 的 floor 是 100,000，而「把全量扫描放回来」正好落在 148k 附近——这条 floor 抓不住这次回退。所以加了第八个指标 `session_open_10k`（ms，`ceiling = 5`），量的就是 `Store::open` 本身；基线里 windows/amd64 那一行是 2026-11-29 补的（三次 0.234 / 0.235 / 0.242 ms，取 0.24），其余平台在各自记录之前会显示成 NEW，不影响红绿。

`session_append_*` 三行这一轮没有动，区间仍在设备噪声里：同一天单独复测 `batch = 48,415 /s`、`shipped = 67,834 /s`、`fsync = 3,145 /s`。