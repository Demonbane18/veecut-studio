#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then
  echo "Usage: $0 <veecut release binary> <output directory>" >&2
  exit 2
fi

root=$(cd -- "$(dirname -- "$0")/.." && pwd)
binary=$1
out=$2
archive=veecut-macos-arm64.zip

if [[ $(lipo -archs "$binary") != arm64 ]]; then
  echo "Expected an arm64 veecut binary: $binary" >&2
  exit 1
fi
version=$("$binary" --version)
version=${version#veecut }
version=${version%%[-+ ]*}

staging=$(mktemp -d "${TMPDIR:-/tmp}/veecut-package.XXXXXXXX")
trap 'rm -rf -- "$staging"' EXIT
payload="$staging/payload"
app="$payload/VeeCut Studio.app"
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources"
cp -X "$binary" "$payload/veecut"
cp -X "$binary" "$contents/MacOS/veecut"
cp -X "$root/scripts/VeeCut.icns" "$contents/Resources/"
cp -X "$root/LICENSE" "$payload/"
python3 "$root/scripts/third-party-notices.py" "$payload/THIRD_PARTY_NOTICES"

cat > "$contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key>
  <string>studio</string>
  <key>CFBundleIconFile</key>
  <string>VeeCut.icns</string>
  <key>CFBundleIdentifier</key>
  <string>dev.demonbane.veecut-studio</string>
  <key>CFBundleName</key>
  <string>VeeCut Studio</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$version</string>
  <key>CFBundleVersion</key>
  <string>$version</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>VeeCut records your voice-overs and saves them on this Mac.</string>
</dict>
</plist>
EOF

# Finder supplies neither the Studio subcommand nor a workspace.
cat > "$contents/MacOS/studio" <<'LAUNCHER'
#!/bin/sh
set -eu
veecut=${0%/*}/veecut
workspace="$HOME/Movies/VeeCut"
if [ ! -f "$workspace/.veecut/workspace.toml" ]; then
  "$veecut" init "$workspace"
fi
exec "$veecut" --workspace "$workspace" studio
LAUNCHER
chmod 755 "$contents/MacOS/studio"

cat > "$payload/INSTALL.txt" <<'INSTALL'
VeeCut Studio for Apple Silicon (macOS arm64)

1. Unzip the download and move VeeCut Studio.app to Applications.
2. Open the app. Your projects go in ~/Movies/VeeCut.
3. If the start screen says that FFmpeg is missing, press Get it.
   If you use Homebrew, "brew install ffmpeg" works too.

The app is ad-hoc signed and not notarized. If macOS blocks it, try
right-clicking it and choosing Open where available. On newer macOS,
open System Settings > Privacy & Security and choose Open Anyway.

If you trust this download, you can also clear quarantine in Terminal.
Before moving the app, run this from the extracted folder:
  xattr -dr com.apple.quarantine "VeeCut Studio.app" veecut

For the CLI, run ./veecut --help or put veecut on your PATH.
Rust is not needed to run either download.
INSTALL

codesign --force --sign - "$payload/veecut"
codesign --force --sign - "$contents/MacOS/veecut"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
ditto -c -k --sequesterRsrc "$payload" "$staging/$archive"
mkdir -p "$out"
mv -- "$staging/$archive" "$out/$archive"
(cd -- "$out" && shasum -a 256 "$archive" > "$archive.sha256")
printf '%s\n' "$out/$archive" "$out/$archive.sha256"
