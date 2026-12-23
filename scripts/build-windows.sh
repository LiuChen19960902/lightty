#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

# 将 Cargo / xwin 缓存放在 Linux 原生文件系统（避免 /mnt/* 的 9p/drvfs 锁与性能问题），均支持外部覆盖。
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/lightty-target}"
export XWIN_CACHE_DIR="${XWIN_CACHE_DIR:-$HOME/.cache/xwin}"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="${CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS:--C relocation-model=static}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-$(nproc 2>/dev/null || echo 4)}"
export WSL_HELPER_BIN="$CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release/wsl-helper"

check_binary() {
    local path="$1" limit="$2" kind="$3" bytes
    file "$path"
    file -b "$path" | grep -Fq "$kind" || { echo "文件类型不符 $path" >&2; exit 1; }
    bytes=$(stat -c %s "$path")
    echo "$path  ${bytes} B"
    (( bytes < limit )) || { echo "文件超过体积预算 $limit" >&2; exit 1; }
    sha256sum "$path"
}

# 工作区 release 配置已启用 strip，保持产物与 Cargo 缓存一致。
cargo build --locked -p wsl-helper --release --target x86_64-unknown-linux-musl
check_binary "$WSL_HELPER_BIN" 2621440 "statically linked"
"$WSL_HELPER_BIN" --self-check

if [[ ! -x node_modules/.bin/tauri ]]; then
    pnpm install --frozen-lockfile
fi
pnpm exec tsc --noEmit
# Tauri 的 beforeBuildCommand 负责执行 pnpm build 并嵌入前端。
pnpm tauri build --runner cargo-xwin --target x86_64-pc-windows-msvc --no-bundle
exe="$CARGO_TARGET_DIR/x86_64-pc-windows-msvc/release/lightty.exe"
check_binary "$exe" 12582912 "PE32+ executable (GUI) x86-64, for MS Windows"
mkdir -p dist-win
install -m 755 "$exe" dist-win/lightty.exe
cmp "$exe" dist-win/lightty.exe
sha256sum dist-win/lightty.exe
