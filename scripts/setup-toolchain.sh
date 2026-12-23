#!/usr/bin/env bash
set -euo pipefail

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/lightty-target}"
export XWIN_CACHE_DIR="${XWIN_CACHE_DIR:-$HOME/.cache/xwin}"

SUDO=""
if [[ "${EUID:-$(id -u)}" -ne 0 ]] && command -v sudo >/dev/null 2>&1; then
    SUDO="sudo"
fi

packages=(clang lld llvm musl-tools)
for package in "${packages[@]}"; do
    if [[ $(dpkg-query -W -f='${db:Status-Status}' "$package" 2>/dev/null || true) != installed ]]; then
        $SUDO apt-get update
        $SUDO env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "${packages[@]}"
        break
    fi
done

for tool in clang clang-cl lld-link llvm-lib llvm-rc musl-gcc; do
    if ! command -v "$tool" >/dev/null; then
        for version in 18 17 16 15 14; do
            if binary=$(command -v "$tool-$version" 2>/dev/null); then
                $SUDO ln -sf "$binary" "/usr/local/bin/$tool"
                break
            fi
        done
        # 部分 Debian/Ubuntu 版本的 clang 根据调用名选择 MSVC 驱动，未默认提供 clang-cl 软链。
        if [[ $tool == clang-cl ]] && ! command -v clang-cl >/dev/null; then
            $SUDO ln -sf "$(command -v clang)" /usr/local/bin/clang-cl
        fi
    fi
    command -v "$tool" || { echo "找不到 $tool" >&2; exit 1; }
done

rustup target add x86_64-pc-windows-msvc x86_64-unknown-linux-musl

CARGO_BIN_DIR="${CARGO_HOME:-$HOME/.cargo}/bin"
install_xwin_release() (
    tmp=$(mktemp -d) || return 1
    trap 'rm -rf "$tmp"' EXIT
    cd "$tmp" || return 1
    curl -fsSL --retry 2 --max-time 90 -o xwin.tar.gz \
        https://github.com/rust-cross/cargo-xwin/releases/download/v0.25.0/cargo-xwin-v0.25.0.x86_64-unknown-linux-musl.tar.gz &&
    echo '0f09f9df77889309550cf868f38172b3adc103f6509078c1130c145fc3016a85  xwin.tar.gz' | sha256sum -c - &&
    tar -xzf xwin.tar.gz cargo-xwin &&
    install -Dm755 cargo-xwin "$CARGO_BIN_DIR/cargo-xwin"
)

if ! command -v cargo-xwin >/dev/null; then
    install_xwin_release || cargo install --locked cargo-xwin --root "${CARGO_HOME:-$HOME/.cargo}"
fi
cargo xwin --version
cargo xwin cache xwin
