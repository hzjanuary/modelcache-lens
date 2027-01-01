# Provider-native cleanup adapters: Ollama and Hugging Face

**Status:** proposal only (2027-01-01). No provider execution is implemented or enabled.
**Baseline:** ModelCache Lens v0.6.0, source `ea5cce185ee8929cce5fcdc869ee9cc33ecafad0`.
**Decision:** add explicit, provider-specific planning first. Do not generalize the standalone GGUF quarantine engine into a provider cache deleter.

## 1. Scope and rationale

Today `scan`, `largest`, `compare`, TUI and desktop inventory are read-only. The scanner visits only caller-supplied roots, detects bounded Ollama manifest references and in-root HF snapshot symlink targets, and reports logical size, optional allocation and duplicate evidence. Its reference graph is incomplete by construction: the report explicitly says unreferenced does not mean safe. See [scanner](../src/scanner.rs), [model](../src/model.rs) and [README](../README.md).

The v0.6.0 [cleanup engine](../src/cleanup.rs) and [CLI confirmation flow](../src/cli_cleanup.rs) deliberately accept only one verified standalone GGUF and reject managed layouts even when labeled as llama.cpp. Keep this boundary unchanged, including symlink/reparse, hardlink, provider-layout, split-file, quarantine, cancellation, and non-overwrite checks. Never use a standalone GGUF plan on a managed cache.

Provider-native actions are not quarantine moves. Providers may change manifests, refs, snapshots and jointly owned data. Their removal is irreversible locally; a later re-download might not be possible (private revisions, custom Ollama model, vanished upstream, offline use). In particular, the existing restore button must never imply a provider-native recovery option.

**In:** Ollama local installed named models; HF explicitly selected Hub cache, model revisions; discovery, capability checks and read-only planning.
**Out initially:** multi-model batch removal, remote hosts/Cloud, datasets/spaces mutation, individual HF file deletion, bulk prune/orphans, Xet chunk/shard cache, incomplete downloads, locks, authentication, inference, download, LM Studio, automatic cleanup recommendations or changes to report/schema v1. No new provider contact from ordinary inventory.

## 2. Adapter boundary and staged UX

Proposed modules: `src/provider_cleanup/mod.rs`, `ollama.rs`, `hf.rs` (separate from `cleanup.rs`). Share a small orchestration API, not filesystem deletion primitives. Suggested Rust interface (illustrative, not present code):

```rust
enum ProviderTarget {
    Ollama { endpoint: LocalEndpoint, exact_name: String },
    HuggingFace { root: RootIdentity, repo_id: String, revision: CommitHash },
}
enum Locality { VerifiedLocal, Unverified, RemoteOrCloud }
enum Availability { InspectionOnly, PlanOnly, Unsupported }
enum SizeEvidence { Unknown, ProviderEstimate(u64), ReportedModelBytes(u64) }
enum Outcome { ConfirmedAbsent, Refused, Cancelled, Failed, UnknownOutcome }

trait ProviderPlanner {
    fn discover(&self, scope: &ExplicitScope) -> Result<Inventory, ProviderError>;
    fn plan(&self, target: &ProviderTarget, live: &Inventory) -> Result<Plan, ProviderError>;
    fn revalidate(&self, plan: &Plan) -> Result<ValidatedPlan, ProviderError>;
}
// Future gated executor is a separate interface that accepts only a
// freshly validated in-memory plan plus one-use interactive confirmation.
```

These schematic types omit detailed errors and representation. They are not a public API promise. An inventory is not an authorization. The immutable plan binds provider and version/capability identity; exact endpoint or canonical path + filesystem identity; target name/repo/revision and full provider identifiers; sorted impacted/preserved ref/owner sets; relevant warnings, activity evidence, size evidence, creation time and a deterministic fingerprint. Unknowns are explicit, not zero. The selection never comes from an imported scan or cached/serialized plan. Imported reports stay isolated and cannot construct a confirmation token. No arbitrary shell argument or file list is accepted by the executor.

Suggested **future** CLI surface (not v0.6 commands):

