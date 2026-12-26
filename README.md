<p align="center">
  <img src="src-tauri/icons/icon.png" width="96" height="96" alt="Lightty" />
</p>

<h1 align="center">Lightty</h1>

<p align="center"><strong>An agent workbench never has to be bloated.</strong></p>

<p align="center">
  A lightweight, terminal-first Windows desktop workbench for <strong>WSL2 + <code>herdr</code> + Mosh / SSH</strong>.<br />
  Portable single-file binary (<code>~8.6 MiB</code>) with runtime <strong>EN / 中文</strong> UI switching that keeps your native terminal first-class and adds only the essentials around it.
</p>

---

## Why Lightty

Many desktop agent workbenches keep getting heavier, wrapping your CLI agents into yet another chat UI and orchestration layer. **Lightty** takes the opposite approach:

> **An agent workbench doesn't need to be heavy — keep your native terminal agents directly interactive, and only add the essentials around them: a focus-following file tree, quick editing & preview, Git diffs, a project-level infinite canvas, and a read-only usage dashboard.**

Lightty puts a native Linux terminal front and center, paired with a collapsible right-hand workspace driven by the same embedded static `musl` Linux helper (`~1.6 MiB`) for both local WSL2 and remote SSH/Mosh hosts.

## Support Matrix (Core vs. Optional)

| Component | Role | Details |
| --- | --- | --- |
| **Windows 10/11 + WebView2** | Required | Runs the portable single-file `lightty.exe` with no Visual Studio runtime required |
| **WSL2 (any distro)** | Required | Discovered via Registry (`Lxss`) and running distro list — **never auto-wakes stopped distros** |
| **SSH / Mosh (+ `tmux`)** | Optional | Reads WSL `~/.ssh/config` (never touches private keys); uses **Mosh + tmux** when `mosh` is available, or plain **SSH** otherwise |
| **`herdr`** | Optional | Automatically subscribes to local or remote `$HOME/.config/herdr/herdr.sock` (zero idle polling) so the sidebar follows the focused pane; silently falls back to OSC 7 / manual navigation when absent |
| **`lightty-canvas-mcp`** | Optional | Standalone static `musl` MCP server (`dist-linux/lightty-canvas-mcp`) for project-level `.lightty/canvas.json` graphs and pluggable image/video providers |
| **`plugins/herdr-rail`** | Optional | Standalone Herdr split-pane translation plugin (depends only on `herdr`, not Lightty) with one-click installer (`plugins/herdr-rail/install.sh`) and built-in `polyglot-translate` backend (`curl` + `jq` + `perl`) |
| **Local AI Agent Logs** | Optional | Read-only scanner for `$HOME/.claude` and multi-agent JSONL logs; sing-box egress isolation audit requires the Claude sing-box isolation environment |

## Key Features

### 1. Native Linux `openpty` Terminal (Bypassing ConPTY)
- The embedded static `wsl-helper` allocates native Linux PTYs via `openpty()` and streams frames over a custom binary protocol (`WSLGW01`) with a `256 KiB` credit flow-control window directly into `@xterm/xterm`, keeping UI and file operations responsive even under heavy stdout floods.
- Full **Kitty Keyboard Protocol** & `modifyOtherKeys` support (zero-latency `Esc`, `Shift+Enter`, plus Mosh fallback).
- **Write-only OSC 52** to the Windows clipboard (rejects `?` read queries), OSC 9/99 & BEL taskbar alerts, cell pixel reporting (SGR-Pixels), `?2031h/?996n` light/dark theme sync, independent terminal font zoom, drag-and-drop paths, clipboard screenshot staging, and CJK IME support.

### 2. Local WSL2 & Remote Mosh / SSH Project Spaces
- **Project Spaces**: Each space preserves its own root path, expanded tree state, open tabs, terminals, and inspector state.
- **Decoupled Remote Dual-Plane**: Interactive shells run over `Mosh + tmux` or `SSH`, while remote file trees, editing, Git review, and streaming previews run over an independent SSH channel using the same embedded `wsl-helper`. Disconnects preserve dirty editors and notify explicitly — **no background reconnect loops**.
- **Download from an SSH or Mosh workspace** by right-clicking a file in the tree and choosing **Download to PC…**. For a folder, choose **Download as ZIP…**. Pick a destination in the Windows save dialog. The tree footer shows progress and lets you cancel or reveal the finished file. Lightty uses the existing SSH connection and builds the ZIP locally. Archives include ordinary hidden files and empty folders. The completion message counts skipped symlinks, special files and protected entries such as `.env` and `.ssh`. If a name is unsafe or ambiguous on Windows, the archive fails without replacing your existing file.

