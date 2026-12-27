#!/usr/bin/env bash
# Offline fixture verifies the installer with the actual built CLI, no real downloads or user HOME.
set -euo pipefail
[[ $# == 2 ]]
installer=$(realpath "$1")
binary=$(realpath "$2")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/bin" "$work/home" "$work/assets"
case "$(uname -s):$(uname -m)" in
 Linux:x86_64) platform=linux-x86_64 ;;
 Darwin:arm64) platform=macos-arm64 ;;
 Darwin:x86_64) platform=macos-x86_64 ;;
 *) exit 1 ;;
esac
version=$("$binary" --version | awk '{print $2}')
asset="modelcache-lens-cli-$version-$platform"
cp "$binary" "$work/assets/$asset"
(cd "$work/assets"; if command -v sha256sum >/dev/null; then sha256sum "$asset"; else shasum -a 256 "$asset"; fi) >"$work/assets/SHA256SUMS"
cat >"$work/bin/curl" <<'MOCK'
#!/bin/sh
set -eu
while [ "$#" -gt 0 ]; do
  case "$1" in
    https://github.com/hzjanuary/modelcache-lens/releases/download/*) name=${1##*/};;
    -o) shift; out=$1;;
  esac
  shift
done
cp "$FIXTURES/$name" "$out"
MOCK
chmod +x "$work/bin/curl"
export PATH="$work/bin:$PATH" HOME="$work/home" FIXTURES="$work/assets"
sh "$installer"
test "$("$HOME/.local/bin/modelcache-lens" --version)" = "modelcache-lens $version"
"$HOME/.local/bin/modelcache-lens" demo --json >/dev/null
if sh "$installer"; then echo 'Installer overwrote existing binary' >&2; exit 1; fi
rm "$HOME/.local/bin/modelcache-lens"
printf x >>"$FIXTURES/$asset"
if sh "$installer"; then echo 'Installer accepted changed payload' >&2; exit 1; fi
test ! -e "$HOME/.local/bin/modelcache-lens"
