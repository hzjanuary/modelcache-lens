# ModelCache Lens

ModelCache Lens is a Rust CLI, Ratatui TUI and native desktop inspector for local AI model caches. Scanning, comparison and TUI remain read-only; desktop and CLI offer a separate opt-in cleanup workflow for one explicitly selected standalone GGUF file.
Inventory inspects explicitly supplied cache directories without scanning home directories, making network calls, collecting telemetry, or modifying cache files. Explicit desktop report exports create a new JSON file outside selected caches.

### Desktop preview

![Native GPUI desktop demo using synthetic fixtures](docs/desktop-demo.gif)

### Cleanup preview

![Native desktop cleanup popup, five-second countdown, cancel permanent deletion and restore using synthetic fixtures](docs/cleanup-demo.gif)

### Terminal preview (CLI/TUI)

![Interactive demo using synthetic fixtures](docs/demo.gif)

## Choose your interface

| Interface | Best for | Launch |
| --- | --- | --- |
| Desktop | Folder selection, visual inventory, duplicate groups and saved comparisons | Open ModelCache Lens, or `modelcache-lens-gui` |
| TUI | Keyboard-driven dashboard in a terminal | `modelcache-lens demo --tui` |
| CLI | Scripting, JSON reports, CI, and explicit interactive GGUF cleanup | `modelcache-lens scan --help` or `modelcache-lens cleanup --help` |

