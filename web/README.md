# agent-evolution web 界面

一个 `agent-evolution` 会话的浏览器界面：会话列表、虚拟化转录、工具卡片、审批弹窗和输入框。
它通过 HTTP 加上每会话一个 WebSocket 跟 `agent-evolution web` 说话。没有 UI 套件、没有 CSS
框架、没有虚拟化库——虚拟滚动与流式 reducer 就在这个目录里，因为它们才是有意思的
部分。

## 跑起来

界面在编译期从 `web/dist` 内嵌进 `agent-evolution` 二进制，并从 `/` 提供。开发时把 API 与
Vite 并行跑：

```powershell
# 终端 1 —— 127.0.0.1:8848 上的 API（token 打在 stderr）
cd D:\agent-evolution
.\bin\agent-evolution.exe web --addr 127.0.0.1:8848

# 终端 2 —— 127.0.0.1:5173 上的界面，把 /api 与 /ws 代理到 :8848
$env:npm_config_cache="D:\agent-evolution\.cache\npm"
cd web
npm run dev
```

带着会话 token 打开一次开发地址：

```
http://127.0.0.1:5173/?token=<token>
```

`?token=` 只被读**一次**，存进 `sessionStorage`（**绝不**用 `localStorage`），
然后用 `history.replaceState` 从地址栏删掉——URL 里的 token 会留在截图、shell 历史
和浏览器历史里。刷新时复用已存的 token。路由是 hash 路由（`#/s/<id>`），所以服务器
不需要任何 SPA 兜底规则。

想把开发代理指向别的服务器，设 `$env:AGENT_EVOLUTION_DEV_API="http://127.0.0.1:9000"`。

## 构建、测试、检查

工具链是 Node 26.14.0 LTS（根 `.nvmrc`；`web/package.json` 的 `engines` 要求 `>=26.14.0`）。

```powershell
$env:npm_config_cache="D:\agent-evolution\.cache\npm"
cd web
npm ci            # 精确锁定的版本，lockfile 进仓库
npm run typecheck # tsc --noEmit
npx vitest run    # 测试
npm run build     # -> web/dist/index.html + web/dist/assets/*
node scripts/bundle-budget.cjs   # 两份预算：首屏载荷，以及懒加载那一组
```

npm 的缓存必须放在仓库里：沙箱挡住了用户目录下的默认缓存（`E:\Cache\npm`），
所以裸跑 `npm install` 会失败。上面那两个变量是修法，不是偏好。

`scripts/bundle-budget.cjs` 量两份载荷，因为工作台里有两种 JavaScript。**首屏**那份
——`index.html` 加它的静态 import，也就是读者要等的东西——上限是 600 KiB gzip，
这是界面设计承诺的数字。Monaco 走动态 `import()`，没打开文件前不会取它；它的
chunk 和语法文件单独算作**懒加载**那一组。两个数字每次运行都会打印，两个上限都写在
脚本里，所以抬高其中任何一个是可见的编辑，而不是悄悄漂移。

三条上限里只有一条是承诺，另外两条不是同一类数字，脚本头部逐条写明了来历。**600 KiB
gzip 是承诺**，也是读者真正付的那笔钱——`crates/server` 的 `static_response` 不发任何
压缩（全部源码里 `Accept-Encoding` 与 `Content-Encoding` 各命中 0 次），所以 gzip 数字
是传输量的诚实代理，raw 数字不是。**`eagerRaw: 700000` 是一条观测，不是承诺**：它写下时
首屏是 403076 raw（[docs/16-chat-ui-port.md](../docs/16-chat-ui-port.md) §6），用掉约
58%；此后没有人按 gzip 那条线重新反推过它。按 2026-11-24 的比值（0.312）算，600 KiB
gzip 相当于约 1.97 MB raw，也就是说这条 raw 线比它旁边那条承诺严了将近三倍。

2026-11-24 的实测分两段，因为中间搬过一次字节：

| | eager raw | eager gzip | 门禁 |
| --- | ---: | ---: | --- |
| 拆分前 | 752225 | 234359 | raw 超 52225，红 |
| 拆分英文表后 | 698275 | 213633 | 绿 |
| 加画布拖拽后 | 701642 | 214703 | 又红（超 1642） |
| 预览路由改懒加载后 | **681607** | **207870** | 绿 |

拆分的是 `src/i18n.ts`：英文表搬到 `src/i18n.en.ts`，变成 `loadEnglish()` 里的动态
import。中文用户的页面里从来没有那 54 KB，英文用户首次请求多一次 chunk。**这是搬字节，
不是调尺子——`LIMITS` 三个值一个没动。** 代价是 `setLocale` 从同步变成 async：它先
`await loadEnglish()` 再翻标志位，所以不存在「翻了一半」的帧；`main.tsx` 在存下来的
语言是 `en` 时同样先取 chunk 再渲染。

按 sourcemap 归属（拆分前那次构建），首屏 752 KB 里 react-dom 占 207 KB、本树 app 代码
311 KB、`src/vendor/chat` 129 KB、`@tanstack/react-virtual` 36 KB、`src/morrow` 15 KB。
react-dom 是不可拆的下限，所以下一刀落在 `vendor/chat` 里没有生产挂点的那几个文件上。

中间那一行值得留着：加画布拖拽（约 3.5 KB）立刻把余量吃掉并越线 1642 字节，于是
`#/morrow` 预览路由改成了 `React.lazy` —— 它是一条没有任何生产路径依赖的 hash 路由，
本来就不该让每个会话页的读者替一个对照页付字节。**注意：这不是「拆包遮丑」**，那条
批评在基线还欠着账的时候是成立的；现在超限的唯一来源就是这个路由，把它移出首屏是正解。

