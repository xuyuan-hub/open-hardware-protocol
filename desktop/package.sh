#!/usr/bin/env bash
# Package previously compiled --release targets. No interpreter on the user's PC.
set -euo pipefail
cd "$(dirname "$0")"
version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml)
out=$(realpath "${1:?downloads directory required}")
target=$(realpath "${CARGO_TARGET_DIR:-target}")
temp=$(mktemp -d)
trap 'rm -rf -- "$temp"' EXIT
umask 022
export SOURCE_DATE_EPOCH=1798675200
app="$temp/Scientex OHP.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources"
install -m 644 ../LICENSE "$app/Resources/LICENSE-OHP"
if [[ -n "${OHP_MAC_ZIP:-}" ]]; then
  # The Mac runner has already built and tested this exact universal application.
  install -m644 "$OHP_MAC_ZIP" "$temp/Scientex-OHP-macOS.zip"
  unzip -p "$OHP_MAC_ZIP" 'Scientex OHP.app/Contents/MacOS/scientex-ohp' > "$app/MacOS/scientex-ohp"
  unzip -p "$OHP_MAC_ZIP" 'Scientex OHP.app/Contents/Info.plist' | grep -F "<key>CFBundleVersion</key><string>$version</string>" >/dev/null
else
rustc --edition 2024 mac-fat.rs -o "$temp/universal"
"$temp/universal" "$target/x86_64-apple-darwin/release/scientex-ohp" \
    "$target/aarch64-apple-darwin/release/scientex-ohp" "$app/MacOS/scientex-ohp"
chmod 755 "$app/MacOS/scientex-ohp"
cat > "$app/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Scientex OHP</string>
<key>CFBundleDisplayName</key><string>Scientex OHP</string>
<key>CFBundleIdentifier</key><string>cn.scientex.ohp</string>
<key>CFBundleExecutable</key><string>scientex-ohp</string>
<key>CFBundleVersion</key><string>$version</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>NSLocalNetworkUsageDescription</key><string>允许所选平台的网页连接本机 OHP。</string>
</dict></plist>
EOF
# Use the CI signing identity when available on a macOS packaging host.
if [[ -n "${MAC_SIGN_IDENTITY:-}" ]]; then
  codesign --force --timestamp --options runtime -s "$MAC_SIGN_IDENTITY" "$temp/Scientex OHP.app"
elif [[ "$(uname -s)" = Darwin ]]; then
  # The final Info.plist and LICENSE need to be sealed with the universal executable.
  codesign --force --sign - "$temp/Scientex OHP.app"
fi
(cd "$temp"; zip -q -r -X Scientex-OHP-macOS.zip 'Scientex OHP.app')
fi
# 1.2.x launchers enforce this limit before verifying and staging an update.
[[ $(wc -c < "$app/MacOS/scientex-ohp") -le 16777216 ]] || { echo "Mac update exceeds 16 MiB" >&2; exit 1; }
LC_ALL=C grep -aF 'managedGateway' "$app/MacOS/scientex-ohp" >/dev/null || { echo "Mac gateway missing" >&2; exit 1; }
if [[ "${2:-}" = --mac-only ]]; then
  install -m644 "$temp/Scientex-OHP-macOS.zip" "$out/"
  exit
fi
makensis -V2 "-DVERSION=$version" "-DOUTPUTDIR=$temp" "-DBINDIR=$target/x86_64-pc-windows-gnu/release" setup.nsi
deb="$temp/deb"
mkdir -p "$deb/DEBIAN" "$deb/usr/bin" "$deb/usr/share/applications" "$deb/usr/share/doc/scientex-ohp"
install -m 755 "$target/x86_64-unknown-linux-gnu/release/scientex-ohp" "$deb/usr/bin/scientex-ohp"
install -m 644 ../LICENSE "$deb/usr/share/doc/scientex-ohp/copyright"
cat > "$deb/DEBIAN/control" <<EOF
Package: scientex-ohp
Version: $version
Section: utils
Priority: optional
Architecture: amd64
Depends: libc6 (>= 2.34), libgcc-s1, curl, cups-client, xdg-utils
Maintainer: Scientex
Description: Scientex OHP desktop connector for local USB hardware
EOF
cat > "$deb/usr/share/applications/scientex-ohp.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Scientex OHP
Comment=Device service, connection and automatic startup settings
Exec=/usr/bin/scientex-ohp
Icon=printer
Terminal=false
Categories=Utility;
EOF
cat > "$deb/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -eu
unit=/etc/systemd/system/ohp-desktop.service
case "$1" in
  remove|purge)
    if [ -f "$unit" ] && [ ! -L "$unit" ] && grep -Fq '/.scientex-hardware/ohp/startup/ohp" --background' "$unit"; then
      systemctl disable ohp-desktop.service
      rm "$unit"
      systemctl daemon-reload
    fi
    ;;
esac
EOF
chmod 755 "$deb/DEBIAN/postrm"
dpkg-deb --root-owner-group --build "$deb" "$temp/scientex-ohp-amd64.deb"
install -m 644 "$temp/Scientex-OHP-Setup-x64.exe" "$temp/Scientex-OHP-macOS.zip" "$temp/scientex-ohp-amd64.deb" "$out/"

# The update channel contains only signed desktop releases. Local builds never
# need the publisher's private key. Never put that key in this repository.
if [[ -n "${OHP_UPDATE_SIGNING_KEY:-}" ]]; then
  key="$OHP_UPDATE_SIGNING_KEY"
  [[ "$(openssl pkey -in "$key" -pubout -outform DER | tail -c 32 | openssl base64 -A)" == "$(cat update-key.b64)" ]] || {
    echo "Update signing key does not match the embedded public key" >&2
    exit 1
  }
  ohp=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' ../crates/ohp-discovery/Cargo.toml)
  [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && "$ohp" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
  mkdir -p "$out/ohp"
  payload() {
    local name="$out/ohp/scientex-ohp-$version-$1.bin"
    install -m644 "$2" "$name"
    openssl dgst -sha256 -r "$name" | cut -d' ' -f1
  }
  win=$(payload windows-x64 "$target/x86_64-pc-windows-gnu/release/scientex-ohp.exe")
  linux=$(payload linux-x64 "$deb/usr/bin/scientex-ohp")
  mac=$(payload macos "$app/MacOS/scientex-ohp")
  printf '{"product":"scientex-ohp","version":"%s","ohp":"%s","files":{"windows-x64":"%s","linux-x64":"%s","macos":"%s"}}' \
    "$version" "$ohp" "$win" "$linux" "$mac" >"$temp/release"
  openssl pkeyutl -sign -rawin -inkey "$key" -in "$temp/release" -out "$temp/signature"
  printf '{"signed":"%s","signature":"%s"}\n' "$(openssl base64 -A -in "$temp/release")" \
    "$(openssl base64 -A -in "$temp/signature")" >"$temp/stable.json"
  install -m644 "$temp/stable.json" "$out/ohp/stable.json"
fi
