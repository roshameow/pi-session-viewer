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

## 验证

`node scripts/test-sidebar-paging.mjs`、`npm run test:detail` 和 `cargo test --offline --manifest-path src-tauri/Cargo.toml remote_connect_tests` 覆盖显式主机选择、取消、工作目录转义、历史副本和空缓存逻辑。真实 SSH、rsync 与 RMUX 检查不等于已传输任意用户会话，也不证明模型登录成功。
