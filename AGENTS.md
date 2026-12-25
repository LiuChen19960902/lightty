# Lightty

Terminal-first Windows Tauri 2 workbench (`dist-win/lightty.exe`) for local WSL2 and remote SSH/Mosh workspaces, native Linux `openpty` terminals, optional `herdr.sock` directory following, companion Herdr translation sidebar (`plugins/herdr-rail`), CodeMirror 6 editing, Git diff review, project-level infinite Canvas (`crates/canvas-mcp`), isolated `127.0.0.1` previews (with HTTP Range video streaming), bilingual `EN/中` UI, and a read-only local AI agent usage & behavior audit dashboard.

## Non-Obvious Constraints

- **Never auto-wake stopped WSL distros**: Startup, `Lxss` discovery, `wsl.exe --list --running --quiet`, and background checks must never wake a `Stopped` distro; boot only on explicit user action (`allow_boot: true`).
- **Keep Rust/xwin caches on Linux ext4 when in WSL2**: When building from `/mnt/*` under WSL2, keep `CARGO_TARGET_DIR` and `XWIN_CACHE_DIR` on native Linux ext4 (defaults to `$HOME/.cache/...` in `scripts/build-windows.sh`) to avoid `9p/drvfs` locking hazards. Release builds enforce size budgets (`musl` helpers `< 2.5 MiB`, Windows PE `< 12 MiB`).
- **Helper transport & filesystem boundaries**: Launch `wsl-helper` only via `C:\Windows\System32\wsl.exe -d <distro> --exec` (no login shell, no UNC data-plane I/O), keep `inotify` `NonRecursive` (`<= 256` dirs), set `GIT_OPTIONAL_LOCKS=0` on helper Git ops, and confine `StageTempFile` to whitelisted images (`<= 16 MiB`) under `0700`/`0600` `/tmp/lightty-<uid>/clipboard`.
- **Per-machine local config & test isolation**: Keep personal paths, proxy tags, private model lists, and MCP provider names out of tracked source code; load optional local overrides from `~/.config/lightty/config.json` (overridden by `LIGHTTY_*` env vars), `~/.config/lightty/canvas-providers.json`, and `~/.config/polyglot-llm/{.env,persona-en.txt}` (for `plugins/herdr-rail`). Tests spawning `wsl-helper`, reading config, or running `polyglot-translate` / `install.sh` must isolate `HOME`, `HERDR_CONFIG_PATH`, `LIGHTTY_CONFIG_PATH`, or `XDG_CONFIG_HOME` to nonexistent or temp paths.
- **Remote SSH/Mosh & terminal host contract**: Remote PTYs prepend `/usr/local/bin` and use single-separator `mosh -- <host> sh -c <script>` (double `--` breaks `mosh-server`); never read SSH keys, add background SSH reconnect loops, or dial real remotes in tests. Keep `browserAcceleratorKeys: false` (`src-tauri/tauri.conf.json`), OSC 52 **write-only** (reject `?`) via Win32 clipboard (`src-tauri/src/host_bridge.rs`), full Kitty CSI u (`Esc` `\x1b[27u`) + Mosh modified-Enter fallback (`\x1b[13;2u`) in `src/terminal/transport.ts`, terminal-only font zoom (`Ctrl+-/+/0`, `Ctrl+wheel`), `Ctrl+click` URLs, and Markdown-only default split preview.
- **`herdr` protocol**: `herdr` subscribes with dotted types (`workspace.focused`) but pushes underscore names (`workspace_focused`, `tab_focused`, `pane_focused`, `pane_updated`). Keep `windowOptions` cell/win pixel reports and PTY `ws_xpixel`/`ws_ypixel` populated so SGR-Pixels (`?1016h`) never sees `0x0` cells.
- **Windows hygiene, ACL & smoke gate**: Use `CREATE_NO_WINDOW (0x08000000)` and `cwd = SystemRoot` on hidden Windows subprocesses; escape `;` as `\;` for `wt.exe -w 0`; use `CommandExt::raw_arg` for `explorer.exe /select,"<unc>"`. Register every new Tauri command in `src-tauri/src/lib.rs` (`generate_handler!` + `only_main_app_has_gateway_access`) and `src-tauri/build.rs` (`allow-gateway`).

## Index

| Topic | Document |
| --- | --- |
| User guide, shortcuts, config, build & test | [README.md](README.md) |
| Wire protocol (`WSLGW01`), security invariants, subsystem design | [ARCHITECTURE.md](ARCHITECTURE.md) |
| Cross-compilation (`musl` helpers + Vite + Windows PE) | [scripts/build-windows.sh](scripts/build-windows.sh) |
| Linux/WSL2 toolchain setup | [scripts/setup-toolchain.sh](scripts/setup-toolchain.sh) |
| Companion Herdr translation sidebar plugin | [plugins/herdr-rail/README.md](plugins/herdr-rail/README.md) |
| License (`MITNC-1.0`) | [LICENSE](LICENSE) |
