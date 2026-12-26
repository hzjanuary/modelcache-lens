use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use modelcache_lens::compare::{ComparisonStatus, DuplicateStatus};
use modelcache_lens::{
    compare_reports, render_json_report, scan_roots, scan_roots_with_duplicates, FileIdentity,
    RootKind, RootSpec, ScanError, ScanErrorKind, ScanReport,
};
use serde_json::{json, Value};
use tempfile::TempDir;

fn cmd() -> Command {
    Command::new(env!("CARGO_BIN_EXE_modelcache-lens"))
}

fn save(path: &Path, report: &ScanReport) {
    fs::write(path, render_json_report(report).unwrap()).unwrap();
}

fn cli_compare(before: &Path, after: &Path, json: bool) -> Output {
    let mut c = cmd();
    c.arg("compare").arg(before).arg(after);
    if json {
        c.arg("--json");
    }
    c.output().unwrap()
}

#[test]
fn compares_actual_saved_reports_without_reopening_cache_paths() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("cache");
    fs::create_dir(&root).unwrap();
    let root_arg = format!("llamacpp={}", root.display());
    fs::write(root.join("a.gguf"), b"same").unwrap();

    let before = tmp.path().join("before.json");
    let after = tmp.path().join("after.json");
    let first = cmd()
        .args(["scan", "--json", "--root", &root_arg])
        .output()
        .unwrap();
    assert!(first.status.success());
    fs::write(&before, &first.stdout).unwrap();
    fs::write(root.join("b.gguf"), b"same").unwrap();
    let second = cmd()
        .args(["scan", "--json", "--root", &root_arg])
        .output()
        .unwrap();
    assert!(second.status.success());
    fs::write(&after, &second.stdout).unwrap();

    // The cache paths no longer exist, but the archived measurements still do.
    fs::remove_dir_all(&root).unwrap();
    let result = cli_compare(&before, &after, true);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let value: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(value["roots_comparable"], true);
    assert_eq!(
        value["regular_file_count"],
        json!({"before":1,"after":2,"delta":1})
    );
    assert_eq!(
        value["total_entry_logical_bytes"],
        json!({"before":4,"after":8,"delta":4})
    );
    assert_eq!(value["duplicate_status"], "comparable");
    assert_eq!(
        value["duplicate_group_count"],
        json!({"before":0,"after":1,"delta":1})
    );
    assert_eq!(value["roots"][0]["status"], "comparable");
    assert_eq!(result.stdout, cli_compare(&before, &after, true).stdout);
    let text = String::from_utf8(cli_compare(&before, &after, false).stdout).unwrap();
    assert!(text.contains("offline, read-only"));
    assert!(text.contains("Logical entry bytes: 4 -> 8 (+4)"));
    assert!(text.contains("not physical disk savings"));
    assert_eq!(fs::read(&before).unwrap(), first.stdout);
    assert_eq!(fs::read(&after).unwrap(), second.stdout);
    assert!(!root.exists());
}

#[test]
fn missing_root_is_not_an_empty_cache_and_other_root_can_still_compare() {
    let tmp = TempDir::new().unwrap();
    let missing = tmp.path().join("missing");
    let valid = tmp.path().join("valid");
    fs::create_dir(&missing).unwrap();
    fs::create_dir(&valid).unwrap();
    fs::write(missing.join("one.gguf"), b"before").unwrap();
    fs::write(valid.join("one.gguf"), b"before").unwrap();
    let specs = [
        RootSpec::new(RootKind::Hf, &missing),
        RootSpec::new(RootKind::LlamaCpp, &valid),
    ];
    let before = scan_roots(&specs);
    fs::remove_dir_all(&missing).unwrap();
    fs::write(valid.join("one.gguf"), b"after").unwrap();
    let after = scan_roots(&specs);
    let result = compare_reports(&before, &after).unwrap();
    assert!(!result.roots_comparable);
    assert_eq!(result.total_entry_logical_bytes, None);
    assert_eq!(result.duplicate_status, DuplicateStatus::IncompatibleRoots);
    let missing = &result.roots[0];
    assert_eq!(missing.status, ComparisonStatus::RootUnavailable);
    assert_eq!(missing.total_entry_logical_bytes, None);
    assert_eq!(
        missing.after[0].status,
        modelcache_lens::RootStatus::Missing
    );
    assert_eq!(missing.after[0].error_count, 1);
    assert_eq!(result.roots[1].status, ComparisonStatus::Comparable);
    assert_eq!(result.roots[1].total_entry_logical_bytes.unwrap().delta, -1);
}

