# ADR-0007 —— `--ssh-fs`：把文件面整体换成远端后端

- **状态：** 2026-11-29 **已接受**。代码、真实 Docker + OpenSSH 的库级 round-trip、一次真实的 `hearth chat --ssh-fs` 回合，以及 `hearth web --ssh-fs` 的浏览器文件面、编辑/还原、diff、搜索、终端与模型 `fs_write` 回合已完成；随后补齐了远端 `read_image`、`environment`、`present` 与 `worktree`（后者通过远端 `git`，模型用 `shell` 进入 checkout）。本条记录的是这个模式的边界，不把 `--ssh` 默认共享树模式改掉。
- **决策人：** 用户：在 ADR-0006 之后要求“把远端文件系统做完”，并明确拒绝逐项确认。
- **关联：** [ADR-0006](19-adr-remote-workspace.md) 仍然描述默认 `--ssh` 的共享树契约；本条是它的一个可选替代面，不是取代。

## 1. 决定

`hearth chat --ssh-fs` 与 `hearth web --ssh-fs` 让下面五个工具直接操作 `--ssh-workspace` 指向的远端目录：

- `fs_read` —— 远端读取，带行号窗口；
- `fs_write` —— 远端写入，逐段创建父目录；
- `fs_edit` —— 远端读取、替换、写回；
- `fs_glob` —— 远端 `find` 后按本地同一套 glob 规则过滤；
- `fs_grep` —— 远端 `find` + `grep -E`，本地先做 RE2 兼容性校验。

同一模式还注册四个远端读者 / 远端动作：

- `read_image` —— 远端读取 8 MiB 以内的图片，嗅探格式后把字节放进 `Result.parts`，日志只记相对 `imagePath` 与远端目标；下一轮由远端历史钩子按同一相对路径重读，不碰本地树；
- `environment` —— 读远端 `.hearth/environment.json`，沿用本地版本/大小/空命令校验；命令仍由 `shell` 在远端执行；
- `present` —— 校验远端常规文件与 8 MiB 上限后，把 `host:/workspace/...` 路径和远端目标追加到本地 `presented.jsonl`，供界面列出；不复制字节；
- `worktree` —— 在远端仓库上执行 `git worktree add/list/remove`，checkout 落在 `<remote-workspace>/.hearth/worktrees/<name>`。远端 `fs_*` 不提供“切换活动根”，所以模型必须用 `shell` `cd` 进该 checkout；工具提示里写明这一点。

`browser_check` 仍不注册：它需要本机的 Node 22 与浏览器，并把截图写到本地工作区；在远端模式下注册它会让“检查的是远端页面”变成一个无法兑现的承诺。

`hearth web --ssh-fs` 还把浏览器文件面接到同一棵远端树：文件树、只读打开、保存（带 `expectedSha256` 的乐观并发）、还原、diff 列表/单文件 diff、文本搜索与浏览器终端都不再读本地工作区。服务器通过 `WorkspaceBackend` trait 取数据，SSH 只存在于 `crates/cli`；`None` 时服务器保留本地实现，所以没加旗标的 `hearth web` 行为不变。

`shell` 仍走同一个 `RemoteShell`，所以一次会话里的命令与文件副作用都在远端账户下，而不是一半本地一半远端。浏览器终端在 `--ssh-fs` 下把用户输入的每一行送到远端 `/bin/sh -lc`，输出/退出/取消帧协议不变。

`--ssh-fs` 要求 `--ssh`、`--ssh-workspace` 与 `--sandbox full-access`；它不是默认模式。没有这个旗标时，`--ssh` 仍然是 ADR-0006 的共享树模式，`fs_*` 继续写本地树，`web` 的文件面与终端也继续用本地。

## 2. 为什么这样做

ADR-0006 把“远端 FS 代理”列为另一个决定，理由是只换一两个工具会让模型读到远端、编辑器看到本地，比共享树分叉更隐蔽。这个理由没有消失，所以本次不是“换一两个”，而是**把整套路径工具与整个浏览器文件面换掉**：

- `fs_read`/`fs_write`/`fs_edit`/`fs_glob`/`fs_grep` 五个全部注册为远端实现；本地同名工具不注册，避免同名工具按调用顺序落到不同后端。
- `hearth web` 的文件树、打开、保存、还原、diff、搜索与终端都通过 `WorkspaceBackend` 走同一个 `RemoteFs`，所以面板里的文件、编辑器保存的字节与模型 `fs_*` 读写的文件是同一棵远端树。
- `read_image`、`environment`、`present` 与 `worktree` 也换成远端实现：图片字节从远端取、历史从远端重读；环境清单从远端解析；产物交接记录远端路径；worktree 的 create/list/remove 都由远端 git 执行。`worktree` 的 checkout 不改变 `fs_*` 的活动根，模型必须用 `shell` 进入它；`browser_check` 仍不注册，因为它需要本机浏览器和本地截图路径。模型看不到 `browser_check`，就不会以为它操作的是远端。需要它时用 `shell` 或回到默认 `--ssh` 共享树模式。