### 3. Fast File Tree, Lossless Editing, Git Diff, Infinite Canvas & Isolated Preview
- **Bounded File Watching**: Virtualized tree + `NonRecursive` `inotify` watches (capped at 256 directories, 150 ms debounce) — never recursively scans `/mnt/*` or `node_modules`.
- **Single-Instance CodeMirror 6 Editor**: Preserves symlinks/hardlinks, file permissions, UTF-8 BOM, and CRLF/LF/MIXED line endings with pre-save write-conflict detection.
- **Built-in Git Changes & Diff**: Supports unified and side-by-side diffs for both local WSL2 and remote hosts using `GIT_OPTIONAL_LOCKS=0`.
- **Project Infinite Canvas & Rust MCP**: Per-project `.lightty/canvas.json` node graph (`Prompt`, `Image`, `Video`, `Generator`) with 3-way merge, CAS persistence, `herdr` focus following, model-capability-aware video/image controls (Seedance modes, duration, resolution, ratio, audio, and edge-input validation), one-click Agent MCP exposure (`Claude Code`, `Codex`, `Antigravity`, `Pi`, `Kimi Code`), and direct OpenAI-compatible HTTP APIs via `lightty-canvas-mcp` (`~/.config/lightty/canvas-providers.json`).
- **Isolated Local Preview**: Split view by default for Markdown only; pure preview for HTML, SVG, images, and Range-seekable videos, backed by a loopback `127.0.0.1` Axum server with capability tokens, Host/Origin validation, CSP, and kernel `openat2(BENEATH | NO_SYMLINKS)` containment. `Ctrl+Click` loopback URLs in the terminal to open them directly in the built-in service preview.

### 4. Read-Only AI Agent Usage & Claude Environment Behavior Audit Dashboard
- **Activity Overview & Tool Parameter Audit**: Incrementally scans local Claude sessions (default `$HOME/.claude`, overridable via config/env) with 24-hour activity trends, contribution heatmap, model breakdown, full parameter inspector, and generic risk flags (cross-WSL host interop, sensitive paths, proxy tampering, browser automation).
- **sing-box Isolation Egress Audit**: Dedicated egress audit view for domain categorization, proxy compliance verification, escape alerts, and `±2 min` tool-call traffic correlation. Depends on the **Claude sing-box isolation environment** (contact `1779596108` for environment setup); without it, local `$HOME/.claude` overview and tool audit still work normally.
- **Multi-Agent Token Usage & Cache Survival**: Aggregates local JSONL sessions for **Codex**, **Antigravity (`agy`)**, **Pi**, **Qoder**, and **Kimi Code**, preserving each agent's native token accounting and measuring per-model cache cooldown survival.
- **Bilingual UI & Custom Comparison Timezone**: Switch `EN / 中文` live in the toolbar and toggle between your local timezone and any custom IANA timezone.

### 5. Standalone Herdr Translation Sidebar (`plugins/herdr-rail`)
- Depends **only on `herdr`** (never coupled to Lightty at runtime). Once installed into `~/.local/share/herdr-rail/`, `~/.config/herdr/config.toml`, and `~/.config/polyglot-llm/.env` (`0600`), it works both inside Lightty and when launching `herdr` directly in any terminal without Lightty.
- **One-click setup inside Lightty**: Click **Settings / 设置** in the top toolbar to manage Herdr & the translation sidebar (`Alt+E` / `prefix+E`), Canvas image & video API credentials (OpenAI-compatible; default base URL `https://api.finecat.life` — self-registration is currently closed, contact **`1779596108`** to enable FineCat site access, or point it to any OpenAI-compatible endpoint), Agent MCP exposure checkboxes, and optional Claude & workbench overrides in one place — deploying `herdr-rail` offline into standard `~/.local/share/herdr-rail` directories and saving secrets locally with `0600` permissions.
- **Or install directly from any Linux/WSL2 terminal**:
  ```bash
  curl -fsSL https://raw.githubusercontent.com/LiuChen19960902/lightty/main/plugins/herdr-rail/install.sh | bash
  ```
  (Or `bash plugins/herdr-rail/install.sh` from a local clone — copies to `~/.local/share/herdr-rail` by default; pass `--dev-link` when developing the plugin.)
- Draft Chinese prompts in a split pane and append English translations directly to the focused agent pane without auto-sending, while automatically back-translating English AI replies (`Pi`, `Claude Code`, `Codex`, `Antigravity CLI`) and Claude `AskUserQuestion` cards.
- Ships a built-in `bin/polyglot-translate` backend defaulting English targets to the LA K–12 teacher persona (customizable via `~/.config/polyglot-llm/persona-en.txt`). See [plugins/herdr-rail/README.md](plugins/herdr-rail/README.md).

## Quick Start

### Option 1: Run the Portable Release Binary (Recommended)

1. Download `lightty-x86_64-windows-portable.exe` (and optionally `lightty-canvas-mcp-x86_64-linux-musl`) from GitHub Releases and verify with `SHA256SUMS.txt`.
2. Ensure at least one WSL2 distro is **running** (if all distros are stopped, Lightty lists them so you can start one explicitly — it never wakes distros silently).
3. Launch `lightty.exe`.

### Option 2: Cross-Compile from Source on Linux / WSL2

Everything — frontend bundle, static `musl` helpers (`wsl-helper` and `lightty-canvas-mcp`), and Windows PE executable — compiles directly inside **WSL2 Linux** or **Ubuntu/Debian Linux** without Visual Studio on Windows.

