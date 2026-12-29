use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::model::{
    DuplicateEntry, DuplicateGroup, FileIdentity, HfSnapshotRef, OllamaManifestRef,
    ReferenceSummary, RootKind, RootSpec, RootStatus, RootSummary, ScanError, ScanErrorKind,
    ScanReport, ScanSummary, ScannedFile, REFERENCE_NOTE, SCHEMA_VERSION, UPPER_BOUND_NOTE,
};

const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
const HASH_BUFFER_SIZE: usize = 64 * 1024;

struct InternalFile {
    full_path: PathBuf,
    root: PathBuf,
    modified: Option<std::time::SystemTime>,
    file: ScannedFile,
}

struct RootScanContext<'a> {
    root_index: usize,
    root_kind: RootKind,
    canonical_root: &'a Path,
    files: &'a mut Vec<InternalFile>,
    hf_snapshot_refs: &'a mut Vec<HfSnapshotRef>,
    ollama_manifest_refs: &'a mut Vec<OllamaManifestRef>,
    errors: &'a mut Vec<ScanError>,
    skipped_symlinks: usize,
    skipped_special_files: usize,
}

/// Scans all explicitly supplied cache roots read-only and returns a deterministic report.
pub fn scan_roots(specs: &[RootSpec]) -> ScanReport {
    scan_roots_with_duplicates(specs, true)
}

/// Inspect metadata and cache references, optionally hashing duplicate candidates.
/// Metadata-only mode still reads bounded Ollama manifest JSON, never model contents.
pub fn scan_roots_with_duplicates(specs: &[RootSpec], detect: bool) -> ScanReport {
    let mut sorted_specs: Vec<RootSpec> = specs.to_vec();
    sorted_specs.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| a.path.to_string_lossy().cmp(&b.path.to_string_lossy()))
    });

    let mut files = Vec::new();
    let mut hf_snapshot_refs = Vec::new();
    let mut ollama_manifest_refs = Vec::new();
    let mut errors = Vec::new();
    let mut roots = Vec::with_capacity(sorted_specs.len());

    for (root_index, spec) in sorted_specs.iter().enumerate() {
        let input_path = spec.path.to_string_lossy().into_owned();
        match fs::canonicalize(&spec.path) {
            Err(err) => {
                let (status, kind) = if err.kind() == io::ErrorKind::NotFound {
                    (RootStatus::Missing, ScanErrorKind::MissingRoot)
                } else {
                    (RootStatus::Unreadable, ScanErrorKind::RootError)
                };
                errors.push(ScanError {
                    root_index,
                    path: input_path.clone(),
                    kind,
                    message: err.to_string(),
                });
                roots.push(empty_root_summary(
                    root_index, spec.kind, input_path, None, status,
                ));
            }
            Ok(canonical_root) => {
                let canonical_str = canonical_root.to_string_lossy().into_owned();
                match fs::symlink_metadata(&canonical_root) {
                    Err(err) => {
                        errors.push(ScanError {
                            root_index,
                            path: canonical_str.clone(),
                            kind: ScanErrorKind::RootError,
                            message: err.to_string(),
                        });
                        roots.push(empty_root_summary(
                            root_index,
                            spec.kind,
                            input_path,
                            Some(canonical_str),
                            RootStatus::Unreadable,
                        ));
                    }
                    Ok(meta) if !meta.is_dir() => {
                        errors.push(ScanError {
                            root_index,
                            path: canonical_str.clone(),
                            kind: ScanErrorKind::RootNotDirectory,
                            message: "supplied root path is not a directory".to_string(),
                        });
                        roots.push(empty_root_summary(
                            root_index,
                            spec.kind,
                            input_path,
                            Some(canonical_str),
                            RootStatus::NotADirectory,
                        ));
                    }
                    Ok(_) => {
                        let start_idx = files.len();
                        let mut ctx = RootScanContext {
                            root_index,
                            root_kind: spec.kind,
                            canonical_root: &canonical_root,
                            files: &mut files,
                            hf_snapshot_refs: &mut hf_snapshot_refs,
                            ollama_manifest_refs: &mut ollama_manifest_refs,
                            errors: &mut errors,
                            skipped_symlinks: 0,
                            skipped_special_files: 0,
                        };
                        walk_directory(&canonical_root, &mut ctx);
                        let skipped_symlinks = ctx.skipped_symlinks;
                        let skipped_special_files = ctx.skipped_special_files;
                        let root_slice = &files[start_idx..];
                        roots.push(build_ok_root_summary(
                            root_index,
                            spec.kind,
                            input_path,
                            canonical_str,
                            root_slice,
                            skipped_symlinks,
                            skipped_special_files,
                        ));
                    }
                }
            }
        }
    }

    files.sort_by(|a, b| {
        a.file
            .root_index
            .cmp(&b.file.root_index)
            .then_with(|| a.file.rel_path.cmp(&b.file.rel_path))
    });

    link_references(&mut files, &hf_snapshot_refs, &mut ollama_manifest_refs);

    let (duplicate_groups, hashed_candidate_count) = if detect {
        detect_duplicates(&mut files, &mut errors)
    } else {
        (Vec::new(), 0)
    };

    hf_snapshot_refs.sort_by(|a, b| {
        a.root_index
            .cmp(&b.root_index)
            .then_with(|| a.snapshot_rel_path.cmp(&b.snapshot_rel_path))
            .then_with(|| a.target_rel_path.cmp(&b.target_rel_path))
    });
    ollama_manifest_refs.sort_by(|a, b| {
        a.root_index
            .cmp(&b.root_index)
            .then_with(|| a.manifest_rel_path.cmp(&b.manifest_rel_path))
            .then_with(|| a.digest.cmp(&b.digest))
    });
    errors.sort_by(|a, b| {
        a.root_index
            .cmp(&b.root_index)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.message.cmp(&b.message))
    });

    let scanned_files: Vec<ScannedFile> = files.into_iter().map(|item| item.file).collect();
    let references =
        build_reference_summary(&scanned_files, &hf_snapshot_refs, &ollama_manifest_refs);
    let summary = build_scan_summary(
        &roots,
        &scanned_files,
        &duplicate_groups,
        hashed_candidate_count,
        errors.len(),
        detect,
    );

    ScanReport {
        schema_version: SCHEMA_VERSION,
        summary,
        roots,
        duplicate_groups,
        references,
        hf_snapshot_refs,
        ollama_manifest_refs,
        files: scanned_files,
        errors,
    }
}

