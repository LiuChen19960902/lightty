<p align="center">
  <img src="src-tauri/icons/icon.png" width="96" height="96" alt="Lightty" />
</p>

<h1 align="center">Lightty</h1>

<p align="center">
  English · <a href="README.md">简体中文</a>
</p>

<p align="center">
  A lightweight, terminal-first Windows desktop workbench for <strong>WSL2 + <code>herdr</code> + Mosh / SSH</strong>.<br />
  Portable single-file binary (<code>~7.7 MiB</code>) that keeps your native terminal first-class and adds only the essentials around it.
</p>

---

## Why Lightty

Many desktop agent workbenches (like Orca or T3 Code) keep getting heavier, wrapping your CLI agents into yet another chat UI and orchestration layer. **Lightty** takes the opposite approach:

> **An agent workbench doesn't need to be heavy — keep your native terminal agents directly interactive, and only add the essentials around them: a focus-following file tree, quick editing & preview, Git diffs, and a read-only usage dashboard.**

Lightty puts a native Linux terminal front and center, paired with a collapsible right-hand workspace driven by the same embedded static `musl` Linux helper (`~1.5 MiB`) for both local WSL2 and remote SSH/Mosh hosts.

## Support Matrix (Core vs. Optional)

| Component | Role | Details |
| --- | --- | --- |
| **Windows 10/11 + WebView2** | Required | Runs the portable single-file `lightty.exe` with no Visual Studio runtime required |
| **WSL2 (any distro)** | Required | Discovered via Registry (`Lxss`) and running distro list — **never auto-wakes stopped distros** |
| **SSH / Mosh (+ `tmux`)** | Optional | Reads WSL `~/.ssh/config` (never touches private keys); uses **Mosh + tmux** when `mosh` is available, or plain **SSH** otherwise |
| **`herdr`** | Optional | Automatically subscribes to local or remote `$HOME/.config/herdr/herdr.sock` (zero idle polling) so the sidebar follows the focused pane; silently falls back to OSC 7 / manual navigation when absent |
| **Local AI Agent Logs** | Optional | Read-only scanner for local JSONL session logs powering the audit & multi-agent token dashboard; zero impact if unused |

## Key Features

### 1. Native Linux `openpty` Terminal (Bypassing ConPTY)
- The embedded static `wsl-helper` allocates native Linux PTYs via `openpty()` and streams frames over a custom binary protocol (`WSLGW01`) with a `256 KiB` credit flow-control window directly into `@xterm/xterm`, keeping UI and file operations responsive even under heavy stdout floods.
- Full **Kitty Keyboard Protocol** & `modifyOtherKeys` support (zero-latency `Esc`, `Shift+Enter`, plus Mosh fallback).
- **Write-only OSC 52** to the Windows clipboard (rejects `?` read queries), OSC 9/99 & BEL taskbar alerts, cell pixel reporting (SGR-Pixels), `?2031h/?996n` light/dark theme sync, independent terminal font zoom, drag-and-drop paths, clipboard screenshot staging, and CJK IME support.

### 2. Local WSL2 & Remote Mosh / SSH Project Spaces
- **Project Spaces**: Each space preserves its own root path, expanded tree state, open tabs, terminals, and inspector state.
- **Decoupled Remote Dual-Plane**: Interactive shells run over `Mosh + tmux` or `SSH`, while remote file trees, editing, Git review, and streaming previews run over an independent SSH channel using the same embedded `wsl-helper`. Disconnects preserve dirty editors and notify explicitly — **no background reconnect loops**.

### 3. Fast File Tree, Lossless Editing, Git Diff & Isolated Preview
- **Bounded File Watching**: Virtualized tree + `NonRecursive` `inotify` watches (capped at 256 directories, 150 ms debounce) — never recursively scans `/mnt/*` or `node_modules`.
- **Single-Instance CodeMirror 6 Editor**: Preserves symlinks/hardlinks, file permissions, UTF-8 BOM, and CRLF/LF/MIXED line endings with pre-save write-conflict detection.
- **Built-in Git Changes & Diff**: Supports unified and side-by-side diffs for both local WSL2 and remote hosts using `GIT_OPTIONAL_LOCKS=0` so read-only queries never contend with terminal Git commands.
- **Isolated Local Preview**: Split view by default for Markdown only; pure preview for HTML, SVG, and images, backed by a loopback `127.0.0.1` Axum server with random capability tokens, Host/Origin validation, CSP, and kernel `openat2(BENEATH | NO_SYMLINKS)` containment. `Ctrl+Click` loopback URLs in the terminal to open them directly in the built-in service preview.

### 4. Read-Only AI Agent Usage & Behavior Audit Dashboard
- **Activity Overview & Tool Parameter Audit**: Incrementally scans local session logs (default `$HOME/.claude`, overridable via `LIGHTTY_CLAUDE_DIR`) with 24-hour activity trends, contribution heatmap, model breakdown, full parameter inspector, and generic risk flags (cross-WSL host interop, sensitive paths, proxy tampering, browser automation).
- **Multi-Agent Token Usage & Cache Survival**: Aggregates local JSONL sessions for **Codex**, **Antigravity (`agy`)**, **Pi**, **Qoder**, and **Kimi Code**, preserving each agent's native token accounting and measuring per-model cache TTL survival.
- **Configurable Comparison Timezone**: Toggle between your system local timezone and any user-selected IANA timezone (9 built-in global presets + validated custom IANA input), persisted across restarts.

