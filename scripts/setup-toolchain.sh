#!/usr/bin/env bash
set -euo pipefail

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/lightty-target}"
export XWIN_CACHE_DIR="${XWIN_CACHE_DIR:-$HOME/.cache/xwin}"

packages=(clang lld llvm musl-tools)
sources=(-o Dir::Etc::sourcelist=sources.list -o Dir::Etc::sourceparts=- -o APT::Get::List-Cleanup=0)
for package in "${packages[@]}"; do
    if [[ $(dpkg-query -W -f='${db:Status-Status}' "$package" 2>/dev/null) != installed ]]; then
        apt-get update "${sources[@]}"
        DEBIAN_FRONTEND=noninteractive apt-get install "${sources[@]}" -y --no-install-recommends "${packages[@]}"
        break
    fi
done

for tool in clang clang-cl lld-link llvm-lib llvm-rc musl-gcc; do
    if ! command -v "$tool" >/dev/null; then
        for version in 14 15; do
            if binary=$(command -v "$tool-$version"); then
                ln -s "$binary" "/usr/local/bin/$tool"
                break
            fi
        done
        # Jammy's clang picks the MSVC driver by argv[0]; the package does not ship a clang-cl symlink.
        if [[ $tool == clang-cl ]] && ! command -v clang-cl >/dev/null; then
            ln -s "$(command -v clang)" /usr/local/bin/clang-cl
        fi
    fi
    command -v "$tool" || { echo "Tool not found: $tool" >&2; exit 1; }
done

rustup target add x86_64-pc-windows-msvc x86_64-unknown-linux-musl

install_xwin_release() (
    tmp=$(mktemp -d) || return 1
    trap 'rm -rf "$tmp"' EXIT
    cd "$tmp" || return 1
    curl -fsSL --retry 2 --max-time 90 -o xwin.tar.gz \
        https://github.com/rust-cross/cargo-xwin/releases/download/v0.25.0/cargo-xwin-v0.25.0.x86_64-unknown-linux-musl.tar.gz &&
    echo '0f09f9df77889309550cf868f38172b3adc103f6509078c1130c145fc3016a85  xwin.tar.gz' | sha256sum -c - &&
    tar -xzf xwin.tar.gz cargo-xwin &&
    install -Dm755 cargo-xwin "$HOME/.cargo/bin/cargo-xwin"
)

if ! command -v cargo-xwin >/dev/null; then
    install_xwin_release || cargo install --locked cargo-xwin --root "$HOME/.cargo"
fi
cargo xwin --version
cargo xwin cache xwin
