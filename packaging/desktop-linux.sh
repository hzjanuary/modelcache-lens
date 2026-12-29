#!/usr/bin/env bash
# Native Linux desktop packages, independent from the CLI/TUI package.
set -euo pipefail
[[ $# == 3 && "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'Usage: desktop-linux.sh VERSION BINARY OUTPUT_DIR' >&2; exit 2; }
version=$1
binary=$(realpath "$2")
out=$(realpath -m "$3")
[[ "$(uname -m)" == x86_64 && -x "$binary" && -f "$binary" ]]
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
glibc=$(objdump -T "$binary" | grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' | sed 's/^GLIBC_//' | sort -V | tail -n 1)
[[ "$glibc" =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]]
deb="$work/deb"
install -D -m 755 "$binary" "$deb/usr/bin/modelcache-lens-gui"
install -D -m 644 "$repo/packaging/desktop/modelcache-lens.desktop" "$deb/usr/share/applications/modelcache-lens.desktop"
install -D -m 644 "$repo/packaging/desktop/modelcache-lens.svg" "$deb/usr/share/icons/hicolor/scalable/apps/modelcache-lens.svg"
install -D -m 644 "$repo/LICENSE" "$deb/usr/share/doc/modelcache-lens-desktop/copyright"
mkdir -p "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: modelcache-lens-desktop
Version: $version
Architecture: amd64
Maintainer: ModelCache Lens contributors
Section: utils
Priority: optional
Depends: libc6 (>= $glibc), libgcc-s1, libgl1, libegl1, libx11-6, libx11-xcb1, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libfontconfig1, libvulkan1
Recommends: xdg-desktop-portal, mesa-vulkan-drivers
Homepage: https://github.com/hzjanuary/modelcache-lens
Description: Local AI model cache desktop inspector with opt-in cleanup
 Native Rust graphical application with explicit folder selection.
CONTROL
dpkg-deb --root-owner-group --build "$deb" "$out/modelcache-lens-desktop_${version}_amd64.deb"
dpkg-deb --contents "$out/modelcache-lens-desktop_${version}_amd64.deb"
top="$work/rpm"
mkdir -p "$top"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}
install -m 755 "$binary" "$top/SOURCES/modelcache-lens-gui"
install -m 644 "$repo/LICENSE" "$top/SOURCES/LICENSE"
install -m 644 "$repo/packaging/desktop/modelcache-lens.desktop" "$top/SOURCES/modelcache-lens.desktop"
install -m 644 "$repo/packaging/desktop/modelcache-lens.svg" "$top/SOURCES/modelcache-lens.svg"
cat > "$top/SPECS/desktop.spec" <<'SPEC'
%global debug_package %{nil}
Name: modelcache-lens-desktop
Version: %{mcl_version}
Release: 1
Summary: Local AI model cache desktop inspector with opt-in cleanup
License: MIT
URL: https://github.com/hzjanuary/modelcache-lens
Source0: modelcache-lens-gui
Source1: LICENSE
Source2: modelcache-lens.desktop
Source3: modelcache-lens.svg
BuildArch: x86_64
Requires: libGL.so.1()(64bit), libEGL.so.1()(64bit), libX11.so.6()(64bit), libX11-xcb.so.1()(64bit), libxcb.so.1()(64bit), libxkbcommon.so.0()(64bit), libxkbcommon-x11.so.0()(64bit), libwayland-client.so.0()(64bit), libfontconfig.so.1()(64bit), libvulkan.so.1()(64bit)
Recommends: xdg-desktop-portal, mesa-vulkan-drivers
%description
Native Rust graphical application with explicit folder selection.
%prep
%build
%install
install -D -m 755 %{SOURCE0} %{buildroot}%{_bindir}/modelcache-lens-gui
install -D -m 644 %{SOURCE1} %{buildroot}%{_licensedir}/modelcache-lens-desktop/LICENSE
install -D -m 644 %{SOURCE2} %{buildroot}%{_datadir}/applications/modelcache-lens.desktop
install -D -m 644 %{SOURCE3} %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/modelcache-lens.svg
%files
%{_bindir}/modelcache-lens-gui
%{_datadir}/applications/modelcache-lens.desktop
%{_datadir}/icons/hicolor/scalable/apps/modelcache-lens.svg
%license %{_licensedir}/modelcache-lens-desktop/LICENSE
SPEC
rpmbuild -bb --define "_topdir $top" --define "mcl_version $version" "$top/SPECS/desktop.spec"
install -m 644 "$top/RPMS/x86_64/modelcache-lens-desktop-$version-1.x86_64.rpm" "$out/modelcache-lens-desktop-$version-1.x86_64.rpm"
rpm -qlp "$out/modelcache-lens-desktop-$version-1.x86_64.rpm"