```text
modelcache-lens provider list ollama --endpoint http://127.0.0.1:11434
modelcache-lens provider plan ollama --endpoint http://127.0.0.1:11434 --model demo:latest
modelcache-lens provider list hf --root /absolute/hub-cache
modelcache-lens provider plan hf --root /absolute/hub-cache --repo model/demo/example --revision <full-commit-hash>
```

The endpoint/path is always explicit; a loopback default may be displayed but never contacted until chosen. No silent fallback to environment defaults. The first implementation returns `PlanOnly` or `InspectionOnly` and performs **zero removal calls**. A human can follow the provider's documented manual workflow independently, outside the app. A later execution milestone, reviewed separately, would reuse the CLI/desktop confirmation barrier: exact scope + impacted refs + irreversible warning, user attests no concurrent activity, cancellable verification, five-second countdown, then explicit fresh typed/action confirmation. Clear buffered keystrokes before showing prompts. Timer expiry alone never acts. Revalidate live immediately before the one provider call; any change invalidates the plan and confirmation. Non-TTY CLI preview only. Desktop uses the same planner/confirmations in a separate Cleanup subsection. No auto-selected rows, no `--yes`, no unattended cleanup, no silent fallback to direct deletion.

After dispatch, show busy state (provider call cannot safely be rolled back). Record a minimal in-memory or explicitly saved receipt with provider, target, endpoint/root, observed IDs, status, timestamps, and before/after inventory; exclude raw credentials, user files, and response bodies. Saving a receipt only to an explicitly selected, new file outside configured caches. Never import a receipt to authorize a retry.

## 3. Ollama adapter

### Read-only contract