fn empty_root_summary(
    root_index: usize,
    kind: RootKind,
    input_path: String,
    canonical_path: Option<String>,
    status: RootStatus,
) -> RootSummary {
    RootSummary {
        root_index,
        kind,
        input_path,
        canonical_path,
        status,
        regular_file_count: 0,
        distinct_known_object_count: 0,
        unknown_identity_file_count: 0,
        total_entry_logical_bytes: 0,
        unique_known_logical_bytes: 0,
        measured_allocated_bytes: None,
        skipped_symlinks: 0,
        skipped_special_files: 0,
    }
}

fn build_ok_root_summary(
    root_index: usize,
    kind: RootKind,
    input_path: String,
    canonical_path: String,
    root_files: &[InternalFile],
    skipped_symlinks: usize,
    skipped_special_files: usize,
) -> RootSummary {
    let mut known_objects: BTreeMap<(u64, u64), (u64, Option<u64>)> = BTreeMap::new();
    let mut unknown_identity_file_count = 0usize;
    let mut total_entry_logical_bytes = 0u64;

    for item in root_files {
        total_entry_logical_bytes =
            total_entry_logical_bytes.saturating_add(item.file.logical_bytes);
        match item.file.identity {
            FileIdentity::Known { dev, ino } => {
                known_objects
                    .entry((dev, ino))
                    .or_insert((item.file.logical_bytes, item.file.allocated_bytes));
            }
            FileIdentity::Unknown => {
                unknown_identity_file_count += 1;
            }
        }
    }

    let unique_known_logical_bytes = known_objects
        .values()
        .fold(0u64, |acc, (logical, _)| acc.saturating_add(*logical));
    let measured_allocated_bytes = measured_allocation(&known_objects, unknown_identity_file_count);

    RootSummary {
        root_index,
        kind,
        input_path,
        canonical_path: Some(canonical_path),
        status: RootStatus::Ok,
        regular_file_count: root_files.len(),
        distinct_known_object_count: known_objects.len(),
        unknown_identity_file_count,
        total_entry_logical_bytes,
        unique_known_logical_bytes,
        measured_allocated_bytes,
        skipped_symlinks,
        skipped_special_files,
    }
}

fn walk_directory(dir: &Path, ctx: &mut RootScanContext<'_>) {
    // Re-check paths before descending, including Windows junctions.
    if !fs::canonicalize(dir).is_ok_and(|p| p.starts_with(ctx.canonical_root))
        || !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && !is_link_or_reparse(&m))
    {
        ctx.errors.push(ScanError {
            root_index: ctx.root_index,
            path: make_rel_path(ctx.canonical_root, dir),
            kind: ScanErrorKind::ReadDirError,
            message: "directory boundary changed; skipped".into(),
        });
        return;
    }
    let read_dir = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(err) => {
            ctx.errors.push(ScanError {
                root_index: ctx.root_index,
                path: make_rel_path(ctx.canonical_root, dir),
                kind: ScanErrorKind::ReadDirError,
                message: err.to_string(),
            });
            return;
        }
    };

    let mut entries = Vec::new();
    for entry_result in read_dir {
        match entry_result {
            Ok(entry) => entries.push(entry),
            Err(err) => {
                ctx.errors.push(ScanError {
                    root_index: ctx.root_index,
                    path: make_rel_path(ctx.canonical_root, dir),
                    kind: ScanErrorKind::ReadDirError,
                    message: err.to_string(),
                });
            }
        }
    }

    entries.sort_by(|a, b| {
        a.file_name()
            .to_string_lossy()
            .cmp(&b.file_name().to_string_lossy())
            .then_with(|| a.file_name().cmp(&b.file_name()))
    });

    for entry in entries {
        let path = entry.path();
        let rel_path = make_rel_path(ctx.canonical_root, &path);
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(err) => {
                ctx.errors.push(ScanError {
                    root_index: ctx.root_index,
                    path: rel_path,
                    kind: ScanErrorKind::MetadataError,
                    message: err.to_string(),
                });
                continue;
            }
        };

        let ft = meta.file_type();
        if is_link_or_reparse(&meta) {
            handle_symlink(&path, &rel_path, ctx);
        } else if ft.is_dir() {
            walk_directory(&path, ctx);
        } else if ft.is_file() {
            handle_regular_file(path, rel_path, &meta, ctx);
        } else {
            ctx.skipped_special_files += 1;
        }
    }
}

