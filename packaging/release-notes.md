## ModelCache Lens 0.3.0

This minor release brings two new features to the installable CLI/TUI:

- **Offline report comparison:** compare two saved JSON reports using `modelcache-lens compare before.json after.json`, optionally with `--json`. Comparable explicit roots expose signed changes in recorded file counts, logical bytes and supported allocation/duplicate metrics. Incompatible roots or measurement semantics are identified instead of being treated as zero.
- **Windows accounting:** supported ordinary files use handle-based allocated byte measurements and representable volume/file IDs. Hardlinks share known identity; distinct copies stay distinct. Sparse/compressed files, unrepresentable IDs and unsupported queries remain unknown.

The scan schema stays at v1. When comparing older reports with new accounting notes, allocation and duplicate-group deltas are withheld. No physical-space savings or safe deletions are promised.

### Install

Choose the asset matching your operating system and CPU architecture. Installers install the command-line executable, not models. They do not scan your home directory or alter model caches.

- Debian/Ubuntu (x86-64): `sudo apt install ./filename.deb`.
- Fedora (x86-64): `sudo dnf install ./filename.rpm`. Other distributions require compatible runtime libraries.
- macOS (Apple Silicon or Intel): open the matching disk image and run the included installer package.
- Windows (x86-64): run the MSI installer, then open a new terminal.

After installation, run `modelcache-lens --version`, `modelcache-lens compare --help`, and `modelcache-lens demo --tui`. The demo uses temporary synthetic fixtures and does not download models.

The installers are not vendor-signed or notarized. Windows and macOS may present security warnings. Do not disable OS protections; build from source if installation is blocked. SHA-256 checksums verify integrity, not publisher identity.

Publication requires all package build and install smoke jobs to succeed, including the installed-binary report comparison and Windows hardlink checks.
