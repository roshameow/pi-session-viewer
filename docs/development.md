# Pi Desktop (pi-session-viewer)

Pi coding agent 的桌面端(Tauri v2 + React):浏览全部会话、查看对话(含子代理嵌套)、在窗口里直接续聊,并实时显示每个会话**运行在哪**(rmux 分离窗口 / 终端窗口 / 已退出)。

GitHub: https://github.com/roshameow/pi-session-viewer

## 0.1.22 — Sidebar Copy path

- **Copy path** writes the displayed `Project.cwd` or `SessionMeta.path` with the same `navigator.clipboard.writeText` call as **Copy session id**. It makes no IPC call and does not read the file. On a remote source the session path is the local cache under `~/.pi/remote/<host>/agent/`.
- The project menu is scoped to the source like the session menu and no longer requires `onRevealProject`. The session menu's bottom clamp allows for the two added items.
- `node scripts/test-sidebar-paging.mjs` covers both menus: Finder callbacks, copied text, keyboard opening, remote disabling, closing on source switch and one menu at a time.

## 0.1.21 — Sidebar Finder actions

- `finder_reveal.rs` adds `reveal_project_in_finder(projectKey)` and `reveal_session_in_finder(projectKey, sessionPath)`. Each runs inside one captured source, refuses remote sources, and resolves its target through `list_projects` / `list_sessions` membership instead of trusting a renderer path.
- A project opens with `/usr/bin/open -b com.apple.finder -- <canonical dir>`, so a directory that looks like a bundle is not launched. A session reuses `local_links::reveal_command` (`open -R --`). The target must canonicalize to a UTF-8 directory or regular file respectively, otherwise the opener never runs. Unsupported platforms return an error.
- Synthetic check: `CARGO_BUILD_JOBS=1 PATH="$HOME/.cargo/bin:$PATH" cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib finder_reveal`. It inspects command arguments with a fake opener and does not launch Finder.

## 0.1.20 — Local Kiro CLI reader

- `kiro.rs` discovers matching workspaces from bounded `session.json` sidecars. Check the directory and session ID, not a decoded hash or a title. Never add a project or mix local Kiro records into remote inventories.
- The bounded reader indexes `messages.jsonl` in file order, skipping bookkeeping and using `toolCallId` rather than arrival order. The generation covers transcript identity and projected sidecar fields. Kiro actions are blocked at both the UI and command boundaries.
- Synthetic checks: `npm run test:agy`, `npm run test:detail` and `cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib -- kiro::tests:: --test-threads=1`. The ignored local read check requires explicit permission, a supplied session root and an exact ID. Keep transcripts and live verification output out of the repository.

## 0.1.19 — Reading first-request cache telemetry

`pi-subagent-durable` 0.2.1 changes Codex routing in the worker, not the persisted v1 format. Desktop reads neither request headers nor provider streams. The first new assistant record fixes the sample, even if its usage is missing. A logged `cacheRead: 0` is a valid counter when there are prompt tokens, but a provider adapter may normalize omitted telemetry to zero. It does not prove a server miss. `npm run test:detail` covers a positive share, a recorded zero and an unavailable breakdown. No model calls are needed.

## 0.1.18 — Durable v1 task inspection (pi-subagent-durable 0.2.0)

- `sessions.rs` resolves the real header after a sync preamble. The v1 header supplies provenance, never a filesystem path or a cache key for the frontend. List rows carry a bounded set of attempt aliases (up to 64). Canonical files win over mirrors. The Tasks and Source links only resolve against the currently validated project inventory.
- `session_detail.rs` counts the contiguous prefix specified by `subagentFork.inheritedEntryCount` in file order **before** branch selection/filtering. Stats cover newly recorded file usage; history counters describe the selected branch, including copied messages. Normal pages omit the prefix unless `includeInherited`, a search or an explicit inherited anchor requests it. Cursors bind that mode. First-request share is `cacheRead / (input + cacheRead + cacheWrite)`, not an estimated saving. No prefix rewriting or new export format.
- `session_task_tree` replays the selected branch's `subagent-tree-v1` events on demand, not the currently mounted rows. `session_task_recall` takes a scope in the same generation or a worker attempt with a matching controller branch, session IDs and `subagent-run-v1` / `subagent-end-v1` markers. The read-only wrappers in `task_api.rs` enforce the current session root. Both IPC replies are byte bounded (256 KiB). Partial trees keep ancestors and signal truncation; recall refuses incomplete marker scans. Excerpts omit edited targets, hidden blocks, thinking and recognizable secrets. This conservative text screen is **not** a guarantee that arbitrary prose is safe to share.
- Local smoke: `npm run demo` uses only synthetic data. Offline tests: `npm run test:detail`, `npm run test:adaptation`, `node scripts/test-sidebar-paging.mjs`. For Rust use the narrow filters below, not the entire suite (which contains live smoke tests).

