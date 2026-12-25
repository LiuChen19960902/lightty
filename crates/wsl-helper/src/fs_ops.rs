use protocol::{
    DirEntryItem, EntryKind, EnvInfo, GuestPosixPath, HelperError, LineEnding,
    MAX_STAGED_IMAGE_BYTES, TextLoadOutcome, WriteOutcome,
};
use rustix::fs::{CWD, FlockOperation, OFlags, RenameFlags, flock, renameat_with};
use rustix::io::Errno;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn at(path: &Path) -> impl Fn(io::Error) -> HelperError + '_ {
    move |err| {
        let path = path.display().to_string();
        match err.kind() {
            ErrorKind::NotFound => HelperError::NotFound { path },
            ErrorKind::PermissionDenied => HelperError::PermissionDenied { path },
            ErrorKind::AlreadyExists => HelperError::AlreadyExists { path },
            _ => HelperError::Io {
                message: format!("{path}: {err}"),
            },
        }
    }
}

pub fn env_info() -> EnvInfo {
    let home = std::env::home_dir()
        .and_then(|p| p.into_os_string().into_string().ok())
        .and_then(|s| GuestPosixPath::try_from(s).ok())
        .unwrap_or_else(|| "/".try_into().unwrap());
    let local = crate::local_config::LocalConfig::load_default();
    let default_root =
        crate::local_config::LocalConfig::resolve_env_str("LIGHTTY_DEFAULT_ROOT", local.default_root.as_deref())
            .and_then(|s| GuestPosixPath::try_from(s).ok())
            .filter(|p| Path::new(p.as_str()).is_dir())
            .unwrap_or_else(|| home.clone());
    EnvInfo {
        uid: rustix::process::getuid().as_raw(),
        home,
        default_root,
    }
}

fn mtime_ns(meta: &Metadata) -> i128 {
    i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec())
}

pub fn stat(path: GuestPosixPath) -> io::Result<Option<DirEntryItem>> {
    let p = path.as_ref();
    let meta = match fs::symlink_metadata(p) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut symlink_target = None;
    let kind = if meta.is_symlink() {
        symlink_target = Some(fs::read_link(p)?.to_string_lossy().into_owned());
        match fs::metadata(p) {
            Ok(m) if m.is_dir() => EntryKind::SymlinkDirectory,
            Ok(_) => EntryKind::SymlinkFile,
            Err(_) => EntryKind::BrokenSymlink,
        }
    } else if meta.is_dir() {
        EntryKind::Directory
    } else if meta.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };
    let name = p
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("/")
        .to_owned();
    Ok(Some(DirEntryItem {
        is_hidden: name.starts_with('.'),
        name,
        path,
        kind,
        size: meta.len(),
        mtime_ns: mtime_ns(&meta),
        readonly: meta.permissions().readonly(),
        symlink_target,
    }))
}

pub fn list_dir(path: &Path, include_hidden: bool) -> io::Result<Vec<DirEntryItem>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(path)? {
        let item = item?;
        if !include_hidden && item.file_name().as_encoded_bytes().starts_with(b".") {
            continue;
        }
        // Non-UTF-8 filenames must not be reconstructed with replacement characters, or later ops could hit another file with the same name.
        let Ok(name) = item.path().into_os_string().into_string() else {
            continue;
        };
        let path = GuestPosixPath::try_from(name).map_err(io::Error::other)?;
        match stat(path) {
            Ok(Some(entry)) => entries.push(entry),
            Ok(None) => (),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    entries.sort_by_cached_key(|e| {
        (
            !matches!(e.kind, EntryKind::Directory | EntryKind::SymlinkDirectory),
            e.name.to_lowercase(),
            e.name.clone(),
        )
    });
    Ok(entries)
}

struct CanvasLockGuard(File);

impl Drop for CanvasLockGuard {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

/// When reading or writing `<project>/.lightty/canvas.json`, share `.lightty/.canvas.lock`
/// with `lightty-canvas-mcp` to eliminate TOCTOU races across `stat -> fsync -> rename`.
fn acquire_canvas_lock(path: &Path, exclusive: bool) -> io::Result<Option<CanvasLockGuard>> {
    let is_canvas = path.file_name().and_then(|n| n.to_str()) == Some("canvas.json")
        && path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            == Some(".lightty");
    if !is_canvas {
        return Ok(None);
    }
    let Some(dir) = path.parent() else {
        return Ok(None);
    };
    if !dir.is_dir() {
        return Ok(None);
    }
    let lock_path = dir.join(".canvas.lock");
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path)?;
    flock(
        &file,
        if exclusive {
            FlockOperation::LockExclusive
        } else {
            FlockOperation::LockShared
        },
    )?;
    Ok(Some(CanvasLockGuard(file)))
}

pub fn read_text(path: &Path, limit: u64) -> io::Result<TextLoadOutcome> {
    let _canvas_lock = acquire_canvas_lock(path, false)?;
    let file = File::options()
        .read(true)
        .custom_flags(OFlags::NONBLOCK.bits() as i32)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("can only read regular files"));
    }
    let size = meta.len();
    let mtime_ns = mtime_ns(&meta);
    if size > limit {
        return Ok(TextLoadOutcome::TooLarge {
            size,
            limit_bytes: limit,
            mtime_ns,
        });
    }
    let mut bytes = Vec::new();
    let mut reader = file.take(limit.saturating_add(1));
    reader.by_ref().take(8192).read_to_end(&mut bytes)?;
    if bytes.contains(&0) || bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff") {
        return Ok(TextLoadOutcome::Binary { size, mtime_ns });
    }
    reader.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Ok(TextLoadOutcome::TooLarge {
            size: bytes.len() as u64,
            limit_bytes: limit,
            mtime_ns,
        });
    }
    let has_bom = bytes.starts_with(b"\xef\xbb\xbf");
    let mut content = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            let bytes = error.as_bytes();
            return Ok(TextLoadOutcome::LossyNonUtf8 {
                preview_content: String::from_utf8_lossy(&bytes[..bytes.len().min(64 * 1024)])
                    .into_owned(),
                detected_hint: "Non-UTF-8, read-only preview".into(),
                size,
                mtime_ns,
            });
        }
    };
    if has_bom {
        content.drain(..3);
    }
    let mut lf = false;
    let mut crlf = false;
    for line in content.split_inclusive('\n') {
        if line.ends_with("\r\n") {
            crlf = true;
        } else if line.ends_with('\n') {
            lf = true;
        }
    }
    let line_ending = match (lf, crlf) {
        (true, true) => LineEnding::Mixed,
        (false, true) => LineEnding::Crlf,
        _ => LineEnding::Lf,
    };
    Ok(TextLoadOutcome::Utf8 {
        content,
        line_ending,
        has_bom,
        size,
        mtime_ns,
        mode: meta.mode() & 0o7777,
        readonly: meta.permissions().readonly(),
    })
}