## Quick Start

### Option 1: Run the Portable Release Binary (Recommended)

1. Download `lightty-x86_64-windows-portable.exe` from GitHub Releases (verify with `SHA256SUMS.txt`).
2. Ensure at least one WSL2 distro is **running** (if all distros are stopped, Lightty lists them so you can start one explicitly — it never wakes distros silently).
3. Launch the executable:
   - Connects to the running default WSL2 distro and opens a native terminal alongside the `$HOME` file tree;
   - Use the space switcher in the top bar to open additional local workspaces or connect to remote hosts from `~/.ssh/config` via `Mosh + tmux` or `SSH`;
   - If `herdr` is running locally or remotely, the right-hand tree follows your focused pane automatically (toggle the lock icon anytime).

### Option 2: Cross-Compile from Source on Linux / WSL2

Everything — frontend bundle, static `musl` helper, and Windows PE executable — compiles directly inside **WSL2 Linux** or **Ubuntu/Debian Linux** without Visual Studio on Windows.

#### Prerequisites
- Rust 1.85+ (Edition 2024) & `rustup`
- Node.js 22+ & `pnpm`
- Linux cross-compile tools: `clang`, `lld`, `llvm`, `musl-tools`, `cargo-xwin` (installed by the setup script)

#### Build Commands

```bash
# 1. One-time toolchain setup & xwin Windows SDK cache
bash scripts/setup-toolchain.sh

# 2. Build static wsl-helper, frontend bundle, and portable Windows executable
bash scripts/build-windows.sh
```

The portable executable is written to `dist-win/lightty.exe` (gitignored). The build script verifies binary formats, enforces size budgets (`wsl-helper < 2.5 MiB`, `lightty.exe < 12 MiB`), and prints SHA-256 hashes.

> **WSL2 Note**: When building inside `/mnt/*`, the scripts default `CARGO_TARGET_DIR` and `XWIN_CACHE_DIR` to native Linux ext4 (`$HOME/.cache/...`) to avoid `9p/drvfs` locking and performance issues. Override them via environment variables if desired.

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy / paste in terminal (stages clipboard screenshots as Linux paths) |
| `Ctrl+-` / `Ctrl++` / `Ctrl+0` / `Ctrl+Wheel` | Zoom out / zoom in / reset terminal font size (persisted) |
| `Ctrl+Click` | Open loopback URLs in built-in service preview; external URLs in default browser |
| `Shift+Enter` | Insert newline in terminal (Kitty Keyboard Protocol / `modifyOtherKeys`) |
| `Ctrl+Shift+B` | Toggle right-hand project file tree |
| `Ctrl+S` / `Ctrl+W` | Save / close active editor tab |

## Optional Environment Variables

| Variable | Default | Description |
| --- | --- | --- |
| `LIGHTTY_DEFAULT_ROOT` | `$HOME` | Default workspace root returned on connect (directory must exist) |
| `LIGHTTY_USAGE_DIR` | `$HOME/.local/state/lightty/usage` | Local read-only incremental cache directory (`0600` permissions) |
| `LIGHTTY_CLAUDE_DIR` | `$HOME/.claude` | Session directory scanned by the behavior & tool audit view |
| `LIGHTTY_BROWSER_WRAPPER` | unset | Optional expected browser wrapper path; flags bypasses when set |
| `HERDR_CONFIG_PATH` | `$HOME/.config/herdr/config.toml` | Optional `herdr` config path used to locate `herdr.sock` |

## Testing & Verification

```bash
pnpm install --frozen-lockfile
pnpm exec tsc --noEmit
pnpm test
cargo test --locked -p protocol -p wsl-helper
cargo test --locked --manifest-path src-tauri/Cargo.toml
RUSTFLAGS="-D warnings" cargo xwin check --locked --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-msvc

# Windows host smoke test (auto-selects running default/sole non-system distro without waking stopped ones)
/mnt/c/Windows/System32/cmd.exe /c "<WindowsPath>\dist-win\lightty.exe --smoke-test" </dev/null
# Or target a specific running distro
/mnt/c/Windows/System32/cmd.exe /c "<WindowsPath>\dist-win\lightty.exe --smoke-test=Ubuntu-22.04" </dev/null
```

## Tech Stack & Architecture

- **Frontend**: React 19 · TypeScript · Vite · `@xterm/xterm` · CodeMirror 6
- **Host & Helper**: Rust (Edition 2024) · Tauri 2 · Axum · static `musl` Linux helper (`openpty` / `inotify` / `openat2`)
- See [ARCHITECTURE.md](ARCHITECTURE.md) for the `WSLGW01` wire protocol, preview containment model, remote dual-plane design, and module layout.

## License

Licensed under the **MIT + NO CLAUDE License (MITNC-1.0)** (`SPDX-License-Identifier: LicenseRef-MITNC-1.0`). See [LICENSE](LICENSE) for full terms.
