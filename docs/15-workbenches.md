# 15 — 工作台：一个会话跑在哪个能力包下

**状态：** 后端已交付（crate、工具装配、CLI、服务端路由、契约、测试）；前端界面与三个停靠页尚未交付，见 §8。
**决策人：** 用户（2026-11-22：通用工作台照 DSH 的界面做，其余工作台再调整）。
不取代 `docs/14-adr-terminal.md`：终端仍是一次一条命令，工作台不打开交互式终端。

## 1. 要解决的问题

hearth 此前只有一种助手：同一份系统提示词、同一套工具，无论用户是让它答问题、改 Rust，还是写小说。配置里的 `profile` 只是「模型与工具设置的名字」，而且服务端只认 `default`，所以它不是能力包，也不该被当成能力包用。

工作台是一个 Markdown 能力包：一份提示词、一份工具要求、一份界面声明。会话跑在哪个包下是**日志里的事实**，不是进程里的变量——用户有权重启，重启之后答案必须还在。

## 2. 包长什么样

一个包一个目录，目录名就是 slug，里面一份 WORKBENCH.md（文件名固定；根目录可以放 README.md，扫描器只认这个文件名）。frontmatter 之后是正文，**正文就是系统提示词，字节原样**：CRLF 保留，不 trim，不重排。

| key | 必填 | 默认 | 约束 |
| --- | --- | --- | --- |
| slug | 是 | — | 小写字母数字与连字符，最长 64，且必须与目录名一致 |
| name | 是 | — | 给人看的名字 |
| description | 否 | 空串 | 一句话，选择器里显示 |
| emoji | 否 | 空串 | 一个图标 |
| dock | 否 | none | none / files / terminal / manuscript |
| tabs | 否 | 空 | files / terminal / manuscript 的子集，不许重复；dock 非 none 时必须包含 dock |
| tools | 是 | — | 工具名列表，或 ["*"] 表示全量；两者不许混用 |
| deny | 否 | 空 | 工具名列表；不许写 "*"（要全禁就写 tools: []） |
| skills | 否 | 空 | 技能 slug 列表（只解析与上报，见 §8） |
| experts | 否 | 空 | 专家 slug 列表（只解析与上报，见 §8） |
| model | 否 | 无 | 点名一个模型；不写就用进程的 |

解析是**拒绝式**的，读不懂就报错并指名文件与修法，三条理由都写在 `crates/workbench/src/pack.rs` 的模块头：

- `tools` 必填。漏写它等于「完全不限制」，于是一个只读评审者会变成能跑命令的角色，而作者以为自己写了限制。
- key 是闭集。一个 typo（`tool:` 而不是 `tools:`）在警告式解析里会被忽略，效果同样是「完全不限制」。
- slug 必须等于目录名。否则目录里叫一个名字、日志里记另一个名字，读者无法把两者对上。

内置的写作包就是这个形状（`workbenches/writing/WORKBENCH.md`）：tools 全量、deny 收走 shell 与 worktree、dock 是手稿、tabs 是手稿与文件。

## 3. 包从哪来

- 内置三个（general / coding / writing）用 include_str! 编进二进制，永远可达，目录里 builtin 为 true。它们是 `workbenches/general/WORKBENCH.md` 这样的真实文件，不是代码里的字符串常量。
- 扫描根来自配置的 workbench.roots，默认是数据目录下的 workbenches/，与技能、专家名册同一套规矩。**第一个扫出非空结果的根**按 slug 覆盖内置包，不是替换整个集合：用户自己写一个 coding，替换的是内置 coding，general 与 writing 还在。
- 读不出来的根记一条 note，指名路径与拒绝理由，然后继续下一个根。操作者写了包，就该知道它被拒绝了，而不是看着它安静消失。
- 仓库里的 workbenches/ 是内置包的**源文件**，不是运行时扫描根。二进制装到别的机器上就没有仓库，运行时也没有「仓库根」这个概念；技能与专家名册同样只认配置根。要改内置包，把改好的包放进配置根。

## 4. 工具怎么被收窄

顺序是：本构建注册的工具 → 按 tools 白名单收窄（["*"] 等于全量）→ 按 deny 减。**deny 赢 allow**。

