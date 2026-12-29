#!/usr/bin/env sh
# Install the lightweight CLI/TUI only, without elevated privileges.
set -eu
version=0.5.0
case "$(uname -s):$(uname -m)" in
  Linux:x86_64) platform=linux-x86_64 ;;
  Darwin:arm64) platform=macos-arm64 ;;
  Darwin:x86_64) platform=macos-x86_64 ;;
  *) echo "Unsupported platform. Build from source instead." >&2; exit 1 ;;
esac
base="https://github.com/hzjanuary/modelcache-lens/releases/download/v$version"
asset="modelcache-lens-cli-$version-$platform"
dest="${HOME:?}/.local/bin"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM
curl --fail --silent --show-error --location --proto '=https' "$base/$asset" -o "$tmp/$asset"
curl --fail --silent --show-error --location --proto '=https' "$base/SHA256SUMS" -o "$tmp/SHA256SUMS"
expected=$(awk -v asset="$asset" '$2 == asset { print $1 }' "$tmp/SHA256SUMS")
case "$expected" in *[!0-9a-f]*|'') echo "Missing or invalid checksum" >&2; exit 1;; esac
[ "${#expected}" -eq 64 ] || { echo "Invalid checksum" >&2; exit 1; }
if command -v sha256sum >/dev/null 2>&1; then actual=$(sha256sum "$tmp/$asset" | awk '{print $1}'); else actual=$(shasum -a 256 "$tmp/$asset" | awk '{print $1}'); fi
[ "$actual" = "$expected" ] || { echo "Checksum mismatch" >&2; exit 1; }
chmod 755 "$tmp/$asset"
[ "$("$tmp/$asset" --version)" = "modelcache-lens $version" ] || { echo "Unexpected CLI version" >&2; exit 1; }
mkdir -p "$dest"
# Do not write through a pre-existing symlink or overwrite another installed command.
if [ -e "$dest/modelcache-lens" ] || [ -L "$dest/modelcache-lens" ]; then
  echo "Already exists: $dest/modelcache-lens. Remove or move it before reinstalling." >&2
  exit 1
fi
install -m 755 "$tmp/$asset" "$dest/modelcache-lens"
printf 'Installed %s\nAdd %s to PATH if needed.\nRun modelcache-lens demo --tui.\nUninstall: rm "%s/modelcache-lens"\n' "$dest/modelcache-lens" "$dest" "$dest"