**余量 18393 字节**（681607 / 700000）。出路仍然是两条：让 `crates/server` 对静态资源发
gzip（raw 就不再是「什么都没代理的代理」），或者按 gzip 那条线重新反推 raw 这个数。

`npm run build` 写出 `web/dist`，`agent-evolution-cli` 在编译期用 `include_dir!` 把它内嵌——
跑起来的二进制不读这个目录，所以重建了 bundle 就得重建二进制
（`cargo build --release -p agent-evolution-cli`，再把产物复制成 `bin/agent-evolution.exe`）。
source map 保持关闭（它们会把源码也打进二进制）。

## 每样东西在哪

| 路径 | 负责什么 |
| --- | --- |
| `src/api/protocol.ts` | wire 形状，镜像 `crates/protocol/src/protocol.rs`——两者必须在同一次提交里改（当初生成这个文件的 Go 生成器没有随重写搬过来） |
| `src/api/types.ts` | 协议类型唯一的导入口（让测试不依赖生成器） |
| `src/api/events.ts` | 来自 `docs/contracts/events-v1.md` 的事件信封与 payload 形状，带未知类型的兜底 |
| `src/api/client.ts` | 带类型的 fetch 包装（Bearer + `X-Agent-Evolution-Protocol`）、token 捕获、POST 上的 `Idempotency-Key` |
| `src/api/stream.ts` | 流式 reducer：snapshot → event → delta，按 seq 去重，检测空洞 |
| `src/api/transport.ts` | WebSocket 本身：带退避的重连、`?after=<lastSeq>`、心跳 |
| `src/state/rows.ts` | 事件 → 转录行（工具调用/结果与审批请求/裁决各自合并） |
| `src/state/sessionStore.ts` | 给 `useSyncExternalStore` 用的每会话 store，每个动画帧只渲染一次 |
| `src/state/capabilities.ts` | 从最后一次请求的工具名 → 能力面板的分节 |
| `src/state/workbench.ts` | 工作台 store：打开的标签、草稿、每个标签读到时的摘要、保存与冲突状态 |
| `src/api/workbench.ts` | `files`/`file`/`diff`/`PUT file`——列目录、读、存，以及那些「宁可拒绝也不渲染」的解析器 |
| `src/virtual/` | 虚拟滚动：Fenwick 偏移索引、按行键测量的高度、锚点恢复 |
| `src/components/` | 各个界面与行（`Transcript`、`TranscriptRow`、`ToolCard`、`ApprovalDialog`、`Composer`、`StatusBar`、`SessionList`、`SessionView`、`CapabilityPanel`、`SubagentPanel`） |
| `src/components/ide/` | 三栏工作台：`Workbench`、`FileTree`、`Tabs`、`EditorPane`（Monaco，懒加载）、`DiffList` |
| `src/markdown/parse.ts` | 块级 markdown 解析器（没有语法高亮） |

## 这个界面必须守的渲染规矩

出自退役树里 `02-architecture.md` §10.1 的设计；这些规矩在这里由测试守着，
[../docs/web-ui.md](../docs/web-ui.md) 记录了让它们对得起账的实测数字。

1. **DOM 里只有可见窗口 ±1 屏**，不管转录多长。行高在提交后测量、按行键缓存；
   滚动位置做锚定，所以往前面塞旧行不会跳。
2. **流式过程中每个动画帧最多渲染一次。** 流帧同步打进 reducer（顺序等不了），
   但 React 的快照从 `requestAnimationFrame` 发布；一串 delta 帧只花一次渲染。
3. **markdown 按块解析、按块记忆。** 正在增长的助手行只重解析它最后一块，
   不是整篇转录。
4. **delta 只是提示。** `assistant/message` 才是权威文本（`docs/contracts/api.md`
   §4.8）；一个 seq 最终没变成 message 事件的 delta 会被丢弃，而不是显示成幽灵。
5. **工具输出是有界的。** 服务器封顶 64 KiB 并用 `truncated: true` 说明；
   卡片显示这个标记、折叠成前 20 行和后 20 行，工具失败时显示机器错误码。
6. **导出签名里不许有 `any`，token 不许进 `localStorage`。**

## seq 出现空洞是服务器的缺陷，不是界面的状态

这条流绝不能把同一个事件应用两次，也绝不能跳过任何一个。reducer 记着 `lastSeq`，
丢掉任何 `<= lastSeq` 的（重连重放），并把超出 `lastSeq + 1` 的 `seq` 当作协议违规：
停止信任这个 socket，从最后应用过的 seq 重新取 `GET /events` 直到追上。状态栏之所以
显示 `lastSeq`，就是为了让这件事可被观察。

## 本版边界

- 目标与定时任务是这一版新增的两条写路径。目标只往会话日志追加 `goal/created` /
  `goal/ended`，不会自动开一轮；定时任务只改 `<dataDir>/schedule/tasks.json`，
  触发仍由 `agent-evolution schedule run` 负责，界面不提供「立即运行」。
- 交付物预览是只读的：Markdown、JSON、CSV/TSV、HTML（空沙箱，脚本不运行）与纯文本
  可以就地读；二进制、被截断的文件、以及远端工作区里的交付物仍交给右栏工作台。
- 审批卡解释的是一条调用，不是一份权限。批准只对这一次生效，界面不提供会话中途
  放宽沙箱的开关；`escalate: true` 只说明服务端在请求越界，不是「已授权」。
- Provider/模型账号、Skill/MCP 安装启停、PR/CI/review、每会话 worktree、文件级
  rewind、Team 派工与消息队列都没有浏览器写路由；界面不画一个点了会撒谎的按钮。
  命令面只调用真实存在的 `GET /api/search` 与会话路由。