use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;

pub const UPPER_BOUND_NOTE: &str = "Upper bound counts only duplicated distinct known-file \
objects (Unix dev/ino or representable Windows volume/file ID); unknown identities are excluded, CoW/reflink sharing is not measured, \
and this is NOT a reclaimable space estimate.";

pub const REFERENCE_NOTE: &str = "Reference counts reflect only explicitly supplied roots. \
Unreferenced files are NOT guaranteed to be safe to delete.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RootKind {
    Hf,
    LlamaCpp,
    LmStudio,
    Ollama,
}

impl RootKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hf => "hf",
            Self::LlamaCpp => "llamacpp",
            Self::LmStudio => "lmstudio",
            Self::Ollama => "ollama",
        }
    }
}

impl fmt::Display for RootKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RootKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "ollama" => Ok(Self::Ollama),
            "hf" => Ok(Self::Hf),
            "lmstudio" => Ok(Self::LmStudio),
            "llamacpp" => Ok(Self::LlamaCpp),
            other => Err(format!(
                "unsupported root kind '{other}'; expected one of: ollama, hf, lmstudio, llamacpp"
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootSpec {
    pub kind: RootKind,
    pub path: PathBuf,
}

impl RootSpec {
    pub fn new(kind: RootKind, path: impl Into<PathBuf>) -> Self {
        Self {
            kind,
            path: path.into(),
        }
    }
}

impl FromStr for RootSpec {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let Some((kind_raw, path_raw)) = s.split_once('=') else {
            return Err(format!(
                "invalid --root value '{s}'; expected KIND=PATH (e.g. ollama=/path/to/models)"
            ));
        };
        if path_raw.is_empty() {
            return Err(format!(
                "invalid --root value '{s}'; PATH after '=' must not be empty"
            ));
        }
        let kind = RootKind::from_str(kind_raw)?;
        Ok(Self {
            kind,
            path: PathBuf::from(path_raw),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootStatus {
    Ok,
    Missing,
    NotADirectory,
    Unreadable,
}

impl RootStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Missing => "missing",
            Self::NotADirectory => "not_a_directory",
            Self::Unreadable => "unreadable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FileIdentity {
    Known { dev: u64, ino: u64 },
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootSummary {
    pub root_index: usize,
    pub kind: RootKind,
    pub input_path: String,
    pub canonical_path: Option<String>,
    pub status: RootStatus,
    pub regular_file_count: usize,
    pub distinct_known_object_count: usize,
    pub unknown_identity_file_count: usize,
    pub total_entry_logical_bytes: u64,
    pub unique_known_logical_bytes: u64,
    pub measured_allocated_bytes: Option<u64>,
    pub skipped_symlinks: usize,
    pub skipped_special_files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScannedFile {
    pub root_index: usize,
    pub root_kind: RootKind,
    pub rel_path: String,
    pub logical_bytes: u64,
    pub allocated_bytes: Option<u64>,
    pub identity: FileIdentity,
    pub sha256: Option<String>,
    pub is_hf_blob: bool,
    pub is_ollama_blob: bool,
    pub referenced_by_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateEntry {
    pub root_index: usize,
    pub root_kind: RootKind,
    pub rel_path: String,
    pub identity: FileIdentity,
    pub allocated_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub sha256: String,
    pub logical_bytes: u64,
    pub entry_count: usize,
    pub distinct_known_objects: usize,
    pub unknown_identity_entries: usize,
    pub duplicated_known_logical_bytes_upper_bound: u64,
    pub duplicated_known_allocated_bytes_upper_bound: Option<u64>,
    pub entries: Vec<DuplicateEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HfSnapshotRef {
    pub root_index: usize,
    pub repo_dir: String,
    pub revision: String,
    pub snapshot_rel_path: String,
    pub target_rel_path: String,
    pub via_symlink: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OllamaManifestRef {
    pub root_index: usize,
    pub manifest_rel_path: String,
    pub digest: String,
    pub expected_blob_rel_path: String,
    pub blob_present: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceSummary {
    pub hf_snapshot_ref_count: usize,
    pub hf_blob_count: usize,
    pub hf_referenced_blob_count: usize,
    pub hf_unreferenced_blob_count: usize,
    pub ollama_manifest_ref_count: usize,
    pub ollama_missing_blob_ref_count: usize,
    pub ollama_blob_count: usize,
    pub ollama_referenced_blob_count: usize,
    pub ollama_unreferenced_blob_count: usize,
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanErrorKind {
    MissingRoot,
    RootNotDirectory,
    RootError,
    ReadDirError,
    MetadataError,
    HashReadError,
    SymlinkOutsideRoot,
    BrokenSymlink,
    SkippedSymlink,
    ManifestTooLarge,
    ManifestParseError,
}

impl ScanErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MissingRoot => "missing_root",
            Self::RootNotDirectory => "root_not_directory",
            Self::RootError => "root_error",
            Self::ReadDirError => "read_dir_error",
            Self::MetadataError => "metadata_error",
            Self::HashReadError => "hash_read_error",
            Self::SymlinkOutsideRoot => "symlink_outside_root",
            Self::BrokenSymlink => "broken_symlink",
            Self::SkippedSymlink => "skipped_symlink",
            Self::ManifestTooLarge => "manifest_too_large",
            Self::ManifestParseError => "manifest_parse_error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanError {
    pub root_index: usize,
    pub path: String,
    pub kind: ScanErrorKind,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanSummary {
    /// False when explicitly requested metadata-only inspection.
    #[serde(default = "default_duplicate_detection")]
    pub duplicate_detection_performed: bool,
    pub root_count: usize,
    pub ok_root_count: usize,
    pub missing_or_error_root_count: usize,
    pub regular_file_count: usize,
    pub distinct_known_object_count: usize,
    pub unknown_identity_file_count: usize,
    pub total_entry_logical_bytes: u64,
    pub unique_known_logical_bytes: u64,
    pub measured_allocated_bytes: Option<u64>,
    pub hashed_candidate_count: usize,
    pub duplicate_group_count: usize,
    pub duplicated_known_logical_bytes_upper_bound: u64,
    pub duplicated_known_allocated_bytes_upper_bound: Option<u64>,
    pub skipped_symlinks: usize,
    pub skipped_special_files: usize,
    pub error_count: usize,
    pub upper_bound_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanReport {
    pub schema_version: u32,
    pub summary: ScanSummary,
    pub roots: Vec<RootSummary>,
    pub duplicate_groups: Vec<DuplicateGroup>,
    pub references: ReferenceSummary,
    pub hf_snapshot_refs: Vec<HfSnapshotRef>,
    pub ollama_manifest_refs: Vec<OllamaManifestRef>,
    pub files: Vec<ScannedFile>,
    pub errors: Vec<ScanError>,
}

fn default_duplicate_detection() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_root_spec_accepts_all_kinds_and_windows_paths() {
        let hf = RootSpec::from_str("hf=C:\\Users\\demo\\hf").expect("valid hf spec");
        assert_eq!(hf.kind, RootKind::Hf);
        assert_eq!(hf.path, PathBuf::from("C:\\Users\\demo\\hf"));

        let ollama = RootSpec::from_str("OLLAMA=/var/lib/ollama").expect("valid ollama spec");
        assert_eq!(ollama.kind, RootKind::Ollama);

        let lm = RootSpec::from_str("lmstudio=/tmp/a=b").expect("path with equals");
        assert_eq!(lm.kind, RootKind::LmStudio);
        assert_eq!(lm.path, PathBuf::from("/tmp/a=b"));

        let llama = RootSpec::from_str("llamacpp=./models").expect("valid llamacpp spec");
        assert_eq!(llama.kind, RootKind::LlamaCpp);
    }

    #[test]
    fn parse_root_spec_rejects_malformed_values() {
        assert!(RootSpec::from_str("hf").is_err());
        assert!(RootSpec::from_str("hf=").is_err());
        assert!(RootSpec::from_str("unknown=/tmp").is_err());
    }
}