- 过滤发生在 team 与 subagent 两个桥注册**之前**（`crates/cli/src/wiring.rs`）。那两个桥把同一个注册表交给子代理执行器，晚过滤等于被 deny 的工具经子代理原样回来。
- 包点名了本构建没有的工具，这一轮**直接失败**，文案形如 workbench "coding" requires tool "exec", which this build does not provide。不静默少给：一个永远失败的工具比一个缺了的工具更难发现。
- goal 模式有一个例外：`goal_end` 即使不在白名单里也追加回来，并记一条 note。目标模式下没有它就收不了尾，而「收不了尾」比「多一个工具」更坏。
- 装配末尾再核对一次白名单里的每个名字都还在注册表里，抓的是 team / subagent 建失败的情形。
- **包只减工具，从不授权。** 沙箱与审批仍是进程级的两个开关，deny 不是沙箱：写作包收走 shell 之后，agent 仍然能写文件，那是策略与审批管的事。
- `--no-tools` 与过滤不冲突：它给 agent 传一个空的执行器，注册表照常装配。

## 5. 提示词怎么组装

组装是纯函数（无时钟、无文件系统），两次调用字节相同：先一行 workbench 标记注释，空行，然后是包的正文；如果还有额外指令（chat 的 `--system`、web 启动时的 system），用一条分隔线接在下面。

- 组装结果作为**第一条模型消息**发送，并裁剪到 8 KiB 记进 `session/start` 的 system（超长时带 systemTruncated 与 systemBytes）。旧的 CLI 契约写的「不记进日志」与代码不符，这次一并纠正。
- 每轮从包重建，从不从日志重放。所以改包影响之后的轮次，不改历史。
- web 此前完全没有系统提示词；接上工作台之后它有了。这是一个行为变化，不是修 bug。

## 6. 会话跑在哪个包下：日志说了算

- `session/start` 可以带 workbench；之后每条 `workbench/switch` 覆盖前一条，**最后一行赢**。
- 投影只折 workbench，不折 from：存了 from 就得决定保留哪一行的 from，而那是读者可以自己算的事。空 slug 被忽略而不是抹掉当前包；重放的行计数但不重复应用（`crates/session/src/projection.rs`）。
- 字段缺失意味着**没记录**，不是 general。进程默认 general 由进程决定，读者不得发明默认值。
- 日志存在但读不出来是**拒绝**，不是回落。回落会把不受限的 general 交给这一轮：一个记着 writing（没有 shell）的会话，会因为历史读不出来而拿回 shell。这是唯一绝不能失败的方向。
- chat 的 flag 校验在任何文件访问之前，因为契约承诺用法错误（退出码 2）不留下会话文件；日志折叠留在打开日志之后，因为记录过的包赢过 flag。
- web 的常驻 host 按会话**且按 slug** 缓存。slug 变了就丢掉旧 host（连带关掉它的 MCP 与插件子进程）重建，而不是继续端出旧工具集与旧提示词。

## 7. 界面声明

| 包 | dock | tabs | 工具 |
| --- | --- | --- | --- |
| general | none | files, terminal | 全量 |
| coding | files | files, terminal | 全量 |
| writing | manuscript | manuscript, files | 全量减 shell、worktree |

dock 是这个工作台默认打开的右栏页，tabs 是它的停靠面允许展示的集合。两者都是**给前端的声明，不是权限**：一个包声明了 terminal 不等于这个会话能跑命令。**阶段一的前端还没有读它们**：右栏只有「文件」一个占用者，开合由用户决定，不按包自动开页；目录里的 dock/tabs 原样上报，生效路径在阶段二的停靠 chrome，见 §8。

## 8. 还没做的（如实）

- **前端阶段一已进**（归属与逐件差异见 [16-chat-ui-port.md](16-chat-ui-port.md)）：三列外壳与受控列宽、设计令牌与亮色主题、左栏导航、新建会话页（按包建会话）、会话头部的工作台切换器、外观设置页。`web/src/components/ide/Workbench.tsx` 加了 `dock` 模式，去掉自带的 agent 列，作为右栏的文件页由 portal 挂载——关闭只把轨道收成 0，标签与草稿不丢。**仍未做**：右栏停靠 chrome（tab 条、全屏、每会话状态）、按 dock 自动开页、终端与手稿两个停靠页、完整设置页、字号接线、过程可见性三档、词条收编。
- **skills 与 experts 只解析与上报，没有生效**：本构建不会按它们裁剪技能名册或专家名册。写了不生效，目录里也如实报出来，不假装限制了。
- 能力面报告（GET /api/capabilities）没有加工作台段；目录走独立的 GET /api/workbenches（契约 §4.24）。理由：能力面回答「本构建能不能」，目录回答「本进程提供哪些包」，读者不同，少改一处冻结契约。
- 包不热重载：改配置根里的包要重启进程，改内置包要重新编译。
- 工作台不改沙箱与审批，也不按工作台加载插件。
- 手稿页的连续性检查未做；阶段三先只做手稿与字数。