fn handle_symlink(path: &Path, rel_path: &str, ctx: &mut RootScanContext<'_>) {
    if ctx.root_kind == RootKind::Hf {
        if let Some((repo_dir, revision)) = parse_hf_snapshot_path(rel_path) {
            match fs::canonicalize(path) {
                Err(err) => {
                    ctx.skipped_symlinks += 1;
                    ctx.errors.push(ScanError {
                        root_index: ctx.root_index,
                        path: rel_path.to_string(),
                        kind: ScanErrorKind::BrokenSymlink,
                        message: err.to_string(),
                    });
                }
                Ok(canonical_target) => {
                    if !canonical_target.starts_with(ctx.canonical_root) {
                        ctx.skipped_symlinks += 1;
                        ctx.errors.push(ScanError {
                            root_index: ctx.root_index,
                            path: rel_path.to_string(),
                            kind: ScanErrorKind::SymlinkOutsideRoot,
                            message: "HF snapshot symlink target escapes canonical root"
                                .to_string(),
                        });
                        return;
                    }
                    match fs::symlink_metadata(&canonical_target) {
                        Ok(target_meta) if target_meta.file_type().is_file() => {
                            let target_rel_path =
                                make_rel_path(ctx.canonical_root, &canonical_target);
                            ctx.hf_snapshot_refs.push(HfSnapshotRef {
                                root_index: ctx.root_index,
                                repo_dir,
                                revision,
                                snapshot_rel_path: rel_path.to_string(),
                                target_rel_path,
                                via_symlink: true,
                            });
                        }
                        Ok(_) => {
                            ctx.skipped_symlinks += 1;
                            ctx.errors.push(ScanError {
                                root_index: ctx.root_index,
                                path: rel_path.to_string(),
                                kind: ScanErrorKind::SkippedSymlink,
                                message: "HF snapshot symlink target is not a regular file"
                                    .to_string(),
                            });
                        }
                        Err(err) => {
                            ctx.skipped_symlinks += 1;
                            ctx.errors.push(ScanError {
                                root_index: ctx.root_index,
                                path: rel_path.to_string(),
                                kind: ScanErrorKind::MetadataError,
                                message: err.to_string(),
                            });
                        }
                    }
                }
            }
            return;
        }
    }
    ctx.skipped_symlinks += 1;
}

fn handle_regular_file(
    path: PathBuf,
    rel_path: String,
    meta: &fs::Metadata,
    ctx: &mut RootScanContext<'_>,
) {
    let logical_bytes = meta.len();
    let (identity, allocated_bytes) = file_measurements(&path, ctx.canonical_root, meta);
    let is_hf_blob = ctx.root_kind == RootKind::Hf && is_hf_blob_rel_path(&rel_path);
    let is_ollama_blob = ctx.root_kind == RootKind::Ollama && is_ollama_blob_rel_path(&rel_path);

    if ctx.root_kind == RootKind::Hf {
        if let Some((repo_dir, revision)) = parse_hf_snapshot_path(&rel_path) {
            ctx.hf_snapshot_refs.push(HfSnapshotRef {
                root_index: ctx.root_index,
                repo_dir,
                revision,
                snapshot_rel_path: rel_path.clone(),
                target_rel_path: rel_path.clone(),
                via_symlink: false,
            });
        }
    } else if ctx.root_kind == RootKind::Ollama && is_ollama_manifest_rel_path(&rel_path) {
        parse_ollama_manifest(&rel_path, &path, meta, identity, ctx);
    }

    ctx.files.push(InternalFile {
        full_path: path,
        root: ctx.canonical_root.to_path_buf(),
        modified: meta.modified().ok(),
        file: ScannedFile {
            root_index: ctx.root_index,
            root_kind: ctx.root_kind,
            rel_path,
            logical_bytes,
            allocated_bytes,
            identity,
            sha256: None,
            is_hf_blob,
            is_ollama_blob,
            referenced_by_count: 0,
        },
    });
}

