## ModelCache Lens 0.4.0

ModelCache Lens now offers an optional **native Rust desktop application built with GPUI Kit** alongside the lightweight CLI and Ratatui TUI. Choose providers and explicit cache folders using native dialogs, run metadata-only or exact SHA-256 scans without blocking the window, and explore root allocation, searchable largest files, duplicate groups, references and issues. Switch between dark and light themes. Save a new JSON report outside selected cache folders or compare two saved reports offline.

All three interfaces share the same read-only scanning engine and report schema. Unavailable allocation and unchecked duplicate detection are not zero; duplicated known-object upper bounds are not reclaimable disk space. No models are deleted, modified or downloaded. Reports contain local filesystem paths.

### Choose an interface

- Download the desktop EXE, DMG, DEB or RPM for your platform.
- Install the standalone CLI/TUI with the curl-based installer in the README. No desktop dependencies or manual CLI package installation are needed.

Verify SHA256SUMS for integrity. The desktop app is unsigned or ad-hoc signed, not notarized. Linux requires compatible graphics drivers and a desktop portal. Neither installer scans or modifies existing model caches.
