//! Project root resolution (including herdr.sock focus lookup), flock file locking, and NTFS/9p-compatible atomic writes.

use crate::schema::{CanvasDocument, empty_document, normalize_document, now_iso};
use rustix::fs::{FlockOperation, flock};
use serde_json::Value;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub const CANVAS_DIRNAME: &str = ".lightty";
pub const CANVAS_FILENAME: &str = "canvas.json";
pub const ASSETS_DIRNAME: &str = "assets";
const LOCK_FILENAME: &str = ".canvas.lock";

fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/root"))
}

fn herdr_socket_path() -> PathBuf {
    if let Some(sock) = env::var_os("HERDR_SOCKET_PATH").filter(|v| !v.is_empty()) {
        return PathBuf::from(sock);
    }
    if let Some(cfg) = env::var_os("HERDR_CONFIG_PATH").filter(|v| !v.is_empty())
        && let Some(dir) = Path::new(&cfg)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
    {
        return dir.join("herdr.sock");
    }
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("herdr/herdr.sock");
    }
    home_dir().join(".config/herdr/herdr.sock")
}

/// Query herdr.sock for the working directory of the **caller's own pane** (`HERDR_PANE_ID`);
/// returns `None` outside herdr or when unavailable. Deliberately ignores the focused pane so a
/// background agent does not write into another project's canvas when the user switches focus.
pub fn query_herdr_own_pane_cwd() -> Option<PathBuf> {
    let pane_id = env::var("HERDR_PANE_ID").ok().filter(|v| !v.trim().is_empty())?;
    let sock = herdr_socket_path();
    if !sock.exists() {
        return None;
    }
    let mut stream = UnixStream::connect(&sock).ok()?;
    let timeout = Duration::from_millis(250);
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    stream
        .write_all(br#"{"id":"canvas-snap","method":"session.snapshot","params":{}}"#)
        .ok()?;
    stream.write_all(b"\n").ok()?;
    stream.flush().ok()?;

    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    reader.read_line(&mut line).ok()?;
    let payload: Value = serde_json::from_str(line.trim()).ok()?;
    let snap = payload.get("result")?.get("snapshot")?;
    let panes = snap.get("panes")?.as_array()?;
    let target = panes
        .iter()
        .find(|p| p.get("pane_id").and_then(Value::as_str) == Some(pane_id.trim()))?;

    for key in ["foreground_cwd", "cwd"] {
        if let Some(raw) = target.get(key).and_then(Value::as_str)
            && raw.starts_with('/')
            && !raw.ends_with(" (deleted)")
        {
            let p = PathBuf::from(raw);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    None
}

/// Resolve the owning project root from any directory (matching frontend `resolveCanvasProjectRoot`):
/// walk upward to the nearest Git repo root (`.git` file or directory), never crossing or adopting
/// `$HOME` or `/`; fall back to the starting directory if no repo is found.
pub fn project_root_for(start: &Path) -> PathBuf {
    let home = env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut dir = start;
    loop {
        if dir.parent().is_none() || (home.as_deref() == Some(dir) && dir != start) {
            break;
        }
        if dir.join(".git").symlink_metadata().is_ok() {
            return dir.to_path_buf();
        }
        match dir.parent() {
            Some(up) => dir = up,
            None => break,
        }
    }
    start.to_path_buf()
}

/// Resolution order: explicit arg (as-is) -> `LIGHTTY_CANVAS_PROJECT_ROOT` (as-is) ->
/// caller's herdr pane cwd -> process cwd; the latter two are normalized to their Git repo root.
pub fn resolve_project_root(project_root: Option<&str>) -> Result<PathBuf, String> {
    if let Some(raw) = project_root.map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(raw);
        let resolved = if p.is_absolute() {
            p
        } else {
            env::current_dir()
                .map_err(|e| format!("failed to get current directory: {e}"))?
                .join(p)
        };
        if !resolved.is_dir() {
            return Err(format!("project directory does not exist: {}", resolved.display()));
        }
        return Ok(resolved);
    }
    if let Ok(env_root) = env::var("LIGHTTY_CANVAS_PROJECT_ROOT") {
        let trimmed = env_root.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_absolute() && p.is_dir() {
                return Ok(p);
            }
        }
    }
    if env::var("LIGHTTY_CANVAS_DISABLE_HERDR").as_deref() != Ok("1")
        && let Some(pane_cwd) = query_herdr_own_pane_cwd()
    {
        return Ok(project_root_for(&pane_cwd));
    }
    let cwd = env::current_dir().map_err(|e| format!("failed to get current directory: {e}"))?;
    Ok(project_root_for(&cwd))
}

pub fn canvas_dir(project_root: &Path) -> PathBuf {
    project_root.join(CANVAS_DIRNAME)
}

pub fn canvas_file(project_root: &Path) -> PathBuf {
    canvas_dir(project_root).join(CANVAS_FILENAME)
}

pub fn assets_dir(project_root: &Path) -> PathBuf {
    canvas_dir(project_root).join(ASSETS_DIRNAME)
}

struct LockGuard(File);

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

fn acquire_lock(project_root: &Path) -> io::Result<LockGuard> {
    let dir = canvas_dir(project_root);
    fs::create_dir_all(&dir)?;
    let lock_path = dir.join(LOCK_FILENAME);
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path)?;
    flock(&file, FlockOperation::LockExclusive)?;
    Ok(LockGuard(file))
}

