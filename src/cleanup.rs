//! Explicit, one-file-at-a-time cleanup for standalone llama.cpp GGUF models.
//! This is separate from the read-only scanner. Managed caches are excluded.
//! Not an adversarial filesystem security boundary; pause all model activity.
mod gguf;
use crate::{
    scanner::{is_link_or_reparse, open_file_identity},
    FileIdentity, RootKind, RootSpec,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

type Result<T> = std::result::Result<T, String>;

/// Minimal valid synthetic GGUF v3 with a single F32 tensor. Not a trained model.
#[cfg(any(test, feature = "desktop-capture"))]
pub const SYNTHETIC_GGUF: &[u8] = b"\x47\x47\x55\x46\x03\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x0e\x00\x00\x00\x00\x00\x00\x00\x66\x69\x78\x74\x75\x72\x65\x2e\x74\x65\x6e\x73\x6f\x72\x01\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Fingerprint {
    identity: FileIdentity,
    len: u64,
    modified: SystemTime,
    hash: String,
}

#[derive(Debug, Clone)]
struct Directory {
    path: PathBuf,
    identity: FileIdentity,
}

/// A live, revalidated preview (never constructed from an imported scan report).
#[derive(Debug, Clone)]
pub struct CleanupPlan {
    root: Directory,
    source_parent: Directory,
    source: PathBuf,
    destination: Directory,
    roots: Vec<Directory>,
    fingerprint: Fingerprint,
}

/// In-session receipt. A human-readable receipt is also kept beside the file,
/// so closing or crashing the application does not destroy the recovery path.
#[derive(Debug, Clone)]
pub struct Quarantined {
    original: PathBuf,
    root: Directory,
    source_parent: Directory,
    directory: Directory,
    file: PathBuf,
    fingerprint: Fingerprint,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn clean_path(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() || path.to_str().is_none_or(|s| s.chars().any(|c| c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))) {
        return Err("Choose an absolute, unambiguous local path.".into());
    }
    // Device streams and traversal components are not standalone file paths.
    if path.components().any(|part| match part {
        std::path::Component::ParentDir => true,
        #[cfg(windows)]
        std::path::Component::Normal(name) => name.to_string_lossy().contains(':'),
        _ => false,
    }) {
        return Err("Traversal and alternate data streams are not supported.".into());
    }
    // Check all components, not just the final entry. Windows reparse points
    // include junctions; do not follow these even if they resolve inside root.
    for p in path.ancestors().filter(|p| p.has_root()) {
        let m = fs::symlink_metadata(p).map_err(err)?;
        if is_link_or_reparse(&m) {
            return Err("Symlink or reparse-point path rejected.".into());
        }
    }
    let canonical = path.canonicalize().map_err(err)?;
    #[cfg(windows)]
    if !matches!(canonical.components().next(), Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err("Only local Windows drive paths are supported.".into());
    }
    Ok(canonical)
}

fn known(id: FileIdentity) -> Result<FileIdentity> {
    match id {
        FileIdentity::Known { ino, .. } if ino != 0 => Ok(id),
        _ => Err("File identity unavailable; cleanup refused.".into()),
    }
}

fn checked_handle(path: &Path, directory: bool) -> Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(
            libc::O_NOFOLLOW | libc::O_NONBLOCK | if directory { libc::O_DIRECTORY } else { 0 },
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        opts.custom_flags(
            FILE_FLAG_OPEN_REPARSE_POINT
                | if directory {
                    FILE_FLAG_BACKUP_SEMANTICS
                } else {
                    0
                },
        );
        if directory {
            opts.access_mode(FILE_READ_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
        } else {
            opts.share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE);
        }
    }
    let f = opts.open(path).map_err(err)?;
    let m = f.metadata().map_err(err)?;
    if is_link_or_reparse(&m) || (if directory { !m.is_dir() } else { !m.is_file() }) {
        return Err("Path is not an ordinary directory or file.".into());
    }
    Ok(f)
}

impl Directory {
    fn inspect(path: &Path) -> Result<Self> {
        let path = clean_path(path)?;
        if path.parent().is_none() {
            return Err("Select a directory, not an entire filesystem.".into());
        }
        let f = checked_handle(&path, true)?;
        let identity = known(open_file_identity(&f, &f.metadata().map_err(err)?))?;
        if clean_path(&path)? != path {
            return Err("Directory changed.".into());
        }
        Ok(Self { path, identity })
    }
    fn check(&self) -> Result<()> {
        let current = Self::inspect(&self.path)?;
        if current.path != self.path || current.identity != self.identity {
            return Err("Directory changed since preview.".into());
        }
        Ok(())
    }
}

