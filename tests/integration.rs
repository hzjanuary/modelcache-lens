use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use modelcache_lens::{
    create_demo_fixture, scan_roots, FileIdentity, RootKind, RootSpec, RootStatus, ScanErrorKind,
    ScanReport,
};
use tempfile::TempDir;

fn bin_cmd() -> Command {
    Command::new(env!("CARGO_BIN_EXE_modelcache-lens"))
}

fn snapshot_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    collect_tree(root, root, &mut out);
    out
}

fn collect_tree(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .expect("read_dir")
        .map(|e| e.expect("entry"))
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).expect("symlink_metadata");
        if meta.file_type().is_dir() {
            collect_tree(base, &path, out);
        } else if meta.file_type().is_file() {
            let rel = path
                .strip_prefix(base)
                .expect("strip_prefix")
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(rel, fs::read(&path).expect("read file"));
        }
    }
}

#[test]
fn exact_duplicates_across_roots_and_upper_bound() {
    let tmp = TempDir::new().expect("tempdir");
    let ollama = tmp.path().join("ollama");
    let lmstudio = tmp.path().join("lmstudio");
    fs::create_dir_all(&ollama).expect("create ollama");
    fs::create_dir_all(&lmstudio).expect("create lmstudio");

    let dup_payload = vec![0x5Au8; 4096];
    let unique_payload = vec![0x11u8; 1234];
    fs::write(ollama.join("model-a.bin"), &dup_payload).expect("write a");
    fs::write(lmstudio.join("model-b.bin"), &dup_payload).expect("write b");
    fs::write(lmstudio.join("unique.bin"), &unique_payload).expect("write unique");

    let report = scan_roots(&[
        RootSpec::new(RootKind::Ollama, &ollama),
        RootSpec::new(RootKind::LmStudio, &lmstudio),
    ]);

    assert_eq!(report.summary.regular_file_count, 3);
    assert_eq!(report.summary.hashed_candidate_count, 2);
    assert_eq!(report.duplicate_groups.len(), 1);

    let unique_file = report
        .files
        .iter()
        .find(|f| f.rel_path == "unique.bin")
        .expect("unique file present");
    assert!(unique_file.sha256.is_none());

    let group = &report.duplicate_groups[0];
    assert_eq!(group.logical_bytes, 4096);
    assert_eq!(group.entry_count, 2);

    #[cfg(any(unix, windows))]
    {
        assert_eq!(group.distinct_known_objects, 2);
        assert_eq!(group.unknown_identity_entries, 0);
        assert_eq!(group.duplicated_known_logical_bytes_upper_bound, 4096);
        assert!(report.summary.measured_allocated_bytes.is_some());
        assert!(group.duplicated_known_allocated_bytes_upper_bound.is_some());
    }

    #[cfg(not(any(unix, windows)))]
    {
        assert_eq!(group.distinct_known_objects, 0);
        assert_eq!(group.unknown_identity_entries, 2);
        assert_eq!(group.duplicated_known_logical_bytes_upper_bound, 0);
        assert!(report.summary.measured_allocated_bytes.is_none());
        assert!(group.duplicated_known_allocated_bytes_upper_bound.is_none());
        assert!(report
            .files
            .iter()
            .all(|f| f.identity == FileIdentity::Unknown && f.allocated_bytes.is_none()));
    }
}

#[test]
fn distinct_same_size_files_are_not_duplicates() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("llamacpp");
    fs::create_dir_all(&root).expect("create root");

    fs::write(root.join("a.gguf"), vec![0xAAu8; 2048]).expect("write a");
    fs::write(root.join("b.gguf"), vec![0xBBu8; 2048]).expect("write b");

    let report = scan_roots(&[RootSpec::new(RootKind::LlamaCpp, &root)]);
    assert_eq!(report.summary.hashed_candidate_count, 2);
    assert!(report.duplicate_groups.is_empty());
    assert_eq!(report.summary.duplicated_known_logical_bytes_upper_bound, 0);
    assert_ne!(report.files[0].sha256, report.files[1].sha256);
    assert!(report.files.iter().all(|f| f.sha256.is_some()));
}