/// Return an empty document only when the canvas file does not exist or is empty. On read errors,
/// invalid JSON, or non-object top-level values, return an error so `mutate_canvas` refuses to
/// overwrite existing user nodes with an empty canvas.
fn read_unlocked(path: &Path) -> Result<CanvasDocument, String> {
    let mut attempt = 0;
    let text = loop {
        match fs::read_to_string(path) {
            Ok(t) => break t,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(empty_document()),
            // Transient Windows-side locks on /mnt/* may return EACCES/EBUSY; retry briefly.
            Err(e)
                if attempt < 4
                    && matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::ResourceBusy) =>
            {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(30 * attempt));
            }
            Err(e) => {
                return Err(format!(
                    "failed to read canvas (refused to write to avoid overwriting existing nodes): {}: {e}",
                    path.display()
                ));
            }
        }
    };
    if text.trim().is_empty() {
        return Ok(empty_document());
    }
    let val = serde_json::from_str::<Value>(&text).map_err(|e| {
        format!(
            "canvas file is not valid JSON (refused to write to avoid overwriting; repair or back up and remove it before retrying): {}: {e}",
            path.display()
        )
    })?;
    if !val.is_object() {
        return Err(format!(
            "canvas file top-level value is not a JSON object (refused to write to avoid overwriting): {}",
            path.display()
        ));
    }
    Ok(normalize_document(val))
}

fn write_atomic(path: &Path, doc: &CanvasDocument) -> io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut bytes = serde_json::to_vec_pretty(doc).map_err(io::Error::other)?;
    bytes.push(b'\n');

    let (tmp_path, mut tmp_file) = loop {
        let name = format!(
            ".canvas-tmp-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let candidate = path.with_file_name(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => break (candidate, f),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };

    if let Err(e) = tmp_file.write_all(&bytes).and_then(|_| tmp_file.sync_all()) {
        drop(tmp_file);
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    // Close the file handle before renaming for WSL2 /mnt/* (Windows NTFS over 9p) compatibility.
    drop(tmp_file);

    let mut res = fs::rename(&tmp_path, path);
    for delay_ms in [15u64, 30, 60, 100, 150] {
        match &res {
            Ok(()) => break,
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::ResourceBusy
                ) =>
            {
                std::thread::sleep(Duration::from_millis(delay_ms));
                res = fs::rename(&tmp_path, path);
            }
            Err(_) => break,
        }
    }
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

pub fn load_canvas(project_root: &Path) -> Result<CanvasDocument, String> {
    let path = canvas_file(project_root);
    if !path.exists() {
        return Ok(empty_document());
    }
    let _guard = acquire_lock(project_root).map_err(|e| format!("failed to acquire canvas lock: {e}"))?;
    read_unlocked(&path)
}

pub fn mutate_canvas<T, F>(project_root: &Path, mutator: F) -> Result<(CanvasDocument, T), String>
where
    F: FnOnce(&mut CanvasDocument) -> Result<T, String>,
{
    let path = canvas_file(project_root);
    let _guard = acquire_lock(project_root).map_err(|e| format!("failed to acquire canvas lock: {e}"))?;
    let mut doc = read_unlocked(&path)?;
    let out = mutator(&mut doc)?;
    doc.revision += 1;
    doc.updated_at = now_iso();
    let normalized = normalize_document(serde_json::to_value(&doc).unwrap_or(Value::Null));
    write_atomic(&path, &normalized).map_err(|e| format!("failed to save canvas: {e}"))?;
    Ok((normalized, out))
}
