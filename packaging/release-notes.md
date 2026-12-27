## ModelCache Lens 0.4.0

ModelCache Lens now offers an optional **native Rust desktop application** alongside the lightweight CLI and Ratatui TUI. Choose providers and explicit cache folders using native dialogs, run metadata-only or exact SHA-256 scans without blocking the window, and explore root allocation, searchable largest files, duplicate groups, references and issues. Switch between dark and light themes. Save a new JSON report outside selected cache folders or compare two saved reports offline.

All three interfaces share the same read-only scanning engine and report schema. Unavailable allocation and unchecked duplicate detection are not zero; duplicated known-object upper bounds are not reclaimable disk space. No models are deleted, modified or downloaded. Reports contain local filesystem paths.

### Choose an interface

- **Windows x86-64:** the desktop EXE is portable; double-click it. The original MSI installs only CLI/TUI.
- **macOS Apple Silicon / Intel:** choose the matching desktop DMG and drag ModelCache Lens.app into Applications; the separate CLI DMG still installs the terminal command.
- **Debian/Ubuntu x86-64:** the desktop DEB installs a graphical launcher, while the regular DEB installs CLI/TUI.
- **Fedora x86-64:** the desktop RPM installs the same graphical launcher, while the regular RPM installs CLI/TUI.

A GUI session with compatible OpenGL and a working folder chooser is required. On Linux use an XDG desktop portal backend or Zenity. The desktop app is not Developer ID notarized, and the Windows EXE/MSI are unsigned; follow operating system security policies and build locally if installation is blocked. Verify SHA256SUMS for integrity, not publisher identity.

Run the synthetic demo without any model downloads. The release workflow requires all native builds and package smoke tests, including the installed CLI report comparison and Linux GUI event loop.
