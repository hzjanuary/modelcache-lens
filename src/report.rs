use std::fmt::Write;

use crate::model::{FileIdentity, ScanReport, ScannedFile};
use crate::sanitize::{format_bytes, sanitize_for_terminal};

/// Serializes a scan report as deterministic pretty-printed JSON.
pub fn render_json_report(report: &ScanReport) -> Result<String, serde_json::Error> {
    // Escape raw C1/bidi controls as valid JSON escapes without changing decoded data.
    let json = serde_json::to_string_pretty(report)?;
    let mut safe = String::with_capacity(json.len());
    for ch in json.chars() {
        if matches!(ch, '\u{007f}'..='\u{009f}' | '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            let _ = write!(&mut safe, "\\u{:04x}", ch as u32);
        } else {
            safe.push(ch);
        }
    }
    Ok(safe)
}

/// Formats a human-readable, control-character-safe terminal report.
pub fn render_text_report(report: &ScanReport) -> String {
    let mut out = String::new();
    let s = &report.summary;

    let _ = writeln!(&mut out, "ModelCache Lens Report (read-only)");
    let _ = writeln!(&mut out, "===================================");
    let _ = writeln!(
        &mut out,
        "Roots: {} total ({} ok, {} missing/error)",
        s.root_count, s.ok_root_count, s.missing_or_error_root_count
    );
    let _ = writeln!(
        &mut out,
        "Regular files: {} (distinct known objects: {}, unknown identity: {})",
        s.regular_file_count, s.distinct_known_object_count, s.unknown_identity_file_count
    );
    let _ = writeln!(
        &mut out,
        "Logical bytes (entries): {} ({} bytes)",
        format_bytes(s.total_entry_logical_bytes),
        s.total_entry_logical_bytes
    );
    let alloc_str = match s.measured_allocated_bytes {
        Some(bytes) => format!("{} ({bytes} bytes)", format_bytes(bytes)),
        None => "null (identity or allocation unavailable)".to_string(),
    };
    let _ = writeln!(&mut out, "Measured allocated bytes: {alloc_str}");
    if s.duplicate_detection_performed {
        let _ = writeln!(
            &mut out,
            "Exact duplicate groups: {} (hashed same-size candidates: {})",
            s.duplicate_group_count, s.hashed_candidate_count
        );
        let _ = writeln!(
            &mut out,
            "Duplicated known-object upper bound (logical): {} ({} bytes)",
            format_bytes(s.duplicated_known_logical_bytes_upper_bound),
            s.duplicated_known_logical_bytes_upper_bound
        );
        if let Some(alloc_ub) = s.duplicated_known_allocated_bytes_upper_bound {
            let _ = writeln!(
                &mut out,
                "Duplicated known-object upper bound (allocated): {} ({alloc_ub} bytes)",
                format_bytes(alloc_ub)
            );
        }
    } else {
        let _ = writeln!(
            &mut out,
            "Exact duplicate detection: not performed (quick mode)"
        );
    }
    let _ = writeln!(
        &mut out,
        "Note: {}",
        sanitize_for_terminal(&s.upper_bound_note)
    );
    let _ = writeln!(
        &mut out,
        "Skipped: {} symlinks, {} special files | Errors: {}",
        s.skipped_symlinks, s.skipped_special_files, s.error_count
    );
    let _ = writeln!(&mut out);

    let _ = writeln!(&mut out, "Roots:");
    for r in &report.roots {
        let display_path =
            sanitize_for_terminal(r.canonical_path.as_deref().unwrap_or(&r.input_path));
        let alloc = r
            .measured_allocated_bytes
            .map(format_bytes)
            .unwrap_or_else(|| "null".to_string());
        let _ = writeln!(
            &mut out,
            "  [{}] kind={} status={} files={} logical={} alloc={} path={}",
            r.root_index,
            r.kind,
            r.status.as_str(),
            r.regular_file_count,
            format_bytes(r.total_entry_logical_bytes),
            alloc,
            display_path
        );
    }
    let _ = writeln!(&mut out);

    let _ = writeln!(&mut out, "Exact Duplicate Groups:");
    if !s.duplicate_detection_performed {
        let _ = writeln!(&mut out, "  (not checked)");
    } else if report.duplicate_groups.is_empty() {
        let _ = writeln!(&mut out, "  (none)");
    } else {
        for group in &report.duplicate_groups {
            let short_sha = &group.sha256[..group.sha256.len().min(16)];
            let _ = writeln!(
                &mut out,
                "  sha256={short_sha}... size={} entries={} known_objects={} unknown_ids={} known_upper_bound={}",
                format_bytes(group.logical_bytes),
                group.entry_count,
                group.distinct_known_objects,
                group.unknown_identity_entries,
                format_bytes(group.duplicated_known_logical_bytes_upper_bound)
            );
            for entry in &group.entries {
                let id_str = match entry.identity {
                    FileIdentity::Known { dev, ino } => format!("dev={dev},ino={ino}"),
                    FileIdentity::Unknown => "unknown".to_string(),
                };
                let _ = writeln!(
                    &mut out,
                    "    - [{}] {}:{} ({id_str})",
                    entry.root_index,
                    entry.root_kind,
                    sanitize_for_terminal(&entry.rel_path)
                );
            }
        }
    }
    let _ = writeln!(&mut out);

    let refs = &report.references;
    let _ = writeln!(&mut out, "References:");
    let _ = writeln!(
        &mut out,
        "  HF snapshots: {} refs | HF blobs: {} total ({} referenced, {} unreferenced)",
        refs.hf_snapshot_ref_count,
        refs.hf_blob_count,
        refs.hf_referenced_blob_count,
        refs.hf_unreferenced_blob_count
    );
    let _ = writeln!(
        &mut out,
        "  Ollama manifests: {} digest refs ({} missing blobs) | Ollama blobs: {} total ({} referenced, {} unreferenced)",
        refs.ollama_manifest_ref_count,
        refs.ollama_missing_blob_ref_count,
        refs.ollama_blob_count,
        refs.ollama_referenced_blob_count,
        refs.ollama_unreferenced_blob_count
    );
    let _ = writeln!(&mut out, "  Note: {}", sanitize_for_terminal(&refs.note));

    if !report.errors.is_empty() {
        let _ = writeln!(&mut out);
        let _ = writeln!(&mut out, "Errors:");
        for err in &report.errors {
            let _ = writeln!(
                &mut out,
                "  [{}] {}: {} ({})",
                err.root_index,
                err.kind.as_str(),
                sanitize_for_terminal(&err.path),
                sanitize_for_terminal(&err.message)
            );
        }
    }

    out
}

