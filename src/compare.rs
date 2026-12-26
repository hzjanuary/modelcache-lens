//! Offline comparison of two JSON scan reports. Paths recorded in reports are
//! labels, never paths to open or canonicalize.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::Path;

use serde::Serialize;

use crate::model::{RootKind, RootStatus, RootSummary, ScanReport, SCHEMA_VERSION};
use crate::sanitize::sanitize_for_terminal;

const COMPARISON_NOTE: &str = "Deltas describe recorded file entries, not physical disk savings, content changes or safe deletions. Matching recorded paths does not prove the same machine or filesystem. Allocation deltas require complete recorded identity/allocation measurements and identical accounting notes.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonStatus {
    Comparable,
    NotInBefore,
    NotInAfter,
    RootUnavailable,
    IncompatibleCanonicalPath,
    ScanErrors,
    AmbiguousRoot,
}

impl ComparisonStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Comparable => "comparable",
            Self::NotInBefore => "not supplied in before report",
            Self::NotInAfter => "not supplied in after report",
            Self::RootUnavailable => "missing/error root",
            Self::IncompatibleCanonicalPath => "incompatible canonical paths",
            Self::ScanErrors => "scan errors (possibly partial)",
            Self::AmbiguousRoot => "ambiguous repeated root",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateStatus {
    Comparable,
    NotPerformed,
    IncompatibleRoots,
    IncompatibleAccounting,
}

impl DuplicateStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Comparable => "comparable",
            Self::NotPerformed => "not performed in one or both reports",
            Self::IncompatibleRoots => "incompatible or incomplete roots",
            Self::IncompatibleAccounting => "different accounting notes",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MetricDelta {
    pub before: u64,
    pub after: u64,
    /// Signed after minus before, wide enough for every u64 input.
    pub delta: i128,
}

