#!/usr/bin/env bash
# Package the native desktop app, separate from the CLI installer.
set -euo pipefail
[[ $# == 4 && "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'Usage: desktop-macos.sh VERSION BINARY OUTPUT_DIR ARCH' >&2; exit 2; }
version=$1
binary=$2
out=$3
arch=$4
[[ "$arch" == arm64 || "$arch" == x86_64 ]]
[[ "$(uname -s)" == Darwin && "$(uname -m)" == "$arch" && "$(lipo -archs "$binary")" == "$arch" ]]
mkdir -p "$out"
dmg="$out/modelcache-lens-desktop-$version-macos-$arch.dmg"
[[ ! -e "$dmg" ]]
work=$(mktemp -d)
mountpoint="$work/mounted"
mounted=0
cleanup() {
  status=$?
  if [[ $mounted == 1 ]]; then hdiutil detach "$mountpoint" >/dev/null || exit 1; fi
  rm -rf -- "$work"
  exit "$status"
}
trap cleanup EXIT
app="$work/image/ModelCache Lens.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$mountpoint"
install -m 755 "$binary" "$app/Contents/MacOS/modelcache-lens-gui"
install -m 644 LICENSE "$app/Contents/Resources/LICENSE.txt"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>ModelCache Lens</string>
  <key>CFBundleDisplayName</key><string>ModelCache Lens</string>
  <key>CFBundleIdentifier</key><string>io.github.hzjanuary.modelcache-lens.desktop</string>
  <key>CFBundleExecutable</key><string>modelcache-lens-gui</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
"$app/Contents/MacOS/modelcache-lens-gui" --smoke-test
ln -s /Applications "$work/image/Applications"
hdiutil create -srcfolder "$work/image" -volname "ModelCache Lens Desktop $version" -fs HFS+ -format UDZO "$dmg"
hdiutil verify "$dmg"
hdiutil attach -nobrowse -readonly -mountpoint "$mountpoint" "$dmg"
mounted=1
mounted_app="$mountpoint/ModelCache Lens.app"
test -x "$mounted_app/Contents/MacOS/modelcache-lens-gui"
codesign --verify --strict "$mounted_app"
"$mounted_app/Contents/MacOS/modelcache-lens-gui" --smoke-test
hdiutil detach "$mountpoint"
mounted=0
