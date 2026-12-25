use crate::reply;
use crossbeam_channel::{Receiver, Sender, after, bounded, never, select};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use protocol::{Frame, FrameKind, GuestPosixPath, HelperError, HelperEvent, HelperResponse};
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const MAX_WATCHES: usize = 256;
const DEBOUNCE: Duration = Duration::from_millis(150);

fn reconcile(
    watcher: &mut RecommendedWatcher,
    current: &mut HashSet<PathBuf>,
    dirs: Vec<GuestPosixPath>,
) -> notify::Result<()> {
    let mut next = HashSet::new();
    for dir in dirs {
        if !dir.as_ref().is_dir() {
            continue;
        }
        next.insert(dir.as_ref().to_path_buf());
        if next.len() == MAX_WATCHES {
            break;
        }
    }
    for dir in current.difference(&next).cloned().collect::<Vec<_>>() {
        if let Err(err) = watcher.unwatch(&dir)
            && !matches!(
                err.kind,
                notify::ErrorKind::WatchNotFound | notify::ErrorKind::PathNotFound
            )
        {
            return Err(err);
        }
        current.remove(&dir);
    }
    for dir in next {
        if !current.contains(&dir) {
            if let Err(err) = watcher.watch(&dir, RecursiveMode::NonRecursive) {
                // The directory may be deleted between the existence check and registering the watch.
                match &err.kind {
                    notify::ErrorKind::PathNotFound => continue,
                    notify::ErrorKind::Io(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        continue;
                    }
                    _ => return Err(err),
                }
            }
            current.insert(dir);
        }
    }
    Ok(())
}

fn paths(items: impl IntoIterator<Item = PathBuf>) -> Vec<GuestPosixPath> {
    items
        .into_iter()
        .filter_map(|p| p.into_os_string().into_string().ok()?.try_into().ok())
        .collect()
}

#[derive(Default)]
struct Pending {
    dirs: BTreeSet<PathBuf>,
    files: BTreeSet<PathBuf>,
}

impl Pending {
    fn add(&mut self, event: Event, current: &HashSet<PathBuf>) {
        for path in event.paths {
            if current.contains(&path) {
                self.dirs.insert(path.clone());
            }
            if let Some(parent) = path.parent()
                && current.contains(parent)
            {
                self.dirs.insert(parent.to_owned());
            }
            if self.files.len() < 1024 {
                self.files.insert(path);
            }
        }
    }

    fn emit(self, current: &HashSet<PathBuf>, out: &Sender<Frame>) {
        let dirs = paths(self.dirs.into_iter().filter(|d| current.contains(d)));
        if dirs.is_empty() {
            return;
        }
        let mut event = HelperEvent::FsChanged {
            dirs,
            paths: paths(self.files.into_iter().filter(|p| {
                current.contains(p) || p.parent().is_some_and(|dir| current.contains(dir))
            })),
        };
        // Under event storms, prioritize directory entries so the host can re-read affected folders.
        let frame = Frame::json(FrameKind::PushEvent, 0, &event).or_else(|_| {
            if let HelperEvent::FsChanged { paths, .. } = &mut event {
                paths.clear();
            }
            Frame::json(FrameKind::PushEvent, 0, &event)
        });
        if let Ok(frame) = frame {
            let _ = out.send(frame);
        }
    }
}

pub fn run(commands: Receiver<(u32, Vec<GuestPosixPath>)>, out: Sender<Frame>) {
    let (tx, events) = bounded(512);
    let overflow = Arc::new(AtomicBool::new(false));
    let lost = overflow.clone();
    let watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
        if let Ok(ref event) = result
            && event.kind.is_access()
            && !matches!(
                event.kind,
                EventKind::Access(notify::event::AccessKind::Close(
                    notify::event::AccessMode::Write
                ))
            )
        {
            return;
        }
        if tx.try_send(result).is_err() {
            lost.store(true, Ordering::Relaxed);
        }
    });
    let mut watcher = match watcher {
        Ok(w) => w,
        Err(e) => {
            for (id, _) in commands {
                reply(
                    &out,
                    id,
                    Err(HelperError::Io {
                        message: e.to_string(),
                    }),
                );
            }
            return;
        }
    };
    let mut current = HashSet::new();
    let mut pending = Pending::default();
    let mut timer = never();
    loop {
        select! {
            recv(commands) -> cmd => {
                let Ok((id, dirs)) = cmd else { break };
                let result = reconcile(&mut watcher, &mut current, dirs)
                    .map(|_| HelperResponse::Ack)
                    .map_err(|e| HelperError::Io { message: e.to_string() });
                reply(&out, id, result);
            }
            recv(events) -> event => {
                let Ok(event) = event else { break };
                match event {
                    Ok(event) if !event.need_rescan() => pending.add(event, &current),
                    _ => pending.dirs.extend(current.iter().cloned()),
                }
                if overflow.swap(false, Ordering::Relaxed) {
                    pending.dirs.extend(current.iter().cloned());
                }
                timer = after(DEBOUNCE);
            }
            recv(timer) -> _ => {
                std::mem::take(&mut pending).emit(&current, &out);
                timer = never();
            }
        }
    }
}