```sh
CARGO_BUILD_JOBS=1 PATH="$HOME/.cargo/bin:$PATH" cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib -- \
  sessions::detail:: sessions::durable_viewer:: sessions::nested_lineage_tests:: task_api:: --test-threads=1
```

## 功能

- 📁 **项目分组**:按工作目录列出所有会话（Pi 会话 `~/.pi/agent/sessions/` 及 Antigravity 会话 `~/.gemini/antigravity-cli/`）
- 💬 **会话浏览**:消息树渲染 — 用户/助手消息、可折叠的 thinking、工具调用卡片、bash 输出、上下文压缩、模型切换、标签;搜索 + 过滤(全部/仅用户/隐藏工具/仅标签)
- 🌌 **Antigravity (AGY) 适配**:解析 `conversation_summaries.db` SQLite 索引与 `transcript.jsonl`，提取工作区归类，清洗 prompt 包装，确定性配对 tool calls 与结果；右键与顶部支持“Open in agy TUI”，以 `agy --dangerously-skip-permissions --conversation <id>` 启动，并与 rmux 统一托管。
- 🕸️ **子代理嵌套**:`pi-subagent-durable` 的显式父 UUID 关联到去重后的主会话或 worker 会话，支持 worker → grandchild（镜像与真实文件的 header `id` 是同一子会话 UUID，不是父 UUID）。缺失、自指、循环或歧义关系不猜测父节点；侧栏主会话分组仍只显示直接子代理，嵌套父标签在子代理区显示
- ⏳ **实时续聊**:输入消息 → Rust 直接 spawn `pi --session <file> --mode json`,增量事件流式渲染(text_delta / tool_execution),pi 自动把新消息写回原 JSONL
- 🟢 **运行状态 chip**(每会话):`● rmux` 已附着 / `○ rmux` 分离 / `ended rmux` worker 已结束但 shell 留存 / `? rmux` Agent 身份未知 / `✕ rmux` pane 已退出 / `● term` 在终端窗口里跑 — **运行状态与位置解耦**:空闲的 rmux 显示位置 chip 但不显示 running
- ⚡ **rmux 集成**:Attach(附着)、右键 Detach(rmux 内 `Ctrl+G` 或关标签页)、Open TUI(在现有 Terminal 窗口开**标签页**,而不是新窗口)
- ⚙️ **Config 面板**:MCP 服务器 / Agents(全局 + 项目级 `.pi/agents`)/ Skills(全局 + 项目级)
- 📤 导出 HTML、右键删除会话、右键在 Finder 中打开项目目录或会话文件、复制其路径、搜索、可拖拽侧边栏、toast

本机、Mac 和 Windows/WSL 的远程浏览及转移入口见[多台远程主机](remote-sources.md)。

## Main sessions 侧栏列表

侧栏和正文走不同入口：`list_sessions` 返回列表元数据，点击会话后才由 `session_detail_page` 分页读取正文。后端全局子代理索引先读镜像头，只有所选项目中仍需旧式文本关联的 worker 才读候选提示词。首次加载仍可能受全局索引及进程状态采集影响。

同一来源内回到近期项目时，App 先显示内存中的上次完整列表，再后台重新查询。缓存最多 4 个项目，每个最多 2,500 条；超出上限的列表不会被截断后缓存。切换来源会清除快照，异步响应按来源／项目世代校验；缓存行不授权侧栏的关闭、删除或转移操作。原有分批展示和搜索范围不变。

`node scripts/test-sidebar-paging.mjs` 验证刷新时侧栏仍渲染列表，`npm run test:detail` 包含列表和正文请求都未完成时回访项目的回归。后端冷加载计时只测 `list_sessions`，不代表原生窗口绘制耗时。

## AGY 历史记录与跳号

AGY transcript 是按文件顺序记录的事件流，`step_index` 是标识，不保证连续；不能用 `step_index - 1` 构造上一条记录。`src-tauri/src/agy_history.rs` 为 bounded index 和 legacy reader 共用实际前驱关联，正文/预览加载沿用 index 中的 parent，避免跳号导致旧消息在当前链上不可达。Pi 的显式 parent-id 分支逻辑不变。

会话切换会释放已加载的分页/正文内存，不会删除日志。较早历史需重新分页或搜索加载；这不等于 AGY 上下文压缩，也不是永久备份功能。修复不改写原始 transcript，不触发 AGY 压缩。编号重复/重置不属于本次跳号修复的验证范围。

