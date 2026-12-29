# Changelog

## 0.6.0

- Add opt-in terminal-only cleanup for one explicitly selected standalone GGUF, sharing the desktop safety engine. Read-only preview by default; separately typed quarantine, restore and permanent-delete confirmation, cancellable five-second countdown, no unattended mode and no receipt import.
- Keep both native desktop GIFs and document CLI cleanup, release installation and recovery semantics. Scanning, compare and TUI remain read-only.

## 0.5.0

- Add a separate opt-in desktop cleanup preview for one explicitly chosen standalone non-sharded GGUF file, with SHA-256, identity, root and link checks. Reject malformed or unsupported bounded GGUF headers/metadata and shard metadata even in renamed files.
- Quarantine via a deliberate native confirmation popup and same-volume no-replace rename, with a recovery receipt. Restore without overwrite or independently confirm irreversible purge of the exact quarantined file after read-only verification and a cancellable five-second countdown. Compact file cards keep technical metadata in Details. Quarantine itself does not reclaim disk space.
- Keep all scanning, comparison and CLI/TUI operations read-only; exclude provider-managed caches and shared objects.

## 0.4.0

- Add optional native Rust desktop application using GPUI Kit with explicit folder picker, background quick/full scans, themed overview, largest-file search, duplicates, reference and issue views.
- Share the existing read-only scanner, JSON schema, comparison and accounting logic with CLI/TUI; no automatic scan or deletion.
- Export new JSON reports outside selected roots, copy JSON, and compare two explicitly selected reports offline.
- Stage separate Linux desktop DEB/RPM, macOS desktop DMG applications and a portable Windows EXE and install the standalone CLI/TUI binary through checksum-verified curl-based scripts.
- Validate the desktop feature in native CI and smoke-test installed Linux GUI rendering with synthetic data.

## 0.3.0

- Compare two saved scan JSON reports offline; show signed recorded metric changes only for comparable roots, measurement semantics and duplicate detection modes.
- Measure supported ordinary Windows files using handle-based FileStandardInfo and representable FileIdInfo identities; count hardlinks without double-counting known file objects. Sparse/compressed files, unrepresentable IDs and unsupported queries remain unknown.
- Verify report comparison using installed binaries on all supported package targets, including Windows hardlink identity and allocation.
- Preserve scan schema v1. Comparisons across different accounting notes withhold allocation and duplicate-group differences. No cache paths are opened by comparison, and no disk savings or deletion safety is inferred.

## 0.2.0

- First installable release with quick inventory, largest files, TUI Files view, strict exit status and Hugging Face shared Xet layout detection.
- Windows identity and allocation were unavailable in this version.
