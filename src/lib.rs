pub mod demo;
pub mod model;
pub mod report;
pub mod sanitize;
pub mod scanner;
pub mod tui;

pub use demo::create_demo_fixture;
pub use model::{
    DuplicateEntry, DuplicateGroup, FileIdentity, HfSnapshotRef, OllamaManifestRef,
    ReferenceSummary, RootKind, RootSpec, RootStatus, RootSummary, ScanError, ScanErrorKind,
    ScanReport, ScanSummary, ScannedFile,
};
pub use report::{render_json_report, render_text_report};
pub use sanitize::{format_bytes, sanitize_for_terminal};
pub use scanner::scan_roots;
pub use tui::run_tui;