The local API exposes [installed model tags](https://docs.ollama.com/api/tags) with name, digest, size and metadata, [loaded models](https://docs.ollama.com/api/ps) with name/digest, and [server version](https://docs.ollama.com/api-reference/get-version). The [delete endpoint](https://docs.ollama.com/api/delete) is named-model based; the equivalent user-facing provider operation is documented in the [Ollama CLI](https://docs.ollama.com/cli). These APIs also have cloud-related behavior; this adapter is local only.

1. Require an explicit literal loopback HTTP endpoint (`127.0.0.1` or `[::1]`, valid port, no userinfo, query, path prefix, redirects, proxy, DNS or auth). Ignore inherited `OLLAMA_HOST` for requests; display a warning if it disagrees. Never send auth headers or contact a hosted/remote endpoint. Do not start/stop or sign into Ollama. Loopback alone does not prove the server or backing model store is local (forwarded ports/containers); label that uncertainty. Remote-backed, proxy-looking, auth-required or unverified servers stay inspection-only.
2. Under a bounded transport (e.g. 2 s connect, 5 s total inventory request, 4 MiB JSON cap; explicit cancellation), capture version, `GET /api/tags` and `GET /api/ps`. Reject malformed/missing critical fields, duplicate/ambiguous name mappings, oversized lists, unexpected responses and unsupported version contracts. Exact identity is a full provider name/tag plus full manifest digest; short strings/prefixes, digest-only selectors, implicit default tag, wildcards and cloud-backed entries are non-executable. Show the provider name exactly, sanitize display separately, and never infer absence from failed requests.
3. Cross-check `ps` by exact name **and digest**; any alias sharing a loaded digest blocks the target. A failed `ps` check is unknown, not idle. Loaded-model list is not a proof that no pulls/creates/copies or external requests are in flight. Require a dedicated quiescent, trusted local server and an operator who has stopped other model use; cannot prove that from `ps` alone.
4. For optional contextual evidence, only audit an explicitly supplied local models root with existing bounded scanner. Legacy single manifests track both config and layer digests; distinct names can point to shared layers. Modern stores can also use manifest lists, nested refs and alternate layouts. Do not use the simple scanner to assert that its graph is complete, link the root to the server by guesswork, or calculate a deletion path. Unexpected/invalid manifests, unknown layout, broken links, unreadable roots, duplicate canonical scopes and unsupported model variants inhibit execution. A local API model size is an attributed model size, not a free-space prediction.

### Future provider-managed action

For a later, specifically approved executor, send **one** `DELETE /api/delete` request with a JSON body containing only `model: <exact validated name/tag>` to the same bound local server. Ollama manages reference lifetimes; its [pinned manifest implementation](https://github.com/ollama/ollama/blob/be38911b99a0b56b94728463d3b5e36dc92f11e8/manifest/manifest.go) computes retained digests and removes unused candidates when possible. It also has digest-reference paths that can remove multiple named references: never substitute a digest selector for a named tag, and block unknown/multi-manifest layouts until exact semantics are tested. The [pinned delete handler](https://github.com/ollama/ollama/blob/be38911b99a0b56b94728463d3b5e36dc92f11e8/server/routes.go) has no supplied expected digest or atomic compare-and-delete contract. Thus even checking digest before deletion leaves a race where a tag can be reassigned. Damaged/unreadable manifests can also make reachability uncertain. If quiescence/identity cannot be established, **do not execute**; the initial release remains plan-only. Never lock or alter provider internals, unlink named manifests or blobs, stop runners or remove orphan data. No automatic pull/restore.

Re-read tags and running state immediately before dispatch; refuse changed version, target digest, size, owner set, loaded state or identity, and recheck after dispatch. A successful HTTP status alone does not establish target absence or unchanged unrelated models. Verify only the named target disappears and preserved names/digests match. Record 404/disappearance *before* dispatch as stale; timeouts, failed postchecks, partial effects and unexpected statuses after dispatch are unknown/failed with refresh required, not success or auto-retry. No promise of bytes saved: model deletion can leave shared content or provider metadata. Report provider inventory delta separately from observed filesystem free-space delta (which may include unrelated activity and is available only on a correctly identified local store).

## 4. Hugging Face adapter

### Read-only contract

Require an explicit absolute **Hub cache** path, not `HF_HOME` generally, not the separate `HF_XET_CACHE` or token/assets directory. Confirm the scope in the UI and bind canonical directory identity; do not follow symlink/reparse directory roots, network/shared/nonlocal mounts or unknown target layouts for execution. Do not automatically follow environment fallback (`HF_HUB_CACHE`, `HF_HOME`, XDG defaults); display these as user hints only.

Hugging Face documents [local cache layout](https://huggingface.co/docs/hub/en/local-cache), [cache management](https://huggingface.co/docs/huggingface_hub/en/guides/manage-cache), and the [structured Python cache APIs](https://huggingface.co/docs/huggingface_hub/en/package_reference/cache). A repository can have `refs/` mapping branch/tag names to immutable commit IDs, `snapshots/<commit>/` entries pointing to repo-local `blobs/`, and newer cross-repo shared storage. A shared Xet payload can be linked through the repo blob to a root-level marked store. Its `.refs` records are not authoritative by themselves; missing/unreadable/contradictory metadata must not justify deletion. Non-symlink cache mode can use ordinary snapshot files. Incomplete downloads, locks and negative-cache markers are not revision payload. The separate Xet chunk/shard cache is out of scope.

1. Prefer a version-gated official `huggingface_hub` helper rather than parsing human CLI summaries or implementing removal with Rust paths. A proposed isolated helper calls `scan_cache_dir(cache_dir=explicit_root)` and reports structured version, typed repo IDs, immutable revision hashes, named refs, bounded relative paths, warnings, and valid scope. As an alternative manual discovery route, use `hf cache ls --cache-dir PATH`; never scrape its human table for execution. Modern provider CLI supports a dry-run for `hf cache rm`, but human text is not an authorization or stable API. No automatic package installation, update, runtime downloads or token discovery. Require a trusted explicitly selected helper executable and tested exact versions; fixed args with no shell, bounded JSON/stdout/stderr/time, scrub credential/proxy env and use offline/telemetry-disabled settings. No Hub request, login or network required for scanning.
2. First version selects a single cached **model** revision using canonical cache root identity + repo type + repo ID + full immutable commit hash. Validate unique match across the entire scan before passing a commit hash to the revision deletion helper, even if provider CLI assumes uniqueness. Branch/tag names are labels only, not mutation targets. Require all relevant refs and selected repo identity visible. Protect named refs by default; initially allow only an explicit detached revision where at least one other revision remains. If the strategy would delete an entire repo (including incomplete or unknown content), any named ref, an unrelated snapshot or unsupported paths, refuse; whole-repo deletion and protected refs are future separate flows. Do not select based on age alone.
3. Before provider planning, verify trusted conventional cache shape and path containment without following unsafe links. Resolve snapshot and blob references only within the selected canonical root; verify every candidate and relevant preserved owner against fresh inventory. Treat permission/corruption warnings, broken/escaping links, unexpected symlink directories, reparse points, partial/unsupported shared stores, missing marker, unknown marker version, contradictory sidecars and unrecognized entries as blockers rather than silently skipping them. Do not remove hardlinked or unknown-identity storage based on estimates. Cross-repo references, not just the selected repository, matter. Validate helper version against a maintained tested allowlist; older `huggingface_hub<=1.31` may leave shared payloads behind and other clients can break shared storage. A marked shared store needs a tested compatible release supporting shared-reference accounting. Untested versions/layouts remain inspection-only even if their numbers look plausible. Preflight never modifies locks, sidecars, refs or blobs.
4. For supported scopes, use the provider's `HFCacheInfo.delete_revisions(full_hash)` to produce its immutable `DeleteCacheStrategy`. No `.execute()` in planning. Expose `expected_freed_size` as **provider-estimated bytes**, not physical bytes promised. Include exact impacted repo/revision/ref and blob/repo/snapshot categories plus preserved owners, warnings and plan fingerprint; do not expose raw deletion paths as executable command input. Validate strategy paths confined to the canonical root and approved identity, no unexpected repo/ref/snapshot removals. A shared blob is attributable to multiple repos but should not be summed as independently reclaimable; if exact shared impact cannot be resolved, show unknown, retain data, and disable execution for that layout.

### Future provider-managed action

When a later executor passes all acceptance gates, ask the helper to rescan and recompute the matching strategy fresh inside a single bounded execution call. Require equality to the confirmed fingerprint (including scope identity, observed refs, owner graph, provider version, and changed-path metadata) and only then invoke **the provider strategy's own execute**. Do not instantiate or patch the strategy to force extra removals; never call filesystem delete/rename/unlink or shell `rm` on its returned paths. In the initial milestone there is no execute command or backend. No provider global prune or direct Hub repo deletion. Programmatic scan/strategy is local cache management, not remote repository management.

No public provider contract establishes atomic compare-and-delete across concurrent downloads or changed ref graph, and warnings can be returned for missing paths. Require a trusted local, quiescent cache with no other loaders/downloaders/writers; lock-file existence alone does not establish activity (absence also does not prove quiescence). If uncertain, leave execution disabled. Recheck actual selected snapshot and preserved snapshot paths and reference targets after any future provider action. Failure, nonzero code, warnings, timeout, post-scan mismatch or partial effect is unknown/failed, not a successful delete; no automatic retry. Even if provider estimate is positive, actual disk recovery varies because of hardlinks, filesystem/CoW, open handles, other activity and separate chunk caches. Report estimate and verified inventory change independently.

## 5. Tests and acceptance gates (synthetic first)

No real user models or network services are needed. Test provider clients using in-memory fake transports/helpers; if integration tests are added, use a private disposable cache created entirely by the test and a fake local HTTP server on a random loopback port. Never connect to a developer's existing Ollama, HF cache, or model runtime. Keep current standalone tests unchanged.

| Test group | Fixture / expected assertion |
| --- | --- |
| Ollama list | Two tags share one manifest digest; another has unique digest. Exact names, digest ownership and attributed size preserved, no sum labeled freed bytes. |
| Ollama variants | Missing/duplicate digest/name, aliases, implicit tag, short digest, digest selectors, malformed JSON, cloud flags, newer unknown manifest list: execution disabled. |
| Ollama activity | Fake `ps` contains same-digest alias: refuse. Timeout/bad JSON in `ps`: unknown, not idle. |
| Ollama scope | Nonloopback/DNS/redirect/proxy/auth-required endpoint refused; env endpoint mismatch not followed; no remote calls, no credential output. |
| Ollama staleness | Reassign selected tag between plan/commit, changed server/version/capability, another alias appears, running state changes: no mutation call. |
| Ollama outcome | Mock future provider call 200 + absent target/preserved tags (confirmed); 200 + target still present, 404, 500, timeout, unexpected preserved disappearance (unknown/failed); count exactly one call and no retries. |
| HF legacy graph | Synthetic repo A with r1 -> {shared 100 B, unique 40 B}, r2 -> {shared 100 B, unique 60 B}; no named ref to r1, main points to r2. Plan r1 only: retain shared and r2, 40 B eligible according to the fixture, not 140 B. |
| HF shared-store graph | Two repos reference a 100 B root shared payload through repo-local links. Removal preview for one detached revision preserves the other repo link/payload; missing/contradictory .refs or unknown/unmarked root store disables execution. No direct payload deletion. |
| HF ref and revision identity | Protected main/tag, ambiguous same hash across two repo records, last remaining revision, wrong repo type, unknown/incomplete state all refuse or remain inspection-only. |
| HF path boundary | Symlink escape, reparse, wrong root, replaced root identity, unknown hardlink, unsupported/non-symlink layout, shared/network mount: no executable plan. Ordinary non-symlink snapshots may be inspected. |
| HF provider schema | Unsupported helper version, malformed/oversized output, stale plan hash, paths outside root, strategy removes unrelated repo/ref, nonzero exit/warnings: deny. Never parse human text into a removal call. |
| HF staleness and outcome | New ref/shared owner or changed helper version between review and confirm: no execute. Future fake success checks exact target absence + untouched owner links; partial result or failed scan reports unknown, no retry. |
| General UI + test isolation | Preview never mutates fixture bytes, symlinks, refs or mtimes; cancellation, Escape, countdown alone, typeahead, JSON/report import, non-TTY, changed plan and invalid choice all trigger zero delete invocations. Error text and paths sanitized. |
| Existing CLI/TUI/Desktop | Existing scan/report/compare output remains stable; new provider planning only when explicitly called. Standalone cleanup still refuses managed layouts, restores only its own quarantine receipt, and retains all existing protections. |

Acceptance order:

- **A — Design review (this change):** source/API references, selector and error model, risks, test cases; no changed runtime, schema, package or release.
- **B — Read-only MVP:** implement separate planner and mocked integration tests; verify real CLI entrypoints against synthetic inputs, zero deletion calls, existing `cargo test --locked`, formatting and Clippy, desktop/CLI builds in normal CI. No new network behavior in scan or desktop inventory. Document exact compatible provider versions and output schema before shipping planning features.
- **C — Provider confirmation pilot (separate review):** first run on isolated provider-created synthetic caches with pinned/reviewed versions, literal local binding and no other activity. Negative/failure/race tests must show fail-closed behavior. Confirm model/snapshot absence, preserved references, cancellation, and no unrelated writes; prove behavior per supported provider/layout and OS (Linux/macOS/Windows) before enabling there. If a provider does not expose sufficient identity/quiescence evidence or tested compatible contract, leave it plan-only and direct the user to provider-managed manual cleanup. No real cache deletion based on this proposal.
- **D — Later expansion:** separately scope and test explicit whole repos/protected refs, broad pruning or remote support. Never equate missing observed refs with safe deletion.

## 6. Sources and verification limits

Primary documentation reviewed on 2027-01-01:

- [Ollama tag list](https://docs.ollama.com/api/tags), [running list](https://docs.ollama.com/api/ps), [delete](https://docs.ollama.com/api/delete), [CLI](https://docs.ollama.com/cli); pinned upstream [delete handler](https://github.com/ollama/ollama/blob/be38911b99a0b56b94728463d3b5e36dc92f11e8/server/routes.go) and [manifest/reference implementation](https://github.com/ollama/ollama/blob/be38911b99a0b56b94728463d3b5e36dc92f11e8/manifest/manifest.go) reviewed to identify limitations rather than promise current release behavior.
- [HF Hub local cache layout](https://huggingface.co/docs/hub/en/local-cache), [cache management guide](https://huggingface.co/docs/huggingface_hub/en/guides/manage-cache), [cache API reference](https://huggingface.co/docs/huggingface_hub/en/package_reference/cache), [CLI reference](https://huggingface.co/docs/huggingface_hub/en/guides/cli).

Provider documentation and upstream implementation are evidence of intended interfaces, not test results. The proposal deliberately does not promote an upstream development commit to a supported version. No actual Ollama/HF runtime was contacted, no real cache inspected or modified, no models downloaded, and no new executable behavior was tested. The synthetic cases are acceptance specifications, not claimed passing tests.