#[test]
fn hardlinks_excluded_from_duplicated_known_objects() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("lmstudio");
    fs::create_dir_all(&root).expect("create root");

    let first = root.join("weights-1.gguf");
    let second = root.join("weights-2.gguf");
    fs::write(&first, vec![0x77u8; 3072]).expect("write first");
    fs::hard_link(&first, &second).expect("create hardlink");

    let report = scan_roots(&[RootSpec::new(RootKind::LmStudio, &root)]);
    assert_eq!(report.summary.regular_file_count, 2);
    assert_eq!(report.summary.duplicated_known_logical_bytes_upper_bound, 0);

    #[cfg(any(unix, windows))]
    {
        assert_eq!(report.summary.distinct_known_object_count, 1);
        assert_eq!(report.summary.hashed_candidate_count, 0);
        assert!(report.duplicate_groups.is_empty());
        assert!(matches!(
            report.files[0].identity,
            FileIdentity::Known { .. }
        ));
        assert_eq!(report.files[0].identity, report.files[1].identity);
    }

    #[cfg(not(any(unix, windows)))]
    {
        assert_eq!(report.summary.distinct_known_object_count, 0);
        assert_eq!(report.summary.unknown_identity_file_count, 2);
        assert_eq!(report.summary.duplicated_known_logical_bytes_upper_bound, 0);
    }
}

#[cfg(unix)]
#[test]
fn symlinks_not_walked_and_hf_snapshot_boundary_enforced() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().expect("tempdir");
    let hf_root = tmp.path().join("hf");
    let outside_dir = tmp.path().join("outside");
    let blobs_dir = hf_root.join("models--org--demo/blobs");
    let snap_dir = hf_root.join("models--org--demo/snapshots/rev1");

    fs::create_dir_all(&blobs_dir).expect("blobs dir");
    fs::create_dir_all(&snap_dir).expect("snap dir");
    fs::create_dir_all(&outside_dir).expect("outside dir");

    let blob_payload = vec![0x33u8; 2048];
    fs::write(blobs_dir.join("blob-referenced"), &blob_payload).expect("write blob1");
    fs::write(blobs_dir.join("blob-unreferenced"), vec![0x44u8; 1024]).expect("write blob2");
    fs::write(outside_dir.join("secret.bin"), &blob_payload).expect("write secret");

    // Valid HF snapshot symlink staying inside the same canonical root.
    symlink(
        "../../blobs/blob-referenced",
        snap_dir.join("model.safetensors"),
    )
    .expect("valid snapshot symlink");
    // Malicious HF snapshot symlink escaping the canonical root.
    symlink(outside_dir.join("secret.bin"), snap_dir.join("escape.bin"))
        .expect("escaping snapshot symlink");
    // Symlinked directory must never be walked.
    symlink(&outside_dir, hf_root.join("linked_outside_dir")).expect("symlink dir");
    // Plain symlink to a regular file outside snapshots must never be hashed.
    symlink(
        blobs_dir.join("blob-referenced"),
        hf_root.join("alias-to-blob.bin"),
    )
    .expect("plain file symlink");

    let report = scan_roots(&[RootSpec::new(RootKind::Hf, &hf_root)]);

    assert_eq!(report.summary.regular_file_count, 2);
    assert!(report.duplicate_groups.is_empty());
    assert_eq!(report.summary.hashed_candidate_count, 0);
    assert_eq!(report.hf_snapshot_refs.len(), 1);
    assert_eq!(
        report.hf_snapshot_refs[0].target_rel_path,
        "models--org--demo/blobs/blob-referenced"
    );
    assert!(report.hf_snapshot_refs[0].via_symlink);
    assert_eq!(report.references.hf_blob_count, 2);
    assert_eq!(report.references.hf_referenced_blob_count, 1);
    assert_eq!(report.references.hf_unreferenced_blob_count, 1);
    assert!(report
        .errors
        .iter()
        .any(|e| e.kind == ScanErrorKind::SymlinkOutsideRoot));
    assert!(report.summary.skipped_symlinks >= 3);
}