fn link_count(_f: &File, m: &fs::Metadata) -> Result<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(m.nlink())
    }
    #[cfg(windows)]
    {
        use std::{
            mem::{size_of, MaybeUninit},
            os::windows::io::AsRawHandle,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            FileStandardInfo, GetFileInformationByHandleEx, FILE_STANDARD_INFO,
        };
        let _ = m;
        let mut buf = MaybeUninit::<FILE_STANDARD_INFO>::uninit();
        // SAFETY: valid live handle and correctly sized output buffer.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                _f.as_raw_handle(),
                FileStandardInfo,
                buf.as_mut_ptr().cast(),
                size_of::<FILE_STANDARD_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(err(io::Error::last_os_error()));
        }
        // SAFETY: the call reported success.
        let info = unsafe { buf.assume_init() };
        if info.Directory || info.DeletePending {
            return Err("File is changing or is not regular.".into());
        }
        Ok(u64::from(info.NumberOfLinks))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = m;
        Err("Cleanup unsupported on this filesystem.".into())
    }
}

fn snapshot(file: &File) -> Result<(FileIdentity, u64, SystemTime)> {
    let m = file.metadata().map_err(err)?;
    if !m.is_file() || is_link_or_reparse(&m) || link_count(file, &m)? != 1 {
        return Err("Only regular, single-link GGUF files are eligible.".into());
    }
    Ok((
        known(open_file_identity(file, &m))?,
        m.len(),
        m.modified().map_err(err)?,
    ))
}

struct CancelRead<'a, R> {
    inner: R,
    cancel: Option<&'a AtomicBool>,
}
impl<R: Read> Read for CancelRead<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Err(io::Error::other("Verification cancelled."));
        }
        self.inner.read(buf)
    }
}
fn inspect_file(path: &Path) -> Result<Fingerprint> {
    inspect_file_cancellable(path, None)
}
fn inspect_file_cancellable(path: &Path, cancel: Option<&AtomicBool>) -> Result<Fingerprint> {
    let canonical = clean_path(path)?;
    if !fs::symlink_metadata(&canonical).is_ok_and(|m| m.is_file() && !is_link_or_reparse(&m)) {
        return Err("Not a regular file.".into());
    }
    let mut file = checked_handle(&canonical, false)?;
    let start = snapshot(&file)?;
    let mut hash = Sha256::new();
    let mut buffered = BufReader::new(CancelRead {
        inner: &mut file,
        cancel,
    });
    let mut count = gguf::validate(&mut buffered, &mut hash, start.1)?;
    let mut buf = [0u8; 65536];
    loop {
        let n = buffered.read(&mut buf).map_err(err)?;
        if n == 0 {
            break;
        }
        count = count.checked_add(n as u64).ok_or("File too large")?;
        if count > start.1 {
            return Err("File grew during inspection.".into());
        }
        hash.update(&buf[..n]);
    }
    if count != start.1
        || snapshot(&file)? != start
        || clean_path(path)? != canonical
        || snapshot(&checked_handle(&canonical, false)?)? != start
    {
        return Err("File changed during inspection.".into());
    }
    Ok(Fingerprint {
        identity: start.0,
        len: start.1,
        modified: start.2,
        hash: format!("{:x}", hash.finalize()),
    })
}

fn managed_component(path: &Path) -> bool {
    path.components().any(|c| {
        let name = c.as_os_str().to_string_lossy().to_ascii_lowercase();
        matches!(
            name.as_str(),
            "blobs"
                | "snapshots"
                | "refs"
                | "manifests"
                | "xet"
                | ".cache"
                | ".ollama"
                | ".huggingface"
                | ".lmstudio"
                | "huggingface"
                | "ollama"
                | "lmstudio"
                | "lm studio"
        ) || name.starts_with("models--")
            || name.starts_with(".modelcache-lens-quarantine-")
    })
}