#[test]
fn absent_in_report_is_distinct_from_a_recorded_missing_root() {
    let tmp = TempDir::new().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let before = scan_roots(&[RootSpec::new(RootKind::Hf, &a)]);
    let after = scan_roots(&[RootSpec::new(RootKind::Hf, &b)]);
    let result = compare_reports(&before, &after).unwrap();
    assert!(!result.roots_comparable);
    assert_eq!(result.roots[0].status, ComparisonStatus::NotInAfter);
    assert_eq!(result.roots[1].status, ComparisonStatus::NotInBefore);
    assert!(result.roots[0].after.is_empty());
    assert!(result.roots[1].before.is_empty());
    assert_eq!(result.regular_file_count, None);
}

#[test]
fn canonical_path_mismatch_and_repeated_root_are_incompatible() {
    let tmp = TempDir::new().unwrap();
    let spec = RootSpec::new(RootKind::Hf, tmp.path());
    let before = scan_roots(std::slice::from_ref(&spec));
    let mut after = before.clone();
    after.roots[0].canonical_path = Some("different recorded destination".to_owned());
    let result = compare_reports(&before, &after).unwrap();
    assert_eq!(
        result.roots[0].status,
        ComparisonStatus::IncompatibleCanonicalPath
    );
    assert!(!result.roots_comparable);
    let repeated = scan_roots(&[spec.clone(), spec]);
    let result = compare_reports(&before, &repeated).unwrap();
    assert_eq!(result.roots[0].status, ComparisonStatus::AmbiguousRoot);
    assert_eq!(result.roots[0].after.len(), 2);
    assert_eq!(result.regular_file_count, None);
}

#[test]
fn recorded_errors_suppress_deltas_even_when_root_status_is_ok() {
    let tmp = TempDir::new().unwrap();
    let before = scan_roots(&[RootSpec::new(RootKind::Hf, tmp.path())]);
    let mut after = before.clone();
    after.errors.push(ScanError {
        root_index: 0,
        path: "fixture".into(),
        kind: ScanErrorKind::ReadDirError,
        message: "failed read".into(),
    });
    after.summary.error_count += 1;
    let result = compare_reports(&before, &after).unwrap();
    assert_eq!(result.roots[0].status, ComparisonStatus::ScanErrors);
    assert_eq!(result.roots[0].after[0].error_count, 1);
    assert!(!result.roots_comparable);
    assert_eq!(result.total_entry_logical_bytes, None);
    assert_eq!(result.duplicate_group_count, None);
}

#[test]
fn quick_mode_is_not_evidence_of_absent_duplicates() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("a"), b"x").unwrap();
    fs::write(tmp.path().join("b"), b"x").unwrap();
    let spec = [RootSpec::new(RootKind::LlamaCpp, tmp.path())];
    let before = scan_roots(&spec);
    let after = scan_roots_with_duplicates(&spec, false);
    assert_eq!(before.summary.duplicate_group_count, 1);
    let comparison = compare_reports(&before, &after).unwrap();
    assert!(comparison.roots_comparable);
    assert_eq!(comparison.regular_file_count.unwrap().delta, 0);
    assert_eq!(comparison.duplicate_group_count, None);
    assert_eq!(comparison.duplicate_status, DuplicateStatus::NotPerformed);
    assert!(comparison.before_duplicate_detection_performed);
    assert!(!comparison.after_duplicate_detection_performed);
    assert_eq!(
        compare_reports(&after, &after).unwrap().duplicate_status,
        DuplicateStatus::NotPerformed
    );
}