## 3. 安全模型

远端路径不能只靠字符串拼接来假设“在 workspace 下”。每个脚本都先：

1. `cd <workspace> && pwd -P` 得到规范根；
2. 对已有目标（或写路径的已有父目录）调用 `realpath`，检查结果必须等于根或以 `根/` 开头；
3. 写路径逐段检查已有组件，缺失的目录用 `mkdir` 创建；创建后再规范化；
4. 最终目标如果是 symlink，解析并再次检查，避免 `cat > link` 把字节写到 workspace 外；
5. 没有 `realpath` 的远端直接 fail closed，不退回猜测。

这挡的是路径逃逸，不是恶意并发：远端账户本身是边界，Hearth 不承诺在远端做内核级 sandbox，也不管理远端进程树。超时仍然只结束本地 `ssh` 客户端；浏览器终端的 `cancel` 也一样，远端命令可能继续运行。

浏览器终端在 `--ssh-fs` 下把一行命令送到远端账户的 `/bin/sh -lc`。它仍拒绝空命令与 `dangerous` 清单里的命令，但那不是远端 sandbox：一行 `cd /etc` 之后，下一次命令就在 `/etc`；远端账户能写哪里，终端就能写哪里。这与 ADR-0005 的本地终端同一边界，只是执行地点换到了远端。

`--ssh-fs` 的启动探测只检查远端 workspace 可写（`check_remote_workspace`），不再要求本地共享树；它写 `.hearth/.ssh-fs-check-<nonce>`、读回、删除。失败时退出 `1`，错误明确说 `remote workspace … is not writable`。

已保存文件的乐观并发用 `expectedSha256`：编辑器拿到的摘要由远端读计算，保存前远端再读一次并比较；摘要不匹配返回 `409`，不会覆盖别人在这段时间写入的字节。

`read_image` 在远端模式下没有 `escalate`：本地审批对远端路径没有权威。它先 `stat` 证明是远端 workspace 内的常规文件且不超过 8 MiB，再把整段字节取回并嗅探格式；日志只写相对 `imagePath` 与 `remoteTarget`，下一次历史钩子仍走 SSH 重读，因此重启后图片仍在，且不会误读本地同名文件。`present` 的 manifest 仍写在本地 data directory，`path` 是 `host:/workspace/...` 的远端标识，不是本地路径；界面不能直接打开远端文件，但文件树用的是同一棵远程树。

## 4. 非目标

- 不把 `browser_check` 改成远端；它需要远端浏览器的运行时、截图目录与截图回传协议，而当前只把文件面换到远端。需要时走 `shell` 或共享树模式。
- `worktree` 是远端 git 动作，不是“切换 `fs_*` 活动根”：`fs_*` 仍固定在 `--ssh-workspace`，进入 checkout 要用 `shell`。这是当前模式的限制，不是本地 worktree 语义的等价迁移。
- 不实现完整的 remote sandbox：不限制远端写范围（只挡路径拼接逃逸）、不枚举/杀远端进程树、不自动挂载/同步。
- 不让 `verify` 的 environment 清单从远端读；`verify` 仍读本地清单、把命令送远端。单独的 `environment` 工具在 `--ssh-fs` 下读远端清单，两者不是同一条路径。
- 不在界面上把会话的 `workspace` 字段改写成远端 POSIX 路径；它仍记录本地启动路径，文件面本身由后端决定。这是一个已知的显示边界，不是“本地文件”承诺。

## 5. 证据