fn validate_location(root: &Directory, source: &Path) -> Result<()> {
    root.check()?;
    if !source.starts_with(&root.path) || clean_path(source)? != source || managed_component(source)
    {
        return Err(
            "File is outside the selected standalone root or resembles a managed cache path."
                .into(),
        );
    }
    let name = source
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Invalid filename")?
        .to_ascii_lowercase();
    if !name.ends_with(".gguf") || name.contains("-of-") {
        return Err("Only standalone, non-sharded .gguf files are supported.".into());
    }
    // Reject managed layouts even if the user selected a different provider.
    for folder in source
        .parent()
        .into_iter()
        .flat_map(Path::ancestors)
        .take_while(|p| p.starts_with(&root.path))
    {
        for marker in [
            "blobs",
            "snapshots",
            "manifests",
            "refs",
            ".huggingface-shared-blobs",
            ".cache",
        ] {
            match fs::symlink_metadata(folder.join(marker)) {
                Ok(_) => return Err("Directory resembles a provider-managed cache.".into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(err(e)),
            }
        }
    }
    Ok(())
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

impl CleanupPlan {
    pub fn prepare(
        root: &RootSpec,
        source: &Path,
        quarantine_parent: &Path,
        configured_roots: &[RootSpec],
    ) -> Result<Self> {
        if root.kind != RootKind::LlamaCpp {
            return Err("Only explicit llama.cpp roots can use cleanup.".into());
        }
        let root_dir = Directory::inspect(&root.path)?;
        let source = clean_path(source)?;
        validate_location(&root_dir, &source)?;
        let destination = Directory::inspect(quarantine_parent)?;
        if managed_component(&destination.path) {
            return Err("Choose a standalone quarantine destination outside caches.".into());
        }
        let mut roots = vec![];
        let mut selected = 0;
        for spec in configured_roots {
            let d = Directory::inspect(&spec.path)?;
            if d.path == root_dir.path && spec.kind == RootKind::LlamaCpp {
                selected += 1;
            } else if overlaps(&d.path, &root_dir.path) {
                return Err("Overlapping cache roots are not eligible.".into());
            }
            if overlaps(&d.path, &destination.path) {
                return Err("Quarantine must be outside all selected cache roots.".into());
            }
            roots.push(d);
        }
        if selected != 1 {
            return Err("Select one distinct llama.cpp root.".into());
        }
        // Rename must be same-volume. Never copy before unlinking.
        match (root_dir.identity, destination.identity) {
            (FileIdentity::Known { dev: a, .. }, FileIdentity::Known { dev: b, .. }) if a == b => {}
            _ => return Err("Quarantine must be on the same filesystem.".into()),
        }
        let source_parent = Directory::inspect(source.parent().ok_or("Missing file parent")?)?;
        let fingerprint = inspect_file(&source)?;
        if !matches!((fingerprint.identity, destination.identity), (FileIdentity::Known { dev: a, .. }, FileIdentity::Known { dev: b, .. }) if a == b)
        {
            return Err("Quarantine must be on the same filesystem as the actual file.".into());
        }
        Ok(Self {
            root: root_dir,
            source_parent,
            source,
            destination,
            roots,
            fingerprint,
        })
    }
    pub fn source(&self) -> &Path {
        &self.source
    }
    pub fn destination(&self) -> &Path {
        &self.destination.path
    }
    pub fn bytes(&self) -> u64 {
        self.fingerprint.len
    }
    pub fn sha256(&self) -> &str {
        &self.fingerprint.hash
    }

    /// Read-only modal preflight; the actual move independently revalidates.
    pub fn verify(&self, cancel: &AtomicBool) -> Result<()> {
        validate_location(&self.root, &self.source)?;
        self.destination.check()?;
        self.source_parent.check()?;
        for root in &self.roots {
            root.check()?;
        }
        if inspect_file_cancellable(&self.source, Some(cancel))? != self.fingerprint {
            return Err("File changed since preview. Prepare a new preview.".into());
        }
        Ok(())
    }

    /// Move into a new unique recovery directory. Never overwrite or delete any files.
    /// A post-move mismatch leaves the data quarantined for manual recovery,
    /// rather than deleting or silently moving an unexpected object again.
    pub fn quarantine(self) -> Result<Quarantined> {
        validate_location(&self.root, &self.source)?;
        self.destination.check()?;
        self.source_parent.check()?;
        for root in &self.roots {
            root.check()?;
        }
        if inspect_file(&self.source)? != self.fingerprint {
            return Err("File changed since preview. Prepare a new preview.".into());
        }
        let temporary = tempfile::Builder::new()
            .prefix(".modelcache-lens-quarantine-")
            .tempdir_in(&self.destination.path)
            .map_err(err)?;
        // Never let TempDir recursively delete recovery data on Drop.
        let dir = temporary.keep();
        let directory = Directory::inspect(&dir)?;
        let dest = directory.path.join("model.gguf");
        let receipt = directory.path.join("receipt.txt");
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&receipt)
            .map_err(err)?;
        writeln!(f, "ModelCache Lens quarantine\nOriginal: {}\nQuarantined: {}\nSHA-256: {}\nLogical bytes: {}\nTo restore manually, stop model activity and move the file back ONLY if original path is absent. Never overwrite it.\nQuarantine does not free disk space. If purge fails, retain purge-pending.gguf in this directory. Delete only after checking that you no longer need the file.",self.source.display(),dest.display(),self.fingerprint.hash,self.fingerprint.len).map_err(err)?;
        f.sync_all().map_err(err)?;
        drop(f);
        validate_location(&self.root, &self.source)?;
        directory.check()?;
        self.source_parent.check()?;
        if inspect_file(&self.source)? != self.fingerprint {
            return Err("File changed before move; nothing moved.".into());
        }
        self.source_parent.check()?;
        directory.check()?;
        rename_no_replace(&self.source, &dest).map_err(err)?;
        let valid =
            directory.check().is_ok() && inspect_file(&dest).is_ok_and(|f| f == self.fingerprint);
        if !valid {
            return Err(format!("Move completed but verification failed. No data was deleted. Inspect the recovery receipt at {}. Do not purge this folder.",receipt.display()));
        }
        Ok(Quarantined {
            original: self.source,
            root: self.root,
            source_parent: self.source_parent,
            directory,
            file: dest,
            fingerprint: self.fingerprint,
        })
    }
}

impl Quarantined {
    pub fn path(&self) -> &Path {
        &self.file
    }
    pub fn original(&self) -> &Path {
        &self.original
    }
    pub fn bytes(&self) -> u64 {
        self.fingerprint.len
    }
    pub fn sha256(&self) -> &str {
        &self.fingerprint.hash
    }
    /// Read-only cancellable preflight; purge independently revalidates.
    pub fn verify(&self, cancel: &AtomicBool) -> Result<()> {
        self.directory.check()?;
        if self.file.parent() != Some(self.directory.path.as_path())
            || inspect_file_cancellable(&self.file, Some(cancel))? != self.fingerprint
        {
            return Err("Quarantined file changed. Refusing action.".into());
        }
        Ok(())
    }
    fn check(&self) -> Result<()> {
        self.directory.check()?;
        if self.file.parent() != Some(self.directory.path.as_path())
            || inspect_file(&self.file)? != self.fingerprint
        {
            return Err("Quarantined file changed. Refusing action.".into());
        }
        Ok(())
    }
    /// No-overwrite restore. A failed check after moving preserves data.
    pub fn restore(&self) -> Result<()> {
        self.check()?;
        self.root.check()?;
        self.source_parent.check()?;
        let parent = self.original.parent().ok_or("Original parent missing")?;
        if !parent.starts_with(&self.root.path)
            || clean_path(parent)? != parent
            || managed_component(parent)
        {
            return Err("Original directory changed.".into());
        }
        rename_no_replace(&self.file, &self.original).map_err(err)?;
        if inspect_file(&self.original)? != self.fingerprint {
            return Err(
                "File moved back but verification failed. Inspect original; no data deleted."
                    .into(),
            );
        }
        Ok(())
    }
    /// Irreversible. Only the single verified quarantined entry is removed;
    /// receipt and directory are intentionally retained. Never recursive.
    pub fn purge(&self) -> Result<()> {
        self.check()?;
        // Lock in a second, unique name in the unique quarantine directory.
        // If an entry was swapped around the rename, verify BEFORE removing.
        let pending = self.directory.path.join("purge-pending.gguf");
        rename_no_replace(&self.file, &pending).map_err(err)?;
        if self.directory.check().is_err()
            || !inspect_file(&pending).is_ok_and(|f| f == self.fingerprint)
        {
            return Err(format!(
                "Purge verification failed. Nothing deleted; inspect {} manually.",
                pending.display()
            ));
        }
        // Trusted local filesystem only: same-user adversarial races are not
        // covered. Final name is within the recovery directory; recheck before the single unlink.
        fs::remove_file(&pending)
            .map_err(|e| format!("Purge failed; data remains at {}: {e}", pending.display()))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let a = CString::new(from.as_os_str().as_bytes())?;
    let b = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both C strings live through the call; no replacement permitted.
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let rc = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
#[cfg(windows)]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let a: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let b: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: null-terminated strings; flags 0 disallow replacement/copy.
    if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn rename_no_replace(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::Error::other("Safe rename unsupported on this platform"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTENT: &[u8] = SYNTHETIC_GGUF;
    struct Fixture {
        _temp: tempfile::TempDir,
        root: RootSpec,
        source: PathBuf,
        destination: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let base = temp.path().canonicalize().unwrap();
            let root = base.join("standalone");
            let destination = base.join("recovery");
            fs::create_dir(&root).unwrap();
            fs::create_dir(&destination).unwrap();
            let source = root.join("sample.gguf");
            fs::write(&source, CONTENT).unwrap();
            fs::write(root.join("unselected.gguf"), CONTENT).unwrap();
            Self {
                _temp: temp,
                root: RootSpec::new(RootKind::LlamaCpp, root),
                source,
                destination,
            }
        }
        fn plan(&self) -> Result<CleanupPlan> {
            CleanupPlan::prepare(
                &self.root,
                &self.source,
                &self.destination,
                std::slice::from_ref(&self.root),
            )
        }
        fn unchanged(&self) {
            assert_eq!(
                fs::read(self.root.path.join("unselected.gguf")).unwrap(),
                CONTENT
            );
        }
    }
    #[test]
    fn preview_quarantine_restore_and_receipt() {
        let f = Fixture::new();
        let p = f.plan().unwrap();
        assert_eq!(p.bytes(), CONTENT.len() as u64);
        assert_eq!(p.sha256(), format!("{:x}", Sha256::digest(CONTENT)));
        assert_eq!(fs::read(&f.source).unwrap(), CONTENT);
        assert_eq!(fs::read_dir(&f.destination).unwrap().count(), 0);
        let q = p.quarantine().unwrap();
        assert!(!f.source.exists());
        assert_eq!(fs::read(q.path()).unwrap(), CONTENT);
        assert!(q.path().parent().unwrap().join("receipt.txt").exists());
        q.restore().unwrap();
        assert_eq!(fs::read(&f.source).unwrap(), CONTENT);
        assert!(!q.path().exists());
        f.unchanged();
    }
    #[test]
    fn purge_only_exact_quarantined_file() {
        let f = Fixture::new();
        let q = f.plan().unwrap().quarantine().unwrap();
        q.purge().unwrap();
        assert!(!q.path().exists());
        assert!(!f.source.exists());
        assert!(q.path().parent().unwrap().join("receipt.txt").exists());
        f.unchanged();
    }
    #[test]
    fn cancelled_preflight_is_read_only_for_plan_and_receipt() {
        let f = Fixture::new();
        let cancel = AtomicBool::new(true);
        let p = f.plan().unwrap();
        assert!(p.verify(&cancel).is_err());
        assert_eq!(fs::read(&f.source).unwrap(), CONTENT);
        assert_eq!(fs::read_dir(&f.destination).unwrap().count(), 0);
        cancel.store(false, Ordering::Release);
        p.verify(&cancel).unwrap();
        let receipt = p.quarantine().unwrap();
        cancel.store(true, Ordering::Release);
        assert!(receipt.verify(&cancel).is_err());
        assert_eq!(fs::read(receipt.path()).unwrap(), CONTENT);
        cancel.store(false, Ordering::Release);
        receipt.verify(&cancel).unwrap();
        receipt.restore().unwrap();
        f.unchanged();
    }
    #[test]
    fn changed_file_refused() {
        let f = Fixture::new();
        let p = f.plan().unwrap();
        fs::write(&f.source, b"GGUF altered").unwrap();
        assert!(p.quarantine().is_err());
        assert_eq!(fs::read(&f.source).unwrap(), b"GGUF altered");
        f.unchanged();
    }
    #[test]
    fn restore_cannot_overwrite() {
        let f = Fixture::new();
        let q = f.plan().unwrap().quarantine().unwrap();
        fs::write(&f.source, b"GGUF replacement").unwrap();
        assert!(q.restore().is_err());
        assert_eq!(fs::read(&f.source).unwrap(), b"GGUF replacement");
        assert_eq!(fs::read(q.path()).unwrap(), CONTENT);
    }
    #[test]
    fn same_bytes_replacement_with_new_identity_refused() {
        let f = Fixture::new();
        let p = f.plan().unwrap();
        // Keep the original live so the replacement cannot reuse its inode.
        let saved = f.root.path.join("renamed-original.gguf");
        fs::rename(&f.source, &saved).unwrap();
        fs::write(&f.source, CONTENT).unwrap();
        assert!(p.quarantine().is_err());
        assert_eq!(fs::read(&f.source).unwrap(), CONTENT);
        assert_eq!(fs::read(saved).unwrap(), CONTENT);
    }
    #[test]
    fn changed_quarantine_parent_refused() {
        let f = Fixture::new();
        let p = f.plan().unwrap();
        let saved = f.destination.with_file_name("previous-recovery");
        fs::rename(&f.destination, saved).unwrap();
        fs::create_dir(&f.destination).unwrap();
        assert!(p.quarantine().is_err());
        assert_eq!(fs::read(&f.source).unwrap(), CONTENT);
        assert_eq!(fs::read_dir(&f.destination).unwrap().count(), 0);
    }
    #[test]
    fn changed_quarantine_refuses_purge() {
        let f = Fixture::new();
        let q = f.plan().unwrap().quarantine().unwrap();
        fs::write(q.path(), b"GGUF changed").unwrap();
        assert!(q.purge().is_err());
        assert_eq!(fs::read(q.path()).unwrap(), b"GGUF changed");
    }
    #[test]
    fn rejects_shared_and_managed_layouts() {
        let mut f = Fixture::new();
        fs::create_dir(f.root.path.join("blobs")).unwrap();
        assert!(f.plan().is_err());
        fs::remove_dir(f.root.path.join("blobs")).unwrap();
        f.root.kind = RootKind::Ollama;
        assert!(f.plan().is_err());
        assert_eq!(fs::read(&f.source).unwrap(), CONTENT);
    }
    #[test]
    fn renamed_shard_metadata_refused_by_cleanup_plan() {
        let f = Fixture::new();
        let mut bytes = CONTENT[..24].to_vec();
        bytes[16..24].copy_from_slice(&1u64.to_le_bytes());
        bytes.extend(11u64.to_le_bytes());
        bytes.extend(b"split.count");
        bytes.extend(2u32.to_le_bytes());
        bytes.extend(2u16.to_le_bytes());
        bytes.extend_from_slice(&CONTENT[24..70]);
        bytes.resize(bytes.len().div_ceil(32) * 32, 0);
        bytes.extend(0f32.to_le_bytes());
        fs::write(&f.source, &bytes).unwrap();
        assert!(f.plan().unwrap_err().contains("split metadata"));
        assert_eq!(fs::read(f.source).unwrap(), bytes);
    }
    #[test]
    fn rejects_wrong_and_sharded_model_files() {
        let mut f = Fixture::new();
        fs::write(&f.source, b"not GGUF").unwrap();
        assert!(f.plan().is_err());
        f.source = f.root.path.join("large-00001-of-00002.gguf");
        fs::write(&f.source, CONTENT).unwrap();
        assert!(f.plan().is_err());
    }
    #[test]
    fn rejects_overlap_and_outside_root() {
        let mut f = Fixture::new();
        assert!(CleanupPlan::prepare(
            &f.root,
            &f.source,
            &f.root.path,
            std::slice::from_ref(&f.root)
        )
        .is_err());
        f.source = f.destination.join("outside.gguf");
        fs::write(&f.source, CONTENT).unwrap();
        assert!(f.plan().is_err());
    }
    #[test]
    fn rejects_hardlinks() {
        let f = Fixture::new();
        fs::hard_link(&f.source, f.destination.join("shared.gguf")).unwrap();
        assert!(f.plan().is_err());
        assert_eq!(fs::read(&f.source).unwrap(), CONTENT);
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlink_and_linked_directory() {
        use std::os::unix::fs::symlink;
        let mut f = Fixture::new();
        let target = f.source.clone();
        f.source = f.root.path.join("alias.gguf");
        symlink(&target, &f.source).unwrap();
        assert!(f.plan().is_err());
        f.source = f.root.path.join("alias-dir").join("outside.gguf");
        symlink(&f.destination, f.source.parent().unwrap()).unwrap();
        fs::write(f.destination.join("outside.gguf"), CONTENT).unwrap();
        assert!(f.plan().is_err());
    }
}
