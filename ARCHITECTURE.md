# Lightty Architecture

本文档说明 `Lightty` 的系统架构、`WSLGW01` 二进制协议、安全边界与核心子系统设计。

## 1. 总体架构

`Lightty` 由三个 Rust crate 与一个 React + TypeScript 前端组成：

```text
+-------------------------------------------------------------------+
| Windows Desktop (Tauri 2 + WebView2, dist-win/lightty.exe)        |
|  - React 19 + CodeMirror 6 + @xterm/xterm (src/)                  |
|  - Lxss distro discovery (never wakes stopped distros)            |
|  - Loopback 127.0.0.1 Axum preview & usage dashboard server       |
|  - Win32 clipboard bridge (OSC 52 write-only, screenshot staging) |
+---------------------------+---------------------------------------+
                            |
           stdin / stdout binary framing (WSLGW01)
           - Local WSL: wsl.exe -d <distro> --exec <helper>
           - Remote:    wsl.exe -d <distro> --exec ssh <host> <helper>
                            |
+---------------------------v---------------------------------------+
| Embedded static musl Linux helper (crates/wsl-helper)             |
|  - openpty() multiplexing + 256 KiB credit flow control           |
|  - NonRecursive inotify watcher (max 256 dirs, 150 ms debounce)   |
|  - Lossless text read/write + openat2 preview containment         |
|  - Read-only Git status/diff (GIT_OPTIONAL_LOCKS=0)               |
|  - Optional herdr.sock event subscription                         |
|  - Isolated usage & audit workers (read-only local JSONL)         |
+-------------------------------------------------------------------+
```

### 目录划分

- `crates/protocol/`：跨端共享领域类型、路径校验（`GuestPosixPath`）、SSH/Mosh 目标校验及 `WSLGW01` 帧编解码器。
- `crates/wsl-helper/`：静态链接 `x86_64-unknown-linux-musl` 助手进程，负责所有 Linux 侧文件、PTY、Git、`inotify`、`herdr` 与只读用量采集。
- `src-tauri/`：Windows 宿主壳，包含无唤醒 WSL 发行版发现、幂等助手投放、多路复用客户端、本地 `127.0.0.1` 预览与看板服务、Win32 桥接、外部终端/资源管理器启动及 `--smoke-test` 真机自检。
- `src-tauri/usage-web/`：编译期 `include_bytes!` 嵌入的用量与行为审计看板静态资源，零外部运行依赖。
- `src/`：前端工作台（终端为主、右侧可收起项目树/Git 侧栏、单实例多状态 CodeMirror 6 编辑器、Markdown/HTML/SVG/图片/本地服务预览）。

## 2. 二进制流式协议 (`WSLGW01`)

### 握手与帧头

连接建立后双方互发 8 字节握手魔数 `WSLGW01\n`。后续所有通信使用 12 字节小端定长帧头 + 变长载荷：

```text
+---------+---------+----------+------------+------------+-------------+
| kind:u8 | flags:u8| rsv:u16  | req_id:u32 | length:u32 | payload     |
+---------+---------+----------+------------+------------+-------------+
```

- `kind = 1` (`Request`)：宿主发往助手的 JSON 请求（上限 `256 KiB`）。
- `kind = 2` (`Response`)：助手返回的 JSON 响应（`flags = 1` 表示错误载荷 `HelperError`）。
- `kind = 3` (`Chunk`)：流式二进制分块（每块上限 `64 KiB`），用于预览文件流与 PTY 原始字节输出。
- `kind = 4` (`Event`)：助手主动推送的事件（目录变更、PTY 退出/CWD 变更、`herdr` 焦点目录切换）。

### PTY 信用窗口流控

每个 PTY 实例在助手侧维护 `256 KiB` 字节发送信用窗口：
1. 助手从 PTY master 读取原始输出并通过 `Chunk` 推送给宿主，同时扣减信用额度；
2. 前端消费后通过 `PtyAck { pty_id, bytes }` 归还信用；
3. 当输出洪峰（如 `yes` 或大日志）耗尽信用时，助手暂停读出而不撑爆 WebView2 IPC 或宿主机内存，也不会阻塞同一助手连接上的文件/Git 控制请求。

