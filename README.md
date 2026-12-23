<p align="center">
  <img src="src-tauri/icons/icon.png" width="96" height="96" alt="Lightty" />
</p>

<h1 align="center">Lightty</h1>

<p align="center">
  <a href="README.en.md">English</a> · 简体中文
</p>

<p align="center">
  面向 <strong>WSL2 + <code>herdr</code> + Mosh / SSH</strong> 的轻量级、终端优先 Windows 桌面工作台。<br />
  单文件便携运行（<code>~7.7 MiB</code>），把原汁原味的终端交互留在主位，只补齐最核心的伴随能力。
</p>

---

## 为什么做 Lightty

很多桌面 Agent 工作台（如 Orca、T3 Code 等）越做越重，试图重造一套聊天界面去包装和接管各个 CLI Agent。**Lightty** 选择相反的思路：

> **Agent 工作台不需要那么重——只要让原汁原味的终端 Agent 保持流畅可交互，旁边配好目录树、编辑预览、Git Diff 和用量统计这几个核心功能就够了。**

Lightty 把主舞台留给原生 Linux 终端，右侧按需收放项目目录树、Git Diff、编辑器与隔离预览，并用同一份内嵌静态 `musl` 助手（`~1.5 MiB`）同时驱动本地 WSL2 与远端 SSH/Mosh 主机。

## 支持矩阵（核心底座与可选增强）

| 组件 | 定位 | 说明 |
| --- | --- | --- |
| **Windows 10/11 + WebView2** | 必选 | 运行单文件 `lightty.exe`，无需安装 Visual Studio 或额外运行时 |
| **WSL2（任意发行版）** | 必选 | 通过注册表（`Lxss`）与运行列表发现发行版，**绝不自动唤醒已停止的发行版** |
| **SSH / Mosh (+ `tmux`)** | 可选增强 | 自动读取 WSL `~/.ssh/config`（绝不触碰私钥）；有 `mosh` 时支持 **Mosh + tmux** 弱网不断线终端，无 `mosh` 时可直接使用纯 **SSH** |
| **`herdr`** | 可选增强 | 检测到本地或远端 `$HOME/.config/herdr/herdr.sock` 时自动订阅焦点事件（空闲零轮询），右侧目录树自动跟随当前焦点 pane；未安装时静默降级为 OSC 7 / 手动导航 |
| **本地 AI Agent 日志** | 可选增强 | 只读扫描本地 JSONL 会话，提供行为审计与多 Agent Token / 缓存保活看板；无日志时零影响 |

## 核心特性

### 1. 原生 Linux `openpty` 终端（绕开 ConPTY）
- 内嵌静态 `wsl-helper` 直接在 Linux 侧调用 `openpty()`，通过自定义二进制帧协议（`WSLGW01`）与 `256 KiB` 信用窗口流控直连前端 `@xterm/xterm`，输出洪峰不拖垮 UI 与文件控制面。
- 完整支持 **Kitty Keyboard Protocol** 与 `modifyOtherKeys`（`Esc` 零延迟、`Shift+Enter` 多行换行，含 Mosh 兼容回退）。
- 支持 **OSC 52 只写 Windows 剪贴板**（拒绝 `?` 读查询）、OSC 9/99 与 BEL 任务栏提醒、单元格像素尺寸上报（适配 SGR-Pixels）、`?2031h/?996n` 深浅色同步、终端字号独立缩放、文件拖放与剪贴板截图自动暂存为 Linux 路径，兼容中文 IME。

### 2. 本地 WSL2 与远程 Mosh / SSH 多项目空间
- **多项目空间（Project Spaces）**：每个空间独立维护根目录、目录树展开状态、打开标签页、终端与检查器状态。
- **远程双平面解耦**：交互终端走 `Mosh + tmux` 或 `SSH`；远端目录树、文件编辑、Git 查询与流式预览通过独立 SSH 通道幂等投放同一份静态 `wsl-helper` 实现。断线仅显式提示并保留脏文件，**不启用后台循环重连**。

