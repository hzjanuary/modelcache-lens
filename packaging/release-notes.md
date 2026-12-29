## ModelCache Lens 0.6.0

### Interactive CLI cleanup for standalone GGUF

The existing GPUI desktop cleanup workflow is now available in the lightweight terminal binary. `modelcache-lens cleanup` defaults to a read-only preview of an explicitly selected standalone non-sharded GGUF. Add `--interactive` to review and confirm a same-filesystem quarantine move. The CLI refuses non-terminal mutation sessions, imported receipts, automatic selections and unattended confirmation.

- Explicitly confirm the move, then choose keep, restore without overwrite, or review permanent removal of the exact quarantined object.
- Permanent removal independently verifies the file, waits through a cancellable five-second countdown and requires a fresh typed confirmation. No deletion on expiry alone.
- Same core root, identity, symlink/reparse, hardlink, SHA-256 and bounded GGUF metadata checks as desktop. No provider-managed caches or sharded GGUF. Quarantine does not free disk space; the human-readable receipt stays in the recovery folder.

All scanning, offline comparison and interactive TUI inventory remain read-only. The desktop preview and cleanup GIFs are included in README. Install desktop packages or the checksum-verified CLI script from GitHub Releases. Packages remain unsigned/ad-hoc and are not notarized.

See README for precise CLI options, safety limitations and recovery instructions.
