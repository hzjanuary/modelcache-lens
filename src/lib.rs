pub mod cleanup;
pub mod compare;
pub mod demo;
pub mod model;
pub mod report;
pub mod sanitize;
pub mod scanner;
pub mod tui;

pub use compare::{
    compare_reports, load_scan_report, render_json_comparison, render_text_comparison,
};
pub use demo::create_demo_fixture;
pub use model::{
    DuplicateEntry, DuplicateGroup, FileIdentity, HfSnapshotRef, OllamaManifestRef,
    ReferenceSummary, RootKind, RootSpec, RootStatus, RootSummary, ScanError, ScanErrorKind,
    ScanReport, ScanSummary, ScannedFile,
};
pub use report::{largest_files, render_json_report, render_largest_files, render_text_report};
pub use sanitize::{format_bytes, sanitize_for_terminal};
pub use scanner::{scan_roots, scan_roots_with_duplicates};
pub use tui::run_tui;