#[test]
fn ollama_manifest_digest_refs_tracked() {
    let tmp = TempDir::new().expect("tempdir");
    let ollama = tmp.path().join("ollama");
    let blobs = ollama.join("blobs");
    let manifests = ollama.join("manifests/registry.ollama.ai/library/tiny");
    fs::create_dir_all(&blobs).expect("blobs");
    fs::create_dir_all(&manifests).expect("manifests");

    let present_hex = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let missing_hex = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let unref_hex = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    fs::write(blobs.join(format!("sha256-{present_hex}")), b"weights").expect("present blob");
    fs::write(blobs.join(format!("sha256-{unref_hex}")), b"orphan").expect("unref blob");
    let manifest = format!(
        r#"{{"config":{{"digest":"sha256:{missing_hex}"}},"layers":[{{"digest":"sha256:{present_hex}"}}]}}"#
    );
    fs::write(manifests.join("latest"), manifest).expect("manifest");

    let report = scan_roots(&[RootSpec::new(RootKind::Ollama, &ollama)]);
    assert_eq!(report.ollama_manifest_refs.len(), 2);
    assert_eq!(report.references.ollama_blob_count, 2);
    assert_eq!(report.references.ollama_referenced_blob_count, 1);
    assert_eq!(report.references.ollama_unreferenced_blob_count, 1);
    assert_eq!(report.references.ollama_missing_blob_ref_count, 1);
}

#[test]
fn missing_roots_reported_without_aborting_valid_roots() {
    let tmp = TempDir::new().expect("tempdir");
    let valid = tmp.path().join("valid");
    let missing = tmp.path().join("does-not-exist");
    fs::create_dir_all(&valid).expect("valid");
    fs::write(valid.join("model.gguf"), b"hello").expect("write");

    let report = scan_roots(&[
        RootSpec::new(RootKind::LlamaCpp, &missing),
        RootSpec::new(RootKind::LmStudio, &valid),
    ]);

    assert_eq!(report.summary.root_count, 2);
    assert_eq!(report.summary.ok_root_count, 1);
    assert_eq!(report.summary.missing_or_error_root_count, 1);
    assert_eq!(report.summary.regular_file_count, 1);
    assert!(report.roots.iter().any(|r| r.status == RootStatus::Missing));
    assert!(report
        .errors
        .iter()
        .any(|e| e.kind == ScanErrorKind::MissingRoot));
}

#[test]
fn cli_json_deterministic_and_strictly_read_only() {
    let tmp = TempDir::new().expect("tempdir");
    let r1 = tmp.path().join("ollama");
    let r2 = tmp.path().join("llamacpp");
    fs::create_dir_all(&r1).expect("r1");
    fs::create_dir_all(&r2).expect("r2");
    fs::write(r1.join("dup.bin"), vec![0x12u8; 2048]).expect("dup1");
    fs::write(r2.join("dup.bin"), vec![0x12u8; 2048]).expect("dup2");

    let before = snapshot_tree(tmp.path());

    let arg1 = format!("ollama={}", r1.display());
    let arg2 = format!("llamacpp={}", r2.display());

    let out_a = bin_cmd()
        .args(["scan", "--json", "--root", &arg1, "--root", &arg2])
        .output()
        .expect("run scan a");
    assert!(out_a.status.success());

    let out_b = bin_cmd()
        .args(["scan", "--json", "--root", &arg2, "--root", &arg1])
        .output()
        .expect("run scan b");
    assert!(out_b.status.success());

    assert_eq!(out_a.stdout, out_b.stdout);

    let parsed: ScanReport = serde_json::from_slice(&out_a.stdout).expect("valid JSON report");
    assert_eq!(parsed.duplicate_groups.len(), 1);
    assert!(parsed
        .summary
        .upper_bound_note
        .contains("NOT a reclaimable space estimate"));

    let after = snapshot_tree(tmp.path());
    assert_eq!(before, after);
}

#[test]
fn cli_tui_falls_back_cleanly_without_tty_and_demo_has_no_side_effects() {
    let (demo_tmp, roots) = create_demo_fixture().expect("demo fixture");
    let demo_path = demo_tmp.path().to_path_buf();
    assert!(demo_path.exists());
    let first_root_arg = format!("{}={}", roots[0].kind, roots[0].path.display());

    let tui_out = bin_cmd()
        .args(["tui", "--root", &first_root_arg])
        .output()
        .expect("run tui non-tty");
    assert!(tui_out.status.success());
    let stdout = String::from_utf8_lossy(&tui_out.stdout);
    assert!(stdout.contains("ModelCache Lens Report (read-only)"));

    drop(demo_tmp);
    assert!(!demo_path.exists());

    let demo_out = bin_cmd()
        .args(["demo", "--json"])
        .output()
        .expect("run demo --json");
    assert!(demo_out.status.success());
    let parsed: ScanReport = serde_json::from_slice(&demo_out.stdout).expect("demo json");
    assert_eq!(parsed.summary.root_count, 4);
    assert!(!parsed.duplicate_groups.is_empty());
}

