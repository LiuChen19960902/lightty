# Lightty Architecture

This document describes Lightty's system architecture, the `WSLGW01` binary framing protocol, security boundaries, and core subsystems.

## 1. System Overview

Lightty consists of four Rust crates and a React + TypeScript frontend:

```text
+-------------------------------------------------------------------+
| Windows Desktop (Tauri 2 + WebView2, dist-win/lightty.exe)        |
|  - React 19 + CodeMirror 6 + @xterm/xterm + @xyflow/react (src/)  |
|  - Lxss distro discovery (never wakes stopped distros)            |
|  - Loopback 127.0.0.1 Axum preview (Range) & usage server         |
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
|  - Isolated usage, behavior audit & optional sing-box workers     |
+-------------------------------------------------------------------+
```

### Repository Layout

- `crates/protocol/`: Shared domain types, validated `GuestPosixPath`, SSH/Mosh target validation, and `WSLGW01` framing codec.
- `crates/wsl-helper/`: Statically linked `x86_64-unknown-linux-musl` helper process handling Linux file I/O, PTYs, Git, `inotify`, `herdr`, unified local settings (`settings.rs` + `local_config.rs`, never echoing API keys over IPC), and read-only usage/audit collection (`usage_audit.rs`, `usage_singbox.rs`, `usage_root.rs`).
- `crates/canvas-mcp/`: Standalone static `musl` stdio MCP server & CLI (`lightty-canvas-mcp`) managing project `.lightty/canvas.json` graphs with flock-protected atomic writes, pluggable MCP servers, and direct FineCat/OpenAI image (`/v1/images/generations` & multipart `/v1/images/edits`) and async video (`/v1/videos` + `/content`) APIs.
- `plugins/herdr-rail/`: Standalone Herdr translation sidebar plugin (`finecat.rail`, depends only on `herdr` rather than Lightty) with a one-click `install.sh` and bundled `polyglot-translate` backend (`curl` + `jq` + `perl`). Its 3 runtime files (~123 KiB) are also compile-time embedded in `wsl-helper` so Lightty's unified **Settings** dialog can deploy them offline into standard `~/.local/share/herdr-rail` directories while keeping runtime execution completely decoupled from Lightty.
- `src-tauri/`: Windows desktop host handling non-waking WSL discovery, idempotent helper deployment, multiplexed helper RPC, local `127.0.0.1` Range preview & usage dashboard server, Win32 clipboard/launch bridges, and `--smoke-test`.
- `src-tauri/usage-web/`: Compile-time embedded (`include_bytes!`) bilingual (`EN / ZH`) Usage & Audit Dashboard assets with zero external runtime dependencies.
- `src/`: Terminal-first React workbench (native terminal, collapsible file/Git sidebar, single-instance CodeMirror 6 editor, infinite Canvas, Markdown/HTML/SVG/image/video/service previews).

## 2. Binary Streaming Protocol (`WSLGW01`)

### Handshake & Frame Header

Both sides exchange the 8-byte handshake magic `WSLGW01\n`. Subsequent frames use a 12-byte little-endian header followed by payload bytes:

```text
+---------+---------+----------+------------+------------+-------------+
| kind:u8 | flags:u8| rsv:u16  | req_id:u32 | length:u32 | payload     |
+---------+---------+----------+------------+------------+-------------+
```

- `kind = 1` (`Request`): Host-to-helper JSON request (up to `256 KiB`).
- `kind = 2` (`Response`): Helper-to-host JSON response (`flags = 1` marks `HelperError`; `flags = 2` marks chunked attachment payload).
- `kind = 3` (`Chunk`): Streaming binary chunks (up to `64 KiB` each) for preview streams and raw PTY output.
- `kind = 4` (`Event`): Helper-initiated events (filesystem changes, PTY exit/CWD updates, `herdr` focus switches).

### PTY Credit Flow Control

Each PTY tracks a `256 KiB` byte send window on the helper side:
1. The helper reads from the PTY master, sends `Chunk` frames, and decrements credit.
2. The frontend consumes output and returns credit via `PtyAck { pty_id, bytes }`.
3. Under heavy stdout floods, the helper pauses master reads instead of saturating WebView2 IPC or starving concurrent file/Git RPCs.

## 3. Security Boundaries & Invariants

1. **Never auto-wake stopped WSL distros**:
   - Discovery reads `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss` and runs `wsl.exe --list --running --quiet` only.
   - Stopped distros boot exclusively on explicit user action (`allow_boot: true`).
2. **No UNC data-plane I/O**:
   - `wsl-helper` is compiled as static `musl` and embedded inside `lightty.exe`, launched exclusively via `C:\Windows\System32\wsl.exe -d <distro> --exec`.
3. **Five-layer preview containment (`src-tauri/src/preview_server.rs` + `crates/wsl-helper/src/preview_guard.rs`)**:
   - Loopback-only `127.0.0.1:0` listener.
   - High-entropy random per-session capability tokens, revoked immediately on close.
   - Strict `Host` / `Origin` and `Referer` validation.
   - Isolated CSP and `X-Content-Type-Options: nosniff` headers with bounded HTTP `Range` slicing for media.
   - Kernel `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)` enforcement inside the helper.
4. **Clipboard & staged screenshot boundaries**:
   - Terminal OSC 52 is **write-only** (rejects `?`) via Win32 clipboard APIs.
   - `StageTempFile` accepts only whitelisted image formats (`<= 16 MiB`) inside `0700` `/tmp/lightty-<uid>/clipboard` (`0600` files).
5. **Bounded `inotify` & lock-free Git**:
   - Strictly `NonRecursive` watches on expanded directories and open tab parents (max 256 directories, 150 ms debounce).
   - Helper Git operations always set `GIT_OPTIONAL_LOCKS=0`.
6. **Decoupled remote SSH/Mosh dual-plane**:
   - Interactive terminals (`mosh -- <host> sh -c <script>` or `ssh -t`) stay independent from the helper file/Git channel.
   - Never reads SSH private keys; never runs background SSH reconnect loops.
7. **Minimal Tauri command ACL**:
   - All custom commands are declared in `src-tauri/src/lib.rs` and `src-tauri/build.rs` (`allow-gateway`), tested to ensure only the `main` window has access.

## 4. Read-Only Usage & Audit Dashboard

Static assets in `src-tauri/usage-web/` are served from the loopback Axum server behind a per-session token and backed by two isolated worker threads inside `wsl-helper`:

- **Behavior Audit Worker (`usage_audit.rs` + `usage_risk.rs` + `usage_singbox.rs`)**: Incrementally scans `$HOME/.claude` (or configured `claudeDir`) for session activity, model breakdown, estimated API cost, and generic tool risk flags. The standalone `usage_singbox.rs` module activates only when a sing-box log is configured via `LIGHTTY_SINGBOX_LOG` or `~/.config/lightty/config.json`; otherwise the dashboard presents a contact/dependency panel while keeping local `~/.claude` auditing fully functional.
- **Multi-Agent Token Worker (`usage_root.rs`)**: Incrementally scans local JSONL sessions for Codex, Antigravity (`agy`), Pi, Qoder, and Kimi Code to compute native token totals and same-session per-model cache cooldown survival.
- Both stores are strictly read-only on source logs, perform zero network calls, and persist incremental indexes with `0600` permissions in `$HOME/.local/state/lightty/usage` (or `LIGHTTY_USAGE_DIR`).