回归：`cargo test --offline --manifest-path src-tauri/Cargo.toml sessions::detail::tests -- --test-threads=1` 与 `npm run test:detail`，涵盖跳号、切换、checkpoint、大正文和原有 Pi 分支/压缩；不触发真实 AGY 会话操作。

## AGY 的 rmux 状态

Pi 与 AGY 共用 `src-tauri/src/sessions/runtime.rs` 中的运行位置模型、字段填充、存活判定、优先级和项目计数器。计数按各引擎内的会话 ID 去重；同一 Pi 的 real/mirror 文件只计一次，且不依赖扫描顺序。两个引擎都要求已关联位置、Agent 存活证据和未退出的 pane 才计入项目 rmux 数；仅 task busy 不再充当 rmux 位置证据。AGY 要求精确 conversation/path 关联；Pi 保留历史 bare `pi` pane 按 cwd/启动时间推断会话的兼容路径，因此 Pi 的位置关联并非全部精确。忙碌/睡眠/中断规则仍由各引擎处理，IPC 字段 `rmuxPiAlive` 暂保留原名以兼容前端。

本机 AGY 列表复用同一次 rmux inventory，按 transcript 完整路径关联位置；直接 `agy --conversation <uuid>` 进程可提供精确身份，且优先于过期的窗口选项。不会把 shell 命令里提到的 agy 当成进程，也不会按相同工作目录或父会话推断子会话位置。

AGY 同样显示 attached / detached / dead / ended / unknown rmux，项目计数只包含有存活证据且 pane 未退出的会话。忙碌状态仍来自 AGY 索引的 `not_fully_idle`，不等于进程存活；仅忙碌而无位置证据时不虚构 term 标签。远程 AGY inventory 和非 rmux 的 AGY 终端识别不在本次支持范围内。

隔离测试：`npm run test:agy`；Rust 使用 `cargo test --offline --manifest-path src-tauri/Cargo.toml agy::runtime_tests`、`cargo test --offline --manifest-path src-tauri/Cargo.toml agy_runtime`、`cargo test --offline --manifest-path src-tauri/Cargo.toml sessions::runtime_tests` 和 `cargo test --offline --manifest-path src-tauri/Cargo.toml runtime_inventory_fake_cli_isolated`，不启动真实 AGY、Pi 或 rmux。

## 空列表与本机验收

rmux 名称是任意用户文本，UUID 前后缀匹配必须用 UTF-8 安全切片；不能按长度直接截取中文或 emoji。`list_projects`、`list_sessions`、`list_running` 的阻塞任务异常返回 IPC error，不转换为空数组；前端沿用错误提示和既有列表保留逻辑。发生过缓存锁中毒时，需要在修复后重新启动进程。

需要核验实际安装版时，可显式设置 `PI_VIEWER_DIAGNOSTICS=1` 并将 stderr 保存到被忽略的 `artifacts/`：仅输出项目/会话条数，不输出会话正文、标题或路径。计数证明后端已给实际页面请求返回数据，不等于完整视觉、分页、终端交互验收；不要只因单元测试通过就宣称原生界面恢复。诊断日志不提交。

回归：`cargo test --offline --manifest-path src-tauri/Cargo.toml rmux_unicode`、`cargo test --offline --manifest-path src-tauri/Cargo.toml runtime_inventory_fake_cli_isolated`、`cargo test --offline --manifest-path src-tauri/Cargo.toml inventory_error_tests`。

## rmux 检测原理(为什么可靠)

pi 会清理自己的 argv(只剩 `pi`),`ps -o command=` 永远看不到 `--session`。所以定位靠:
- **每 pi 一个独立 rmux 会话**:`pi-<编码cwd>-<id12>`(uuid 前 12 位,含第 8 位破折号,避免 id8 前缀碰撞),窗口固定 `main`。attach 一个 pi 只影响它自己的会话,tmux 的 attach 不会让其他 pi 的窗口跟着跳
- **@pi_session 窗口选项(历史归属)**:每个 pi 在 `session_start` 时用 `getSessionFile()` 把自己注册进所在窗口的 `@pi_session` 选项(扩展自注册);desktop 建窗口时也写入。map 读选项保留位置；只有通过存活/PID 复用校验的独立 runtime slot 才是更强的当前归属证据。选项本身不能证明 worker 进程仍活着
- **子代理**:在独立 `pi-agents` 会话里,每个子代理一个窗口 `<agent>-task-<taskId>`;map 归到镜像路径,list_sessions 去重时把 rmux 状态合并给真实会话
- **终端 pi**:`comm=pi` 且 tty 不属于任何 rmux pane(`#{pane_tty}` 排除)→ 映射到项目内最新非 rmux 主会话
- **死窗口**:`remain-on-exit` 保留崩溃画面;map 中活窗口优先于死窗口;浏览刷新不自动删除窗口或 runtime 文件；清理由 durable owner 或用户显式操作负责