## 9. 怎么验

本机实测（Windows，MSVC，离线）：

| 命令 | 结果 |
| --- | --- |
| cargo test -p hearth-workbench --offline | 39 + 26 passed |
| cargo test -p hearth-session --offline | 30 passed（含 5 条工作台折叠用例） |
| cargo test -p hearth-core --offline | 契约 19 + 一致性 3 + 3 passed |
| cargo test -p hearth-cli --offline --lib | 213 passed（含两条 flag 拼写单测） |
| cargo test -p hearth-e2e --offline | 7 passed |
| cargo test -p hearth-server --offline --test workbench_route | 7 passed |

两条 e2e 用例是这件事的判据，不是数个数：

- 写作包真的收走了 shell：同一个数据目录先跑默认包做对照（断言默认包**有** shell，否则「没有 shell」可能是空证明），再跑写作包，断言会话起始行记着 writing、被收走的工具非空且不含 shell、第一条系统消息带着写作包的标记。
- 未知 slug 是退出码 2，且数据目录里没有任何会话文件。

服务端两条路由的判据在 `crates/server/tests/workbench_route.rs`（7 条）。它们用裸 TCP 发 HTTP，因为这一层要验的就是状态码与信封本身，而不是某个客户端库怎么解释它：

| 用例 | 它钉住的事 |
| --- | --- |
| 目录 | 三包按 slug 排序、**不含提示词正文**、写作包的 dock 与 deny、POST 是 405 |
| 空目录 | 没接线的目录拒绝每个具名 slug（400 带 known 为空），省略字段仍能建会话，且 detail 里没有 workbench 键 |
| 建会话 | 未知 slug 400 带 known；选中的包写进会话起始行；省略时用服务器默认 |
| 切换校验 | 缺键 428、空 slug 422、未知 slug 400、未知会话 404，且每次拒绝之后日志里没有多出来的行 |
| 重放 | 201 带 from 与 seq；同键重放 200 同 body 同 seq、磁盘只有一行；**第二次切换之后再重放第一个键，body 仍是那一行记下的** |
| 轮在跑 | 409 带 details.turn；那一轮结束之后同一个切换 201 |

最后那条重放用例抓到一个真缺陷：重放原本用「今天折叠出来的状态」重算 `from`，于是先切编程再切写作、之后重放第一个键，会拿到一个与原响应不同的 body。同一个幂等键返回两个 body，调用方两个都不能信。修法是重放时按 seq 把那一行读回来，body 取自记录；读不回来就 500，而不是编一个。

真机另跑了一轮 29 条断言（`hearth web` 加一个把每次请求记下来的假 provider），全过。其中三条是上面那层测试给不了的：

- 目录、建会话、切换、重放、409、轮后切换在真实 HTTP 上的状态码与信封；
- 假 provider 记下的工具清单：默认包与编程包各 14 个工具（含 shell 与 worktree），写作包 12 个、两者都不在；
- 切换之后同一会话的第二轮，系统消息换成了新包的正文，而历史仍然照旧重放（角色序列 system、user、assistant、user）——这证明常驻 host 真的按新 slug 重建了，而不是只改了投影里的一个字符串。

全量门禁：`check.ps1` ok，`cargo test --workspace --offline` 117 套 1621 passed / 0 failed（这件事之前是 113 套 1540）；web 42 文件 413 passed，`tsc --noEmit` 干净。这里的 web 数字是后端那次提交时的基线；前端阶段二三四落地之后是 **57 文件 626 passed**，另有真机探针三组（外壳 58、停靠与手稿 31、设置页与过程三档 22）全过，见 [16-chat-ui-port.md](16-chat-ui-port.md) §6。