### 3. 目录树、无损编辑、Git Diff 与隔离预览
- **受控目录监听**：虚拟化文件树 + `NonRecursive` `inotify` 监听（上限 256 个目录，150 ms 去抖），绝不递归扫描 `/mnt/*` 或 `node_modules`。
- **单实例 CodeMirror 6 编辑器**：多标签共享单实例并保留撤销历史、符号链接/硬链接、权限位、BOM 与 CRLF/LF/MIXED 行尾，带保存前写冲突检测。
- **内置 Git 变更侧栏**：支持本地 WSL2 与远程主机的状态列表和统一 / 并排 Diff 视图，所有只读查询附加 `GIT_OPTIONAL_LOCKS=0`，不与终端 Git 命令争锁。
- **安全隔离预览**：仅 Markdown 默认「源码 + 预览」分栏，HTML / SVG / 图片默认纯预览；由本地 `127.0.0.1` Axum 服务提供，叠加随机能力令牌、Host/Origin 校验、CSP 与内核 `openat2(BENEATH | NO_SYMLINKS)` 边界防护；终端内 `Ctrl+左键` 点击本机环回 URL 可直接在内置服务预览打开。

### 4. 只读 AI Agent 用量与行为审计看板
- **行为总览 & 工具参数审计**：只读增量扫描本地会话日志（默认 `$HOME/.claude`，可通过 `LIGHTTY_CLAUDE_DIR` 覆盖），展示 24 小时活动趋势、活跃热力图、模型分布、完整参数检查器及通用安全风险标记（跨 WSL 宿主机调用、敏感路径读写、代理篡改、浏览器自动化等）。
- **多 Agent Token 用量与缓存保活分析**：只读聚合当前用户下 **Codex**、**Antigravity (`agy`)**、**Pi**、**Qoder**、**Kimi Code** 的本地 JSONL 会话，保留各 Agent 原生 Token 口径并统计单模型缓存冷却存活率。
- **自定义对比时区**：支持在「系统本地时区」与用户自选的任意 IANA 时区（内置 9 个全球常用预设 + 自定义输入校验）之间一键切换并跨重启持久化。

## 快速开始

### 方式一：直接运行预编译便携版（推荐）

1. 从 GitHub Releases 下载便携版 `lightty-x86_64-windows-portable.exe`（可对照 `SHA256SUMS.txt` 校验）。
2. 确保本机至少有一个 **正在运行** 的 WSL2 发行版（若所有发行版均处于停止状态，软件会给出列表由你手动点击启动，绝不静默拉起）。
3. 双击运行可执行文件：
   - 首次打开会自动连接运行中的默认 WSL2 发行版并打开原生终端与 `$HOME` 目录树；
   - 点击顶栏空间切换可新建本地目录空间或连接 `~/.ssh/config` 中的远程主机（支持选择 `Mosh + tmux` 或 `SSH`）；
   - 若本地或远端正在运行 `herdr`，右侧目录树会自动跟随焦点 pane 切换，可随时点击顶栏锁图标暂停/恢复跟随。

### 方式二：在 Linux / WSL2 中从源码交叉编译

全部构建步骤（前端打包 + 静态 `musl` 助手 + Windows PE 交叉编译）均在 **WSL2 Linux** 或 **Ubuntu/Debian Linux** 内完成，**无需在 Windows 安装 Visual Studio**。

#### 前置条件
- Rust 1.85+（Edition 2024）与 `rustup`
- Node.js 22+ 与 `pnpm`
- Linux 交叉编译工具：`clang`、`lld`、`llvm`、`musl-tools`、`cargo-xwin`（由脚本自动安装）

#### 构建命令

```bash
# 1. 首次准备交叉编译工具链与 xwin Windows SDK 缓存
bash scripts/setup-toolchain.sh

# 2. 一键构建静态 wsl-helper、前端资源与便携版 Windows 可执行文件
bash scripts/build-windows.sh
```