## macOS 标签页(Open TUI)

Attach / Open TUI 的行为和在现有终端窗口按 **⌘T** 一样：每次新建一个标签，不切回旧的附着标签，也不向旧终端写命令。Terminal.app 使用原有的 `tab-open-helper` 发送快捷键；通过辅助功能验证可见窗口数量不变、原窗口多一个标签，再用新标签的 TTY 精确定位。不能只比较 AppleScript 窗口 ID：macOS 原生标签可能各自有独立的逻辑窗口 ID。iTerm 使用新建标签返回的 session。

**授权与更新**：macOS TCC 不只是检查二进制 hash。主 app 使用同一证书、同一 identifier 和稳定 designated requirement 签名时，可在重建后保持身份；ad-hoc 主 app 的要求包含随构建变化的 CDHash，可能导致旧授权失效。当前 `tab-open-helper` 自身为 ad-hoc 签名，因此保持它的字节、路径和签名不变；但 helper 不变并不能保证主 app 的授权归属不变。系统升级、手动撤权等仍可能要求重新授权。

首次授权或从 unsigned 版本迁移后仍无法开标签页时：

1. 在系统设置 → 隐私与安全性 → **辅助功能**中重新添加 `/Applications/pi-session-viewer.app` 并启用（若已有失效条目，先移除旧条目）。
2. 若仍失败，再按下方路径添加 helper。不要重置整个 TCC 数据库，也不需要为开 tab 开启完全磁盘访问。

Helper 添加方式:

1. 系统设置 → 隐私与安全性 → **辅助功能**
2. `+` → `Cmd+Shift+G` → 输入路径:
   `/Applications/pi-session-viewer.app/Contents/Resources/resources/tab-open-helper`
3. 打开开关,重启 app

> 没有已打开的终端窗口、缺少权限或无法验证新标签时，显示错误，不自动开新窗口，也不运行会话命令。Terminal 的可见标签验证需要辅助功能及向 Terminal / System Events 发送 Apple Events 的权限。

`cargo test --manifest-path src-tauri/Cargo.toml terminal_launch_tests` 模拟新标签、误开窗口、超时和目标变化。macOS 下可用 `cargo test --manifest-path src-tauri/Cargo.toml live_open_creates_one_native_tab -- --ignored` 显式运行一次原生测试：会在当前 Terminal 窗口新增一个测试标签，只在该标签运行 `/usr/bin/tty`。

## 代码签名

本地 ad-hoc 签名 app 的二进制 hash 随重建变化，TCC 授权可能需要重新确认。仓库保留维护者的既有签名身份 `Pi Session Viewer Dev Signing`（tauri.conf.json → `bundle.macOS.signingIdentity`），但不包含证书或私钥，也不要求新环境创建该身份。

维护者本机的日常更新统一使用：

```bash
npm run update:mac
```

此命令**会关闭、替换并重启查看器**，请先完成查看器中的当前操作。它用既有证书构建 `.app`，保留 helper 字节，验证后安装到 `/Applications/pi-session-viewer.app`；旧 app 移至被忽略的 `artifacts/builds/stable-signing/backups/`。不修改会话数据、TCC 或钥匙串，不主动停止独立 Pi / RMUX 进程。若查看器无法正常退出则取消，不强制杀进程。

需要分步操作时：

```bash
npm run build:mac                 # 只构建并验签，不安装、不启动
npm run install:mac               # 安装并重启已构建的签名版
npm run verify:mac -- /Applications/pi-session-viewer.app
```

`scripts/build-macos-signed.sh` 固定既有证书指纹和 `com.pidesktop.viewer` 的 designated requirement，不仅检查证书同名；还直接验证 helper、核对其 SHA-256 并执行整个 bundle 的严格验签。证书缺失不会创建新证书、修改信任或降级为 unsigned。**保留原证书及私钥；新建一个同名证书不能保持身份。** 这些检查不代表 Apple 公证，也不保证所有系统版本永久保留 TCC 授权。

其他没有维护者证书的开发环境仍可使用：

```bash
npm run build:unsigned -- --bundles app --ci
```

此命令只做本地开发构建，不安装、不启动。**不要用 unsigned 产物覆盖日常使用的签名 app**，否则可能再次失去授权连续性。签名安装命令会拒绝此产物。

