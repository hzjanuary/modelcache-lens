## ModelCache Lens 0.5.0

### New: explicit desktop cleanup for standalone GGUF

The GPUI Kit desktop application now includes a separate **Cleanup** tab alongside the existing read-only inventory, duplicate and reference views.

- Select one standalone, non-sharded GGUF model in an explicitly configured llama.cpp folder. Preview the exact canonical path and logical size before moving anything; Details reveals SHA-256 and the same-filesystem quarantine destination.
- A native popup revalidates and explicitly confirms a no-overwrite move into a unique quarantine folder with a recovery receipt. Restore without overwriting another file, or open a separate deletion popup, verify the file, wait through a cancellable five-second countdown, then explicitly confirm irreversible removal. Countdown expiry never deletes anything.
- Bounded little-endian GGUF v2/v3 metadata, root, identity and link checks reject malformed/unsupported headers, renamed shards, shared or linked files, stale selections and changed objects. This is not a complete tensor decoder or dependency detector.

**Quarantine does not reclaim disk space.** Permanent removal requires a separate action, and logical bytes are not a disk-savings estimate. Stop model-server/download activity before standalone cleanup. The application keeps a recovery receipt after closing; in-app restore/purge controls apply to the current session, and the receipt enables manual recovery afterwards without overwriting an existing model.

The scanner, comparison, CLI and TUI remain read-only. ModelCache Lens does not automatically choose cleanup candidates or delete Ollama layers, Hugging Face snapshots/Xet/shared blobs, LM Studio managed caches, manifests or other provider-owned data. The app and README point to each provider's native model-management tools instead.

### Choose an interface

- Download the native GPUI Kit desktop EXE, DMG, DEB or RPM for your platform.
- Install the lightweight, still read-only CLI/TUI using the checksum-verified curl-based installer in the README. No desktop dependencies or manual CLI package download are needed.

Verify SHA256SUMS for integrity. Desktop packages are unsigned or ad-hoc signed, not notarized. Linux requires compatible graphics drivers and a desktop portal. Neither installer scans or modifies existing model caches.
