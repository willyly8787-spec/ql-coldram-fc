#!/usr/bin/env bash
# 在 Linux 上交叉編譯 Windows x64 執行檔。
# 需要：rustup、gcc-mingw-w64-x86-64（Ubuntu：apt install gcc-mingw-w64-x86-64）
set -euo pipefail
cd "$(dirname "$0")/.."

target=x86_64-pc-windows-gnu
rustup target add "$target" >/dev/null

# 去除路徑與時間戳記，讓相同原始碼與工具鏈產生相同的檔案
sysroot=$(rustc --print sysroot)
export RUSTFLAGS="--remap-path-prefix=$PWD=/src --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$sysroot=/rust -C link-arg=-Wl,--no-insert-timestamp"

cargo build --release --locked --target "$target" -p ql-coldram
mkdir -p dist
cp "${CARGO_TARGET_DIR:-target}/$target/release/ql-coldram.exe" dist/
(cd dist && sha256sum ql-coldram.exe | tee SHA256SUMS.txt)