fn parse_ollama_manifest(
    rel_path: &str,
    full_path: &Path,
    expected: &fs::Metadata,
    identity: FileIdentity,
    ctx: &mut RootScanContext<'_>,
) {
    let root_index = ctx.root_index;
    let logical_bytes = expected.len();
    let root = ctx.canonical_root;
    let refs = &mut ctx.ollama_manifest_refs;
    let errors = &mut ctx.errors;
    if logical_bytes > MAX_MANIFEST_BYTES {
        errors.push(ScanError {
            root_index,
            path: rel_path.to_string(),
            kind: ScanErrorKind::ManifestTooLarge,
            message: format!(
                "manifest exceeds {MAX_MANIFEST_BYTES} byte read limit ({logical_bytes} bytes)"
            ),
        });
        return;
    }
    let data = match (|| {
        let file = checked_open(
            full_path,
            root,
            expected.len(),
            identity,
            expected.modified().ok(),
        )?;
        let mut data = String::new();
        file.take(MAX_MANIFEST_BYTES + 1)
            .read_to_string(&mut data)?;
        if data.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(io::Error::other("manifest grew beyond read limit"));
        }
        Ok::<_, io::Error>(data)
    })() {
        Ok(content) => content,
        Err(err) => {
            errors.push(ScanError {
                root_index,
                path: rel_path.to_string(),
                kind: ScanErrorKind::ManifestParseError,
                message: err.to_string(),
            });
            return;
        }
    };
    let parsed: serde_json::Value = match serde_json::from_str(&data) {
        Ok(val) => val,
        Err(err) => {
            errors.push(ScanError {
                root_index,
                path: rel_path.to_string(),
                kind: ScanErrorKind::ManifestParseError,
                message: err.to_string(),
            });
            return;
        }
    };

    let mut digests = BTreeSet::new();
    if let Some(d) = parsed
        .get("config")
        .and_then(|c| c.get("digest"))
        .and_then(|d| d.as_str())
    {
        digests.insert(d.to_string());
    }
    if let Some(layers) = parsed.get("layers").and_then(|l| l.as_array()) {
        for layer in layers {
            if let Some(d) = layer.get("digest").and_then(|d| d.as_str()) {
                digests.insert(d.to_string());
            }
        }
    }

    for raw_digest in digests {
        if let Some((normalized, expected_blob_rel_path)) = normalize_sha256_digest(&raw_digest) {
            refs.push(OllamaManifestRef {
                root_index,
                manifest_rel_path: rel_path.to_string(),
                digest: normalized,
                expected_blob_rel_path,
                blob_present: false,
            });
        } else {
            errors.push(ScanError {
                root_index,
                path: rel_path.to_string(),
                kind: ScanErrorKind::ManifestParseError,
                message: format!("unsupported or malformed digest: {raw_digest}"),
            });
        }
    }
}

