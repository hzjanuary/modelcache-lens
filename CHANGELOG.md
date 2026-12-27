# Changelog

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
