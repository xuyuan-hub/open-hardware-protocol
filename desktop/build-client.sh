#!/usr/bin/env bash
# Build the same gateway and desktop together on Linux or Windows (GNU).
set -euo pipefail
cd "$(dirname "$0")/.."
triple="${1:?target required}"
case "$triple" in
  x86_64-unknown-linux-gnu) suffix= ;;
  x86_64-pc-windows-gnu|x86_64-pc-windows-msvc) suffix=.exe ;;
  *) exit 2 ;;
esac
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export OHP_MCP_DIR="$CARGO_TARGET_DIR/$triple/bundle"
mkdir -p "$OHP_MCP_DIR"
CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_STRIP=symbols \
  cargo build --locked --release --bins --target "$triple"
for tool in open-hardware open-hardware-local; do
  gzip -9 -cn "$CARGO_TARGET_DIR/$triple/release/$tool$suffix" > "$OHP_MCP_DIR/$tool.gz"
done
cargo build --locked --manifest-path desktop/Cargo.toml --release --features bundled-mcp --target "$triple"
exe="$CARGO_TARGET_DIR/$triple/release/scientex-ohp$suffix"
test "$(wc -c <"$exe")" -le 16777216
