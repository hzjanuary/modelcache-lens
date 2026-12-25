## ModelCache Lens 0.2.0

The first installable release of the read-only CLI/TUI for Ollama, Hugging Face, LM Studio and llama.cpp model caches.

- Exact duplicate detection remains the default; quick mode reports metadata and cache references without hashing model weights.
- Largest-file listing, a size-sorted Files dashboard tab, and strict exit status for automation.
- Hugging Face shared Xet payload detection and snapshot reference tracking.

### Install

Choose the asset matching your operating system and CPU architecture. The installers only install the command-line executable; the tool never deletes or modifies model caches or automatically scans your home directory.

- Debian/Ubuntu (x86-64): install the .deb with sudo apt install ./filename.deb.
- Fedora (x86-64): install the .rpm with sudo dnf install ./filename.rpm. Other distributions require compatible runtime libraries.
- macOS: open the matching disk image and run the included installer package.
- Windows (x86-64): run the MSI installer, then open a new terminal.

After installation, run modelcache-lens --version and modelcache-lens demo --tui. The demo uses temporary synthetic fixtures and does not download models.

The release packages are not vendor-signed or notarized. Windows and macOS may present platform security warnings. Do not disable operating-system protections. If installation is blocked, use the source build instructions instead. SHA-256 checksums are provided for integrity verification; checksums are not signatures.

All packages were built and smoke-tested on the relevant native GitHub-hosted runners or the supported Linux container. No physical-space savings are promised; Windows physical allocation and file identity remain unknown.