本地验证注意：`security find-identity -v -p codesigning` 的有效列表可能不列出既有自签名 identity，不能仅凭这一列表判断身份不存在；普通 `find-identity -p codesigning` 可确认 presence。本次既有身份的正常 app-only 构建与严格签名验证通过，而 unsigned 配置产生的 linker ad-hoc 签名缺少 bundle resource seal，严格验证失败。Unsigned 构建只用于开发，不应冒充签名验收通过的发行包。

## 架构

```
Tauri v2 + React 18 + Vite (TypeScript)
├── src-tauri/src/sessions.rs   纯 Rust 解析 JSONL(serde 映射 session v3 格式)
│                               - list_projects / list_sessions / session_detail
│                               - rmux_runtime_map(每 pi 会话 + @pi_session 选项)/ alive_terminal_pis(进程级)
│                               - 多级缓存:(mtime,size) 文件指纹 + 2s TTL 子进程结果
├── src-tauri/src/sessions/runtime.rs  Pi/AGY 共用位置模型、填充、存活/优先级与去重计数
├── src-tauri/src/agy.rs        AGY 索引/会话解析与忙碌状态，复用共享 runtime
├── src-tauri/src/agent.rs      spawn `pi --mode json`,stdout 逐行转发到 Channel 流
├── src-tauri/src/lib.rs        命令注册(全部 spawn_blocking 后台线程)+ rmux/terminal 集成
├── src-tauri/resources/        tab-open-helper(字节/签名保持不变的标签页按键助手)
└── src/                        React 前端(侧边栏 + 线程渲染 + 输入区)
```

**为什么不需要 Node sidecar**:pi 自带 `--mode json`(增量事件流),且 `pi --session <file>` 续聊会自动把结果写回同一个 JSONL。对话层 = Rust 直接 spawn pi 进程并转发事件,复用本机 pi 配置(扩展、auth、模型)。

## 历史性能观察（开发者本地环境）

**主线程零阻塞(核心修复)**:Tauri v2 的同步命令直接跑在主线程,而 `list_projects` / `list_sessions` / `session_detail` 在 470+ 会话的项目上各要 6-8s —— 打开 app 即冻结 15s+,10s 轮询又重复占满主线程,表现为"一打开就卡死,任何操作都卡"。现在所有重命令都是 `async fn` + `tauri::async_runtime::spawn_blocking`,跑在 tokio 阻塞线程池,避免这些命令直接阻塞 UI 主线程(同 agy_bridge 的 `asyncio.to_thread` 原则)。

**子进程批量化**:`rmux_runtime_map` 原本每个 pane 单独 `kill -0`、每个会话单独 `rmux list-clients -t`、每个注册条目/裸 pane 各一次全量 `ps` 扫描(实测 5s);改为一次 `ps -p <全部pid>` + 一次 `rmux list-clients -F`(本 rmux 无 `-a` 标志,默认即列出全部客户端)批量获取存活/etime/命令行(~100ms)。

**结果级缓存**:`list_projects` 按(会话目录 + agent-log 最新 mtime)指纹 12s 缓存;`list_sessions` 按目录指纹缓存;`list_running` 复用 `parse_meta` 的 per-file (mtime,size) 缓存 —— 10s 轮询不再每轮重读 ~120MB 会话文件头。

**前端**:轮询结果与上次逐字段比对(identity guard),没变化就保持原数组引用 → memo 化的 Sidebar / Thread 跳过重渲染;运行中会话的 detail 只在文件 mtime/size 变化时才重新拉取;流式事件按 rAF 批处理(每秒最多 60 次渲染,而不是每行事件一次);`SessionDetail` 携带 `size`/`updatedAt` 供前端判断。

实测(quantnight 项目,472 文件):`list_projects` 8.4s→0.6s(缓存命中 2ms)、`list_sessions` 6.5s→1.2s、`list_running` 520ms→44ms;前端 279 会话侧边栏 + 14.5MB 巨型会话渲染,曾观察到约 120fps 滚动；该记录未包含完整硬件、采样方法与版本信息，不作为可复现性能保证。

## 运行

```bash
npm install
npm run tauri dev          # 开发模式
npm run tauri build        # 打包(需 rustup 工具链:$HOME/.cargo/bin)
```

需要:Node ≥ 22、Rust ≥ 1.88（选择已有合适工具链）、本机装有 `pi`（从 PATH 或 /opt/homebrew/bin 解析）；RMUX 功能需另装 `rmux`。隔离测试与构建不需要启动 Pi 或 RMUX。

## 测试

```bash
cd src-tauri && cargo test   # 解析层:ISO 时间、真实会话列表/详情、子代理关联率(需本机有会话数据)
```

## Native MCP 与运行状态兼容（2026-10-04）

