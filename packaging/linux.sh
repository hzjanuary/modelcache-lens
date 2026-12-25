#!/usr/bin/env bash
# Build installable Debian and RPM packages from a native Linux release binary.
set -euo pipefail
if [[ $# != 3 ]]; then
  echo 'Usage: linux.sh VERSION BINARY OUTPUT_DIR' >&2
  exit 2
fi
version=$1
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'Invalid package version' >&2; exit 2; }
binary=$(realpath "$2")
out=$(realpath -m "$3")
[[ "$(uname -m)" == x86_64 && -f "$binary" && -x "$binary" ]] || { echo 'Expected native Linux x86_64 executable' >&2; exit 2; }
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
# Record the actual glibc symbol floor. Build on Ubuntu 22.04 for compatibility.
glibc=$(objdump -T "$binary" | grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' | sed 's/^GLIBC_//' | sort -V | tail -n 1)
[[ "$glibc" =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]]
deb="$work/deb"
install -d "$deb/DEBIAN" "$deb/usr/bin" "$deb/usr/share/doc/modelcache-lens"
install -m 755 "$binary" "$deb/usr/bin/modelcache-lens"
install -m 644 "$repo/LICENSE" "$deb/usr/share/doc/modelcache-lens/copyright"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: modelcache-lens
Version: $version
Architecture: amd64
Maintainer: ModelCache Lens contributors
Section: utils
Priority: optional
Depends: libc6 (>= $glibc), libgcc-s1
Homepage: https://github.com/hzjanuary/modelcache-lens
Description: Read-only local AI model cache inspector
 Inspect explicitly supplied cache roots using a CLI or terminal dashboard.
CONTROL
dpkg-deb --root-owner-group --build "$deb" "$out/modelcache-lens_${version}_amd64.deb"
dpkg-deb --info "$out/modelcache-lens_${version}_amd64.deb"
dpkg-deb --contents "$out/modelcache-lens_${version}_amd64.deb"

# Use a private RPM build tree; no root installation or scripts in the package.
top="$work/rpm"
mkdir -p "$top"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}
install -m 755 "$binary" "$top/SOURCES/modelcache-lens"
install -m 644 "$repo/LICENSE" "$top/SOURCES/LICENSE"
cat > "$top/SPECS/modelcache-lens.spec" <<'SPEC'
%global debug_package %{nil}
Name:           modelcache-lens
Version:        %{mcl_version}
Release:        1
Summary:        Read-only local AI model cache inspector
License:        MIT
URL:            https://github.com/hzjanuary/modelcache-lens
Source0:        modelcache-lens
Source1:        LICENSE
BuildArch:      x86_64

%description
Inspect explicitly supplied cache roots using a CLI or terminal dashboard.

%prep
%build
%install
install -D -m 0755 %{SOURCE0} %{buildroot}%{_bindir}/modelcache-lens
install -D -m 0644 %{SOURCE1} %{buildroot}%{_licensedir}/modelcache-lens/LICENSE

%files
%{_bindir}/modelcache-lens
%license %{_licensedir}/modelcache-lens/LICENSE
SPEC
rpmbuild -bb --define "_topdir $top" --define "mcl_version $version" "$top/SPECS/modelcache-lens.spec"
rpm_path="$top/RPMS/x86_64/modelcache-lens-$version-1.x86_64.rpm"
install -m 644 "$rpm_path" "$out/modelcache-lens-$version-1.x86_64.rpm"
rpm -qip "$out/modelcache-lens-$version-1.x86_64.rpm"
rpm -qlp "$out/modelcache-lens-$version-1.x86_64.rpm"