#[test]
fn accounting_change_and_unknown_allocations_do_not_produce_deltas() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("a"), b"x").unwrap();
    let before = scan_roots(&[RootSpec::new(RootKind::Hf, tmp.path())]);
    let mut after = before.clone();
    after.files[0].allocated_bytes = None;
    after.files[0].identity = FileIdentity::Unknown;
    let result = compare_reports(&before, &after).unwrap();
    assert_eq!(result.measured_allocated_bytes, None);
    assert_eq!(result.roots[0].measured_allocated_bytes, None);
    after = before.clone();
    after.summary.upper_bound_note = "different accounting policy".into();
    let result = compare_reports(&before, &after).unwrap();
    assert_eq!(
        result.duplicate_status,
        DuplicateStatus::IncompatibleAccounting
    );
    assert_eq!(result.duplicate_group_count, None);
    assert_eq!(result.measured_allocated_bytes, None);
    assert_eq!(result.roots[0].measured_allocated_bytes, None);
}

#[test]
fn unsupported_or_inconsistent_saved_json_fails_closed() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("cache");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("a"), b"x").unwrap();
    let report = scan_roots(&[RootSpec::new(RootKind::Hf, &root)]);
    let before = tmp.path().join("before.json");
    let after = tmp.path().join("after.json");
    save(&before, &report);
    fs::write(&after, "{").unwrap();
    let result = cli_compare(&before, &after, true);
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("invalid scan JSON"));

    let mut wrong = report.clone();
    wrong.schema_version += 1;
    save(&after, &wrong);
    let result = cli_compare(&before, &after, true);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("unsupported scan schema version"));

    wrong = report.clone();
    wrong.summary.total_entry_logical_bytes += 1;
    save(&after, &wrong);
    assert!(!cli_compare(&before, &after, true).status.success());
    wrong = report.clone();
    wrong.files[0].root_index = 99;
    save(&after, &wrong);
    assert!(!cli_compare(&before, &after, true).status.success());
    assert!(!cli_compare(&before, &root, true).status.success());
    assert!(
        !cli_compare(&before, &tmp.path().join("not-found.json"), true)
            .status
            .success()
    );
}

#[test]
fn legacy_schema_one_reports_without_quick_flag_are_full_scan_reports() {
    let tmp = TempDir::new().unwrap();
    let report = scan_roots(&[RootSpec::new(RootKind::Hf, tmp.path())]);
    let before = tmp.path().join("before.json");
    let after = tmp.path().join("after.json");
    save(&after, &report);
    let mut legacy = serde_json::to_value(&report).unwrap();
    legacy["summary"]
        .as_object_mut()
        .unwrap()
        .remove("duplicate_detection_performed");
    fs::write(&before, serde_json::to_string(&legacy).unwrap()).unwrap();
    let result = cli_compare(&before, &after, true);
    assert!(result.status.success());
    let value: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(value["before_duplicate_detection_performed"], true);
    assert_eq!(value["duplicate_status"], "comparable");
}

#[test]
fn saved_report_labels_cannot_inject_terminal_controls() {
    let tmp = TempDir::new().unwrap();
    let mut report = scan_roots(&[RootSpec::new(RootKind::Hf, tmp.path())]);
    let unsafe_label = "cache\u{009b}2J\u{202e}";
    report.roots[0].input_path = unsafe_label.into();
    report.roots[0].canonical_path = Some(unsafe_label.into());
    let before = tmp.path().join("before.json");
    let after = tmp.path().join("after.json");
    save(&before, &report);
    save(&after, &report);
    for json in [false, true] {
        let result = cli_compare(&before, &after, json);
        assert!(result.status.success());
        let raw = String::from_utf8(result.stdout).unwrap();
        assert!(!raw.contains('\u{009b}'));
        assert!(!raw.contains('\u{202e}'));
        if json {
            let value: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(value["roots"][0]["input_path"], unsafe_label);
        }
    }
}