- Config 面板是**配置清单，不是连接状态**。读取全局 `mcp.json`、会话 header 的真实 cwd 下 `.pi/mcp.json`，保留旧 adapter 的 `.mcp.json`。项目路径不再从编码目录名反推（路径含 `-` 会失真）。同名 global/project 行分别显示来源文件；Pi 在**可信项目**中按项目条目替换全局条目。
- 显示 native `enabled`、`exposure`（缺省 codemode）、`toolExposure`，并分别显示 adapter `disabled`、`socket`、`directTools`。Adapter 的 disabled/directTools 不是 native 选项；不要把清单展示当成已切换 backend。禁用 builtin:mcp 或由 adapter 注册 `/mcp` 替换内建时，实际行为由 Pi 决定；扩展动态注册的 session-only servers 不在静态文件清单内。远程仅展示已同步的全局配置，不探测本机上的远程 cwd。
- 续聊使用 **Pi CLI JSON 模式，不是 SDK**；显式对齐进程 cwd（已核实当前 Pi CLI 也从 SessionManager header 重建 runtime/resource cwd；进程 cwd 是防御性对齐 bootstrap 与相对 CLI 路径），不限制 tools、不禁用扩展，保留 Pi 内建 MCP/codemode/tool_search 的发现与替换机制。stderr 并行读取并显示诊断，避免 MCP 启动日志堵塞管道。若未来改用 `createAgentSession`，SDK 不自动加载 builtin：应在 `DefaultResourceLoader.extensionFactories` 添加 `createMcpExtension()`、`createCodemodeExtension()`、`createToolSearchExtension()`，reload 后 bindExtensions；以实际 Pi SDK 文档和 replaceable/builtin 语义为准，勿直接混用 CLI 假设。
- `mcp__<server>__<tool>`、`codemode`、`tool_search` 和旧 adapter 工具名均保留原名渲染。实时 nested/parallel 调用按 `toolCallId` 关联 update/end，不再改写“最后一个工具”的结果；展开可看完整参数（包含 script code）。持久化 transcript 不会伪造 nested 子调用条目。
- `rmuxDead` 仅表示 `pane_dead=1`；`rmuxPiAlive` 是 true/false/null。独立 PID runtime slot / 实际 Pi task argv 是存活证据；shell、tee、tail 或 `read` wrapper 中提到 task 路径不算 worker alive。已结束 worker 的留存 shell 显示 `ended rmux`；缺进程快照或无可验证 SDK/runtime 身份显示 `? rmux`，而非 dead/running。正常 idle TUI 和仍有精确存活身份的 settled worker **不会**因 agent_end/agent_settled 被判死。历史 pane 仍可 attach 浏览（Attach 可浏览 dead pane；Open TUI 重建仍走既有用户操作）。

### 隔离回归验证（不启动 Pi / MCP / rmux / SSH / desktop）

```bash
npm run test:adaptation
npm run build
PATH="$HOME/.cargo/bin:$PATH" cargo test --offline --manifest-path src-tauri/Cargo.toml adaptation_tests
```

新增 Unix fake CLI 用 Python 3，输出超过 1MiB stderr；复用真实 command builder 与 stderr drainer，以 5 秒本地超时验证 cwd 与退出，不执行真实 send_message。macOS 临时目录可能以 `/var` 或 `/private/var` 表示，测试用 canonicalize 比较 cwd。

全量旧 Rust 测试包含读取真实本机会话、调用 rmux 的 smoke/dump 测试，**不适用于 mock-only 验收**。选已安装的 Rust ≥1.88 工具链；无需升级依赖。私有检查点、源码审计和构建日志保存在被忽略的 `/artifacts/`，不随源码发布。

## 0.1.2 黄点兼容推断边界

- 黄点（busy）是**已验证 Pi 身份 + transcript 最后一条有效消息仍 pending** 的兼容推断（user、assistant `toolUse` / toolCall、toolResult），**不是 SDK 实时 `isStreaming`**。已验证 Pi 的长思考或工具执行，不会仅因超过 60 秒未写 JSONL 而失去黄点；最后 assistant 为 stop / error / abort 等完成状态时，不点亮 idle TUI。
- UNKNOWN 身份只允许短暂 fresh transcript 的弱兜底；明确已结束 Pi / 留存 dead shell 仍为 false，不把终端存活当 busy。
- 识别 anchored `pi-subagent-task-*` 进程标题，不匹配 shell / tee 内的文本；正常 `pi_subagent_exit(exitCode=0)` 元信息不掩盖此前 `agent_settled`。
- 远程 PID age guard 使用采集时的源主机时间；旧快照使用固定 snapshot mtime。同步过滤包含 `pi-subagent` 标题，但远程仍是**最近一次手动同步的快照，不是实时状态**。

