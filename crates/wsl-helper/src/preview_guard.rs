use crate::fs_ops::at;
use protocol::HelperError;
use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
use std::fs::{self, File};
use std::path::{Component, Path};

fn forbidden() -> HelperError {
    HelperError::PreviewAccessForbidden {
        reason: "preview path is outside root or references a sensitive file".into(),
    }
}

fn sensitive(path: &Path) -> bool {
    let mut git = false;
    for part in path.iter() {
        let name = part.as_encoded_bytes();
        if matches!(
            name,
            b".ssh"
                | b".gnupg"
                | b".aws"
                | b".kube"
                | b".docker"
                | b".env"
                | b".netrc"
                | b".npmrc"
                | b".pypirc"
        ) || (name.starts_with(b".env.") && name != b".env.example")
            || (git && name == b"config")
        {
            return true;
        }
        git = name == b".git";
    }
    false
}

pub fn open(root: &Path, relative: &str) -> Result<(File, u64), HelperError> {
    let path = Path::new(relative);
    if relative.contains('\0')
        || path.is_absolute()
        || path.components().any(|c| c == Component::ParentDir)
        || sensitive(&root.join(path))
    {
        return Err(forbidden());
    }
    let root = fs::canonicalize(root).map_err(at(root))?;
    let requested = root.join(path);
    if sensitive(&requested) {
        return Err(forbidden());
    }
    let target = fs::canonicalize(&requested).map_err(at(&requested))?;
    let inside = target.strip_prefix(&root).map_err(|_| forbidden())?;
    if sensitive(&target) || inside.as_os_str().is_empty() {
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
