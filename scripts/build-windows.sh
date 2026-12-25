#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

# Keep Cargo / xwin caches on native Linux ext4 (avoids 9p/drvfs locking and performance issues on /mnt/*); all paths are overridable.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/lightty-target}"
export XWIN_CACHE_DIR="${XWIN_CACHE_DIR:-$HOME/.cache/xwin}"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="${CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS:--C relocation-model=static}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-$(nproc 2>/dev/null || echo 4)}"
export WSL_HELPER_BIN="$CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release/wsl-helper"

check_binary() {
    local path="$1" limit="$2" kind="$3" bytes
    file "$path"
    file -b "$path" | grep -Fq "$kind" || { echo "Unexpected binary format: $path" >&2; exit 1; }
    bytes=$(stat -c %s "$path")
    echo "$path  ${bytes} B"
    (( bytes < limit )) || { echo "Binary exceeds size budget $limit: $path" >&2; exit 1; }
    sha256sum "$path"
}

# Workspace release profile already enables strip; keep outputs aligned with Cargo cache.
cargo build --locked -p wsl-helper -p canvas-mcp --release --target x86_64-unknown-linux-musl
check_binary "$WSL_HELPER_BIN" 2621440 "statically linked"
"$WSL_HELPER_BIN" --self-check
CANVAS_MCP_BIN="$CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release/lightty-canvas-mcp"
check_binary "$CANVAS_MCP_BIN" 2621440 "statically linked"
"$CANVAS_MCP_BIN" --self-check
mkdir -p dist-linux
install -m 755 "$CANVAS_MCP_BIN" dist-linux/lightty-canvas-mcp

if [[ ! -x node_modules/.bin/tauri ]]; then
    pnpm install --frozen-lockfile
fi
pnpm exec tsc --noEmit
# Tauri's beforeBuildCommand runs `pnpm build` and embeds the frontend bundle.
pnpm tauri build --runner cargo-xwin --target x86_64-pc-windows-msvc --no-bundle
exe="$CARGO_TARGET_DIR/x86_64-pc-windows-msvc/release/lightty.exe"
check_binary "$exe" 12582912 "PE32+ executable (GUI) x86-64, for MS Windows"
mkdir -p dist-win
install -m 755 "$exe" dist-win/lightty.exe
cmp "$exe" dist-win/lightty.exe
sha256sum dist-win/lightty.exe