兼容推断无法全面保证 auto-retry、compaction、超大 / 截断 JSON 或 SSH 降级场景；纯回归和一次本机只读 inventory 不等于 GUI / 远程端到端验收。

隔离检查另加 `cargo test --offline --manifest-path src-tauri/Cargo.toml running_diagnostics -- --skip live_running_inventory`（5 个纯回归）。`live_running_inventory` 默认 ignored；经授权可用 `PI_VIEWER_DIAGNOSTIC_PROJECT=<编码项目目录名>` 只读核验该项目，不调用全项目 `list_projects` / `list_running`，不启动或控制 Pi / RMUX。

## 0.1.6 bounded detail transport

Normal detail calls are `session_detail_page` and explicit `session_entry_body`, not a full-session IPC result. Initial index is readonly and retains offsets/relationships rather than bodies. Source/canonical path and inode/ctime/nanosecond-mtime/size generations guard reads and cursors. Index/parsed caches use estimated byte budgets; these estimates are not process RSS/physical footprints. Default 100 entries and 256 KiB apply to the entire serialized page; giant entries expose a lossless original-record chunk action. Counts/search/filter cover the selected branch, not only downloaded rows; raw JSONL download preserves fields the UI renderer does not interpret.

Legacy explicit full detail/export stays available but has no unbounded retained deep-clone cache. Header-only getters avoid parsing content for CWD-dependent terminal/attach/send actions. Existing Pi CLI/model/task gates and authentication are unchanged.

Run small isolated checks serially: `node scripts/test-bounded-detail-app.mjs`, `node scripts/test-bounded-detail-thread.mjs`, and `CARGO_BUILD_JOBS=1 PATH="$HOME/.cargo/bin:$PATH" cargo test --offline --manifest-path src-tauri/Cargo.toml sessions::detail -- --test-threads=1`. Frontend 52 MiB stress is opt-in with `PI_VIEWER_FULL_BODY_STRESS=1`; real-file aggregate benchmark is ignored unless explicitly approved. Do not run heavy tests concurrently on a pressured desktop.

## 0.1.7 explicit data-sharing broker

`Data access / 数据目录` is an opt-in read-only import workflow, not an OS sandbox for launched Pi/bash/Python/MCP processes. Native NSOpenPanel runs in the viewer on the AppKit main thread. Persisted source inventory reads only private metadata, never probes source folders. Source paths come from selected-folder IDs and validated relative paths; reads retain the applicable URL scope and use descriptor-relative no-follow traversal. Copies are explicit single regular files (100 MiB maximum), 0600 inside private 0700 storage, with separate revoke/delete controls and no automatic model send. See [usage and limitations](data-access.md).

Frontend regressions use real App/panel code with synthetic IPC: `npm run test:data-access`, `npm run test:detail`, `npm run test:adaptation`, and `node scripts/test-sidebar-paging.mjs`. Backend fixtures: `CARGO_BUILD_JOBS=1 PATH="$HOME/.cargo/bin:$PATH" cargo test --offline --manifest-path src-tauri/Cargo.toml data_access_tests -- --test-threads=1`. Use the narrow filters: the old full Rust suite includes live-local smoke tests.

These checks do **not** exercise the native picker, TCC, or bookmark restoration after quit/relaunch. The current app has Hardened Runtime but does not enable App Sandbox. Apple documents scoped bookmarks for sandboxed apps; do not promise permanent other-app-container authorization in this build, add bookmark entitlements alone as an undocumented workaround, or fall back to plain path access after failed activation. Native acceptance requires an explicitly approved disposable folder in the signed app. No real WeChat content, privacy setting, certificate or running application is modified by the offline test suite/build.

## 0.1.9 compact history and local file links

The Data access launcher remains an icon beside Config. `HistoryControls` is a stateless disclosure placed inside the existing search row: no automatic fetch/dismiss timers, full branch/file/role counters and exact notices retained in native details, small warning/update chips visible when closed. Search/filter/cursor semantics and entry IDs are unchanged. Escape closes the disclosure. Narrow content widths may wrap controls rather than overflow.

Local links retain only a narrow `href` exception to Markdown URL filtering; `file:` images and arbitrary schemes are not enabled. Anchors issue `open_local_file` only after an explicit click in a ready local desktop session. Memoized context updates anchors without reparsing text; the click validator checks source/detail epochs before IPC, including before a React rerender. Backend obtains relative CWD from the selected session header, validates the target, avoids shell interpolation, and returns failed native opener status. Pure preview/remote contexts do not open local paths or fetch from SSH. File opening remains subject to OS authorization; it is not a general whitelist.