fn save_bytes(file: &mut File, bytes: &[u8], meta: Option<&Metadata>) -> io::Result<()> {
    file.write_all(bytes)?;
    if let Some(meta) = meta {
        file.set_permissions(meta.permissions())?;
    }
    file.sync_all()
}

fn replace(path: &Path, bytes: &[u8], meta: Option<&Metadata>) -> io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if meta.is_none_or(|m| m.nlink() <= 1) {
        let (tmp, mut file) = loop {
            let name = format!(
                ".wslgw-tmp-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            );
            let tmp = path.with_file_name(name);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)
            {
                Ok(file) => break (tmp, file),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };
        if let Err(e) = save_bytes(&mut file, bytes, meta) {
            drop(file);
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        // On Windows 9p/drvfs (/mnt/*), close the temp file handle first or rename/remove may fail with EACCES.
        drop(file);
        let can_retry_ntfs = meta.is_some_and(|m| !m.permissions().readonly());
        let mut result = if meta.is_some() {
            fs::rename(&tmp, path)
        } else {
            rename(&tmp, path)
        };
        if can_retry_ntfs {
            for delay_ms in [15u64, 30, 60, 100, 150] {
                match &result {
                    Ok(()) => break,
                    Err(e)
                        if matches!(
                            e.kind(),
                            ErrorKind::PermissionDenied | ErrorKind::ResourceBusy
                        ) =>
                    {
                        std::thread::sleep(Duration::from_millis(delay_ms));
                        result = fs::rename(&tmp, path);
                    }
                    Err(_) => break,
                }
            }
        }
        match result {
            Ok(()) => return Ok(()),
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                if !matches!(
                    e.kind(),
                    ErrorKind::ResourceBusy | ErrorKind::CrossesDevices
                ) {
                    return Err(e);
                }
            }
        }
    }
    let mut file = OpenOptions::new()
        .write(true)
        .truncate(true)
        .custom_flags(OFlags::NOFOLLOW.bits() as i32)
        .open(path)?;
    save_bytes(&mut file, bytes, None)
}

