# 多台远程主机

在 Mac 上的 `~/.pi-session-viewer.json` 配置已在本机 SSH 中验证过的别名，例如：

```json
{"remoteHosts":["work-mac","windows-wsl-example"]}
```

重启查看器后，侧栏来源菜单会列出 Local 和各台远程主机。**一次浏览一个来源**，每台主机的缓存和刷新状态独立。Windows 目标在 **WSL Linux** 内运行 Pi、RMUX、SSH 和 rsync；不是直接向 Windows PowerShell 或 NT 路径传文件。远端须有 `~/.pi/agent/sessions/`，首次成功同步后，空会话目录也可以浏览。运行状态是同步快照。

## 转移

在 **Local → Main sessions** 右键 Pi 会话，选择 **Transfer to Remote… → 主机**。选择主机本身不会复制数据；随后确认该主机上**已经存在**的项目目录和可选首条消息。目录应为 Linux/macOS 绝对路径或 `~/…`。空消息只尝试恢复 TUI，点击取消不发送，不自动重新派发子代理。

转移复制历史，不搬项目源码、凭据、扩展配置或运行中的进程。新副本只修改会话头的工作目录，不批量替换历史正文。现有目标文件不会被覆盖。正在运行的本机会话、AGY 和子代理不能走此入口。模型鉴权和项目权限需在目标主机独立配置；会话已复制但启动失败时，先检查目标，避免盲目重试。

Remote hosts must use trusted SSH keys/known hosts; the viewer uses strict host-key checking. Noninteractive SSH and detached panes include the target's user bin and standard Homebrew paths. Network, proxy, credentials, and Windows/WSL startup are configured outside the viewer and are not copied between hosts.

## Config：MCP、Agents 和 Skills

Config 跟随当前来源。远程来源通过已核验的 SSH 运行只读清单探测（远端需要 Python 3.9+），不依赖会话缓存里是否有配置文件。它从目标主机的全局配置和会话历史中发现的项目目录读取配置清单；只在该主机用户 home 内探测，不会扫描其他主机文件或启用项目配置。

- MCP 只包含名称、配置来源、传输类型和静态状态概要。远端的实际命令、参数、URL、socket 路径、请求头和环境变量不传输。列表不是 MCP 连接检测，也不包含扩展运行时动态注册的 MCP。
- Skills 包括标准目录、settings 指定的资源，以及已安装的 npm、Git 和本地 Pi 包声明的技能。可查看指向同一用户 home 内的符号链接（不修改 rsync 的文件规则）。静态探测不安装或执行插件，也不等价于 Pi 的会话资源解析和项目授权。
- 点击技能只读取当前来源清单中的那个 Markdown，限制 1 MiB。SSH 或探测失败会显示错误，不会把失败当成空配置。本地标准目录仍由原生读取；本机也有 Python 3 时会补充包与 settings 技能。

## 验证

`node scripts/test-sidebar-paging.mjs`、`npm run test:detail` 和 `cargo test --offline --manifest-path src-tauri/Cargo.toml remote_connect_tests` 覆盖显式主机选择、取消、工作目录转义、历史副本和空缓存逻辑。真实 SSH、rsync 与 RMUX 检查不等于已传输任意用户会话，也不证明模型登录成功。`python3 -B scripts/test-remote-config.py` 使用合成目录覆盖 MCP 脱敏、插件资源、符号链接和技能正文边界。