构建成功后产物输出至 `dist-win/lightty.exe`（默认 `.gitignore` 忽略），脚本会自动校验二进制类型与体积预算（`wsl-helper < 2.5 MiB`，`lightty.exe < 12 MiB`）并打印 SHA-256。

> **WSL2 构建提示**：若源码位于 `/mnt/*`（Windows 挂载盘），脚本默认将 `CARGO_TARGET_DIR` 与 `XWIN_CACHE_DIR` 指向 Linux 原生文件系统（`$HOME/.cache/...`），避免 `9p/drvfs` 文件锁报错与编译性能退化。可通过环境变量自行覆盖。

## 常用快捷键

| 快捷键 | 说明 |
| --- | --- |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | 终端复制 / 粘贴（剪贴板截图自动暂存为 Linux 路径） |
| `Ctrl+-` / `Ctrl++` / `Ctrl+0` / `Ctrl+滚轮` | 缩小 / 放大 / 重置终端字号（独立持久化） |
| `Ctrl+左键` | 终端内环回链接在内置服务预览打开，外网链接在默认浏览器打开 |
| `Shift+Enter` | 终端多行换行（支持 Kitty Keyboard Protocol / `modifyOtherKeys`） |
| `Ctrl+Shift+B` | 显示或收起右侧项目目录树 |
| `Ctrl+S` / `Ctrl+W` | 保存 / 关闭当前编辑标签页 |

## 可选环境变量

| 环境变量 | 默认值 | 说明 |
| --- | --- | --- |
| `LIGHTTY_DEFAULT_ROOT` | `$HOME` | 指定连接后的默认工作区根目录（目录必须存在） |
| `LIGHTTY_USAGE_DIR` | `$HOME/.local/state/lightty/usage` | 用量与审计看板的本地只读增量缓存目录（`0600` 权限） |
| `LIGHTTY_CLAUDE_DIR` | `$HOME/.claude` | 行为与工具审计扫描的会话目录 |
| `LIGHTTY_BROWSER_WRAPPER` | 未设置 | 可选：指定期望的浏览器包装器路径；设置后若脚本绕过会标为高危 |
| `HERDR_CONFIG_PATH` | `$HOME/.config/herdr/config.toml` | 可选：自定义 `herdr` 配置文件路径以定位 `herdr.sock` |

## 测试与验证

```bash
pnpm install --frozen-lockfile
pnpm exec tsc --noEmit
pnpm test
cargo test --locked -p protocol -p wsl-helper
cargo test --locked --manifest-path src-tauri/Cargo.toml
RUSTFLAGS="-D warnings" cargo xwin check --locked --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-msvc

# Windows 宿主机真机冒烟检查（自动选择运行中的默认/唯一非系统发行版，不唤醒已停止发行版）
/mnt/c/Windows/System32/cmd.exe /c "<Windows路径>\dist-win\lightty.exe --smoke-test" </dev/null
# 或显式指定运行中的目标发行版
/mnt/c/Windows/System32/cmd.exe /c "<Windows路径>\dist-win\lightty.exe --smoke-test=Ubuntu-22.04" </dev/null
```

## 技术栈与架构文档

- **前端**：React 19 · TypeScript · Vite · `@xterm/xterm` · CodeMirror 6
- **宿主机与助手**：Rust (Edition 2024) · Tauri 2 · Axum · 静态 `musl` Linux 助手（`openpty` / `inotify` / `openat2`）
- 详细二进制协议（`WSLGW01`）、五层预览安全模型、远程双平面与模块划分请参见 [ARCHITECTURE.md](ARCHITECTURE.md)。

## 许可证

本项目采用 **MIT + NO CLAUDE License (MITNC-1.0)**（`SPDX-License-Identifier: LicenseRef-MITNC-1.0`），完整条款见 [LICENSE](LICENSE)。