#[test]
fn cli_never_scans_without_explicit_roots() {
    let output = bin_cmd().arg("scan").output().expect("run scan");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--root"));
}

#[cfg(unix)]
#[test]
fn json_terminal_controls_are_escaped_and_round_trip() {
    let tmp = TempDir::new().unwrap();
    let name = "model\u{009b}2J\u{202e}.gguf";
    fs::write(tmp.path().join(name), b"payload").unwrap();
    let output = bin_cmd()
        .args(["scan", "--json", "--root"])
        .arg(format!("llamacpp={}", tmp.path().display()))
        .output()
        .unwrap();
    assert!(output.status.success());
    let raw = String::from_utf8(output.stdout).unwrap();
    assert!(!raw.contains('\u{009b}'));
    assert!(!raw.contains('\u{202e}'));
    let report: ScanReport = serde_json::from_str(&raw).unwrap();
    assert_eq!(report.files[0].rel_path, name);
}

#[test]
fn malformed_ollama_digest_is_not_treated_as_reference() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir_all(tmp.path().join("manifests")).unwrap();
    fs::write(
        tmp.path().join("manifests/test"),
        br#"{"config":{"digest":"sha256:a"}}"#,
    )
    .unwrap();
    let report = scan_roots(&[RootSpec::new(RootKind::Ollama, tmp.path())]);
    assert!(report.ollama_manifest_refs.is_empty());
    assert!(report
        .errors
        .iter()
        .any(|e| e.kind == ScanErrorKind::ManifestParseError));
}

#[test]
fn metadata_only_scan_reports_no_duplicate_claim_and_strict_errors() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("a.gguf"), b"same").unwrap();
    fs::write(tmp.path().join("b.gguf"), b"same").unwrap();
    let root = format!("llamacpp={}", tmp.path().display());
    let before = snapshot_tree(tmp.path());
    let out = bin_cmd()
        .args(["scan", "--quick", "--json", "--root", &root])
        .output()
        .unwrap();
    assert!(out.status.success());
    let r: ScanReport = serde_json::from_slice(&out.stdout).unwrap();
    assert!(!r.summary.duplicate_detection_performed);
    assert_eq!(r.summary.regular_file_count, 2);
    assert_eq!(r.summary.hashed_candidate_count, 0);
    assert!(r.duplicate_groups.is_empty());
    assert!(r.files.iter().all(|f| f.sha256.is_none()));
    assert!(r
        .summary
        .duplicated_known_allocated_bytes_upper_bound
        .is_none());
    let text = bin_cmd()
        .args(["tui", "--quick", "--root", &root])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&text.stdout).contains("not performed"));
    let missing = format!("hf={}", tmp.path().join("absent").display());
    let strict = bin_cmd()
        .args([
            "scan", "--quick", "--json", "--strict", "--root", &root, "--root", &missing,
        ])
        .output()
        .unwrap();
    assert!(!strict.status.success());
    let r: ScanReport = serde_json::from_slice(&strict.stdout).unwrap();
    assert_eq!(r.summary.ok_root_count, 1);
    assert_eq!(r.summary.error_count, 1);
    assert_eq!(before, snapshot_tree(tmp.path()));
}

#[test]
fn largest_inventory_limits_filters_and_ordering() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("z.gguf"), vec![0; 20]).unwrap();
    fs::write(tmp.path().join("a.gguf"), vec![1; 20]).unwrap();
    fs::write(tmp.path().join("small.gguf"), vec![2; 4]).unwrap();
    let root = format!("llamacpp={}", tmp.path().display());
    let out = bin_cmd()
        .args([
            "largest",
            "--root",
            &root,
            "--limit",
            "2",
            "--min-bytes",
            "5",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.find("a.gguf").unwrap() < text.find("z.gguf").unwrap());
    assert!(!text.contains("small.gguf"));
    let one = bin_cmd()
        .args(["largest", "--root", &root, "--limit", "1"])
        .output()
        .unwrap();
    let text = String::from_utf8(one.stdout).unwrap();
    assert!(text.contains("a.gguf"));
    assert!(!text.contains("z.gguf"));
}