## 3. 安全边界与系统不变量

1. **绝不自动唤醒已停止的 WSL 发行版**：
   - 启动与刷新仅读取 Windows 注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss` 及执行 `wsl.exe --list --running --quiet`；
   - 只有在用户显式选择启动（`allow_boot: true`）时才会唤醒目标发行版。
2. **免 UNC 数据面投放与运行**：
   - `wsl-helper` 以静态 `musl` 二进制编译并内嵌于 `lightty.exe`；
   - 仅通过 `C:\Windows\System32\wsl.exe -d <distro> --exec` 以 stdin/stdout 管道通信，不做 `\\wsl.localhost` 大规模数据面文件扫描。
3. **预览服务五层防护 (`src-tauri/src/preview_server.rs` + `crates/wsl-helper/src/preview_guard.rs`)**：
   - 仅监听 `127.0.0.1:0` 随机端口；
   - 每次预览会话签发随机高熵 capability token，撤销即失效；
   - 校验 `Host` / `Origin` 与跨站访问边界；
   - 响应头强制注入隔离 CSP 与 `X-Content-Type-Options: nosniff`；
   - Linux 助手侧通过 `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)` 将文件读取严格限制在预览根目录内。
4. **剪贴板与临时截图边界**：
   - 终端 OSC 52 **只写不读**（拒绝 `?` 查询），写入经 Win32 剪贴板 API 执行；
   - 截图粘贴（`StageTempFile`）仅允许白名单图片格式且不超过 `16 MiB`，落盘至 `0700` 目录 `/tmp/lightty-<uid>/clipboard` 下 `0600` 权限文件。
5. **受控 `inotify` 与只读 Git**：
   - 严禁递归 `inotify`；仅对展开目录与已打开文件父目录挂 `NonRecursive` 监听（上限 256 个目录，150 ms 去抖）；
   - 所有助手侧 Git 查询强制设置 `GIT_OPTIONAL_LOCKS=0`，不阻塞终端中的提交/变基。
6. **远程 SSH/Mosh 双平面解耦**：
   - 交互终端（`mosh -- <host> sh -c <script>` 或 `ssh -t`）与文件/目录树助手通道彼此独立；
   - 从不读取用户 SSH 私钥，依赖本机 OpenSSH 配置与 Agent；断线后仅显式提示，不启用后台无限重连循环。
7. **Tauri 命令最小权限 ACL**：
   - 所有自定义命令集中声明在 `src-tauri/src/lib.rs` 与 `src-tauri/build.rs` 的 `allow-gateway` 权限集中，并由单测约束仅主窗口 `main` 拥有访问权限。

## 4. 只读用量与行为审计看板

看板静态资源打包在 `src-tauri/usage-web/`，由本地 `127.0.0.1` 预览服务按会话令牌提供，后端在 `wsl-helper` 中以两个独立只读工作线程运行：

- **行为审计线程 (`usage_audit.rs` + `usage_risk.rs`)**：增量读取 `$HOME/.claude`（或 `LIGHTTY_CLAUDE_DIR`）下的 JSONL 会话，计算时间线、模型占比、预估成本并对工具调用做通用安全风险标记（跨 WSL 宿主机调用、敏感路径、代理篡改、浏览器自动化等）。
- **多 Agent Token 线程 (`usage_root.rs`)**：增量扫描当前用户下 Codex、Antigravity (`agy`)、Pi、Qoder、Kimi Code 的本地 JSONL 日志，输出原生口径聚合统计与单模型缓存冷却存活率。
- 两套数据均严格只读采集本地日志，不发起任何网络请求，增量索引状态以 `0600` 权限缓存在 `$HOME/.local/state/lightty/usage`（或 `LIGHTTY_USAGE_DIR`）。