impl MetricDelta {
    fn new(before: u64, after: u64) -> Self {
        Self {
            before,
            after,
            delta: i128::from(after) - i128::from(before),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RootObservation {
    pub canonical_path: Option<String>,
    pub status: RootStatus,
    pub error_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RootComparison {
    pub kind: RootKind,
    pub input_path: String,
    /// Repeated input keys are represented explicitly, not paired arbitrarily.
    pub before: Vec<RootObservation>,
    pub after: Vec<RootObservation>,
    pub status: ComparisonStatus,
    pub regular_file_count: Option<MetricDelta>,
    pub total_entry_logical_bytes: Option<MetricDelta>,
    pub measured_allocated_bytes: Option<MetricDelta>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportComparison {
    pub comparison_schema_version: u32,
    pub scan_schema_version: u32,
    pub roots_comparable: bool,
    pub before_error_count: usize,
    pub after_error_count: usize,
    pub before_duplicate_detection_performed: bool,
    pub after_duplicate_detection_performed: bool,
    pub duplicate_status: DuplicateStatus,
    pub regular_file_count: Option<MetricDelta>,
    pub total_entry_logical_bytes: Option<MetricDelta>,
    pub measured_allocated_bytes: Option<MetricDelta>,
    pub duplicate_group_count: Option<MetricDelta>,
    pub roots: Vec<RootComparison>,
    pub note: String,
}

/// Opens only the explicitly supplied JSON report, not any cache path inside it.
pub fn load_scan_report(path: &Path) -> Result<ScanReport, String> {
    let display_path = sanitize_for_terminal(&path.to_string_lossy());
    let metadata =
        fs::metadata(path).map_err(|err| format!("cannot read report {display_path}: {err}"))?;
    if !metadata.is_file() {
        return Err(format!("report is not a regular file: {display_path}"));
    }
    let file =
        File::open(path).map_err(|err| format!("cannot open report {display_path}: {err}"))?;
    let report: ScanReport = serde_json::from_reader(BufReader::new(file)).map_err(|err| {
        format!(
            "invalid scan JSON in {display_path}: {}",
            sanitize_for_terminal(&err.to_string())
        )
    })?;
    validate_report(&report).map_err(|err| format!("invalid report {display_path}: {err}"))?;
    Ok(report)
}

/// Check the structural invariants that affect comparison. This is not proof
/// that a saved report is authentic or that its measurements were correct.
fn validate_report(report: &ScanReport) -> Result<(), String> {
    if report.schema_version != SCHEMA_VERSION {
        return Err(format!(
            "unsupported scan schema version {}; expected {}",
            report.schema_version, SCHEMA_VERSION
        ));
    }

    let mut by_index = BTreeMap::new();
    for root in &report.roots {
        if root.root_index >= report.roots.len() || by_index.insert(root.root_index, root).is_some()
        {
            return Err("invalid or repeated root_index".into());
        }
        if root.status == RootStatus::Ok && root.canonical_path.as_deref().is_none_or(str::is_empty)
        {
            return Err("ok root lacks a canonical path".into());
        }
    }

    let mut file_totals = BTreeMap::<usize, (usize, u64)>::new();
    for file in &report.files {
        let root = by_index
            .get(&file.root_index)
            .ok_or("file references an unknown root_index")?;
        if root.kind != file.root_kind || root.status != RootStatus::Ok {
            return Err("file references an incompatible root".into());
        }
        let totals = file_totals.entry(file.root_index).or_default();
        totals.0 += 1;
        totals.1 = totals.1.saturating_add(file.logical_bytes);
    }
    for root in &report.roots {
        let actual = file_totals
            .get(&root.root_index)
            .copied()
            .unwrap_or_default();
        if actual != (root.regular_file_count, root.total_entry_logical_bytes) {
            return Err("root file totals do not match recorded files".into());
        }
    }
    if report
        .errors
        .iter()
        .any(|err| !by_index.contains_key(&err.root_index))
    {
        return Err("error references an unknown root_index".into());
    }

    let s = &report.summary;
    let ok_roots = report
        .roots
        .iter()
        .filter(|r| r.status == RootStatus::Ok)
        .count();
    let logical = report.roots.iter().fold(0u64, |sum, r| {
        sum.saturating_add(r.total_entry_logical_bytes)
    });
    if s.root_count != report.roots.len()
        || s.ok_root_count != ok_roots
        || s.missing_or_error_root_count != report.roots.len() - ok_roots
        || s.error_count != report.errors.len()
        || s.regular_file_count != report.files.len()
        || s.total_entry_logical_bytes != logical
        || s.duplicate_group_count != report.duplicate_groups.len()
        || (!s.duplicate_detection_performed
            && (!report.duplicate_groups.is_empty() || s.hashed_candidate_count != 0))
    {
        return Err("summary totals do not match recorded scan data".into());
    }
    if report.roots.is_empty() {
        return Err("scan report has no explicit roots".into());
    }
    Ok(())
}

type RootKey = (RootKind, String);

fn by_root(report: &ScanReport) -> BTreeMap<RootKey, Vec<&RootSummary>> {
    let mut roots = BTreeMap::<_, Vec<_>>::new();
    for root in &report.roots {
        roots
            .entry((root.kind, root.input_path.clone()))
            .or_default()
            .push(root);
    }
    roots
}

fn error_counts(report: &ScanReport) -> BTreeMap<usize, usize> {
    let mut counts = BTreeMap::new();
    for err in &report.errors {
        *counts.entry(err.root_index).or_insert(0) += 1;
    }
    counts
}

fn observations(roots: &[&RootSummary], counts: &BTreeMap<usize, usize>) -> Vec<RootObservation> {
    roots
        .iter()
        .map(|r| RootObservation {
            canonical_path: r.canonical_path.clone(),
            status: r.status,
            error_count: counts.get(&r.root_index).copied().unwrap_or(0),
        })
        .collect()
}

fn incomplete_allocation_roots(report: &ScanReport) -> BTreeSet<usize> {
    report
        .files
        .iter()
        .filter(|f| {
            f.allocated_bytes.is_none() || matches!(f.identity, crate::model::FileIdentity::Unknown)
        })
        .map(|f| f.root_index)
        .collect()
}

fn comparable_allocation(
    before: Option<u64>,
    after: Option<u64>,
    complete: bool,
) -> Option<MetricDelta> {
    if complete {
        Some(MetricDelta::new(before?, after?))
    } else {
        None
    }
}

/// Compare recorded snapshots without accessing any cache. Comparability uses
/// exact recorded strings; it does not infer path equivalence across machines.
pub fn compare_reports(
    before: &ScanReport,
    after: &ScanReport,
) -> Result<ReportComparison, String> {
    validate_report(before).map_err(|err| format!("before report: {err}"))?;
    validate_report(after).map_err(|err| format!("after report: {err}"))?;

    let before_roots = by_root(before);
    let after_roots = by_root(after);
    let keys: BTreeSet<_> = before_roots
        .keys()
        .chain(after_roots.keys())
        .cloned()
        .collect();
    let before_errors = error_counts(before);
    let after_errors = error_counts(after);
    let same_accounting = before.summary.upper_bound_note == after.summary.upper_bound_note;
    let before_incomplete_alloc = incomplete_allocation_roots(before);
    let after_incomplete_alloc = incomplete_allocation_roots(after);

    let mut roots = Vec::with_capacity(keys.len());
    for (kind, input_path) in keys {
        let key = (kind, input_path.clone());
        let b = before_roots.get(&key).map_or(&[][..], Vec::as_slice);
        let a = after_roots.get(&key).map_or(&[][..], Vec::as_slice);
        let b_obs = observations(b, &before_errors);
        let a_obs = observations(a, &after_errors);
        let status = match (b, a) {
            _ if b.len() > 1 || a.len() > 1 => ComparisonStatus::AmbiguousRoot,
            ([], _) => ComparisonStatus::NotInBefore,
            (_, []) => ComparisonStatus::NotInAfter,
            ([b], [a]) if b.status != RootStatus::Ok || a.status != RootStatus::Ok => {
                ComparisonStatus::RootUnavailable
            }
            ([b], [a]) if b.canonical_path != a.canonical_path => {
                ComparisonStatus::IncompatibleCanonicalPath
            }
            ([_], [_]) if b_obs[0].error_count != 0 || a_obs[0].error_count != 0 => {
                ComparisonStatus::ScanErrors
            }
            ([_], [_]) => ComparisonStatus::Comparable,
            _ => unreachable!("all root multiplicities covered"),
        };

        let mut row = RootComparison {
            kind,
            input_path,
            before: b_obs,
            after: a_obs,
            status,
            regular_file_count: None,
            total_entry_logical_bytes: None,
            measured_allocated_bytes: None,
        };
        if status == ComparisonStatus::Comparable {
            let (b, a) = (b[0], a[0]);
            row.regular_file_count = Some(MetricDelta::new(
                b.regular_file_count as u64,
                a.regular_file_count as u64,
            ));
            row.total_entry_logical_bytes = Some(MetricDelta::new(
                b.total_entry_logical_bytes,
                a.total_entry_logical_bytes,
            ));
            row.measured_allocated_bytes = comparable_allocation(
                b.measured_allocated_bytes,
                a.measured_allocated_bytes,
                same_accounting
                    && !before_incomplete_alloc.contains(&b.root_index)
                    && !after_incomplete_alloc.contains(&a.root_index),
            );
        }
        roots.push(row);
    }

    let roots_comparable = roots
        .iter()
        .all(|r| r.status == ComparisonStatus::Comparable);
    let b = &before.summary;
    let a = &after.summary;
    let both_duplicates = b.duplicate_detection_performed && a.duplicate_detection_performed;
    let duplicate_status = if !both_duplicates {
        DuplicateStatus::NotPerformed
    } else if !roots_comparable {
        DuplicateStatus::IncompatibleRoots
    } else if !same_accounting {
        DuplicateStatus::IncompatibleAccounting
    } else {
        DuplicateStatus::Comparable
    };

    Ok(ReportComparison {
        comparison_schema_version: 1,
        scan_schema_version: SCHEMA_VERSION,
        roots_comparable,
        before_error_count: b.error_count,
        after_error_count: a.error_count,
        before_duplicate_detection_performed: b.duplicate_detection_performed,
        after_duplicate_detection_performed: a.duplicate_detection_performed,
        duplicate_status,
        regular_file_count: roots_comparable
            .then(|| MetricDelta::new(b.regular_file_count as u64, a.regular_file_count as u64)),
        total_entry_logical_bytes: roots_comparable
            .then(|| MetricDelta::new(b.total_entry_logical_bytes, a.total_entry_logical_bytes)),
        measured_allocated_bytes: comparable_allocation(
            b.measured_allocated_bytes,
            a.measured_allocated_bytes,
            roots_comparable
                && same_accounting
                && before_incomplete_alloc.is_empty()
                && after_incomplete_alloc.is_empty(),
        ),
        duplicate_group_count: (duplicate_status == DuplicateStatus::Comparable).then(|| {
            MetricDelta::new(
                b.duplicate_group_count as u64,
                a.duplicate_group_count as u64,
            )
        }),
        roots,
        note: COMPARISON_NOTE.into(),
    })
}

fn write_change(out: &mut String, label: &str, value: Option<MetricDelta>) {
    match value {
        Some(d) => {
            let _ = writeln!(
                out,
                "  {label}: {} -> {} ({:+})",
                d.before, d.after, d.delta
            );
        }
        None => {
            let _ = writeln!(out, "  {label}: not comparable");
        }
    }
}

pub fn render_text_comparison(report: &ReportComparison) -> String {
    let mut out = String::from("ModelCache Lens Report Comparison (offline, read-only)\n");
    let _ = writeln!(
        out,
        "Recorded scan errors: {} -> {}",
        report.before_error_count, report.after_error_count
    );
    let _ = writeln!(
        out,
        "Whole-report roots: {}",
        if report.roots_comparable {
            "comparable"
        } else {
            "incompatible or incomplete"
        }
    );
    write_change(&mut out, "Regular file entries", report.regular_file_count);
    write_change(
        &mut out,
        "Logical entry bytes",
        report.total_entry_logical_bytes,
    );
    write_change(
        &mut out,
        "Measured allocated bytes",
        report.measured_allocated_bytes,
    );
    let _ = writeln!(
        out,
        "Duplicate detection: {} -> {} ({})",
        if report.before_duplicate_detection_performed {
            "performed"
        } else {
            "not performed"
        },
        if report.after_duplicate_detection_performed {
            "performed"
        } else {
            "not performed"
        },
        report.duplicate_status.as_str()
    );
    write_change(
        &mut out,
        "Exact duplicate groups",
        report.duplicate_group_count,
    );
    let _ = writeln!(out, "\nRoots:");
    for root in &report.roots {
        let _ = writeln!(
            out,
            "{}={} [{}]",
            root.kind,
            sanitize_for_terminal(&root.input_path),
            root.status.as_str()
        );
        for (side, obs) in [("before", &root.before), ("after", &root.after)] {
            if obs.is_empty() {
                let _ = writeln!(out, "  {side}: not supplied");
            }
            for item in obs {
                let path = item
                    .canonical_path
                    .as_deref()
                    .map(sanitize_for_terminal)
                    .unwrap_or_else(|| "(none)".into());
                let _ = writeln!(
                    out,
                    "  {side}: {} | errors={} | canonical={path}",
                    item.status.as_str(),
                    item.error_count
                );
            }
        }
        write_change(&mut out, "Regular file entries", root.regular_file_count);
        write_change(
            &mut out,
            "Logical entry bytes",
            root.total_entry_logical_bytes,
        );
        write_change(
            &mut out,
            "Measured allocated bytes",
            root.measured_allocated_bytes,
        );
    }
    let _ = writeln!(out, "\nNote: {}", sanitize_for_terminal(&report.note));
    out
}

/// Keep JSON round-trippable while avoiding raw terminal controls.
pub fn render_json_comparison(report: &ReportComparison) -> Result<String, serde_json::Error> {
    let json = serde_json::to_string_pretty(report)?;
    let mut safe = String::with_capacity(json.len());
    for ch in json.chars() {
        if matches!(ch, '\u{007f}'..='\u{009f}' | '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            let _ = write!(safe, "\\u{:04x}", ch as u32);
        } else {
            safe.push(ch);
        }
    }
    Ok(safe)
}