#[test]
fn hf_shared_layout_identifies_payload_not_sidecars() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let id = format!("ab{}", "c".repeat(62));
    fs::create_dir_all(root.join("blobs/ab")).unwrap();
    fs::create_dir_all(root.join("blobs/ff")).unwrap();
    fs::create_dir_all(root.join("models--org--demo/blobs")).unwrap();
    fs::write(root.join("blobs/.huggingface-shared-blobs"), b"1").unwrap();
    fs::write(root.join(format!("blobs/ab/{id}")), b"payload").unwrap();
    fs::write(root.join(format!("blobs/ab/{id}.refs")), b"sidecar").unwrap();
    fs::write(root.join(format!("blobs/ab/{id}.lock")), b"").unwrap();
    fs::write(root.join(format!("blobs/ab/{id}.incomplete")), b"partial").unwrap();
    fs::write(root.join(format!("blobs/ff/{id}")), b"wrong prefix").unwrap();
    fs::write(root.join("models--org--demo/blobs/legacy"), b"older").unwrap();
    let report = scan_roots(&[RootSpec::new(RootKind::Hf, root)]);
    assert_eq!(report.summary.regular_file_count, 7);
    assert_eq!(report.references.hf_blob_count, 2);
    assert_eq!(report.references.hf_unreferenced_blob_count, 2);
    assert!(report
        .files
        .iter()
        .any(|f| f.rel_path == format!("blobs/ab/{id}") && f.is_hf_blob));
    assert!(
        !report
            .files
            .iter()
            .find(|f| f.rel_path.ends_with(".huggingface-shared-blobs"))
            .unwrap()
            .is_hf_blob
    );
}
#[cfg(unix)]
#[test]
fn hf_shared_chain_counts_snapshots_without_reading_symlink_payloads() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("hub");
    let id = format!("ab{}", "d".repeat(62));
    let target = format!("blobs/ab/{id}");
    fs::create_dir_all(root.join("blobs/ab")).unwrap();
    fs::write(root.join(&target), b"shared model").unwrap();
    fs::write(root.join("blobs/.huggingface-shared-blobs"), b"1").unwrap();
    for repo in ["models--org--one", "models--org--two"] {
        fs::create_dir_all(root.join(repo).join("blobs")).unwrap();
        fs::create_dir_all(root.join(repo).join("snapshots/rev")).unwrap();
        symlink(
            format!("../../{target}"),
            root.join(repo).join("blobs/etag"),
        )
        .unwrap();
        symlink(
            "../../blobs/etag",
            root.join(repo).join("snapshots/rev/model.gguf"),
        )
        .unwrap();
    }
    let outside = tmp.path().join("outside.gguf");
    fs::write(&outside, b"outside").unwrap();
    symlink(
        &outside,
        root.join("models--org--one/snapshots/rev/escape.gguf"),
    )
    .unwrap();
    let report = scan_roots(&[RootSpec::new(RootKind::Hf, &root)]);
    assert_eq!(report.references.hf_blob_count, 1);
    assert_eq!(report.references.hf_referenced_blob_count, 1);
    assert_eq!(report.references.hf_snapshot_ref_count, 2);
    let payload = report.files.iter().find(|f| f.rel_path == target).unwrap();
    assert_eq!(payload.referenced_by_count, 2);
    assert!(report
        .errors
        .iter()
        .any(|e| e.kind == ScanErrorKind::SymlinkOutsideRoot));
    assert_eq!(report.summary.regular_file_count, 2);
}

