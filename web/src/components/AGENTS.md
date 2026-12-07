# components/ —— 先读 README.md

这个目录按**功能域**分，不按文件类型分。完整文件树和每个目录的边界在
`README.md`；改任何组件前先读它。

三条硬规矩：

1. `components/` 根下只放目录、`README.md` 和本文件，不再新增散落的 `.tsx`/`.ts`/`.css`。
2. 新组件先选功能域：会话壳进 `session/`，消息流进 `transcript/`，目标/计划进
   `goals/`，团队/子代理进 `collaboration/`，交付预览进 `delivery/`，通用小件进
   `ui/`。只被一个 feature 用的东西不要放 `ui/`。
3. 测试和自有 CSS 跟着源文件走；`vendor/` 保留上游命名，本地适配层不要塞回去。

跨功能域引用用显式文件路径；目前没有 barrel `index.ts`。如果以后要加，先证明
它减少了跨域耦合，而不是只多了一层 `export *`。