#[test]
fn root_indexes_are_not_used_as_snapshot_identity() {
    let tmp = TempDir::new().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    fs::write(a.join("a"), b"x").unwrap();
    fs::write(b.join("b"), b"yy").unwrap();
    let before = scan_roots(&[
        RootSpec::new(RootKind::LlamaCpp, &a),
        RootSpec::new(RootKind::LlamaCpp, &b),
    ]);
    let mut after = before.clone();
    after.roots.reverse();
    for root in &mut after.roots {
        root.root_index = 1 - root.root_index;
    }
    for file in &mut after.files {
        file.root_index = 1 - file.root_index;
    }
    let result = compare_reports(&before, &after).unwrap();
    assert!(result.roots_comparable);
    assert_eq!(result.roots[0].total_entry_logical_bytes.unwrap().delta, 0);
    assert_eq!(result.roots[1].total_entry_logical_bytes.unwrap().delta, 0);
    assert_eq!(result.roots[0].total_entry_logical_bytes.unwrap().before, 1);
    assert_eq!(result.roots[1].total_entry_logical_bytes.unwrap().before, 2);
}

#[test]
fn signed_delta_can_represent_the_full_unsigned_byte_range() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("a"), b"").unwrap();
    let after = scan_roots(&[RootSpec::new(RootKind::LlamaCpp, tmp.path())]);
    let mut before = after.clone();
    before.files[0].logical_bytes = u64::MAX;
    before.roots[0].total_entry_logical_bytes = u64::MAX;
    before.summary.total_entry_logical_bytes = u64::MAX;
    let comparison = compare_reports(&before, &after).unwrap();
    assert_eq!(
        comparison.total_entry_logical_bytes.unwrap().delta,
        -i128::from(u64::MAX)
    );
    let rendered = modelcache_lens::render_json_comparison(&comparison).unwrap();
    assert!(rendered.contains("\"delta\": -18446744073709551615"));
}

#[test]
fn historical_schema_one_accounting_note_preserves_logical_deltas_only() {
    // The exact pre-Windows-accounting note from the v0.2.0 scan schema.
    const OLD_ACCOUNTING: &str = "Upper bound counts only duplicated distinct known-file \
objects (Unix dev/ino); unknown identities are excluded, CoW/reflink sharing is not measured, \
and this is NOT a reclaimable space estimate.";

    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("cache");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("a.gguf"), b"old").unwrap();

    let spec = [RootSpec::new(RootKind::LlamaCpp, &root)];
    let mut before = scan_roots(&spec);
    before.summary.upper_bound_note = OLD_ACCOUNTING.into();
    let old_path = tmp.path().join("old.json");
    save(&old_path, &before);

    fs::write(root.join("b.gguf"), b"new!").unwrap();
    let after = scan_roots(&spec);
    assert_ne!(after.summary.upper_bound_note, OLD_ACCOUNTING);
    let new_path = tmp.path().join("new.json");
    save(&new_path, &after);

    let result = cli_compare(&old_path, &new_path, true);
    assert!(result.status.success());
    let result: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(result["roots_comparable"], true);
    assert_eq!(result["regular_file_count"]["delta"], 1);
    assert_eq!(result["total_entry_logical_bytes"]["delta"], 4);
    assert_eq!(result["roots"][0]["total_entry_logical_bytes"]["delta"], 4);
    assert_eq!(result["duplicate_status"], "incompatible_accounting");
    assert!(result["duplicate_group_count"].is_null());
    assert!(result["measured_allocated_bytes"].is_null());
    assert!(result["roots"][0]["measured_allocated_bytes"].is_null());
}