/// Sort regular file entries by descending logical size with deterministic ties.
/// Hardlinks and overlapping roots may appear more than once; these are not disk savings.
pub fn largest_files(report: &ScanReport) -> Vec<&ScannedFile> {
    let mut files: Vec<_> = report.files.iter().collect();
    files.sort_by(|a, b| {
        b.logical_bytes
            .cmp(&a.logical_bytes)
            .then_with(|| a.root_index.cmp(&b.root_index))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    files
}

/// Compact metadata-only inventory of the largest regular file entries.
pub fn render_largest_files(report: &ScanReport, limit: usize, min_bytes: u64) -> String {
    let mut out = String::from("Largest file entries (logical size; read-only)\n");
    let _ = writeln!(
        &mut out,
        "File entries only; hardlinks may repeat; not reclaimable space."
    );
    let _ = writeln!(
        &mut out,
        "Roots: {}/{} ok | Errors: {}",
        report.summary.ok_root_count, report.summary.root_count, report.summary.error_count
    );
    for root in &report.roots {
        let _ = writeln!(
            &mut out,
            "Root [{}] {}: {}",
            root.root_index,
            root.kind,
            sanitize_for_terminal(root.canonical_path.as_deref().unwrap_or(&root.input_path))
        );
    }
    for file in largest_files(report)
        .into_iter()
        .filter(|f| f.logical_bytes >= min_bytes)
        .take(limit)
    {
        let _ = writeln!(
            &mut out,
            "{:>12} [{}] {}:{}",
            format_bytes(file.logical_bytes),
            file.root_index,
            file.root_kind,
            sanitize_for_terminal(&file.rel_path)
        );
    }
    for err in &report.errors {
        let _ = writeln!(
            &mut out,
            "Error [{}] {}: {} ({})",
            err.root_index,
            err.kind.as_str(),
            sanitize_for_terminal(&err.path),
            sanitize_for_terminal(&err.message)
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{create_demo_fixture, scan_roots};

    #[test]
    fn text_allocation_label_matches_known_or_unavailable_value() {
        let (_tmp, roots) = create_demo_fixture().expect("demo fixture");
        let mut report = scan_roots(&roots);
        report.summary.measured_allocated_bytes = Some(4096);
        let known = render_text_report(&report);
        assert!(known.contains(&format!(
            "Measured allocated bytes: {} (4096 bytes)",
            format_bytes(4096)
        )));
        assert!(!known.contains("Unix blocks*512"));
        report.summary.measured_allocated_bytes = None;
        let unknown = render_text_report(&report);
        assert!(
            unknown.contains("Measured allocated bytes: null (identity or allocation unavailable)")
        );
        assert!(!unknown.contains("not measured on this platform"));
    }
}
