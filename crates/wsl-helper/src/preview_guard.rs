use crate::fs_ops::at;
use protocol::{HelperError, sensitive_path};
use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
use std::fs::{self, File};
use std::path::{Component, Path};

fn forbidden() -> HelperError {
    HelperError::PreviewAccessForbidden {
        reason: "preview path is outside root or references a sensitive file".into(),
    }
}

pub fn open(root: &Path, relative: &str) -> Result<(File, u64), HelperError> {
    let path = Path::new(relative);
    if relative.contains('\0')
        || path.is_absolute()
        || path.components().any(|c| c == Component::ParentDir)
        || sensitive_path(&root.join(path))
    {
        return Err(forbidden());
    }
    let root = fs::canonicalize(root).map_err(at(root))?;
    let requested = root.join(path);
    if sensitive_path(&requested) {
        return Err(forbidden());
    }
    let target = fs::canonicalize(&requested).map_err(at(&requested))?;
    let inside = target.strip_prefix(&root).map_err(|_| forbidden())?;
    if sensitive_path(&target) || inside.as_os_str().is_empty() {
        return Err(forbidden());
    }
    // Open only the canonicalized in-root path to prevent post-validation symlink swaps.
    let dir = File::open(&root).map_err(at(&root))?;
    let fd = openat2(
        &dir,
        inside,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
    )
    .map_err(|e| match e {
        rustix::io::Errno::XDEV | rustix::io::Errno::LOOP => forbidden(),
        _ => at(&target)(e.into()),
    })?;
    let file = File::from(fd);
    let metadata = file.metadata().map_err(at(&target))?;
    if !metadata.is_file() {
        return Err(forbidden());
    }
    Ok((file, metadata.len()))
}