#[cfg(windows)]
#[test]
fn windows_cli_deduplicates_hardlinks_but_counts_distinct_copies() {
    let tmp = TempDir::new().expect("tempdir");
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let bytes = vec![0x5a; 12_345];
    let first = a.join("original.gguf");
    fs::write(&first, &bytes).unwrap();
    fs::hard_link(&first, b.join("alias.gguf")).unwrap();
    fs::write(b.join("copy.gguf"), &bytes).unwrap();
    let before = snapshot_tree(tmp.path());
    let a_root = format!("llamacpp={}", a.display());
    let b_root = format!("lmstudio={}", b.display());

    let quick = bin_cmd()
        .args([
            "scan", "--quick", "--json", "--root", &a_root, "--root", &b_root,
        ])
        .output()
        .unwrap();
    assert!(quick.status.success());
    let quick: ScanReport = serde_json::from_slice(&quick.stdout).unwrap();
    assert_eq!(quick.summary.regular_file_count, 3);
    assert_eq!(quick.summary.distinct_known_object_count, 2);
    assert_eq!(quick.summary.unknown_identity_file_count, 0);
    assert_eq!(quick.summary.hashed_candidate_count, 0);
    assert!(quick.files.iter().all(|f| f.sha256.is_none()));
    let find = |name: &str| quick.files.iter().find(|f| f.rel_path == name).unwrap();
    let original = find("original.gguf");
    let alias = find("alias.gguf");
    let copy = find("copy.gguf");
    assert_eq!(original.identity, alias.identity);
    assert_ne!(original.identity, copy.identity);
    let original_alloc = original.allocated_bytes.expect("Windows allocation");
    let copy_alloc = copy.allocated_bytes.expect("Windows allocation");
    assert!(original_alloc >= bytes.len() as u64);
    assert!(copy_alloc >= bytes.len() as u64);
    assert_eq!(alias.allocated_bytes, Some(original_alloc));
    assert_eq!(
        quick.summary.measured_allocated_bytes,
        Some(original_alloc + copy_alloc)
    );
    assert_eq!(
        quick.summary.total_entry_logical_bytes,
        3 * bytes.len() as u64
    );
    assert_eq!(
        quick.summary.unique_known_logical_bytes,
        2 * bytes.len() as u64
    );

    let full = bin_cmd()
        .args(["scan", "--json", "--root", &a_root, "--root", &b_root])
        .output()
        .unwrap();
    assert!(full.status.success());
    let full: ScanReport = serde_json::from_slice(&full.stdout).unwrap();
    assert_eq!(full.summary.error_count, 0);
    assert_eq!(full.summary.hashed_candidate_count, 2);
    assert_eq!(full.duplicate_groups.len(), 1);
    let group = &full.duplicate_groups[0];
    assert_eq!(group.entry_count, 3);
    assert_eq!(group.distinct_known_objects, 2);
    assert_eq!(
        group.duplicated_known_logical_bytes_upper_bound,
        bytes.len() as u64
    );
    assert_eq!(
        group.duplicated_known_allocated_bytes_upper_bound,
        Some(original_alloc.max(copy_alloc))
    );
    assert_eq!(before, snapshot_tree(tmp.path()));
}

#[test]
fn cli_cleanup_preview_and_non_terminal_interactive_refusal_are_read_only() {
    let tmp = TempDir::new().expect("tempdir");
    // Resolve the test-owned temp directory, since macOS may expose TMPDIR
    // through a system symlink. Production cleanup still rejects linked paths.
    let base = tmp.path().canonicalize().unwrap();
    let models = base.join("standalone");
    let recovery = base.join("recovery");
    fs::create_dir(&models).unwrap();
    fs::create_dir(&recovery).unwrap();
    let file = models.join("example.gguf");

    let mut gguf = b"GGUF".to_vec();
    gguf.extend(3u32.to_le_bytes());
    gguf.extend(1u64.to_le_bytes());
    gguf.extend(0u64.to_le_bytes());
    gguf.extend(1u64.to_le_bytes());
    gguf.push(b'x');
    gguf.extend(1u32.to_le_bytes());
    gguf.extend(1u64.to_le_bytes());
    gguf.extend(0u32.to_le_bytes());
    gguf.extend(0u64.to_le_bytes());
    gguf.resize(gguf.len().div_ceil(32) * 32, 0);
    gguf.extend(0f32.to_le_bytes());
    fs::write(&file, &gguf).unwrap();

    let args = [
        "cleanup".to_string(),
        "--root".to_string(),
        format!("llamacpp={}", models.display()),
        "--file".to_string(),
        file.display().to_string(),
        "--quarantine-dir".to_string(),
        recovery.display().to_string(),
    ];
    let before = snapshot_tree(&base);
    let preview = bin_cmd().args(&args).output().unwrap();
    assert!(preview.status.success(), "{:?}", preview);
    assert!(String::from_utf8_lossy(&preview.stdout).contains("Preview only"));
    assert!(String::from_utf8_lossy(&preview.stdout).contains("SHA-256:"));
    assert_eq!(snapshot_tree(&base), before);
    let refused = bin_cmd().args(&args).arg("--interactive").output().unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("requires a terminal"));
    assert_eq!(snapshot_tree(&base), before);
    assert_eq!(fs::read_dir(&recovery).unwrap().count(), 0);
}
