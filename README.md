# Pi Desktop

[English](README.en.md) · [源码](https://github.com/roshameow/pi-session-viewer) · [开发说明](docs/development.md)

与 Pi TUI 协同使用的桌面会话工作台：需要深入交互时 attach 到 TUI；Agent 自己干活时 detach，在 Desktop 侧边栏掌握多项目、会话与子代理总览。

## 先看真实演示

![Pi Desktop 原生实录：总览 → attach → TUI 补充指令 → detach → 回到总览（无声）](docs/assets/native-workflow.zh.gif)

[19 秒无声 MP4](docs/assets/native-workflow.zh.mp4) · [PNG 封面](docs/assets/native-workflow.zh.png) · [演示说明与验证](docs/native-walkthrough.md)

完整闭环：**总览 → attach → TUI 交互 → detach → 总览**。这是实际原生 UI 与真实 Pi TUI / RMUX / 模型执行的剪辑，不是 SVG 概念动画；GIF 本身无声。

工作区与种子 history 为合成示例；仅演示本地多项目，不演示实时 remote。放大、高亮与隐私遮罩为后期处理；结尾是任务完成后的独立总览镜头，不代表任务仍在运行。实录使用较早版本界面，0.1.9 的侧栏授权图标和紧凑历史工具栏以当前应用与下方说明为准。

使用合成会话浏览真实的侧边栏与对话组件，不需要安装 Pi、RMUX 或配置模型：

```bash
git clone https://github.com/roshameow/pi-session-viewer.git
cd pi-session-viewer
npm ci
npm run demo
```

打开 `/demo.html`，切换主会话和子代理，展开工具调用并试用搜索/过滤。演示仅展示合成记录，不连接本机会话目录，也不调用模型。

## 0.1.22 右键在 Finder 中打开或复制路径

在侧栏右键项目：**Open in Finder** 打开它的工作目录，**Copy path** 复制这个目录的路径。右键会话（主会话或子代理，Pi、AGY、Kiro 均可）：**Open in Finder** 在 Finder 中选中会话记录文件，**Copy path** 复制这个文件的路径。也可以用菜单键或 Shift+F10 打开同一菜单。

Open in Finder 的路径由桌面端在当前项目和会话列表中查找，不接受界面传来的任意路径。文件夹总是用 Finder 打开，不交给默认程序。目录或文件已不存在时会提示错误。远程来源下 Open in Finder 不可用，Copy path 仍可用：项目复制远程主机上的工作目录，会话复制本机缓存副本（`~/.pi/remote/<主机>/agent/` 下）的路径。

## 0.1.20 只读查看 Kiro CLI 会话

在 **Local → 已有工作目录 → Sessions** 搜索 `kiro`、会话标题或 `sess_…` ID。点开带 **KIRO** 标识的记录，即可分页浏览、搜索正文、展开推理记录，查看按 ID 配对的工具调用和结果。

只读取 `~/.kiro/sessions/<工作区哈希>/<会话 ID>/` 下的 `session.json` 和 `messages.jsonl`。按真实工作目录匹配，不新建项目。不会启动 Kiro、修改原记录或把 Kiro 用量换算成美元。Kiro 会话可以复制 ID，不提供发送、恢复、删除、转移或会话导出操作。

## 0.1.19 查看逻辑任务和 Fork 上下文

选中一个 Pi 会话，在侧栏从 **Sessions** 切到 **Tasks**。任务树按当前历史分支显示主会话自己的工作、嵌套任务和派发的 Worker。选中节点可查看摘要、历史、明确记下的决策、文件和工具执行证据，再点条目 ID 跳到原文。重新执行过的 Worker 可以在同一节点下切换查看每次执行的记录。这里只读日志，不启动 Worker、调用模型或改变上下文。

- **Parent** 是派发者，**Source** 是继承上下文的来源。例如主会话派发 B，B 从 A 继承时，Parent 回到主会话，Source 跳到 A 的分叉点。只链接当前项目内能唯一确认的会话；缺失或歧义时不猜测。
- **Fork** 默认收起继承记录。点按钮展开；搜索也覆盖继承区。收起只影响显示，不会改写历史。顶部 **New usage** 只统计该会话新增的消息、Token 和费用，包括新请求实际产生的缓存读取费。
- **First request** 只看继承区之后的第一个新请求。悬停可查看输入明细。例如 `800 / 1,000 (80.0%)` 表示 1,000 个输入侧 Token 中有 800 个记为缓存读取，不是请求命中率或费用节省比例。显示 `0.0%` 时请核对分子：上游没有返回计数时，Pi 也可能写入零值。日志缺少可用明细则显示 `Cache data unavailable`，不拿第二轮补。

**验证 Fork 首轮缓存**：在 **Tasks → Open worker** 查看 **First request**，再用 **Source** 核对来源。[pi-subagent-durable 0.2.1](https://github.com/roshameow/pi-subagent-durable/blob/main/docs/reference.md#task-tree-fork-and-recall) 修复了默认 Codex 端点上的分叉缓存路由。只更新 Desktop 不会改变模型请求，也不会重算旧日志。

任务树和执行范围依赖 [pi-subagent-durable 0.2.0](https://github.com/roshameow/pi-subagent-durable) 引入的 v1 记录。新版 Viewer 不会补写旧日志。旧会话仍可在 Sessions 查看。用上面的合成演示可试走 **Tasks → Document the task runner → Open worker → Source**，演示的缓存数字为模拟值。

## 桌面功能

- 按工作目录组织会话，浏览消息、thinking、工具调用和输出。历史计数收在搜索旁，角色统计／分支跳转在 `⋯` 详情里，搜索／筛选／分页保持可用。
- 适配 Antigravity (`agy`) 会话：支持发现、解析 `~/.gemini/antigravity-cli/` 会话并按项目工作区归并展示，支持工具流解析与一键调用 `agy --dangerously-skip-permissions --conversation <id>` 终端交互。
- 会话内本地文件链接交给系统打开，相对路径按会话项目目录解析；macOS 源码以文本查看、失败就地提示。见[支持格式与安全边界](docs/local-file-links.md)。
- 将 `pi-subagent-durable` 子会话嵌入父会话列表。显式父 UUID 支持 worker → grandchild，使用去重后的会话路径（优先真实会话）；缺失、自指、循环或歧义关系不猜测父会话。侧栏主会话分组仍只展示直接子代理，嵌套 worker 的父标签显示在子代理区。
- 区分终端位置与运行状态，支持 RMUX attach/detach。
- 通过本机 Pi 继续会话，复用已配置的模型与扩展。
- 浏览 Agents、Skills 和 MCP 配置，导出会话 HTML。

## 侧栏列表、远程主机和文件预览

- **侧栏 Main sessions**：切回同一来源中最近浏览过的项目，先显示已有列表，再后台刷新。首次打开没有缓存的项目仍需扫描；这不改变右侧正文的加载方式。
- **多台远程主机**：可在侧栏切换 Mac 或 Windows/WSL 来源。右键本地 Pi 主会话，用 **Transfer to Remote… → 主机** 选目的地。见[配置及转移说明](docs/remote-sources.md)。
- **本地 SVG 和媒体**：SVG 用默认浏览器预览；macOS 识别的普通图片、音频和视频按系统关联打开，源码仍按文本查看。见[文件打开规则](docs/local-file-links.md)。

## 0.1.17 中文窗口名导致空列表修复

修复中文／emoji rmux 名称触发读取崩溃、所有项目会话变成空列表的问题。加载失败现在明确报错，不再当作正常空列表；无需删除或重新导入会话数据。

## 0.1.16 AGY 旧消息显示修复

修复查看器遇到 AGY 日志编号跳号时截断历史链、隐藏更早消息的问题。现在按实际记录顺序关联，旧消息可正常分页和搜索；切换会话不会删除磁盘历史。仍采用按需分页，较早内容可通过加载历史或搜索查看；不改写 AGY 日志，不改变其压缩机制。

## 0.1.15 统一运行状态与稳定签名更新

Pi 与 AGY 共用 rmux 状态采集、字段填充、存活判定和项目计数。AGY 可显示已附着／分离／退出／未知状态；“正在工作”与“进程存活”分开判断。项目 rmux 数只计有明确存活证据的非 dead pane，同一 Pi 的 real/mirror 会话只计一次。远程 AGY 和非 rmux 的 AGY 终端识别暂不支持。

维护者本机日常更新运行 `npm run update:mac`：使用原有固定证书构建、验签、备份旧版并安装重启。不要用 unsigned 构建覆盖日常签名 app；首次迁移可能仍需授权，系统升级等也可能改变 TCC 状态，不承诺永久免授权。详见[运行状态与签名说明](docs/development.md)。

## 0.1.14 适配 Antigravity (AGY) 会话与 TUI

- **双引擎会话发现**：自动读取 `~/.gemini/antigravity-cli/conversation_summaries.db`，提取工作区路径并与 Pi 会话统一按项目工作区（`cwd`）归类，侧边栏以 `AGY` 徽章标明引擎类型。
- **结构化步骤解析**：支持 AGY `transcript.jsonl` 日志，自动清洗 `<USER_REQUEST>` 提示词包装，将 `PLANNER_RESPONSE` 的 `tool_calls` 与后续 `GENERIC` 执行结果稳定配对渲染，并呈现 Token 与 Thinking 开销。
- **一键 TUI 交互**：侧边栏右键“Open in agy TUI (terminal)”或会话详情顶部“Open agy TUI”，自动执行 `cd <cwd> && agy --dangerously-skip-permissions --conversation <id>`；支持通过 rmux 托管后台会话并在 Terminal/iTerm 标签页打开。
- **安全只读提示**：AGY 会话在桌面端以只读模式展现，展示说明横幅并隐藏 Pi 专用发送框及 HTML 导出，防止非兼容指令误发。

## 0.1.13 点击查看 Skills

在 **Config → Skills** 点任意技能卡片，可直接在 App 内查看 `SKILL.md`，支持 **Preview / Raw source** 切换、来源路径、返回和错误重试。只读查看，不执行、不启用、不发送技能；完整正文按点击加载，预览不自动请求外部图片。详见 [Skills 查看说明](docs/config-skills.md)。

## 0.1.12 网页预览链接修复

会话中的 HTTP／HTTPS “查看模型／报告”链接现在显式交给默认浏览器，不再依赖 WebView 新窗口。localhost 预览保留端口、路径和尾部斜杠，不转成 `file://`；右键可在核对服务响应与会话项目内文件一致后定位到 Finder，无法确认就提示，不猜路径。远程会话仍可打开网页，但不映射本机文件。详见[网页链接与 localhost 说明](docs/web-links.md)。

## 0.1.11 文件操作与完整内容样式

Markdown 按系统 `.md` 关联应用打开（例如 VS Code Insiders），不再被统一交给纯文本编辑器；本地文件链接的右键菜单提供原生“在 Finder 中显示”，按会话项目目录解析，不走网页导航。加载完整内容、取消、释放和下载按钮统一为紧凑的消息工具样式，分块与无损下载行为不变。详见[文件链接操作](docs/file-link-actions.md)。

## 0.1.10 HTML 报告修复

本地 `.html`／`.htm` 报告改用 macOS 系统默认浏览器打开，默认 Safari 就用 Safari，不再交给文本编辑器。保留原文件位置解析相对图片和样式；JavaScript 绘制的 SVG／Canvas 图表由浏览器渲染。源码脚本仍只按文本查看，不启动临时文件服务器或修改浏览器安全设置。详见 [HTML 与图片说明](docs/html-reports.md)。

这解决打开方式，不保证每份报告的资源或脚本本身正确；若仍缺图，需要具体链接和资源错误来判断。

## 0.1.9 更新

- 数据目录授权入口改为侧边栏 Config 旁的文件夹锁小图标，不再占用主区域顶部。
- 修复本地 Markdown 文件链接：`file:///…`、绝对／项目相对路径交给系统打开，macOS 源码以文本查看，失败在链接旁显示原因；远程与浏览器预览不打开本机同名文件。
- 历史导航并入搜索行，默认显示已加载／匹配数量、Latest 和 `⋯`；完整统计、提示与分支跳转在详情中。原有搜索、筛选和分页保持不变。

构建、隔离回归和本地签名完整性检查通过；尚未验证微信目录跨重启免授权或所有默认应用的原生打开效果，不将本地自签名构建当作正式公证发行版。详见[版本记录](CHANGELOG.md)。

## 指定数据目录授权

需要读取微信附件等其他 App 的文件时，可点击侧边栏 Config 旁的文件夹锁图标（**Data access / 数据目录**），通过系统文件选择器选择具体子目录并记住授权，再按需复制单个文件、插入本地会话草稿。源目录读取入口只读，不自动发送文件内容，不要求完全磁盘访问。

这是查看器的授权读取入口，**不是任意 Pi/Python 任务的路径白名单或沙箱**。任务直接访问原目录仍可能弹窗；书签失效时可能需要重新选择。移除授权与删除文件副本是独立操作。见[使用说明与隐私边界](docs/data-access.md)。

## 0.1.6 大会话详情

普通查看与刷新只下载最近的 100 条 active-branch 记录，整个回复最多 256 KiB；使用“更早消息”查看旧页，搜索／过滤在服务端覆盖整条所选分支，统计不是当前页统计。超大消息明确标成预览，可按需分块读取、取消或下载原始完整 JSONL；不会静默截掉代码或证据。导出仍读取完整会话。文件变化会使旧 cursor／body 引用失效并提示刷新；完整历史文件不改写。

这些修改降低常规传输和内存保留，不保证首次大文件索引瞬时完成，也不消除其它进程／整机内存压力。

## 0.1.5 目录切换与远程缓存

会话列表先显示 100 条，使用“显示更多”继续浏览；搜索仍覆盖全部已加载会话，选中的旧会话不会丢失。目录结果按来源与项目复用，旧请求和已取消轮询不会覆盖新目录。

连接有可用缓存的远程主机时先显示缓存，再后台同步；界面显示缓存时间、同步阶段与错误。没有缓存时仍需要首次同步。缓存不是实时状态，同步中或失败时不能保证整个历史／进程快照处于同一个时间点。局域网不能消除首次历史索引和 GUI 渲染成本。

## 0.1.4 会话列表规模与远程来源

列表头部改为有上限的流式读取，只有未标记的旧子代理才触发完整正文的父节点匹配；侧栏父查找使用索引。进程身份按批次验证，远程读取只使用对应主机已同步的快照，不查询本机同号 PID。缓存按来源、目录与快照隔离。

这些优化不删除历史、不关闭 Pi/worker，也不把远程缓存冒充实时状态。首次打开多 GB 历史目录仍可能耗时数秒；内存缓存命中与冷加载必须分别衡量，不能承诺所有目录瞬时加载。

## 0.1.2 运行黄点修复

- 黄点（busy）是**已验证 Pi 身份 + transcript 最后一条有效消息仍 pending** 的兼容推断（user、assistant `toolUse` / toolCall、toolResult），**不是 SDK 实时 `isStreaming`**。已验证 Pi 的长思考或工具执行，不会仅因超过 60 秒未写 JSONL 而失去黄点；最后 assistant 为 stop / error / abort 等完成状态时，不点亮 idle TUI。
- UNKNOWN 身份只允许短暂 fresh transcript 的弱兜底；明确已结束 Pi / 留存 dead shell 仍为 false，不把终端存活当 busy。
- 识别 anchored `pi-subagent-task-*` 进程标题，不匹配 shell / tee 内的文本；正常 `pi_subagent_exit(exitCode=0)` 元信息不掩盖此前 `agent_settled`。
- 远程 PID age guard 使用采集时的源主机时间；旧快照使用固定 snapshot mtime。同步过滤包含 `pi-subagent` 标题，但远程仍是**最近一次手动同步的快照，不是实时状态**。

兼容推断无法全面保证 auto-retry、compaction、超大 / 截断 JSON 或 SSH 降级场景；纯回归和一次本机只读 inventory 不等于 GUI / 远程端到端验收。

## 0.1.1 兼容更新

- MCP 清单支持 native `.pi/mcp.json` 与旧 adapter `.mcp.json`；展示来源和 exposure，不冒充实时连接状态或项目 trust。
- 保留 native MCP / codemode / tool_search 工具名，按 `toolCallId` 关联并行与嵌套结果；展开显示完整参数。
- 区分 `ended rmux`（worker 已结束、shell 留存）、`? rmux`（身份未知）与退出 pane；浏览刷新不自动清理窗口或 runtime 文件。
- 续聊仍使用 Pi CLI JSON 模式：对齐会话 cwd，并行读取 stderr 诊断；不覆盖模型、扩展或工具配置。

本次回归使用 mock / fake CLI，不代表真实 MCP、RMUX、SSH 或模型联调通过。

## 安装状态与平台

目前提供源码构建，尚无已验证的正式安装包。不要将本地自签名构建视为已公证的 macOS 发行版。

| 环境 | 当前说明 |
| --- | --- |
| macOS | 主要开发平台；终端标签页助手与辅助功能设置见开发文档 |
| Linux / Windows | 代码含部分平台分支，尚未提供完整桌面功能验证或发行包 |
| 浏览器演示 | 仅合成会话预览，使用 Node.js 22+ |

## 从源码运行

需要 Node.js 22+、Rust 1.88+、[Tauri 系统依赖](https://v2.tauri.app/start/prerequisites/)及本机 Pi。RMUX 用于终端会话管理；需使用该功能时单独安装。

```bash
npm ci
npm run tauri dev
```

macOS 本地打包可运行 `npm run build:unsigned -- --bundles app --ci`（只构建 `.app`，不生成 DMG）；它覆盖开发者证书配置，不需要创建同名私有签名身份。用于分发的签名、公证及系统授权仍需自行处理。维护者日常更新使用 `npm run update:mac`：沿用既有证书、验签、备份旧 app，并安装重启；只构建则用 `npm run build:mac`。**不要用 unsigned 产物覆盖日常签名 app**，以免更新后重复授权。详见[开发文档](docs/development.md#代码签名)。

## 隔离验证

```bash
npm run test:adaptation
npm run test:agy
npm run test:data-access
npm run test:local-links
npm run test:history-controls
npm run test:detail
node scripts/test-sidebar-paging.mjs
npm run build
cargo test --offline --manifest-path src-tauri/Cargo.toml running_diagnostics -- --skip live_running_inventory
cargo test --offline --manifest-path src-tauri/Cargo.toml runtime_tests -- --test-threads=1
cargo test --offline --manifest-path src-tauri/Cargo.toml runtime_inventory_fake_cli_isolated -- --test-threads=1
cargo test --offline --manifest-path src-tauri/Cargo.toml adaptation_tests -- --test-threads=1
cargo test --offline --manifest-path src-tauri/Cargo.toml data_access_tests -- --test-threads=1
cargo test --offline --manifest-path src-tauri/Cargo.toml local_links_tests -- --test-threads=1
```

Unix fake CLI 测试需要 Python 3。macOS 如已有 rustup 工具链，可在 Rust 命令前加 `PATH="$HOME/.cargo/bin:$PATH"`；选择已安装的 Rust ≥1.88，无需升级依赖。不要将包含本机数据 / RMUX 测试的全量 `cargo test` 当作隔离验收。

## 开发与反馈

- [实现、签名和历史性能记录](docs/development.md)
- [版本记录](CHANGELOG.md)
- [关联项目：pi-subagent-durable](https://github.com/roshameow/pi-subagent-durable)
- [提交问题](https://github.com/roshameow/pi-session-viewer/issues)：请提供系统、Pi 版本、复现步骤；会话日志请先脱敏。

[MIT](LICENSE)