fn link_references(
    files: &mut [InternalFile],
    hf_snapshot_refs: &[HfSnapshotRef],
    ollama_manifest_refs: &mut [OllamaManifestRef],
) {
    let mut by_rel: BTreeMap<(usize, String), usize> = BTreeMap::new();
    let mut hf_blobs_by_identity: BTreeMap<(usize, u64, u64), Vec<usize>> = BTreeMap::new();

    for (idx, item) in files.iter().enumerate() {
        by_rel.insert((item.file.root_index, item.file.rel_path.clone()), idx);
        if item.file.is_hf_blob {
            if let FileIdentity::Known { dev, ino } = item.file.identity {
                hf_blobs_by_identity
                    .entry((item.file.root_index, dev, ino))
                    .or_default()
                    .push(idx);
            }
        }
    }

    for r in hf_snapshot_refs {
        if let Some(&idx) = by_rel.get(&(r.root_index, r.target_rel_path.clone())) {
            files[idx].file.referenced_by_count += 1;
            if !r.via_symlink {
                if let FileIdentity::Known { dev, ino } = files[idx].file.identity {
                    if let Some(blob_indices) = hf_blobs_by_identity.get(&(r.root_index, dev, ino))
                    {
                        for &blob_idx in blob_indices {
                            if blob_idx != idx {
                                files[blob_idx].file.referenced_by_count += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    for r in ollama_manifest_refs {
        if let Some(&idx) = by_rel.get(&(r.root_index, r.expected_blob_rel_path.clone())) {
            r.blob_present = true;
            files[idx].file.referenced_by_count += 1;
        }
    }
}

fn detect_duplicates(
    files: &mut [InternalFile],
    errors: &mut Vec<ScanError>,
) -> (Vec<DuplicateGroup>, usize) {
    let mut by_size: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for (idx, item) in files.iter().enumerate() {
        by_size
            .entry(item.file.logical_bytes)
            .or_default()
            .push(idx);
    }

    let mut groups = Vec::new();
    let mut hashed_candidate_count = 0usize;

    for (size, indices) in by_size {
        if size == 0 || indices.len() < 2 {
            continue;
        }

        let mut distinct_known_ids = BTreeSet::new();
        let mut unknown_count = 0usize;
        for &idx in &indices {
            match files[idx].file.identity {
                FileIdentity::Known { dev, ino } => {
                    distinct_known_ids.insert((dev, ino));
                }
                FileIdentity::Unknown => {
                    unknown_count += 1;
                }
            }
        }

        if unknown_count == 0 && distinct_known_ids.len() <= 1 {
            continue;
        }

        let mut known_hashes: BTreeMap<(u64, u64), String> = BTreeMap::new();
        let mut by_hash: BTreeMap<String, Vec<usize>> = BTreeMap::new();

        for &idx in &indices {
            match files[idx].file.identity {
                FileIdentity::Known { dev, ino } => {
                    if let Some(existing) = known_hashes.get(&(dev, ino)) {
                        files[idx].file.sha256 = Some(existing.clone());
                        by_hash.entry(existing.clone()).or_default().push(idx);
                    } else {
                        match hash_regular_file(&files[idx]) {
                            Ok(digest) => {
                                hashed_candidate_count += 1;
                                known_hashes.insert((dev, ino), digest.clone());
                                files[idx].file.sha256 = Some(digest.clone());
                                by_hash.entry(digest).or_default().push(idx);
                            }
                            Err(err) => {
                                errors.push(ScanError {
                                    root_index: files[idx].file.root_index,
                                    path: files[idx].file.rel_path.clone(),
                                    kind: ScanErrorKind::HashReadError,
                                    message: err.to_string(),
                                });
                            }
                        }
                    }
                }
                FileIdentity::Unknown => match hash_regular_file(&files[idx]) {
                    Ok(digest) => {
                        hashed_candidate_count += 1;
                        files[idx].file.sha256 = Some(digest.clone());
                        by_hash.entry(digest).or_default().push(idx);
                    }
                    Err(err) => {
                        errors.push(ScanError {
                            root_index: files[idx].file.root_index,
                            path: files[idx].file.rel_path.clone(),
                            kind: ScanErrorKind::HashReadError,
                            message: err.to_string(),
                        });
                    }
                },
            }
        }

        for (sha256, group_indices) in by_hash {
            let mut known_allocs: BTreeMap<(u64, u64), Option<u64>> = BTreeMap::new();
            let mut unknown_identity_entries = 0usize;

            for &idx in &group_indices {
                match files[idx].file.identity {
                    FileIdentity::Known { dev, ino } => {
                        known_allocs
                            .entry((dev, ino))
                            .or_insert(files[idx].file.allocated_bytes);
                    }
                    FileIdentity::Unknown => {
                        unknown_identity_entries += 1;
                    }
                }
            }

            let distinct_known_objects = known_allocs.len();
            if distinct_known_objects < 2 && distinct_known_objects + unknown_identity_entries < 2 {
                continue;
            }

            let duplicated_known_logical_bytes_upper_bound =
                (distinct_known_objects.saturating_sub(1) as u64).saturating_mul(size);
            let duplicated_known_allocated_bytes_upper_bound =
                compute_group_allocated_upper_bound(&known_allocs);

            let entries = group_indices
                .iter()
                .map(|&idx| DuplicateEntry {
                    root_index: files[idx].file.root_index,
                    root_kind: files[idx].file.root_kind,
                    rel_path: files[idx].file.rel_path.clone(),
                    identity: files[idx].file.identity,
                    allocated_bytes: files[idx].file.allocated_bytes,
                })
                .collect();

            groups.push(DuplicateGroup {
                sha256,
                logical_bytes: size,
                entry_count: group_indices.len(),
                distinct_known_objects,
                unknown_identity_entries,
                duplicated_known_logical_bytes_upper_bound,
                duplicated_known_allocated_bytes_upper_bound,
                entries,
            });
        }
    }

    groups.sort_by(|a, b| {
        b.duplicated_known_logical_bytes_upper_bound
            .cmp(&a.duplicated_known_logical_bytes_upper_bound)
            .then_with(|| b.logical_bytes.cmp(&a.logical_bytes))
            .then_with(|| a.sha256.cmp(&b.sha256))
    });

    (groups, hashed_candidate_count)
}

fn compute_group_allocated_upper_bound(
    known_allocs: &BTreeMap<(u64, u64), Option<u64>>,
) -> Option<u64> {
    if !cfg!(any(unix, windows)) || known_allocs.is_empty() {
        return None;
    }
    let mut sum = 0u64;
    let mut min_alloc = u64::MAX;
    for alloc in known_allocs.values() {
        let bytes = (*alloc)?;
        sum = sum.saturating_add(bytes);
        if bytes < min_alloc {
            min_alloc = bytes;
        }
    }
    Some(sum.saturating_sub(min_alloc))
}

fn build_reference_summary(
    files: &[ScannedFile],
    hf_snapshot_refs: &[HfSnapshotRef],
    ollama_manifest_refs: &[OllamaManifestRef],
) -> ReferenceSummary {
    let mut hf_blob_count = 0usize;
    let mut hf_referenced_blob_count = 0usize;
    let mut ollama_blob_count = 0usize;
    let mut ollama_referenced_blob_count = 0usize;

    for file in files {
        if file.is_hf_blob {
            hf_blob_count += 1;
            if file.referenced_by_count > 0 {
                hf_referenced_blob_count += 1;
            }
        }
        if file.is_ollama_blob {
            ollama_blob_count += 1;
            if file.referenced_by_count > 0 {
                ollama_referenced_blob_count += 1;
            }
        }
    }

    let ollama_missing_blob_ref_count = ollama_manifest_refs
        .iter()
        .filter(|r| !r.blob_present)
        .count();

    ReferenceSummary {
        hf_snapshot_ref_count: hf_snapshot_refs.len(),
        hf_blob_count,
        hf_referenced_blob_count,
        hf_unreferenced_blob_count: hf_blob_count.saturating_sub(hf_referenced_blob_count),
        ollama_manifest_ref_count: ollama_manifest_refs.len(),
        ollama_missing_blob_ref_count,
        ollama_blob_count,
        ollama_referenced_blob_count,
        ollama_unreferenced_blob_count: ollama_blob_count
            .saturating_sub(ollama_referenced_blob_count),
        note: REFERENCE_NOTE.to_string(),
    }
}

fn build_scan_summary(
    roots: &[RootSummary],
    files: &[ScannedFile],
    duplicate_groups: &[DuplicateGroup],
    hashed_candidate_count: usize,
    error_count: usize,
    duplicate_detection_performed: bool,
) -> ScanSummary {
    let ok_root_count = roots.iter().filter(|r| r.status == RootStatus::Ok).count();
    let missing_or_error_root_count = roots.len().saturating_sub(ok_root_count);
    let skipped_symlinks = roots.iter().map(|r| r.skipped_symlinks).sum();
    let skipped_special_files = roots.iter().map(|r| r.skipped_special_files).sum();

    let mut known_objects: BTreeMap<(u64, u64), (u64, Option<u64>)> = BTreeMap::new();
    let mut unknown_identity_file_count = 0usize;
    let mut total_entry_logical_bytes = 0u64;

    for file in files {
        total_entry_logical_bytes = total_entry_logical_bytes.saturating_add(file.logical_bytes);
        match file.identity {
            FileIdentity::Known { dev, ino } => {
                known_objects
                    .entry((dev, ino))
                    .or_insert((file.logical_bytes, file.allocated_bytes));
            }
            FileIdentity::Unknown => {
                unknown_identity_file_count += 1;
            }
        }
    }

    let unique_known_logical_bytes = known_objects
        .values()
        .fold(0u64, |acc, (logical, _)| acc.saturating_add(*logical));
    let measured_allocated_bytes = measured_allocation(&known_objects, unknown_identity_file_count);

    let duplicated_known_logical_bytes_upper_bound =
        duplicate_groups.iter().fold(0u64, |acc, g| {
            acc.saturating_add(g.duplicated_known_logical_bytes_upper_bound)
        });
    let duplicated_known_allocated_bytes_upper_bound =
        if duplicate_detection_performed && cfg!(any(unix, windows)) {
            duplicate_groups.iter().try_fold(0u64, |acc, g| {
                Some(acc.saturating_add(g.duplicated_known_allocated_bytes_upper_bound?))
            })
        } else {
            None
        };

    ScanSummary {
        duplicate_detection_performed,
        root_count: roots.len(),
        ok_root_count,
        missing_or_error_root_count,
        regular_file_count: files.len(),
        distinct_known_object_count: known_objects.len(),
        unknown_identity_file_count,
        total_entry_logical_bytes,
        unique_known_logical_bytes,
        measured_allocated_bytes,
        hashed_candidate_count,
        duplicate_group_count: duplicate_groups.len(),
        duplicated_known_logical_bytes_upper_bound,
        duplicated_known_allocated_bytes_upper_bound,
        skipped_symlinks,
        skipped_special_files,
        error_count,
        upper_bound_note: UPPER_BOUND_NOTE.to_string(),
    }
}

pub(crate) fn is_link_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT includes directory junctions.
        meta.file_attributes() & 0x400 != 0 || meta.file_type().is_symlink()
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn checked_open(
    path: &Path,
    root: &Path,
    len: u64,
    id: FileIdentity,
    modified: Option<std::time::SystemTime>,
) -> io::Result<fs::File> {
    let path_ok = || fs::canonicalize(path).is_ok_and(|p| p.starts_with(root));
    let matches = |meta: &fs::Metadata| {
        meta.is_file()
            && !is_link_or_reparse(meta)
            && meta.len() == len
            && meta.modified().ok() == modified
    };
    if !path_ok() {
        return Err(io::Error::other("file changed or left root; skipped"));
    }
    let before = fs::symlink_metadata(path)?;
    if !matches(&before) || !path_identity_matches(&before, id) {
        return Err(io::Error::other("file changed or left root; skipped"));
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = opts.open(path)?;
    let opened_meta = file.metadata()?;
    if !matches(&opened_meta) || open_file_identity(&file, &opened_meta) != id || !path_ok() {
        return Err(io::Error::other("file changed during open; skipped"));
    }
    Ok(file)
}

fn hash_regular_file(item: &InternalFile) -> io::Result<String> {
    let mut file = checked_open(
        &item.full_path,
        &item.root,
        item.file.logical_bytes,
        item.file.identity,
        item.modified,
    )?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; HASH_BUFFER_SIZE];
    let mut read_total = 0u64;
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        read_total += read as u64;
        if read_total > item.file.logical_bytes {
            return Err(io::Error::other("file grew during hash"));
        }
        hasher.update(&buf[..read]);
    }
    let after = file.metadata()?;
    if read_total != item.file.logical_bytes
        || after.len() != item.file.logical_bytes
        || after.modified().ok() != item.modified
        || open_file_identity(&file, &after) != item.file.identity
    {
        return Err(io::Error::other("file changed during hash"));
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

fn make_rel_path(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    let mut parts = Vec::new();
    for comp in rel.components() {
        parts.push(comp.as_os_str().to_string_lossy().into_owned());
    }
    parts.join("/")
}

fn parse_hf_snapshot_path(rel_path: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = rel_path.split('/').collect();
    if parts.len() >= 4 && parts[1] == "snapshots" && !parts[0].is_empty() && !parts[2].is_empty() {
        return Some((parts[0].to_string(), parts[2].to_string()));
    }
    if parts.len() >= 3 && parts[0] == "snapshots" && !parts[1].is_empty() {
        return Some((".".to_string(), parts[1].to_string()));
    }
    None
}

fn is_hf_blob_rel_path(rel_path: &str) -> bool {
    let parts: Vec<&str> = rel_path.split('/').collect();
    // Shared Xet payloads use blobs/<two hex prefix>/<64 hex id>.
    // Sidecars and the layout marker are inventory entries but not payloads.
    if let ["blobs", prefix, id] = parts.as_slice() {
        return prefix.len() == 2
            && id.len() == 64
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && id.get(..2).is_some_and(|p| p.eq_ignore_ascii_case(prefix));
    }
    let name = match parts.as_slice() {
        [_, "blobs", name] | ["blobs", name] => *name,
        _ => return false,
    };
    !name.is_empty()
        && name != ".huggingface-shared-blobs"
        && !name.ends_with(".refs")
        && !name.ends_with(".lock")
        && !name.ends_with(".incomplete")
}

fn is_ollama_manifest_rel_path(rel_path: &str) -> bool {
    match rel_path.strip_prefix("manifests/") {
        Some(rest) => !rest.is_empty(),
        None => false,
    }
}

fn is_ollama_blob_rel_path(rel_path: &str) -> bool {
    let parts: Vec<&str> = rel_path.split('/').collect();
    parts.len() == 2 && parts[0] == "blobs" && !parts[1].is_empty()
}

fn normalize_sha256_digest(digest: &str) -> Option<(String, String)> {
    let hex = digest.strip_prefix("sha256:")?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let lower = hex.to_ascii_lowercase();
    Some((format!("sha256:{lower}"), format!("blobs/sha256-{lower}")))
}

fn measured_allocation(
    known_objects: &BTreeMap<(u64, u64), (u64, Option<u64>)>,
    unknown_identity_file_count: usize,
) -> Option<u64> {
    if !cfg!(any(unix, windows)) || unknown_identity_file_count != 0 {
        return None;
    }
    // Do not silently substitute zero for unavailable allocation metadata.
    known_objects
        .values()
        .try_fold(0u64, |acc, (_, allocated)| {
            Some(acc.saturating_add((*allocated)?))
        })
}

#[cfg(unix)]
fn metadata_identity(meta: &fs::Metadata) -> FileIdentity {
    use std::os::unix::fs::MetadataExt;
    FileIdentity::Known {
        dev: meta.dev(),
        ino: meta.ino(),
    }
}

#[cfg(not(any(unix, windows)))]
fn metadata_identity(_meta: &fs::Metadata) -> FileIdentity {
    FileIdentity::Unknown
}

#[cfg(not(windows))]
fn path_identity_matches(meta: &fs::Metadata, expected: FileIdentity) -> bool {
    metadata_identity(meta) == expected
}

#[cfg(windows)]
fn path_identity_matches(_meta: &fs::Metadata, _expected: FileIdentity) -> bool {
    // Stable Windows IDs require an open handle; validate it after opening.
    true
}

#[cfg(not(windows))]
pub(crate) fn open_file_identity(_file: &fs::File, meta: &fs::Metadata) -> FileIdentity {
    metadata_identity(meta)
}

#[cfg(windows)]
pub(crate) fn open_file_identity(file: &fs::File, _meta: &fs::Metadata) -> FileIdentity {
    windows_file_identity(file)
}

#[cfg(unix)]
fn file_measurements(
    _path: &Path,
    _root: &Path,
    meta: &fs::Metadata,
) -> (FileIdentity, Option<u64>) {
    use std::os::unix::fs::MetadataExt;
    (
        metadata_identity(meta),
        Some(meta.blocks().saturating_mul(512)),
    )
}

#[cfg(not(any(unix, windows)))]
fn file_measurements(
    _path: &Path,
    _root: &Path,
    _meta: &fs::Metadata,
) -> (FileIdentity, Option<u64>) {
    (FileIdentity::Unknown, None)
}

#[cfg(windows)]
fn file_measurements(path: &Path, root: &Path, meta: &fs::Metadata) -> (FileIdentity, Option<u64>) {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    };

    let unknown = (FileIdentity::Unknown, None);
    let path_ok = || fs::canonicalize(path).is_ok_and(|p| p.starts_with(root));
    if !path_ok() {
        return unknown;
    }
    // Attribute access is sufficient for both queries; quick scan need not
    // request data access, and this handle never follows the final reparse point.
    let file = match fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(_) => return unknown,
    };
    let Ok(current) = file.metadata() else {
        return unknown;
    };
    if !current.is_file()
        || is_link_or_reparse(&current)
        || current.len() != meta.len()
        || current.modified().ok() != meta.modified().ok()
        || !path_ok()
    {
        return unknown;
    }
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_SPARSE_FILE,
    };
    // Standard allocation is not a validated physical measurement for sparse
    // or compressed Windows streams. Keep their allocation explicitly unknown.
    let allocated = if current.file_attributes()
        & (FILE_ATTRIBUTE_COMPRESSED | FILE_ATTRIBUTE_SPARSE_FILE)
        == 0
    {
        windows_allocation(&file, meta.len())
    } else {
        None
    };
    (windows_file_identity(&file), allocated)
}

#[cfg(windows)]
fn windows_file_identity(file: &fs::File) -> FileIdentity {
    use std::mem::{size_of, MaybeUninit};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileIdInfo, GetFileInformationByHandleEx, FILE_ID_INFO,
    };

    let mut info = MaybeUninit::<FILE_ID_INFO>::uninit();
    // SAFETY: file owns a live handle, and info supplies correctly sized/aligned
    // writable storage for FileIdInfo. Read it only after reported success.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            info.as_mut_ptr().cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 {
        return FileIdentity::Unknown;
    }
    // SAFETY: success means the requested structure was initialized.
    let info = unsafe { info.assume_init() };
    windows_identity_from_id(info.VolumeSerialNumber, info.FileId.Identifier)
}

// NTFS FileId128 has a zero high half. Never truncate a full 128-bit ID into
// the existing report's 64-bit inode field, nor accept an all-zero sentinel.
#[cfg(any(windows, test))]
fn windows_identity_from_id(volume_serial: u64, id: [u8; 16]) -> FileIdentity {
    if id[8..].iter().any(|&byte| byte != 0) {
        return FileIdentity::Unknown;
    }
    let ino = u64::from_le_bytes(id[..8].try_into().expect("8-byte prefix"));
    if ino == 0 {
        return FileIdentity::Unknown;
    }
    FileIdentity::Known {
        dev: volume_serial,
        ino,
    }
}

#[cfg(windows)]
fn windows_allocation(file: &fs::File, logical_bytes: u64) -> Option<u64> {
    use std::mem::{size_of, MaybeUninit};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileStandardInfo, GetFileInformationByHandleEx, FILE_STANDARD_INFO,
    };

    let mut info = MaybeUninit::<FILE_STANDARD_INFO>::uninit();
    // SAFETY: same handle lifetime and output buffer conditions as FileIdInfo.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStandardInfo,
            info.as_mut_ptr().cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: success means the requested structure was initialized.
    let info = unsafe { info.assume_init() };
    if info.Directory || info.DeletePending || u64::try_from(info.EndOfFile).ok()? != logical_bytes
    {
        return None;
    }
    u64::try_from(info.AllocationSize).ok()
}

#[cfg(test)]
mod platform_tests {
    use super::*;

    #[test]
    fn windows_id_never_truncates_or_accepts_zero_sentinel() {
        assert_eq!(windows_identity_from_id(42, [0; 16]), FileIdentity::Unknown);
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&123u64.to_le_bytes());
        assert_eq!(
            windows_identity_from_id(42, bytes),
            FileIdentity::Known { dev: 42, ino: 123 }
        );
        bytes[8] = 1;
        assert_eq!(windows_identity_from_id(42, bytes), FileIdentity::Unknown);
    }

    #[test]
    fn unknown_identity_or_allocation_is_not_counted_as_zero() {
        let known = BTreeMap::from([((1, 2), (1024, Some(4096))), ((1, 3), (1024, None))]);
        assert_eq!(measured_allocation(&known, 0), None);
        assert_eq!(measured_allocation(&BTreeMap::new(), 1), None);
        assert_eq!(
            compute_group_allocated_upper_bound(&BTreeMap::from([
                ((1, 2), Some(4096)),
                ((1, 3), None)
            ])),
            None
        );
    }
}