The desktop is a native Rust application built with [GPUI Kit](https://github.com/longbridge/gpui-kit), not a browser or WebView. It uses the same read-only scanner and report schema as the CLI/TUI. The optional `desktop` feature keeps terminal-only builds lightweight.

## Features

- **Explicit roots only**: Scan commands require `--root KIND=PATH` (repeatable) with supported kinds `ollama`, `hf`, `lmstudio`, and `llamacpp`. Never scans `$HOME` or default user paths automatically.
- **Read-only boundary-checked traversal**:
  - Scans regular files inside each canonicalized root.
  - Never walks symlinked directories or reads special files (FIFOs, sockets, devices).
  - Never hashes files via symlinks.
  - Allows Hugging Face `snapshots/<rev>/...` symlink metadata resolution **only** when the canonical target stays within the same canonical root and resolves to a regular file.
- **Honest byte and link accounting**:
  - Reports logical bytes (`len`) on all platforms.
  - Reports allocated file bytes (`blocks * 512` on Unix, handle-based `FileStandardInfo.AllocationSize` for supported ordinary Windows files); unavailable values are `null`.
  - Tracks hardlinks via `(dev, ino)` on Unix and representable volume/file IDs on Windows; unsupported identities remain `unknown`.
- **Exact duplicate detection (streaming SHA-256)**:
  - Hashes only same-size candidate files using streaming 64 KiB reads.
  - Reports an **upper bound on duplicated distinct known-file objects only** (excluding `unknown` identities and not accounting for CoW/reflink block sharing).
  - Scanning never claims reclaimable disk savings and never deletes or modifies files.
- **Desktop dashboard**: Explicit provider/folder selection, responsive background scans, quick/exact modes, light/dark themes, per-root metrics, searchable largest files, duplicate groups, references, issues and offline comparisons. Copy JSON or create a new report outside selected cache directories.
- **Quick inventory**: Inspect metadata and bounded manifests without hashing model files; browse largest files, filter by size, or use strict exit status for automation.
- **Offline report comparison**: Compare two saved JSON scans to inspect recorded size, count and duplicate-group changes without touching cache paths.
- **Cache reference tracking**:
  - Tracks Hugging Face snapshot references through legacy and [shared Xet blob layouts](https://huggingface.co/docs/hub/en/local-cache#shared-blob-store); marker files, reference sidecars, lock files and incomplete downloads are not classified as blob payloads.
  - Parses Ollama manifest JSON files to track `config.digest` and `layers[*].digest` blob references.
  - Never claims unreferenced files are safe to delete.
- **Terminal safety and TUI ergonomics**:
  - Escapes control characters and Unicode bidi overrides in all terminal output.
  - Deterministic sorting across roots, files, duplicates, references, and errors.
  - Interactive Ratatui dashboard with row selection, detail view, automatic non-TTY fallback, and terminal restoration on exit or panic.

## Install a release

### Desktop app

Download the appropriate desktop package from [GitHub Releases](https://github.com/hzjanuary/modelcache-lens/releases). Desktop was introduced in v0.4.0; the separate opt-in desktop Cleanup tab arrived in v0.5.0. Interactive CLI cleanup requires v0.6.0 or a build from this source.

| Platform | Desktop download |
| --- | --- |
| Debian / Ubuntu, x86-64 | `modelcache-lens-desktop_*.deb` |
| Fedora, x86-64 | `modelcache-lens-desktop-*.rpm` |
| macOS Apple Silicon / Intel | Desktop `.dmg` (drag the app into Applications) |
| Windows x86-64 | Desktop `.exe` (portable) |

Linux requires a graphical session, compatible Vulkan graphics drivers and a working XDG desktop portal. Software Vulkan may also work. Install the DEB/RPM using your package manager. Desktop packages are unsigned or ad-hoc signed, not notarized; use your platform's security policy. Each release includes SHA-256 checksums for integrity.

### CLI / TUI

Install only the terminal binary (no desktop dependencies, no sudo). Review the installer before running it. The script fetches the platform binary and validates its SHA-256 checksum and version.

Linux / macOS:

```sh
curl -fsSL https://github.com/hzjanuary/modelcache-lens/releases/latest/download/install.sh -o install-modelcache-lens.sh
sh install-modelcache-lens.sh
```

Windows PowerShell:

```powershell
curl.exe -fsSL https://github.com/hzjanuary/modelcache-lens/releases/latest/download/install.ps1 -o install-modelcache-lens.ps1
.\install-modelcache-lens.ps1
```

The latest release installer selects its own pinned version and checks its hash. CLI cleanup requires v0.6.0; if the latest published release is older, build from source. If needed, add the printed install directory to your user PATH. Run `modelcache-lens --version` and `modelcache-lens demo --tui`. Remove the installed binary to uninstall. No cache files are touched during installation.

## Install from source

Install a stable Rust toolchain, then clone the repository and run:

```bash
cargo install --locked --path .
modelcache-lens demo --tui
```

For the optional native desktop build:

```bash
cargo install --locked --path . --features desktop --bin modelcache-lens-gui
modelcache-lens-gui
# Optional, synthetic data only:
modelcache-lens-gui --demo
```

No model downloads or GPU compute are required for the demo. A graphical session and compatible graphics drivers are required for the GUI. On Linux, install libxcb, libxkbcommon, libxkbcommon-x11 and fontconfig development packages before building.

### Desktop workflow

1. Open the app and choose the cache provider and folder. Add more explicit roots as needed.
2. Use **Quick inventory** to inspect metadata, or select **Exact duplicates (SHA-256)** for duplicate detection; large model files can take time.
3. Review root summaries, largest files, duplicate groups, references and issues. The interface distinguishes unmeasured allocation from zero and unchecked duplicates from no duplicates.
4. Save or copy the JSON only when needed. Saved reports include local paths. Report export refuses existing files and destinations within selected cache roots; comparisons read only the two selected report files and do not reopen cache paths.

The desktop does not automatically locate caches, delete models or recommend safe deletions. Try the synthetic demo without choosing any real folder.

### Explicit desktop cleanup (standalone GGUF only)

The **Cleanup** tab is separate from inventory and does not accept imported reports or automatically select duplicate candidates. TUI, scan and compare continue to be read-only.

1. Stop model servers, downloads and other applications accessing the files. Configure a standalone **llama.cpp** directory in **Scan sources**.
2. In **Cleanup**, choose exactly one .gguf file and an existing directory outside all configured cache roots, on the same filesystem.
3. Prepare a read-only preview. Review the exact model name, canonical path and logical size. Open Details to inspect SHA-256 and the quarantine destination. The tool checks regular files, stable identity, hardlink count, symlinks/reparse points, provider layouts and changed metadata/content. A bounded little-endian GGUF v2/v3 header and metadata check rejects malformed, unsupported or oversized headers, duplicate metadata keys, and all conventional split keys even if a shard was renamed. The check accepts at most 128 MiB of header/metadata/descriptors, 65,536 metadata entries, 100,000 tensors, and 2 million array items; nested arrays and unknown type IDs are refused. It checks descriptor boundaries but does not decode or validate all quantized tensor contents or infer model dependencies.
4. Choose Move to quarantine. A native popup revalidates the file and requires an explicit confirmation before the no-overwrite move into a unique recovery directory with a receipt. Cancel or dismiss the popup before confirming to leave the file unchanged. **Quarantine does not free disk space.** It makes the model unavailable to its original path.
5. Restore it without overwriting another file, or review permanent deletion. The popup verifies the exact quarantined file, then displays a five-second countdown; only afterwards does an explicit Delete button appear. Cancel, Escape or dismiss before confirmation to preserve the file. Expiry alone never deletes anything. A committed filesystem operation shows a busy state and cannot be cancelled unsafely. This is irreversible. Actual space freed is filesystem-dependent; logical size is not a reclaimable-space estimate.

The receipt stays beside the quarantined file if the app closes or a move/purge check fails. It records the original path and hash; the current application session can restore or purge. If it ends, manually recover the file using the receipt, without overwriting a replacement. A failed purge can leave a `purge-pending.gguf` file; retain it and inspect the recovery folder.

Cleanup excludes Hugging Face snapshots, Xet/shared blobs, Ollama manifests/layers, LM Studio managed models, sharded GGUF names and linked files. Choosing a different provider label does not make known managed layouts eligible. Use the provider's own model management instead:

- [Ollama CLI](https://docs.ollama.com/cli): use `ollama list` on the intended server, check the exact local name/tag and `OLLAMA_HOST`, then manually run `ollama rm MODEL:TAG` only for that model. Ollama owns shared layers. Never delete hash-named blobs.
- [Hugging Face cache CLI](https://huggingface.co/docs/huggingface_hub/en/guides/manage-cache): use `hf cache ls --cache-dir PATH`, then `hf cache rm model/ORG/NAME --cache-dir PATH --dry-run` for an exact repo ID. Review the provider's preview and, only if intended, rerun without `--dry-run` and use the normal interactive confirmation (no `--yes`). Replace the placeholders with the actual cache path and repo ID. These are local cache commands, not Hub-repository deletion. ModelCache Lens does not run these commands or estimate their effects.
- LM Studio: use its model manager for the selected installed model rather than editing provider directories directly.

Provider-native execution is a separate future milestone, pending dedicated endpoint/identity and safety tests. No orphan or duplicate report establishes deletion safety. Use this feature only for standalone files whose ownership and dependencies you know. It is not an adversarial filesystem security boundary; stop concurrent writers, do not use untrusted/shared network storage or elevated privileges. Rename and identity failures are refused rather than falling back to copying, recursive deletion or guessed metadata.

## Usage

### CLI cleanup (v0.6.0, standalone GGUF only)

The cleanup command uses the same checked single-file engine as desktop. It defaults to a read-only preview; no imported scan report can authorize modification. Use absolute paths, one explicit standalone llama.cpp root, an exact non-sharded GGUF, and an existing same-filesystem quarantine directory outside all configured cache roots.

```bash
# Read-only: verify eligibility, canonical paths, logical bytes and SHA-256.
modelcache-lens cleanup --root llamacpp=/path/to/standalone/models \
  --file /path/to/standalone/models/example.gguf \
  --quarantine-dir /path/to/recovery
# Stop model activity first. Explicitly start a terminal-only cleanup session.
modelcache-lens cleanup --root llamacpp=/path/to/standalone/models \
  --file /path/to/standalone/models/example.gguf \
  --quarantine-dir /path/to/recovery --interactive
```

Use repeatable `--other-root KIND=ABSOLUTE_PATH` for any additional configured cache roots, so the quarantine destination cannot overlap them. Do not use broad or provider-managed roots.

In interactive mode, read the preview, type **QUARANTINE** to move the exact file without overwriting, then choose **R** (restore), **D** (review permanent deletion), or **K** (keep it quarantined). Restore requires typing **RESTORE**. Deletion requires revalidation, a cancellable five-second countdown, then typing **DELETE** at a separate fresh prompt. Escape or Ctrl+C cancels at prompts/countdown. Input during the countdown never authorizes deletion. Non-interactive input/output is refused for mutations; there is no unattended confirmation flag. Once a filesystem action begins, wait for its result.

Quarantine does not free space and is not an automatic deletion recommendation. The recovery receipt stays beside the file. If the process exits while the file is quarantined, recover manually from the receipt without overwriting an existing model; the CLI does not import receipts as deletion authority. The same provider, symlink/reparse, hardlink, GGUF header/metadata, identity and content checks and limitations described in desktop cleanup apply.

### Scan and print a text report

```bash
modelcache-lens scan \
  --root ollama=/path/to/ollama/models \
  --root hf=/path/to/huggingface/hub \
  --root lmstudio=/path/to/lmstudio/models \
  --root llamacpp=/path/to/llamacpp/models
```

### Scan and emit deterministic JSON

```bash
modelcache-lens scan --json \
  --root ollama=/path/to/ollama/models \
  --root hf=/path/to/huggingface/hub
```

### Quick inspection, largest files and automation

```bash
modelcache-lens scan --quick --root hf=/path/to/huggingface/hub
modelcache-lens largest --root ollama=/path/to/ollama/models --limit 10 --min-bytes 1048576
modelcache-lens scan --quick --strict --json --root hf=/path/to/huggingface/hub
```

Quick mode skips model hashing, but still reads bounded Ollama manifests and resolves HF snapshot references. JSON includes `summary.duplicate_detection_performed`; when false, empty groups and zero duplicate counts do **not** demonstrate the absence of duplicates. `largest` ranks file entries by logical bytes (not disk savings); hardlinks may repeat. `--strict` returns a nonzero status if the scan reports errors, after printing the report.

### Compare saved reports (offline)

Save snapshots over time, then compare them without reopening any cache paths:

```bash
modelcache-lens scan --json --root hf=/path/to/huggingface/hub > before.json
# Later, after your usual model/cache activity:
modelcache-lens scan --json --root hf=/path/to/huggingface/hub > after.json
modelcache-lens compare before.json after.json
modelcache-lens compare before.json after.json --json
```

Only the two explicitly named JSON files are read. Root pairs must have the same recorded kind, input path and canonical path, be unambiguous, have status `ok`, and contain no recorded scan errors. Use the same explicit root arguments for each snapshot. Unmatched, missing, error, repeated or incompatible roots are shown separately; they are **not** interpreted as empty directories. Global deltas are withheld unless every root is comparable. Otherwise, unaffected root pairs can still be compared.

The comparison reports signed `after - before` differences for regular file entry counts and logical entry bytes. Allocation differences are shown only when both snapshots report complete identity and allocation data with matching accounting notes. Duplicate-group differences require full duplicate detection in both reports, comparable roots and matching accounting notes; an empty quick report never means duplicates are absent. An accounting-note change between scanner versions (including the introduction of Windows file identity/allocation support) suppresses allocation and duplicate-group differences while preserving comparable entry-count and logical-byte differences. The JSON output uses `null` for unavailable deltas; malformed or unsupported scan JSON returns a nonzero exit status. Incompatible but structurally valid snapshots still produce a diagnostic comparison.

This compares **recorded aggregate measurements**, not content changes, physical disk savings, renames or deletion recommendations. Equal recorded paths do not establish the same machine or filesystem; compare snapshots from a consistent environment and scanner version.

### Launch the interactive Ratatui dashboard

```bash
modelcache-lens tui \
  --root ollama=/path/to/ollama/models \
  --root hf=/path/to/huggingface/hub
```

Use `--quick` to open the dashboard without an exact duplicate scan. If standard input or output is not a TTY, `tui` falls back to printing the plain-text report and exits cleanly.

**Dashboard controls:**
- `Up` / `Down` or `k` / `j`: Move selected row
- `Home` / `End` or `g` / `G`: Jump to first / last row
- `Tab` / `Left` / `Right` or `1`-`5`: Switch between Duplicates, Roots, References, Errors and Files (largest first) tabs
- `q` / `Esc` / `Ctrl+C`: Quit and restore terminal

### Run the synthetic demo (no persistent side effects)

```bash
modelcache-lens demo
modelcache-lens demo --json
modelcache-lens demo --tui
```

The `demo` command builds a temporary synthetic fixture using `tempfile::TempDir`, scans it, and removes the temporary directory automatically before exiting.

## Limitations and Semantics

- **Upper bound != reclaimable space**: Distinct known file IDs on copy-on-write filesystems (APFS, Btrfs, ZFS, ReFS) can share physical extents. Files with `unknown` identity are excluded from the known-object upper bound because they could be hardlinks.
- **Unreferenced != safe to delete**: Reference tracking only inspects the roots explicitly passed on the command line. HF counts observed snapshot targets, not potentially stale shared-store .refs sidecars. Unreferenced blobs may belong to another root, an in-progress download, or a custom tool layout.

- The scanner is intended for a trusted local filesystem at rest, not an adversarial filesystem security boundary. It rechecks paths and file metadata before opening and after hashing, but concurrent rename, mount, or content changes can still make a scan incomplete. Run while model downloads are paused.
- Files with unresolved or unavailable identity are never assumed to represent distinct physical files. Windows queries [FileIdInfo](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_info) and [FileStandardInfo](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_standard_info) on a read-attributes-only handle; the v1 JSON `dev`/`ino` fields hold the volume serial and low 64 bits only when the full file ID has a zero upper half (the documented NTFS layout). IDs requiring 128 bits, zero IDs, and failed queries remain unknown; IDs are not durable across file deletion/recreation or across computers. No 128-bit truncation or legacy index fallback. Directory reparse points are skipped. Windows sparse/compressed files retain unknown allocation; metadata overhead, alternate streams, and extent sharing are not measured. If any file identity or allocation in a root/global count is unavailable, its allocated total is `null`, not a partial sum.
- Explicitly supplied roots should not overlap; repeated entries may appear in per-root reports. Global known-object accounting deduplicates supported file identities within a scan.
- Missing roots and unreadable files appear in the report; totals may be partial. Check errors before interpreting results.

## Development

```bash
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
```

## License

MIT - see [LICENSE](LICENSE).