pub fn write_text(
    path: &Path,
    content: String,
    ending: LineEnding,
    has_bom: bool,
    expected_mtime_ns: Option<i128>,
    expected_size: Option<u64>,
    force: bool,
) -> Result<WriteOutcome, HelperError> {
    let _canvas_lock = acquire_canvas_lock(path, true).map_err(at(path))?;
    let (target, meta) = match fs::symlink_metadata(path) {
        Ok(m) if m.is_symlink() => {
            let link_error = |err: io::Error| {
                if err.kind() == ErrorKind::NotFound
                    && !force
                    && (expected_mtime_ns.is_some() || expected_size.is_some())
                {
                    HelperError::WriteConflict {
                        current_mtime_ns: 0,
                        current_size: 0,
                    }
                } else {
                    at(path)(err)
                }
            };
            let real = fs::canonicalize(path).map_err(link_error)?;
            let meta = fs::metadata(&real).map_err(link_error)?;
            (real, Some(meta))
        }
        Ok(m) => (path.to_owned(), Some(m)),
        Err(e) if e.kind() == ErrorKind::NotFound => (path.to_owned(), None),
        Err(e) => return Err(at(path)(e)),
    };
    let current_time = meta.as_ref().map(mtime_ns);
    let current_size = meta.as_ref().map(Metadata::len);
    if !force
        && (expected_mtime_ns.is_some() && expected_mtime_ns != current_time
            || expected_size.is_some() && expected_size != current_size)
    {
        return Err(HelperError::WriteConflict {
            current_mtime_ns: current_time.unwrap_or(0),
            current_size: current_size.unwrap_or(0),
        });
    }
    if meta.as_ref().is_some_and(|m| !m.is_file()) {
        return Err(HelperError::Io {
            message: "can only save regular files".into(),
        });
    }
    let mut bytes = Vec::with_capacity(content.len() + 3);
    if has_bom {
        bytes.extend_from_slice(b"\xef\xbb\xbf");
    }
    match ending {
        LineEnding::Mixed => bytes.extend_from_slice(content.as_bytes()),
        LineEnding::Lf | LineEnding::Crlf => {
            let newline = if ending == LineEnding::Crlf {
                b"\r\n".as_slice()
            } else {
                b"\n"
            };
            for line in content.split_inclusive('\n') {
                if let Some(text) = line.strip_suffix('\n') {
                    bytes.extend_from_slice(text.strip_suffix('\r').unwrap_or(text).as_bytes());
                    bytes.extend_from_slice(newline);
                } else {
                    bytes.extend_from_slice(line.as_bytes());
                }
            }
        }
    }
    replace(&target, &bytes, meta.as_ref()).map_err(at(&target))?;
    let saved = fs::metadata(&target).map_err(at(&target))?;
    Ok(WriteOutcome {
        size: saved.len(),
        mtime_ns: mtime_ns(&saved),
    })
}

pub fn create(path: &Path, is_dir: bool) -> io::Result<()> {
    if is_dir {
        fs::create_dir(path)
    } else {
        File::create_new(path).map(drop)
    }
}

pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        // WSL2 9p/drvfs (/mnt/*) does not support RENAME_NOREPLACE and returns EINVAL / EOPNOTSUPP / ENOSYS;
        // check symlink_metadata before falling back to plain rename so existing files or symlinks are never overwritten.
        Err(Errno::INVAL | Errno::OPNOTSUPP | Errno::NOSYS) => match fs::symlink_metadata(to) {
            Ok(_) => Err(io::Error::new(ErrorKind::AlreadyExists, "target path already exists")),
            Err(e) if e.kind() == ErrorKind::NotFound => fs::rename(from, to),
            Err(e) => Err(e),
        },
        Err(err) => Err(err.into()),
    }
}

pub fn delete(path: &Path, recursive: bool) -> io::Result<()> {
    // Linux follows directory symlinks with a trailing slash even for lstat.
    let path = path.components().as_path();
    if path.file_name().is_none() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "missing entry name to delete",
        ));
    }
    if !fs::symlink_metadata(path)?.is_dir() {
        fs::remove_file(path)
    } else if recursive {
        fs::remove_dir_all(path)
    } else {
        fs::remove_dir(path)
    }
}

fn ensure_private_dir(path: &Path, uid: u32) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    match builder.create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != uid {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "unsafe temp directory permissions or ownership",
        ));
    }
    if meta.mode() & 0o777 != 0o700 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn stage_temp_file(ext: &str, data: &[u8]) -> io::Result<GuestPosixPath> {
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    ) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "only png/jpg/jpeg/gif/webp/bmp temp image formats are supported",
        ));
    }
    if data.is_empty() || data.len() > MAX_STAGED_IMAGE_BYTES {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "staged image is empty or exceeds the 16 MiB limit",
        ));
    }
    let uid = rustix::process::getuid().as_raw();
    let root = PathBuf::from(format!("/tmp/lightty-{uid}"));
    ensure_private_dir(&root, uid)?;
    let dir = root.join("clipboard");
    ensure_private_dir(&dir, uid)?;

    // Prune staged images older than 2 hours to prevent unbounded /tmp growth.
    if let Ok(entries) = fs::read_dir(&dir) {
        let now = SystemTime::now();
        let mut files: Vec<(SystemTime, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                if !meta.is_file() {
                    return None;
                }
                let modified = meta.modified().unwrap_or(UNIX_EPOCH);
                if now.duration_since(modified).unwrap_or_default() > Duration::from_secs(7200) {
                    let _ = fs::remove_file(e.path());
                    None
                } else {
                    Some((modified, e.path()))
                }
            })
            .collect();
        if files.len() > 32 {
            files.sort_by_key(|(t, _)| *t);
            for (_, old) in files.iter().take(files.len() - 32) {
                let _ = fs::remove_file(old);
            }
        }
    }

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let pid = std::process::id();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let target = dir.join(format!("clip-{ts}-{pid}-{seq}.{ext}"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&target)?;
    file.write_all(data)?;
    file.flush()?;
    let path = target
        .into_os_string()
        .into_string()
        .map_err(|_| io::Error::other("temp path is not valid UTF-8"))?;
    GuestPosixPath::try_from(path).map_err(io::Error::other)
}