- `crates/tool/tests/remote_fs_live.rs`（`#[ignore]`，需要 `HEARTH_SSH_TEST_*`）在真实 Docker + OpenSSH 上跑 `fs_write → fs_read → fs_edit → fs_glob → fs_grep`，并验证指向 `/etc/passwd` 的 symlink 读与写都被拒绝、`../outside.txt` 被拒绝；第二个 `#[ignore]` 用例在同一个远端 workspace 上跑 `read_image`、`environment` 与 `present`，第三个用例在真实远端 git 仓库上跑 `worktree create/list/remove` 并确认 checkout 被删除；三个用例用 `WORKSPACE_LOCK` 串行化，避免并发 reset 互相删文件。真实容器上三个用例 `3 passed`。
- 真实 `hearth chat --ssh-fs` 回合：用一个本地 OpenAI 兼容 SSE provider 让模型依次调用 `fs_write` 与 `fs_read`；远端 `/workspace/remote-proof.txt` 出现、本地工作区为空、会话日志里 `tool/call`/`tool/result` 都是这两个远端工具。记录在 `audit/ssh-fs-e2e.log`；容器与测试 key 的接法见该日志与 `audit/ssh-test/Dockerfile`。
- `crates/tool/tests/remote_tools.rs` 用脚本化 runner 覆盖远端 `read_image` 的 image part、`environment` 的版本门禁和 `present` 的远端路径/manifest；`crates/cli/src/attachments.rs` 的 `a_remote_tool_image_is_read_again_through_the_ssh_workspace` 覆盖下一轮从远端 SSH 重读图片。`crates/server/tests/server_features.rs` 的 present 清单用例包含一条 `host:/workspace/...` 行，证明界面路由不会把远端路径当损坏行丢掉。
- 真实 `hearth chat --ssh-fs` 回合：用一个本地 OpenAI 兼容 SSE provider 让模型依次调用 `read_image artifacts/shot.png`、`environment`、`present reports/q3.md`，最后答 `REMOTE READERS OK`；远端图片 70 bytes、类型 `image/png`，`present` 写入 `hearth@127.0.0.1:/workspace/reports/q3.md` / 22 bytes 到本地 `presented.jsonl`。会话 `20261128-204227-c909a2`，日志在树外 `C:\hearth-target\hearth-readers-final-home\sessions\`，抄本在 `audit/ssh-fs-readers-session.jsonl`。`audit/ssh-fs-readers-chat.log` 与 `audit/ssh-fs-readers-presented.jsonl` 是这次回合的其余抄本。
- 远端图片历史：同一会话 `--resume` 且带 `--ssh-fs` 后，新回合的模型请求仍然 `imageMessages=1`；`audit/ssh-fs-readers-requests.jsonl` 的 5 个请求里，n2–n4（首轮直接结果与后续请求）和 n5（重启后的新回合）都是 `1`，n1 是还没有图片的首个请求 `0`。这说明历史钩子确实按远端 workspace 重读，而不是碰巧读到本地同名文件；重启后的回合同时用 `--no-tools`，排除了本轮新工具结果制造图片的可能。
- 真实 `hearth web --ssh-fs`（Docker + OpenSSH，`hearth@127.0.0.1:2222`，远端 `/workspace`）：`GET /files` 列出远端 `remote-seed.txt`；`GET /file` 读出 `remote seed\n` 与 SHA-256 `7cc4067…`；`GET /search?q=remote` 命中该文件；`PUT /file` 新建 `web-note.txt` 后远端容器可见；修改 tracked 文件再 `GET /diff` 得到 `modified` 与真实 unified diff；`POST /revert` 后远端内容恢复 `remote seed\n`。同一个服务器上通过真实 WebSocket 终端执行 `pwd; hostname; cat /workspace/remote-seed.txt`，得到 `/workspace`、容器 hostname 与文件内容，exit `0`。再用脚本化 SSE provider 让模型调用 `fs_write` 写 `model-note.txt`：远端 `/workspace/model-note.txt` 出现，本地工作树没有该文件，证明面板与模型的 `fs_*` 用同一棵远端树。记录在 `audit/ssh-fs-web.log`。
- 2026-11-29 的复验补上了远端读者在真实 web 回合里的证据：重建容器后，`hearth web --ssh-fs` 的模型回合依次调用 `read_image artifacts/shot.png`、`environment`、`present reports/q3.md`，答 `REMOTE READERS OK`；`GET /api/presents` 返回 `hearth@127.0.0.1:/workspace/reports/q3.md` / 17 bytes，`GET /file?path=reports%2Fq3.md` 从远端读出 `Q3 remote report\n`。真实 Edge 以 1440×900 打开该会话并等到远端文件树出现，截图在 `audit/browser-gate/browser-gate-2026-11-29_web-readers-1440.png`；HTTP 与浏览器两次都成功。`hearth chat --ssh-fs` 的模型回合另行调用 `worktree create`、`list`、`remove`，远端 `/workspace/.hearth/worktrees/turn-model` 创建后被列出并删除，答 `REMOTE WORKTREE OK`，日志 `C:\hearth-target\hearth-worktree-chat.log`。
- `crates/server/tests/workspace_route.rs` 的 `a_configured_backend_answers_instead_of_the_local_tree` 用一个 `StubBackend` 证明 `/files`、`/file`、`/search` 在注入后端时不再读本地；本地路径由同一套既有测试覆盖。
- 失败路径：`--ssh-workspace /nope` 在模型调用前退出 `1`，报 `remote workspace /nope is not writable`；没有退回本地。
- 全量门禁 `check.ps1 -Browser` 在远端 `worktree` 补齐后为 `check: ok`：Rust `1935`（3 ignored，均为真实 SSH live 用例）、Web `1070/112`、浏览器 `8`；日志在树外 `C:\hearth-target\remote-worktree-final3.log`。前两次尝试分别遇到 Windows 页面文件耗尽导致的 rustc OOM 与一次 Edge `ERR_NO_BUFFER_SPACE`，降低 Cargo 并发并单独复跑浏览器门禁后，第三次全量门禁才得到上面的结果；不把环境失败算成代码通过。真实 `--ssh-fs` web 回合与 Edge 截图在 `audit/ssh-fs-web-readers-2026-11-29.log`、`audit/browser-gate/browser-gate-2026-11-29_web-readers-*.png`，远端 `worktree` 回合在 `audit/ssh-fs-worktree-chat.log`。本条不把尚未跑过的门禁写成已通过。