```bash
# 1. One-time toolchain setup & xwin Windows SDK cache
bash scripts/setup-toolchain.sh

# 2. Build static musl helpers, frontend bundle, and portable Windows executable
bash scripts/build-windows.sh
```

Build outputs (gitignored):
- `dist-win/lightty.exe` (`< 12 MiB`)
- `dist-linux/lightty-canvas-mcp` (`< 2.5 MiB`)

> **WSL2 Note**: When building inside `/mnt/*`, the scripts default `CARGO_TARGET_DIR` and `XWIN_CACHE_DIR` to native Linux ext4 (`$HOME/.cache/...`) to avoid `9p/drvfs` locking and performance hazards.

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy / paste in terminal (stages clipboard screenshots as Linux paths) |
| `Ctrl+-` / `Ctrl++` / `Ctrl+0` / `Ctrl+Wheel` | Zoom out / zoom in / reset terminal font size (persisted) |
| `Ctrl+Click` | Open loopback URLs in built-in service preview; external URLs in default browser |
| `Shift+Enter` | Insert newline in terminal (Kitty Keyboard Protocol / `modifyOtherKeys`) |
| `Ctrl+Shift+B` | Toggle right-hand project file tree |
| `Ctrl+S` / `Ctrl+W` | Save / close active editor tab |

## Optional Configuration & Environment Variables

Because `wsl-helper` launches via `wsl.exe --exec` (non-login shell), persistent per-machine settings can be placed in `$HOME/.config/lightty/config.json` (`0600`), with explicit `LIGHTTY_*` environment variables taking precedence:

```json
{
  "defaultRoot": "/path/to/workspace",
  "claudeDir": "/path/to/.claude",
  "singboxLog": "/path/to/sing-box.log",
  "singboxExpectedTag": "your-isolated-tag",
  "browserWrapper": "/path/to/browser-wrapper",
  "monthlyFixedCostUsd": 20.0,
  "canvasDefaultProvider": "mcp:your-image-server"
}
```

| Variable | Default | Description |
| --- | --- | --- |
| `LIGHTTY_CONFIG_PATH` | `$HOME/.config/lightty/config.json` | Optional path to local JSON settings file |
| `LIGHTTY_DEFAULT_ROOT` | `$HOME` | Default workspace root returned on connect (directory must exist) |
| `LIGHTTY_USAGE_DIR` | `$HOME/.local/state/lightty/usage` | Local read-only incremental cache directory (`0600` permissions) |
| `LIGHTTY_CLAUDE_DIR` | `$HOME/.claude` | Session directory scanned by the behavior & tool audit view |
| `LIGHTTY_SINGBOX_LOG` | unset | Optional sing-box log path enabling live isolation egress audit |
| `LIGHTTY_SINGBOX_EXPECTED_TAG` | unset | Optional expected outbound proxy tag for compliance checks |
| `LIGHTTY_BROWSER_WRAPPER` | unset | Optional expected browser wrapper path; flags bypasses when set |
| `LIGHTTY_CANVAS_PROVIDERS_CONFIG` | `$HOME/.config/lightty/canvas-providers.json` | Pluggable MCP & direct FineCat/OpenAI image/video providers for `lightty-canvas-mcp` |
| `LIGHTTY_CANVAS_DEFAULT_PROVIDER` | unset | Default image generator provider (`api:finecat-image` or `mcp:<name>`) |
| `LIGHTTY_CANVAS_DEFAULT_VIDEO_PROVIDER` | unset | Default video generator provider (`api:finecat-video` or `mcp:<name>`) |
| `HERDR_CONFIG_PATH` | `$HOME/.config/herdr/config.toml` | Optional `herdr` config path used to locate `herdr.sock` |

## Testing & Verification

```bash
pnpm install --frozen-lockfile
pnpm exec tsc --noEmit
pnpm test
cargo test --locked -p protocol -p canvas-mcp -p wsl-helper
cargo test --locked --manifest-path src-tauri/Cargo.toml
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s plugins/herdr-rail/tests -v
RUSTFLAGS="-D warnings" cargo xwin check --locked --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-msvc

# Windows host smoke test (auto-selects running default/sole non-system distro without waking stopped ones)
/mnt/c/Windows/System32/cmd.exe /c "<WindowsPath>\dist-win\lightty.exe --smoke-test" </dev/null
```

## Tech Stack & Architecture

- **Frontend**: React 19 · TypeScript · Vite · `@xterm/xterm` · CodeMirror 6 · `@xyflow/react`
- **Host & Helpers**: Rust (Edition 2024) · Tauri 2 · Axum · static `musl` Linux helpers (`openpty` / `inotify` / `openat2`)
- See [ARCHITECTURE.md](ARCHITECTURE.md) for the `WSLGW01` wire protocol, preview containment model, remote dual-plane design, and module layout.

## License

Licensed under the **MIT + NO CLAUDE License (MITNC-1.0)** (`SPDX-License-Identifier: LicenseRef-MITNC-1.0`). See [LICENSE](LICENSE) for full terms.
