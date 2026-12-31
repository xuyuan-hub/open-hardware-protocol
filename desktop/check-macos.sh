#!/usr/bin/env bash
# Smoke test the actual application in an empty account, without opening devices.
set -euo pipefail
cd "$(dirname "$0")"
unzip -q "$1" -d "$RUNNER_TEMP/mac-app"
exe="$RUNNER_TEMP/mac-app/Scientex OHP.app/Contents/MacOS/scientex-ohp"
export HOME="$RUNNER_TEMP/mac-home" https_proxy=http://127.0.0.1:1
mkdir -p "$HOME"
lipo "$exe" -verify_arch arm64 x86_64
codesign --verify --strict --all-architectures "$RUNNER_TEMP/mac-app/Scientex OHP.app"
"$exe" --version
# An existing launcher runs the verified executable from its per-user cache.
install -m 700 "$exe" "$RUNNER_TEMP/standalone-app"
"$RUNNER_TEMP/standalone-app" --version
"$exe" --background &
pid=$!
trap 'kill "$pid" || true' EXIT
bin="$HOME/.scientex-hardware/ohp/bin"
for _ in {1..40}; do
  kill -0 "$pid"
  [[ -x "$bin/open-hardware" ]] && break
  sleep .25
done
"$bin/open-hardware" --config ../examples/bench.json --check
"$bin/open-hardware-local" --version
printf '%s\n' '{"jsonrpc":"2.0","method":"initialize","id":1,"params":{"protocolVersion":"2025-06-18"}}' |
  "$bin/open-hardware" | jq -e --arg v "$(sed -n 's/^version = "\([^"]*\)"$/\1/p' ../Cargo.toml)" '.result.serverInfo.version == $v'