Additional offline checks: `npm run test:local-links`, `npm run test:history-controls`, and `CARGO_BUILD_JOBS=1 PATH="$HOME/.cargo/bin:$PATH" cargo test --offline --manifest-path src-tauri/Cargo.toml local_links_tests -- --test-threads=1`. Synthetic tests inspect command arguments and fake IPC; they do not launch Finder/default editors, read real linked files, exercise native TCC or prove pixel layout. Build and install receipts remain private under ignored `artifacts/builds/`.

## 0.1.10 HTML browser routing

HTML/HTM reports have a distinct route from source text. On macOS, a configuration-only NSWorkspace query for a non-fetched HTTPS URL selects the default browser application; the opener passes the original validated HTML location to that application instead of `open -t`. Tests inject the browser provider and inspect arguments for Safari/another browser/error cases without relying on machine preferences or launching applications. No local server, temporary HTML, base-tag injection, resource collection or browser-security preference edits are introduced. See [HTML report troubleshooting](html-reports.md).

Browser charts may be JavaScript-generated SVG/Canvas, not external image files. File-origin restrictions and missing/incorrect resources still require report-specific diagnosis; a renderer fix must not automatically rewrite or scan unrelated user files. The same local source/epoch/target checks remain in force.

## 0.1.11 Markdown association, link menus and full-body theme

Non-executable Markdown follows its own file association instead of `open -t`; executable Markdown and script-looking aliases still use text-only safeguards. The right-click local-link menu routes explicit Reveal through `reveal_local_file`, resolving from the selected local session and invoking macOS `open -R -- <canonical target>`; it is never a fallback to opening the file. Unknown/executable targets may be selected in Finder without being launched. Unsupported platforms return errors.

The inline fixed-position menu avoids block elements inside Markdown paragraphs and keeps non-file context menus native. It supports keyboard opening/navigation, bounds/focus restoration, outside/scroll/resize dismissal and stale-context guards. A stream-only Markdown reparse invalidates old menus but does not hide an already-submitted action's genuine error when href/session remain unchanged. No data is read/opened on right-click itself.

`FullBodyView.css` scopes its compact themed actions/status/error/disabled/focus rules to full-body controls. Fetch loops, identity/byte validation, cancellation, blob download/release and raw JSONL text remain unchanged; only the small status region is live-announced, not the entire original record. Verification remains synthetic component/IPC/command inspection, not native editor/Finder or pixel-layout acceptance.

## 0.1.12 explicit web dispatch and verified loopback mapping

A model/report anchor may be HTTP, not a file URL. Desktop HTTP(S) clicks invoke `open_web_url`; the original URL is passed as one validated argument to the system browser. Do not route localhost development pages through the local HTML opener or flatten their asset/module base. Generic web opening is independent of local filesystem eligibility, so remote-session HTTP links remain usable.

`reveal_web_url` is a separate explicit local-only action: validate a loopback URL, derive one contained candidate from the actual selected-session CWD, read/fetch at most 1 MiB with connection/total timeouts, refuse redirects/credentials/proxies, verify response identity with narrowly supported Vite transforms, then reveal. It does not scan the project, restart a server, weaken browser security or guess an unrelated same-name path. Mapping errors are visible.

Use filtered `cargo test --offline --manifest-path src-tauri/Cargo.toml web_links_tests -- --test-threads=1`; the real-session mapping diagnostic is ignored unless explicitly configured and authorized, resolves only and never constructs an opener. Public fixtures are synthetic; exact-session URLs/HTTP responses/browser captures and native probes stay under ignored artifacts. A headless browser rendering the page, a native open command and an installed-app anchor click are distinct checks, not interchangeable E2E proof.

## 0.1.13 Config skill documents

`list_config` runs in the blocking pool with a source snapshot. `SkillInfo.file` identifies the discovered resource; only explicit `read_config_skill({file})` returns `{file, content}`. The body reader rebuilds current-source path discovery without reading every other skill body, checks regular-file/UTF-8/1 MiB limits, and rejects unknown paths. Project skill roots use actual session headers; remote skills stay inside their cache rather than following a remote path into the local filesystem.

The in-app detail is a read-only document viewer, never a skill invocation or trust/enable operation. Preview omits a complete frontmatter block while Raw source retains the original string. Source-epoch keys and synchronous validators reject stale actions before IPC; selection/request identities reject late successes and failures after Back, a different skill or unmount. Source paths, raw private bodies and secrets must not enter public fixtures/screenshots. Run `npm run test:config-skills` and filtered Rust `config_skill_tests`; see [Skills viewer behavior and limits](config-skills.md).
