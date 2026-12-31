#!/usr/bin/env bash
# Build a single Mac client slice with both matching Rust tools embedded.
set -euo pipefail
cd "$(dirname "$0")/.."
arch=${1:?aarch64 or x86_64}
case "$arch" in aarch64|x86_64) ;; *) exit 2 ;; esac
triple="$arch-apple-darwin"
export CARGO_TARGET_DIR="$PWD/target/mac-desktop"
export MACOSX_DEPLOYMENT_TARGET=11.0
export OHP_MCP_DIR="$CARGO_TARGET_DIR/$triple/bundle"
mkdir -p "$OHP_MCP_DIR"
CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_STRIP=symbols \
  cargo build --locked --release --bins --target "$triple"
for tool in open-hardware open-hardware-local; do
  exe="$CARGO_TARGET_DIR/$triple/release/$tool"
  codesign --force --sign - "$exe"
  codesign --verify "$exe"
  gzip -9 -cn "$exe" >"$OHP_MCP_DIR/$tool.gz"
done
cd desktop
cargo build --locked --release --features bundled-mcp --target "$triple"
exe="$CARGO_TARGET_DIR/$triple/release/scientex-ohp"
codesign --force --sign - "$exe"
codesign --verify "$exe"
wc -c "$exe"
if [[ "$(rustc -vV | awk '/^host:/ {print $2}')" = "$triple" ]]; then
  cargo test --locked --release --features bundled-mcp --target "$triple"
fi
