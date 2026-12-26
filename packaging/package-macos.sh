#!/usr/bin/env bash
# Build the native, non-notarized macOS disk image. No developer account needed.
# Usage: bash package-macos.sh VERSION BINARY OUTPUT_DIR ARCH [--smoke-test]
# ARCH: arm64 (Apple silicon) or x86_64 (Intel). Smoke test is hosted CI only.
set -euo pipefail
umask 022

die() { printf 'error: %s\n' "$*" >&2; exit 1; }
[[ $# -eq 4 || $# -eq 5 ]] || die "Usage: $0 VERSION BINARY OUTPUT_DIR ARCH [--smoke-test]"
version=$1
binary=$2
out_dir=$3
arch=$4
smoke=${5:-}
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "expected numeric major.minor.patch version"
case "$arch" in arm64|x86_64) ;; *) die "unsupported macOS architecture: $arch" ;; esac
[[ -z "$smoke" || "$smoke" == --smoke-test ]] || die "unknown flag: $smoke"
[[ "$(uname -s)" == Darwin && "$(uname -m)" == "$arch" ]] || die "a native $arch macOS host is required"
[[ -f "$binary" && -x "$binary" ]] || die "binary is not an executable regular file"
[[ -f LICENSE ]] || die "run from the repository root (LICENSE required)"
[[ "$(lipo -archs "$binary")" == "$arch" ]] || die "binary architecture differs from package architecture"
[[ "$("$binary" --version)" == "modelcache-lens $version" ]] || die "binary version differs from package version"

pkg_id=io.github.hzjanuary.modelcache-lens
installed=/usr/local/bin/modelcache-lens
pkg_name="ModelCache Lens.pkg"
mkdir -p "$out_dir"
out_dir="$(cd "$out_dir" && pwd -P)"
dmg="$out_dir/modelcache-lens-$version-macos-$arch.dmg"
[[ ! -e "$dmg" && ! -L "$dmg" ]] || die "output already exists: $dmg"

work_dir="$(mktemp -d "${TMPDIR:-/tmp}/modelcache-lens-macos.XXXXXX")"
work_dir="$(cd "$work_dir" && pwd -P)"
mountpoint="$work_dir/mounted"
mounted=0
cleanup() {
    status=$?
    if [[ "$mounted" == 1 ]]; then
        # Never recursively remove a still-mounted disk image.
        if ! hdiutil detach "$mountpoint" >/dev/null; then
            printf 'error: failed to detach %s\n' "$mountpoint" >&2
            exit 1
        fi
    fi
    rm -rf -- "$work_dir"
    exit "$status"
}
trap cleanup EXIT

payload="$work_dir/payload"
image="$work_dir/image"
mkdir -p "$image" "$payload" "$mountpoint"
install -m 0755 "$binary" "$payload/modelcache-lens"
install -m 0644 LICENSE "$image/LICENSE.txt"
# Exactly one CLI binary, no privileged post-install script or cache access.
pkgbuild --root "$payload" --identifier "$pkg_id" --version "$version" \
    --install-location /usr/local/bin --ownership recommended "$image/$pkg_name"
cat > "$image/Read Me.txt" <<README
ModelCache Lens $version ($arch)

1. Open ModelCache Lens.pkg in this disk image.
2. Follow the macOS Installer prompts. The CLI is installed in /usr/local/bin.
3. Open Terminal and run:
      modelcache-lens --version
      modelcache-lens demo --tui

The installer is not Developer ID signed or notarized. Gatekeeper may block
its opening. Verify the release checksums and source before installing. If your
Mac requires notarized software, build the CLI locally from source instead.

ModelCache Lens inspects explicitly supplied cache directories; installation
does not inspect, delete, or modify model caches. The program is a CLI/TUI,
not a graphical application; it does not create an Applications shortcut.

To uninstall this package (if still using the package-installed binary):
  sudo rm /usr/local/bin/modelcache-lens
  sudo pkgutil --forget $pkg_id

Do not remove that path if it has been replaced by another installation.
README
# The image is compressed, read-only, and contains no other binaries.
hdiutil create -srcfolder "$image" -volname "ModelCache Lens $version" \
    -fs HFS+ -format UDZO "$dmg"
hdiutil verify "$dmg"
hdiutil attach -nobrowse -readonly -mountpoint "$mountpoint" "$dmg"
mounted=1
test -f "$mountpoint/$pkg_name"
test -f "$mountpoint/Read Me.txt"
cmp LICENSE "$mountpoint/LICENSE.txt"
# Reject an unexpected payload. Package paths are relative to the install location.
payload_files="$(pkgutil --payload-files "$mountpoint/$pkg_name" | sed -e 's#^\./##' -e '/^\.$/d' -e '/^$/d')"
[[ "$payload_files" == modelcache-lens ]] || die "unexpected package payload: $payload_files"

if [[ "$smoke" == --smoke-test ]]; then
    [[ "${GITHUB_ACTIONS:-}" == true && "${RUNNER_ENVIRONMENT:-}" == github-hosted ]] ||
        die "install smoke test is restricted to disposable GitHub-hosted runners"
    [[ ! -e "$installed" && ! -L "$installed" ]] || die "refusing to replace existing CLI"
    if pkgutil --pkg-info "$pkg_id" >/dev/null 2>&1; then
        die "refusing to replace existing package receipt"
    fi
    sudo -n installer -pkg "$mountpoint/$pkg_name" -target /
    test -x "$installed"
    cmp "$binary" "$installed"
    pkgutil --pkg-info "$pkg_id"
    [[ "$("$installed" --version)" == "modelcache-lens $version" ]] || die "installed version differs"
    "$installed" demo --json > "$work_dir/demo.json"
    python3 - "$work_dir/demo.json" <<'PY'
import json
import sys
with open(sys.argv[1], encoding="utf-8") as src:
    report = json.load(src)
assert report["summary"]["root_count"] == 4
assert report["summary"]["ok_root_count"] == 4
assert report["summary"]["duplicate_group_count"] >= 1
assert report["summary"]["duplicate_detection_performed"] is True
assert report["summary"]["error_count"] == 0
PY
    python3 packaging/smoke-release.py "$installed" "$version"
    # Cleanup only the exact binary and receipt created during this CI test.
    sudo -n rm -- "$installed"
    sudo -n pkgutil --forget "$pkg_id"
    [[ ! -e "$installed" ]] || die "smoke-test binary still exists"
    if pkgutil --pkg-info "$pkg_id" >/dev/null 2>&1; then
        die "smoke-test receipt still exists"
    fi
fi

hdiutil detach "$mountpoint"
mounted=0
printf 'Package verified: %s\n' "$dmg"
