use protocol::HelperRequest::*;
use protocol::HelperResponse::*;
use protocol::{
    DEFAULT_EDITABLE_BYTES, EntryKind, FLAG_ATTACHMENT, Frame, FrameKind, GuestPosixPath,
    HelperError, HelperEvent, HelperRequest, HelperResponse, LineEnding, MAX_CHUNK,
    TextLoadOutcome, WriteOutcome, attach_response, read_magic, write_magic, write_request,
};
use std::fs::{self, File, Permissions};
use std::io::{BufReader, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::{TempDir, tempdir_in};

const BIN: &str = env!("CARGO_BIN_EXE_wsl-helper");
const WAIT: Duration = Duration::from_secs(3);

fn guest(path: impl AsRef<Path>) -> GuestPosixPath {
    path.as_ref().to_str().unwrap().try_into().unwrap()
}

fn temp() -> TempDir {
    tempdir_in("/tmp").unwrap()
}

struct Client {
    child: Child,
    frames: Receiver<Frame>,
    next: u32,
}

impl Client {
    fn new() -> Self {
        let mut cmd = Command::new(BIN);
        cmd.env("HERDR_CONFIG_PATH", "/nonexistent/lightty-test/config.toml");
        cmd.env("LIGHTTY_CONFIG_PATH", "/nonexistent/lightty-test/config.json");
        Self::start(cmd)
    }

    fn start(mut command: Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (ready, hello) = mpsc::channel();
        let (tx, frames) = mpsc::sync_channel(1);
        thread::spawn(move || {
            ready.send(read_magic(&mut stdout)).unwrap();
            while let Some(frame) = Frame::read(&mut stdout).unwrap() {
                if tx.send(frame).is_err() {
                    break;
                }
            }
        });
        hello.recv_timeout(WAIT).unwrap().unwrap();
        write_magic(child.stdin.as_mut().unwrap()).unwrap();
        Self {
            child,
            frames,
            next: 1,
        }
    }

    fn send(&mut self, request: HelperRequest) -> u32 {
        let id = self.next;
        self.next += 1;
        write_request(self.child.stdin.as_mut().unwrap(), id, request).unwrap();
        id
    }

    fn receive(&self) -> Frame {
        self.frames.recv_timeout(WAIT).expect("timed out waiting for helper")
    }

    fn response(&self, id: u32) -> HelperResponse {
        let head = self.receive();
        assert_eq!((head.req_id, head.kind), (id, FrameKind::RpcResponse));
        let mut value = head.decode().unwrap();
        if head.flags == FLAG_ATTACHMENT {
            let mut body = vec![];
            loop {
                let part = self.receive();
                assert_eq!(part.req_id, id);
                if part.kind == FrameKind::StreamEnd {
                    assert!(part.payload.is_empty());
                    break;
                }
                assert_eq!(part.kind, FrameKind::StreamChunk);
                body.extend(part.payload);
            }
            attach_response(&mut value, body).unwrap();
        } else {
            assert_eq!(head.flags, 0);
        }
        value
    }

    fn call(&mut self, req: HelperRequest) -> HelperResponse {
        let id = self.send(req);
        self.response(id)
    }

    fn read(&mut self, path: impl AsRef<Path>) -> TextLoadOutcome {
        let response = self.call(ReadTextFile {
            path: guest(path),
            max_editable_bytes: DEFAULT_EDITABLE_BYTES,
        });
        let TextLoaded(value) = response else {
            panic!("{response:?}")
        };
        value
    }

    fn close(mut self) {
        let start = Instant::now();
        drop(self.child.stdin.take());
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "{status}");
                break;
            }
            assert!(
                start.elapsed() < Duration::from_millis(100),
                "process did not exit promptly after stdin EOF"
            );
            thread::sleep(Duration::from_millis(1));
        }
        let elapsed = start.elapsed();
        eprintln!("EOF -> exit 0 {elapsed:?}");
        assert!(elapsed < Duration::from_millis(100));
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            drop(self.child.stdin.take());
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn write(
    path: &Path,
    content: &str,
    ending: LineEnding,
    bom: bool,
    expected: Option<WriteOutcome>,
    force: bool,
) -> HelperRequest {
    WriteTextFile {
        path: guest(path),
        content: content.into(),
        line_ending: ending,
        has_bom: bom,
        expected_mtime_ns: expected.as_ref().map(|m| m.mtime_ns),
        expected_size: expected.map(|m| m.size),
        force_overwrite: force,
    }
}

fn preview(root: &Path, relative: &str) -> HelperRequest {
    OpenPreviewStream {
        preview_root: guest(root),
        relative_path: relative.into(),
        offset: 0,
        max_bytes: None,
    }
}

#[test]
fn self_check_is_silent_and_bad_handshake_fails() {
    let output = Command::new(BIN).arg("--self-check").output().unwrap();
    assert!(output.status.success() && output.stdout.is_empty() && output.stderr.is_empty());
    let mut child = Command::new(BIN)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"badmagic").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stdout, b"WSLGW01\n");
}

#[test]
fn directories_first_hidden_links_and_stable_ties() {
    let dir = temp();
    let p = dir.path();
    fs::create_dir(p.join("Zoo")).unwrap();
    for file in [".hide", "A", "a", "b"] {
        fs::write(p.join(file), "a").unwrap();
    }
    symlink("Zoo", p.join("Docs")).unwrap();
    symlink("a", p.join("alias")).unwrap();
    symlink("missing", p.join("broken")).unwrap();
    let mut h = Client::new();
    let DirList { entries } = h.call(ListDir {
        path: guest(p),
        include_hidden: false,
    }) else {
        panic!()
    };
    use EntryKind::*;
    assert_eq!(
        entries
            .iter()
            .map(|e| (e.name.as_str(), e.kind))
            .collect::<Vec<_>>(),
        [
            ("Docs", SymlinkDirectory),
            ("Zoo", Directory),
            ("A", File),
            ("a", File),
            ("alias", SymlinkFile),
            ("b", File),
            ("broken", BrokenSymlink)
        ]
    );
    assert_eq!(entries[0].symlink_target.as_deref(), Some("Zoo"));
    let DirList { entries } = h.call(ListDir {
        path: guest(p),
        include_hidden: true,
    }) else {
        panic!()
    };
    assert_eq!(entries.len(), 8);
    assert!(entries[2].is_hidden);
    assert_eq!(
        h.call(StatPath {
            path: guest(p.join("missing"))
        }),
        Stat { entry: None }
    );
    assert_eq!(
        h.call(StatPath {
            path: guest(p.join("broken"))
        }),
        Stat {
            entry: entries.last().cloned()
        }
    );
}

#[test]
fn save_through_link_preserves_mode_bom_and_crlf() {
    let dir = temp();
    let path = dir.path().join("run.sh");
    let link = dir.path().join("start");
    fs::write(&path, b"\xef\xbb\xbfhi\r\n").unwrap();
    fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
    symlink("run.sh", &link).unwrap();
    let old = fs::metadata(&path).unwrap().ino();
    let mut h = Client::new();
    let TextLoadOutcome::Utf8 {
        content,
        line_ending,
        has_bom,
        size,
        mtime_ns,
        mode,
        ..
    } = h.read(&link)
    else {
        panic!()
    };
    assert_eq!(content, "hi\r\n");
    assert_eq!(
        (line_ending, has_bom, mode),
        (LineEnding::Crlf, true, 0o755)
    );
    let TextWritten(saved) = h.call(write(
        &link,
        "a\nb\r\n",
        line_ending,
        has_bom,
        Some(WriteOutcome { size, mtime_ns }),
        false,
    )) else {
        panic!()
    };
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("run.sh"));
    assert_eq!(fs::read(&path).unwrap(), b"\xef\xbb\xbfa\r\nb\r\n");
    let after = fs::metadata(&path).unwrap();
    assert_ne!(after.ino(), old);
    assert_eq!(after.mode() & 0o7777, 0o755);
    let Stat { entry: Some(entry) } = h.call(StatPath { path: guest(&path) }) else {
        panic!()
    };
    assert_eq!((saved.mtime_ns, saved.size), (entry.mtime_ns, 9));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    fs::remove_file(&path).unwrap();
    assert!(matches!(
        h.call(write(
            &link,
            "bad",
            line_ending,
            has_bom,
            Some(saved),
            false
        )),
        Error(HelperError::WriteConflict { .. })
    ));
    assert!(link.is_symlink());
    assert!(!path.exists());
}

#[test]
fn hardlinks_share_the_written_inode_and_mixed_newlines_are_verbatim() {
    let dir = temp();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    fs::write(&a, "old").unwrap();
    fs::set_permissions(&a, Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&a, &b).unwrap();
    let old = fs::metadata(&a).unwrap().ino();
    let mut h = Client::new();
    let text = "0\r\n1\n2";
    assert!(matches!(
        h.call(write(&a, text, LineEnding::Mixed, false, None, false)),
        TextWritten(_)
    ));
    assert_eq!(fs::read_to_string(&b).unwrap(), text);
    assert!(matches!(
        h.read(&b),
        TextLoadOutcome::Utf8 {
            line_ending: LineEnding::Mixed,
            ..
        }
    ));
    assert!(matches!(
        h.call(write(&a, text, LineEnding::Lf, false, None, false)),
        TextWritten(_)
    ));
    assert_eq!(fs::read_to_string(&b).unwrap(), "0\n1\n2");
    let m = fs::metadata(&a).unwrap();
    assert_eq!((m.ino(), m.nlink(), m.mode() & 0o777), (old, 2, 0o600));
}

#[test]
fn conflict_rejects_changed_size_timestamp_or_removed_target_unless_forced() {
    let dir = temp();
    let path = dir.path().join("file");
    let mut h = Client::new();
    let TextWritten(initial) = h.call(write(&path, "old", LineEnding::Lf, false, None, false))
    else {
        panic!()
    };
    fs::write(&path, "newer").unwrap();
    let Stat { entry: Some(now) } = h.call(StatPath { path: guest(&path) }) else {
        panic!()
    };
    for stale in [
        initial.clone(),
        WriteOutcome {
            mtime_ns: now.mtime_ns - 1,
            size: now.size,
        },
        WriteOutcome {
            mtime_ns: now.mtime_ns,
            size: now.size + 1,
        },
    ] {
        assert_eq!(
            h.call(write(
                &path,
                "bad",
                LineEnding::Lf,
                false,
                Some(stale),
                false
            )),
            Error(HelperError::WriteConflict {
                current_mtime_ns: now.mtime_ns,
                current_size: now.size
            })
        );
        assert_eq!(fs::read(&path).unwrap(), b"newer");
    }
    assert!(matches!(
        h.call(write(
            &path,
            "forced",
            LineEnding::Lf,
            false,
            Some(initial.clone()),
            true
        )),
        TextWritten(_)
    ));
    assert_eq!(fs::read(&path).unwrap(), b"forced");
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    fs::remove_file(&path).unwrap();
    assert!(matches!(
        h.call(write(
            &path,
            "bad",
            LineEnding::Lf,
            false,
            Some(initial),
            false
        )),
        Error(HelperError::WriteConflict { .. })
    ));
    assert!(!path.exists());
}

#[test]
fn classifies_binary_lossy_and_oversized_before_loading() {
    let dir = temp();
    let path = dir.path().join("file");
    let mut h = Client::new();
    for bytes in [b"text\0data".as_slice(), b"\xff\xfe", b"\xfe\xff"] {
        fs::write(&path, bytes).unwrap();
        assert!(matches!(h.read(&path), TextLoadOutcome::Binary { .. }));
    }
    let mut bad = vec![b'z'; 70_000];
    bad[0] = 0xff;
    fs::write(&path, bad).unwrap();
    let TextLoadOutcome::LossyNonUtf8 {
        preview_content,
        size,
        ..
    } = h.read(&path)
    else {
        panic!()
    };
    assert_eq!(size, 70_000);
    assert!(preview_content.starts_with('�'));
    assert_eq!(preview_content.chars().count(), 65536);
    File::create(&path)
        .unwrap()
        .set_len(DEFAULT_EDITABLE_BYTES + 1)
        .unwrap();
    assert!(matches!(
        h.read(&path),
        TextLoadOutcome::TooLarge {
            limit_bytes: DEFAULT_EDITABLE_BYTES,
            ..
        }
    ));
    fs::write(&path, "é").unwrap();
    assert!(matches!(
        h.call(ReadTextFile {
            path: guest(&path),
            max_editable_bytes: 1
        }),
        TextLoaded(TextLoadOutcome::TooLarge { size: 2, .. })
    ));
}

#[test]
fn multi_frame_text_is_saved_and_loaded_exactly() {
    let dir = temp();
    let path = dir.path().join("big");
    let text = "\u{20AC}\u{20AC}\n".repeat(90_000);
    let mut h = Client::new();
    assert!(matches!(
        h.call(write(&path, &text, LineEnding::Lf, false, None, false)),
        TextWritten(_)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    let TextLoadOutcome::Utf8 { content, .. } = h.read(&path) else {
        panic!()
    };
    assert_eq!(content, text);
}

#[test]
fn create_rename_delete_never_clobber_or_traverse_links() {
    let dir = temp();
    let folder = dir.path().join("folder");
    let file = folder.join("a");
    let to = folder.join("b");
    let link = dir.path().join("link");
    let mut h = Client::new();
    assert_eq!(
        h.call(CreateEntry {
            path: guest(&folder),
            is_dir: true
        }),
        Ack
    );
    assert_eq!(
        h.call(CreateEntry {
            path: guest(&file),
            is_dir: false
        }),
        Ack
    );
    assert!(matches!(
        h.call(CreateEntry {
            path: guest(&file),
            is_dir: false
        }),
        Error(HelperError::AlreadyExists { .. })
    ));
    fs::write(&file, "saved").unwrap();
    symlink("dangling", &to).unwrap();
    let rename = RenameEntry {
        from: guest(&file),
        to: guest(&to),
    };
    assert!(matches!(
        h.call(rename.clone()),
        Error(HelperError::AlreadyExists { .. })
    ));
    assert!(to.is_symlink());
    fs::remove_file(&to).unwrap();
    assert_eq!(h.call(rename), Ack);
    symlink(&folder, &link).unwrap();
    assert_eq!(
        h.call(DeleteEntry {
            path: guest(&link),
            recursive: true
        }),
        Ack
    );
    assert!(!link.is_symlink());
    assert_eq!(fs::read(&to).unwrap(), b"saved");
    assert!(matches!(
        h.call(DeleteEntry {
            path: guest(&folder),
            recursive: false
        }),
        Error(_)
    ));
    assert_eq!(
        h.call(DeleteEntry {
            path: guest(&folder),
            recursive: true
        }),
        Ack
    );
    assert!(!folder.exists());
}

#[test]
fn preview_rejects_escapes_sensitive_aliases_and_absolute_paths() {
    let dir = temp();
    let root = dir.path().join("site");
    fs::create_dir(&root).unwrap();
    fs::write(dir.path().join("outside"), "outside").unwrap();
    symlink("../outside", root.join("escape")).unwrap();
    fs::write(root.join("public"), "public").unwrap();
    let mut h = Client::new();
    for name in [
        ".ssh/id_rsa",
        ".gnupg/key",
        ".aws/config",
        ".kube/config",
        ".docker/config.json",
        ".env",
        ".env.local",
        ".env.production",
        ".env.example.old",
        ".netrc",
        ".npmrc",
        ".pypirc",
        ".git/config",
        "nested/.ssh/config",
        "nested/.git/config",
    ] {
        let p = root.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "private").unwrap();
        assert!(
            matches!(
                h.call(preview(&root, name)),
                Error(HelperError::PreviewAccessForbidden { .. })
            ),
            "{name}"
        );
    }
    symlink(".ssh/id_rsa", root.join("alias")).unwrap();
    symlink(".git", root.join("git")).unwrap();
    symlink("../public", root.join(".ssh/to_public")).unwrap();
    for name in [
        "../outside",
        "../../etc/passwd",
        "/etc/passwd",
        "escape",
        "alias",
        "git/config",
        ".ssh/to_public",
        "nested/../public",
        "a\0b",
    ] {
        assert!(
            matches!(
                h.call(preview(&root, name)),
                Error(HelperError::PreviewAccessForbidden { .. })
            ),
            "{name}"
        );
    }
    assert!(matches!(
        h.call(preview(&root, "missing")),
        Error(HelperError::NotFound { .. })
    ));
    assert!(matches!(
        h.read(root.join(".env")),
        TextLoadOutcome::Utf8 { .. }
    ));
    File::create(root.join(".env.example")).unwrap();
    assert!(matches!(
        h.call(preview(&root, ".env.example")),
        StreamOpened { size: 0, .. }
    ));
    let end = h.receive();
    assert_eq!(end.kind, FrameKind::StreamEnd);
    assert!(end.payload.is_empty());
}

#[test]
fn preview_chunks_interleave_with_stat_and_list_and_preserve_all_bytes() {
    let dir = temp();
    let path = dir.path().join("asset.bin");
    let bytes: Vec<u8> = (0..=255).cycle().take(MAX_CHUNK * 64 + 59).collect();
    fs::write(&path, &bytes).unwrap();
    symlink("asset.bin", dir.path().join("alias")).unwrap();
    let mut h = Client::new();
    let stream = h.send(preview(dir.path(), "alias"));
    assert!(matches!(h.response(stream),StreamOpened{size,..} if size==bytes.len() as u64));
    let first = h.receive();
    assert_eq!(
        (first.req_id, first.kind, first.payload.len()),
        (stream, FrameKind::StreamChunk, MAX_CHUNK)
    );
    let stat = h.send(StatPath { path: guest(&path) });
    let list = h.send(ListDir {
        path: guest(dir.path()),
        include_hidden: true,
    });
    let mut data = first.payload;
    let mut control = vec![];
    loop {
        let frame = h.receive();
        assert_eq!(frame.flags, 0);
        if frame.req_id == stream {
            if frame.kind == FrameKind::StreamEnd {
                assert!(frame.payload.is_empty());
                break;
            }
            assert_eq!(frame.kind, FrameKind::StreamChunk);
            assert!((1..=MAX_CHUNK).contains(&frame.payload.len()));
            data.extend(frame.payload);
        } else {
            assert_eq!(frame.kind, FrameKind::RpcResponse);
            match frame.decode::<HelperResponse>().unwrap() {
                Stat { entry: Some(e) } => {
                    assert_eq!((frame.req_id, e.size), (stat, bytes.len() as u64))
                }
                DirList { entries } => assert_eq!((frame.req_id, entries.len()), (list, 2)),
                other => panic!("{other:?}"),
            }
            control.push(frame.req_id);
            assert!(data.len() < bytes.len());
        }
    }
    assert_eq!(control, [stat, list]);
    assert_eq!(data, bytes);
}

#[test]
fn preview_truncation_reports_stream_end_error() {
    let dir = temp();
    let file = File::create(dir.path().join("changing")).unwrap();
    file.set_len(8 * 1024 * 1024).unwrap();
    let mut h = Client::new();
    let id = h.send(preview(dir.path(), "changing"));
    assert!(matches!(h.response(id), StreamOpened { .. }));
    file.set_len(0).unwrap();
    loop {
        let frame = h.receive();
        assert_eq!(frame.req_id, id);
        if frame.kind == FrameKind::StreamEnd {
            assert!(matches!(
                frame.decode::<HelperError>().unwrap(),
                HelperError::Io { .. }
            ));
            break;
        }
        assert_eq!(frame.kind, FrameKind::StreamChunk);
    }
    assert!(matches!(h.call(GetEnvInfo), EnvInfo(_)));
}

#[test]
fn nonrecursive_watches_debounce_and_reconcile() {
    let dir = temp();
    let p = dir.path();
    let nested = p.join("sub");
    fs::create_dir(&nested).unwrap();
    let mut h = Client::new();
    let watch = SyncWatches {
        dirs: vec![guest(p), guest(p)],
    };
    assert_eq!(h.call(watch.clone()), Ack);
    assert_eq!(h.call(watch), Ack);
    fs::write(nested.join("unwatched"), "x").unwrap();
    assert!(matches!(
        h.frames.recv_timeout(Duration::from_millis(200)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    let start = Instant::now();
    fs::write(p.join("one"), "1").unwrap();
    thread::sleep(Duration::from_millis(60));
    let last = Instant::now();
    fs::write(p.join("two"), "2").unwrap();
    let frame = h.frames.recv_timeout(Duration::from_millis(350)).unwrap();
    let elapsed = start.elapsed();
    eprintln!(
        "inotify -> PushEvent {elapsed:?}, last write {:?}",
        last.elapsed()
    );
    assert!(elapsed < Duration::from_millis(350));
    assert!(last.elapsed() >= Duration::from_millis(145));
    assert_eq!((frame.kind, frame.req_id), (FrameKind::PushEvent, 0));
    let HelperEvent::FsChanged { dirs, paths } = frame.decode().unwrap() else {
        panic!("expected file change event")
    };
    assert_eq!(dirs, [guest(p)]);
    assert_eq!(paths, [guest(p.join("one")), guest(p.join("two"))]);
    assert_eq!(h.call(SyncWatches { dirs: vec![] }), Ack);
    fs::write(p.join("one"), "3").unwrap();
    assert!(matches!(
        h.frames.recv_timeout(Duration::from_millis(210)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    h.close();
}

#[test]
fn deleted_directory_does_not_block_other_watches() {
    let dir = temp();
    let missing = dir.path().join("deleted");
    let live = dir.path().join("live");
    fs::create_dir(&missing).unwrap();
    fs::create_dir(&live).unwrap();
    let mut h = Client::new();
    let watch = SyncWatches {
        dirs: vec![guest(&missing), guest(&live)],
    };
    fs::remove_dir(missing).unwrap();
    assert_eq!(h.call(watch.clone()), Ack);
    assert_eq!(h.call(watch), Ack);
    let file = live.join("updated");
    fs::write(&file, "ok").unwrap();
    let HelperEvent::FsChanged { dirs, paths } = h.receive().decode().unwrap() else {
        panic!("expected file change event")
    };
    assert_eq!(dirs, [guest(live)]);
    assert_eq!(paths, [guest(file)]);
}

#[test]
fn watch_cap_counts_unique_directories_only() {
    let dir = temp();
    let paths: Vec<_> = (0..257)
        .map(|i| {
            let p = dir.path().join(i.to_string());
            fs::create_dir(&p).unwrap();
            p
        })
        .collect();
    let mut h = Client::new();
    let dirs = paths.iter().flat_map(|p| [guest(p), guest(p)]).collect();
    assert_eq!(h.call(SyncWatches { dirs }), Ack);
    fs::write(paths[255].join("last"), "ok").unwrap();
    fs::write(paths[256].join("extra"), "skip").unwrap();
    let frame = h.receive();
    let HelperEvent::FsChanged { dirs, paths: files } = frame.decode().unwrap() else {
        panic!("expected file change event")
    };
    assert_eq!(dirs, [guest(&paths[255])]);
    assert_eq!(files, [guest(paths[255].join("last"))]);
}

#[test]
fn eof_flushes_queued_control_response_and_exits() {
    let mut h = Client::new();
    let id = h.send(GetEnvInfo);
    drop(h.child.stdin.take());
    assert!(matches!(h.response(id), EnvInfo(_)));
    h.close();
}

#[test]
fn eof_exits_even_when_host_stops_reading_preview() {
    let dir = temp();
    File::create(dir.path().join("large"))
        .unwrap()
        .set_len(20 * 1024 * 1024)
        .unwrap();
    let mut h = Client::new();
    assert!(matches!(
        h.call(preview(dir.path(), "large")),
        StreamOpened { .. }
    ));
    assert_eq!(h.receive().kind, FrameKind::StreamChunk);
    h.close();
}

#[test]
fn trailing_slash_must_not_delete_the_link_target() {
    let dir = temp();
    let target = dir.path().join("target");
    let link = dir.path().join("link");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep"), "unchanged").unwrap();
    symlink(&target, &link).unwrap();
    let mut h = Client::new();
    let result = h.call(DeleteEntry {
        path: guest(link.join("")),
        recursive: true,
    });
    assert_eq!(fs::read(target.join("keep")).unwrap(), b"unchanged");
    assert_eq!(result, Ack);
    assert!(!link.is_symlink());
}

#[test]
fn saturated_preview_queue_cannot_block_eof() {
    let dir = temp();
    File::create(dir.path().join("large"))
        .unwrap()
        .set_len(20 * 1024 * 1024)
        .unwrap();
    let mut h = Client::new();
    assert!(matches!(
        h.call(preview(dir.path(), "large")),
        StreamOpened { .. }
    ));
    assert_eq!(h.receive().kind, FrameKind::StreamChunk);
    for _ in 0..16 {
        h.send(preview(dir.path(), "large"));
    }
    h.close();
}

impl Client {
    fn spawn_pty(&mut self, dir: &Path) -> (u32, String) {
        let PtySpawned { pty_id, shell, cwd } = self.call(PtySpawn {
            remote: None,
            cwd: Some(guest(dir)),
            cols: 84,
            rows: 26,
            xpixel: 840,
            ypixel: 520,
        }) else {
            panic!("terminal was not spawned")
        };
        assert_ne!(pty_id, 0);
        assert_eq!(cwd, guest(dir));
        assert!(Path::new(&shell).is_absolute());
        (pty_id, shell)
    }

    fn frame(&mut self, frame: Frame) {
        frame.write(self.child.stdin.as_mut().unwrap()).unwrap();
    }

    fn input(&mut self, id: u32, bytes: &[u8]) {
        self.frame(Frame::new(FrameKind::PtyData, id, bytes.to_vec()));
    }

    fn terminal_until(&self, id: u32, marker: &str) -> Vec<u8> {
        let mut output = Vec::new();
        let start = Instant::now();
        while !output.windows(marker.len()).any(|w| w == marker.as_bytes()) {
            let frame = self
                .frames
                .recv_timeout(WAIT.saturating_sub(start.elapsed()))
                .unwrap_or_else(|_| {
                    panic!(
                        "did not receive {marker}, output was {:?}",
                        String::from_utf8_lossy(&output)
                    )
                });
            assert_eq!((frame.kind, frame.req_id), (FrameKind::PtyData, id));
            output.extend(frame.payload);
        }
        output
    }

    fn exited(&self, id: u32) -> HelperEvent {
        loop {
            let frame = self.receive();
            if frame.kind == FrameKind::PushEvent {
                let event = frame.decode().unwrap();
                assert!(matches!(event, HelperEvent::PtyExited { pty_id, .. } if pty_id == id));
                return event;
            }
            assert_eq!((frame.kind, frame.req_id), (FrameKind::PtyData, id));
        }
    }
}

fn pid_in(dir: &Path) -> u32 {
    fs::read_to_string(dir.join("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

#[test]
fn cwd_change_after_silent_cd_then_no_idle_polling() {
    let dir = temp();
    let dest = dir.path().join("caf\u{00E9} A");
    fs::create_dir(&dest).unwrap();
    let mut h = Client::new();
    let (id, _) = h.spawn_pty(dir.path());
    h.input(id, "unset HISTFILE; stty -echo; printf 'Start%s\\n' Here; sleep 0.05; cd 'caf\u{00E9} A'; read -r done\n".as_bytes());
    let mut output = Vec::new();
    let deadline = Instant::now() + WAIT;
    loop {
        let frame = h
            .frames
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        if frame.kind == FrameKind::PushEvent {
            assert_eq!(
                frame.decode::<HelperEvent>().unwrap(),
                HelperEvent::PtyCwdChanged {
                    pty_id: id,
                    cwd: guest(&dest)
                }
            );
            break;
        }
        assert_eq!((frame.kind, frame.req_id), (FrameKind::PtyData, id));
        output.extend(frame.payload);
    }
    assert!(String::from_utf8_lossy(&output).contains("StartHere"));
    // While the main thread blocks in poll, no voluntary context switches should accumulate across throttle intervals.
    let sleeps = || {
        let status = fs::read_to_string(format!("/proc/{}/status", h.child.id())).unwrap();
        status
            .lines()
            .find_map(|l| l.strip_prefix("voluntary_ctxt_switches:"))
            .unwrap()
            .trim()
            .parse::<u64>()
            .unwrap()
    };
    thread::sleep(Duration::from_millis(240));
    let before = sleeps();
    assert!(matches!(
        h.frames.recv_timeout(Duration::from_millis(480)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    assert_eq!(sleeps(), before);
    h.input(id, b"\nexit\n");
    h.exited(id);
}

#[test]
fn login_shell_owns_tty_and_receives_winch_then_exits() {
    let dir = temp();
    let mut h = Client::new();
    let (id, shell) = h.spawn_pty(dir.path());
    h.input(id, br#"unset HISTFILE; stty -echo; echo $$ > pid; test -t 0 && test -t 1 && test -t 2 && test -r /dev/tty && printf '\nTTY:%s:%s:%s:%s\n' "$0" "$TERM" "$COLORTERM" "$PWD"; stty size; trap 'printf "\nWIN%s\n" CH; stty size' WINCH; printf '\nREADY%s\n' NOW
"#);
    let buf = h.terminal_until(id, "READYNOW");
    let text = String::from_utf8_lossy(&buf);
    let name = shell.rsplit('/').next().unwrap();
    assert!(
        text.contains(&format!(
            "TTY:-{name}:xterm-256color:truecolor:{}",
            dir.path().display()
        )),
        "{text}"
    );
    assert!(
        text.contains("26 84")
            && !text.contains("no job control")
            && !text.contains("cannot set terminal process group"),
        "{text}"
    );
    let pid = pid_in(dir.path());
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let ids: Vec<_> = stat
        .rsplit_once(") ")
        .unwrap()
        .1
        .split_whitespace()
        .collect();
    assert_eq!(ids[2], pid.to_string());
    assert_eq!(ids[3], pid.to_string());
    assert_ne!(ids[4], "0");
    assert_eq!(ids[5], pid.to_string());
    for entry in fs::read_dir(format!("/proc/{pid}/fd")).unwrap().flatten() {
        if let Ok(link) = fs::read_link(entry.path()) {
            let link = link.to_string_lossy();
            assert!(
                !link.contains("inotify")
                    && !link.contains("ptmx")
                    && !link.contains("pipe:[")
                    && !link.contains("eventfd"),
                "{link}"
            );
        }
    }
    let req = h.send(PtyResize {
        pty_id: id,
        cols: 117,
        rows: 39,
        xpixel: 1170,
        ypixel: 780,
    });
    let mut ack = false;
    let mut output = String::new();
    while !ack || !output.contains("39 117") {
        let f = h.receive();
        if f.kind == FrameKind::RpcResponse {
            assert_eq!(f.req_id, req);
            assert_eq!(f.decode::<HelperResponse>().unwrap(), Ack);
            ack = true;
        } else {
            assert_eq!((f.kind, f.req_id), (FrameKind::PtyData, id));
            output.push_str(&String::from_utf8_lossy(&f.payload));
        }
    }
    assert!(output.contains("WINCH"));
    h.input(id, b"exit 17\n");
    assert_eq!(
        h.exited(id),
        HelperEvent::PtyExited {
            pty_id: id,
            exit_code: Some(17),
            signal: None
        }
    );
    assert!(!alive(pid));
    assert_eq!(h.call(PtyClose { pty_id: id }), Ack);
    h.close();
}

#[test]
fn zero_credit_blocks_only_output_and_ctrl_c_interrupts_the_foreground_job() {
    let dir = temp();
    let mut h = Client::new();
    let (id, _) = h.spawn_pty(dir.path());
    h.input(
        id,
        b"unset HISTFILE; stty -echo; yes; echo stopped > interrupted\n",
    );
    for window in [262144, 137] {
        let mut received = 0;
        while received < window {
            let frame = h.receive();
            assert_eq!((frame.kind, frame.req_id), (FrameKind::PtyData, id));
            assert!((1..=MAX_CHUNK).contains(&frame.payload.len()));
            received += frame.payload.len();
        }
        assert_eq!(received, window);
        assert!(h.frames.recv_timeout(Duration::from_millis(50)).is_err());
        assert!(matches!(
            h.call(ListDir {
                path: guest(dir.path()),
                include_hidden: false
            }),
            DirList { .. }
        ));
        if window == 262144 {
            h.frame(Frame::pty_window(id, 137));
        }
    }
    assert!(!dir.path().join("interrupted").exists());
    h.input(id, b"\x03");
    // Without refilling the window, verify that the foreground job was terminated.
    h.input(id, b"echo stopped > interrupted\n");
    let start = Instant::now();
    while !dir.path().join("interrupted").exists() {
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "zero credit window blocked Ctrl+C"
        );
        thread::sleep(Duration::from_millis(5));
    }
    h.frame(Frame::pty_window(id, 262144));
    h.input(id, b"printf '\\nRE%s\\n' SUMED; exit\n");
    h.terminal_until(id, "RESUMED");
    h.exited(id);
    h.close();
}

#[test]
fn close_and_eof_reap_even_hup_ignoring_shells() {
    for explicit in [true, false] {
        let dir = temp();
        let mut h = Client::new();
        let (id, _) = h.spawn_pty(dir.path());
        h.input(
            id,
            b"unset HISTFILE; trap '' HUP; echo $$ > pid; printf '\\nPID%s\\n' SAVED\n",
        );
        h.terminal_until(id, "PIDSAVED");
        let pid = pid_in(dir.path());
        assert!(alive(pid));
        if explicit {
            let req = h.send(PtyClose { pty_id: id });
            loop {
                let frame = h.receive();
                if frame.kind == FrameKind::RpcResponse {
                    assert_eq!(frame.req_id, req);
                    assert_eq!(frame.decode::<HelperResponse>().unwrap(), Ack);
                    break;
                }
                assert_eq!(frame.kind, FrameKind::PtyData);
            }
            h.exited(id);
            assert!(!alive(pid));
            assert_eq!(h.call(PtyClose { pty_id: id }), Ack);
        }
        h.close();
        assert!(!alive(pid));
    }
}

#[test]
fn exited_job_keeps_its_uncredited_tail_without_a_zombie() {
    let dir = temp();
    let mut h = Client::new();
    let (id, _) = h.spawn_pty(dir.path());
    h.input(id, b"unset HISTFILE; stty -echo; echo $$ > pid; printf 'BYTES%s' NOW; read n; exec head -c \"$n\" /dev/zero\n");
    let used = h.terminal_until(id, "BYTESNOW").len();
    let remaining = 262144 - used;
    let pid = pid_in(dir.path());
    h.input(id, format!("{}\n", remaining + 512).as_bytes());
    let mut bytes = 0;
    while bytes < remaining {
        let part = h.receive();
        assert_eq!(part.kind, FrameKind::PtyData);
        assert!(part.payload.iter().all(|&b| b == 0));
        bytes += part.payload.len();
    }
    let start = Instant::now();
    while alive(pid) {
        assert!(start.elapsed() < WAIT, "exited terminal process was not reaped");
        thread::sleep(Duration::from_millis(2));
    }
    assert!(h.frames.recv_timeout(Duration::from_millis(25)).is_err());
    h.frame(Frame::pty_window(id, 512));
    while bytes < remaining + 512 {
        let part = h.receive();
        assert_eq!(part.kind, FrameKind::PtyData);
        bytes += part.payload.len();
    }
    assert_eq!(bytes, remaining + 512);
    assert!(matches!(
        h.exited(id),
        HelperEvent::PtyExited {
            exit_code: Some(0),
            ..
        }
    ));
    h.close();
}

#[test]
fn eof_during_a_foreground_job_reaps_both_processes() {
    let dir = temp();
    let mut h = Client::new();
    let (id, _) = h.spawn_pty(dir.path());
    h.input(id, b"unset HISTFILE; echo $$ > pid; sh -c 'trap \"\" HUP; echo $$ > job; printf \"FORE%s\" GROUND; exec sleep 30'\n");
    h.terminal_until(id, "FOREGROUND");
    let pid = pid_in(dir.path());
    let job = fs::read_to_string(dir.path().join("job"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(alive(pid) && alive(job));
    h.close();
    assert!(
        !alive(pid) && !alive(job),
        "shell or foreground job remained alive after terminal close"
    );
}

#[test]
fn ssh_hosts_are_config_only_concrete_and_single_level() {
    let root = temp();
    let ssh = root.path().join(".ssh");
    fs::create_dir_all(ssh.join("conf.d")).unwrap();
    let absolute = root.path().join("absolute.conf");
    fs::write(&absolute, "Host office\n User bob\n").unwrap();
    fs::write(ssh.join("id_ed25519"), "Host never-read\n").unwrap();
    fs::write(
        ssh.join("conf.d/team.conf"),
        "Host alpha beta !ignored *.lab\nUser=dev\n Port 2222\nInclude ignored\n",
    )
    .unwrap();
    fs::write(ssh.join("ignored"), "Host nested\n").unwrap();
    fs::write(ssh.join("extra"), "Host staging\n").unwrap();
    let config = format!(
        r#"Include conf.d/*.conf '{}' extra id_*
Host home
 User alice # notes
 Port=22
 IdentityFile ~/.ssh/id_ed25519
Host gitlab.com gitee.com github.com git@test
Host forge
 HostName GitHub.COM
Host repo
 User git
Host * ? !foo -option
"#,
        absolute.display()
    );
    fs::write(ssh.join("config"), config).unwrap();
    let mut cmd = Command::new(BIN);
    cmd.env("HOME", root.path());
    let mut h = Client::start(cmd);
    let SshHosts { hosts, .. } = h.call(ListSshHosts) else {
        panic!()
    };
    let list: Vec<_> = hosts
        .iter()
        .map(|a| (a.alias.as_str(), a.user.as_deref(), a.port))
        .collect();
    assert_eq!(
        list,
        [
            ("alpha", Some("dev"), Some(2222)),
            ("beta", Some("dev"), Some(2222)),
            ("home", Some("alice"), Some(22)),
            ("office", Some("bob"), None),
            ("staging", None, None)
        ]
    );
    h.close();
}

#[test]
fn ssh_option_request_is_rejected_before_any_launch() {
    let mut h = Client::new();
    let request = br#"{"op":"pty_spawn","cwd":null,"cols":80,"rows":24,"remote":{"host":"-oProxyCommand=bad","transport":"ssh"}}"#;
    h.frame(Frame::new(FrameKind::RpcRequest, 1, request.to_vec()));
    assert!(h.frames.recv_timeout(WAIT).is_err());
    assert!(!h.child.wait().unwrap().success());
}

#[test]
fn stage_temp_file_writes_private_image_and_rejects_bad_extensions() {
    let mut h = Client::new();
    let payload: Vec<u8> = b"\x89PNG\r\n\x1a\n"
        .iter()
        .copied()
        .chain((0..=255u8).cycle().take(80_000))
        .collect();
    let TempFileStaged { path } = h.call(StageTempFile {
        ext: "PNG".into(),
        data: payload.clone(),
    }) else {
        panic!("expected staged image path");
    };
    assert!(path.as_str().ends_with(".png"), "{}", path.as_str());
    let saved = fs::read(path.as_ref()).unwrap();
    assert_eq!(saved, payload);
    assert_eq!(
        fs::metadata(path.as_ref()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let _ = fs::remove_file(path.as_ref());

    assert!(matches!(
        h.call(StageTempFile {
            ext: "../sh".into(),
            data: vec![1, 2, 3],
        }),
        Error(_)
    ));
    h.close();
}

#[test]
fn usage_rpc_isolated_roundtrip_and_large_attachment() {
    let dir = temp();
    let usage_dir = dir.path().join("usage-store");
    let fake_home = dir.path().join("home");
    let pi_dir = fake_home.join(".pi/agent/sessions");
    let claude_dir = dir.path().join("claude-data");
    let proj_dir = claude_dir.join("projects/-home-demo-work");
    fs::create_dir_all(&pi_dir).unwrap();
    fs::create_dir_all(&proj_dir).unwrap();

    fs::write(
        pi_dir.join("s1.jsonl"),
        r#"{"type":"message","id":"p1","timestamp":"2026-12-01T00:00:00Z","message":{"role":"assistant","model":"m-pi","responseId":"r1","usage":{"input":100,"output":25,"cacheRead":50,"totalTokens":175}}}"#.to_owned() + "\n",
    )
    .unwrap();
    fs::write(
        proj_dir.join("sess.jsonl"),
        r#"{"type":"assistant","timestamp":"2026-12-01T00:00:00Z","sessionId":"sess","cwd":"/home/demo/work","message":{"id":"m1","model":"claude-opus-4-6","usage":{"input_tokens":10,"output_tokens":5},"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"echo hello-usage-token"}}]}}"#.to_owned() + "\n",
    )
    .unwrap();
    let sb_log = dir.path().join("sing-box.log");
    fs::write(
        &sb_log,
        "-0700 2026-12-01 00:00:01 INFO [1 0ms] outbound/hysteria2[isolated-proxy]: outbound connection to api.anthropic.com:443\n",
    )
    .unwrap();

    let mut cmd = Command::new(BIN);
    cmd.env("HERDR_CONFIG_PATH", "/nonexistent/lightty-test/config.toml")
        .env("LIGHTTY_CONFIG_PATH", "/nonexistent/lightty-test/config.json")
        .env("HOME", &fake_home)
        .env("LIGHTTY_USAGE_DIR", &usage_dir)
        .env("LIGHTTY_CLAUDE_DIR", &claude_dir)
        .env("LIGHTTY_SINGBOX_LOG", &sb_log)
        .env("LIGHTTY_SINGBOX_EXPECTED_TAG", "isolated-proxy");
    let mut h = Client::start(cmd);

    let JsonPayload { json: audit_json } = h.call(UsageAuditSummary {
        force_refresh: true,
    }) else {
        panic!("expected audit summary JSON");
    };
    assert!(audit_json.contains("\"totalModelCalls\":1"), "{audit_json}");
    assert!(audit_json.contains("\"singBoxEnabled\":true"), "{audit_json}");
    assert!(audit_json.contains("\"singBoxTotalConns\":1"), "{audit_json}");

    let JsonPayload { json: detail_json } = h.call(UsageAuditToolDetail { id: "t1".into() }) else {
        panic!("expected tool detail JSON");
    };
    assert!(detail_json.contains("hello-usage-token"), "{detail_json}");

    let JsonPayload { json: search_json } = h.call(UsageAuditSearch {
        query: "hello-usage-token".into(),
    }) else {
        panic!("expected search IDs JSON");
    };
    assert_eq!(search_json, r#"["t1"]"#);

    let JsonPayload { json: root_json } = h.call(UsageRootTokens {
        force_refresh: true,
    }) else {
        panic!("expected Root Token JSON");
    };
    assert!(root_json.contains("\"totalCalls\":1"), "{root_json}");
    assert!(root_json.contains("\"totalTokens\":175"), "{root_json}");

    assert!(usage_dir.join("audit-store.json").is_file());
    assert!(usage_dir.join("root-token-store.json").is_file());
    h.close();
}

fn build_isolated_rail_bin(bin_dir: &Path, omit: &[&str]) {
    fs::create_dir_all(bin_dir).unwrap();
    for cmd in [
        "sh", "bash", "env", "python3", "curl", "jq", "perl", "mkdir", "cp", "chmod", "mv", "rm",
        "touch", "cat",
    ] {
        if omit.contains(&cmd) {
            continue;
        }
        let out = Command::new("sh")
            .args(["-c", &format!("command -v {cmd}")])
            .output()
            .unwrap();
        if out.status.success() {
            let target = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !target.is_empty() {
                symlink(target, bin_dir.join(cmd)).unwrap();
            }
        }
    }
}

fn write_fake_herdr_cli(path: &Path) {
    let script = r#"#!/usr/bin/env python3
import json, os, sys
from pathlib import Path

log_file = Path(os.environ["FAKE_HERDR_LOG"])
state_file = Path(os.environ["FAKE_HERDR_STATE"])
args = sys.argv[1:]
with log_file.open("a", encoding="utf-8") as fh:
    fh.write(json.dumps(args) + "\n")

state = json.loads(state_file.read_text()) if state_file.exists() else {"plugins": {}}
def save():
    state_file.write_text(json.dumps(state))

if args == ["--version"]:
    print("herdr 0.9.5")
    sys.exit(0)
if args[:2] == ["plugin", "list"]:
    plugins = state["plugins"]
    print(f"{len(plugins)} plugins installed:")
    for pid, meta in plugins.items():
        print(f"- {pid} (rail) enabled [{meta['source']}]")
    sys.exit(0)
if args[:2] == ["plugin", "link"]:
    state["plugins"]["finecat.rail"] = {"source": f"local:{args[2]}"}
    save()
    sys.exit(0)
if args[:2] == ["plugin", "unlink"]:
    state["plugins"].pop(args[2], None)
    save()
    sys.exit(0)
if args[:2] == ["plugin", "uninstall"]:
    state["plugins"].pop(args[2], None)
    save()
    sys.exit(0)
if args[:2] == ["server", "reload-config"]:
    sys.exit(0)
sys.exit(2)
"#;
    fs::write(path, script).unwrap();
    fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn herdr_rail_status_and_install_deploy_embedded_plugin_and_protect_api_key() {
    let dir = temp();
    let fake_home = dir.path().join("home");
    let xdg_cfg = dir.path().join("xdg-config");
    let xdg_data = dir.path().join("xdg-data");
    let bin_dir = dir.path().join("bin");
    let fake_herdr_src = dir.path().join("fake-herdr-src");
    let herdr_log = dir.path().join("herdr.log");
    let herdr_state = dir.path().join("herdr-state.json");
    fs::create_dir_all(&fake_home).unwrap();
    build_isolated_rail_bin(&bin_dir, &[]);
    write_fake_herdr_cli(&fake_herdr_src);

    let install_cmd = format!(
        "mkdir -p \"$HOME/.local/bin\" && cp \"{}\" \"$HOME/.local/bin/herdr\" && chmod 755 \"$HOME/.local/bin/herdr\"",
        fake_herdr_src.display()
    );

    let mut cmd = Command::new(BIN);
    cmd.env_remove("HERDR_BIN_PATH")
        .env_remove("HERDR_CONFIG_PATH")
        .env_remove("POLYGLOT_LLM_ENV")
        .env("LIGHTTY_CONFIG_PATH", "/nonexistent/lightty-test/config.json")
        .env("HOME", &fake_home)
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .env("XDG_DATA_HOME", &xdg_data)
        .env("PATH", &bin_dir)
        .env("HERDR_INSTALL_CMD", &install_cmd)
        .env("FAKE_HERDR_LOG", &herdr_log)
        .env("FAKE_HERDR_STATE", &herdr_state);
    let mut h = Client::start(cmd);

    let HerdrRailStatus(initial) = h.call(GetHerdrRailStatus) else {
        panic!("expected HerdrRailStatus");
    };
    assert!(initial.missing_deps.is_empty(), "{:?}", initial.missing_deps);
    assert!(!initial.herdr_installed);
    assert!(!initial.plugin_installed);
    assert!(!initial.keybindings_configured);
    assert!(!initial.env_configured);
    assert!(!initial.has_api_key);
    assert_eq!(initial.base_url, "https://api.finecat.life");

    let secret_key = "sk-secret-123'quote$var";
    let resp = h.call(InstallHerdrRail {
        install_herdr: true,
        configure_keybindings: true,
        base_url: Some("https://api.test.local/v1".into()),
        api_key: Some(secret_key.into()),
        model: Some("test-model".into()),
        fallbacks: Some("fb-1,fb-2".into()),
    });
    let serialized = serde_json::to_string(&resp).unwrap();
    assert!(
        !serialized.contains("sk-secret-123"),
        "API key must never be echoed back over IPC"
    );
    let HerdrRailInstalled(out) = resp else {
        panic!("expected HerdrRailInstalled, got {resp:?}");
    };
    assert!(out.installed_herdr);
    assert!(out.installed_plugin);
    assert!(out.updated_keybindings);
    assert!(out.updated_env);
    assert!(out.reloaded_herdr);
    assert!(out.status.herdr_installed);
    assert_eq!(out.status.herdr_version.as_deref(), Some("herdr 0.9.5"));
    assert!(out.status.plugin_installed);
    assert!(out.status.keybindings_configured);
    assert!(out.status.env_configured);
    assert!(out.status.has_api_key);
    assert_eq!(out.status.base_url, "https://api.test.local/v1");
    assert_eq!(out.status.model, "test-model");
    assert_eq!(out.status.fallbacks, "fb-1,fb-2");

    // Verify embedded files deployed atomically to standard XDG data dir with executable bits
    let install_dir = xdg_data.join("herdr-rail");
    assert!(install_dir.join("herdr-plugin.toml").is_file());
    assert_eq!(
        fs::metadata(install_dir.join("bin/rail.py")).unwrap().mode() & 0o777,
        0o755
    );
    assert_eq!(
        fs::metadata(install_dir.join("bin/polyglot-translate"))
            .unwrap()
            .mode()
            & 0o777,
        0o755
    );

    // Verify herdr config.toml keybindings and 0600 .env shell-safe quoting
    let cfg_text = fs::read_to_string(xdg_cfg.join("herdr/config.toml")).unwrap();
    assert!(cfg_text.contains("key = \"alt+e\""));
    assert!(cfg_text.contains("key = \"prefix+e\""));
    assert_eq!(cfg_text.matches("finecat.rail.toggle").count(), 2);

    let env_file = xdg_cfg.join("polyglot-llm/.env");
    assert_eq!(fs::metadata(&env_file).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(env_file.parent().unwrap()).unwrap().mode() & 0o777,
        0o700
    );
    let sourced = Command::new("bash")
        .args([
            "-c",
            "set -a; source \"$1\"; printf '%s|%s|%s|%s' \"$TRANSLATE_BASE_URL\" \"$TRANSLATE_API_KEY\" \"$TRANSLATE_MODEL\" \"$TRANSLATE_MODEL_FALLBACKS\"",
            "_",
            env_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(sourced.status.success());
    assert_eq!(
        String::from_utf8_lossy(&sourced.stdout),
        format!("https://api.test.local/v1|{secret_key}|test-model|fb-1,fb-2")
    );

    // Re-running with empty api_key preserves existing secret & extra user keys and does not duplicate bindings
    let mut env_raw = fs::read_to_string(&env_file).unwrap();
    env_raw.push_str("TRANSLATE_TIMEOUT=90\n");
    fs::write(&env_file, env_raw).unwrap();

    let HerdrRailInstalled(out2) = h.call(InstallHerdrRail {
        install_herdr: true,
        configure_keybindings: true,
        base_url: Some("https://api.test.local/v1".into()),
        api_key: None,
        model: Some("model-v2".into()),
        fallbacks: Some(String::new()),
    }) else {
        panic!("expected HerdrRailInstalled on second run");
    };
    assert!(!out2.installed_herdr);
    assert!(!out2.updated_keybindings);
    assert!(out2.status.has_api_key);
    assert_eq!(out2.status.model, "model-v2");
    assert_eq!(out2.status.fallbacks, "");
    let cfg_text2 = fs::read_to_string(xdg_cfg.join("herdr/config.toml")).unwrap();
    assert_eq!(cfg_text2.matches("finecat.rail.toggle").count(), 2);
    let sourced2 = Command::new("bash")
        .args([
            "-c",
            "set -a; source \"$1\"; printf '%s|%s|%s' \"$TRANSLATE_API_KEY\" \"$TRANSLATE_MODEL\" \"$TRANSLATE_TIMEOUT\"",
            "_",
            env_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&sourced2.stdout),
        format!("{secret_key}|model-v2|90")
    );

    // Reject newline control characters to prevent .env injection
    let bad = h.call(InstallHerdrRail {
        install_herdr: false,
        configure_keybindings: false,
        base_url: None,
        api_key: None,
        model: Some("bad\nINJECTED=1".into()),
        fallbacks: None,
    });
    assert!(matches!(bad, Error(HelperError::Io { .. })), "{bad:?}");

    h.close();
}

#[test]
fn herdr_rail_install_fails_fast_when_dependency_missing() {
    let dir = temp();
    let fake_home = dir.path().join("home");
    let xdg_cfg = dir.path().join("xdg-config");
    let xdg_data = dir.path().join("xdg-data");
    let bin_dir = dir.path().join("bin");
    let marker = dir.path().join("installer-ran");
    fs::create_dir_all(&fake_home).unwrap();
    build_isolated_rail_bin(&bin_dir, &["jq"]);

    let mut cmd = Command::new(BIN);
    cmd.env_remove("HERDR_BIN_PATH")
        .env_remove("HERDR_CONFIG_PATH")
        .env_remove("POLYGLOT_LLM_ENV")
        .env("LIGHTTY_CONFIG_PATH", "/nonexistent/lightty-test/config.json")
        .env("HOME", &fake_home)
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .env("XDG_DATA_HOME", &xdg_data)
        .env("PATH", &bin_dir)
        .env("HERDR_INSTALL_CMD", format!("touch \"{}\"", marker.display()));
    let mut h = Client::start(cmd);

    let HerdrRailStatus(st) = h.call(GetHerdrRailStatus) else {
        panic!("expected HerdrRailStatus");
    };
    assert_eq!(st.missing_deps, vec!["jq".to_string()]);

    let resp = h.call(InstallHerdrRail {
        install_herdr: true,
        configure_keybindings: true,
        base_url: None,
        api_key: None,
        model: None,
        fallbacks: None,
    });
    match resp {
        Error(HelperError::Io { message }) => assert!(message.contains("jq"), "{message}"),
        other => panic!("expected missing dependency error, got {other:?}"),
    }
    assert!(!marker.exists(), "must not run herdr installer when deps missing");
    h.close();
}

#[test]
fn herdr_rail_install_surfaces_pipeline_download_error() {
    let dir = temp();
    let fake_home = dir.path().join("home");
    let xdg_cfg = dir.path().join("xdg-config");
    let xdg_data = dir.path().join("xdg-data");
    let bin_dir = dir.path().join("bin");
    fs::create_dir_all(&fake_home).unwrap();
    build_isolated_rail_bin(&bin_dir, &[]);

    let mut cmd = Command::new(BIN);
    cmd.env_remove("HERDR_BIN_PATH")
        .env_remove("HERDR_CONFIG_PATH")
        .env_remove("POLYGLOT_LLM_ENV")
        .env("LIGHTTY_CONFIG_PATH", "/nonexistent/lightty-test/config.json")
        .env("HOME", &fake_home)
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .env("XDG_DATA_HOME", &xdg_data)
        .env("PATH", &bin_dir)
        .env(
            "HERDR_INSTALL_CMD",
            "sh -c 'echo simulated-curl-error >&2; exit 7' | sh",
        );
    let mut h = Client::start(cmd);

    let resp = h.call(InstallHerdrRail {
        install_herdr: true,
        configure_keybindings: false,
        base_url: None,
        api_key: None,
        model: None,
        fallbacks: None,
    });
    match resp {
        Error(HelperError::Io { message }) => {
            assert!(
                message.contains("simulated-curl-error"),
                "expected curl stderr to propagate instead of generic missing-binary error, got: {message}"
            );
        }
        other => panic!("expected installer failure error, got {other:?}"),
    }
    h.close();
}

#[test]
fn lightty_settings_reads_defaults_saves_0600_and_never_echoes_keys() {
    let dir = temp();
    let fake_home = dir.path().join("home");
    let cfg_dir = fake_home.join(".config/lightty");
    fs::create_dir_all(&cfg_dir).unwrap();
    let providers_path = cfg_dir.join("canvas-providers.json");
    let config_path = cfg_dir.join("config.json");
    // 预置一个现有 MCP server，验证保存直连 API 设置时绝不破坏它
    fs::write(
        &providers_path,
        r#"{"mcp_servers":{"custom-mcp":{"command":"/bin/true","args":[]}}}"#,
    )
    .unwrap();

    let mut cmd = Command::new(BIN);
    cmd.env("HERDR_CONFIG_PATH", "/nonexistent/lightty-test/config.toml")
        .env("HOME", &fake_home)
        .env("LIGHTTY_CONFIG_PATH", &config_path)
        .env("LIGHTTY_CANVAS_PROVIDERS_CONFIG", &providers_path);
    let mut h = Client::start(cmd);

    let LighttySettings(initial) = h.call(GetLighttySettings) else {
        panic!("expected LighttySettings");
    };
    assert_eq!(initial.image_base_url, "https://api.finecat.life");
    assert_eq!(initial.image_model, "gpt-image-2");
    assert!(!initial.has_image_api_key);
    assert_eq!(initial.video_base_url, "https://api.finecat.life");
    assert_eq!(initial.video_model, "doubao-seedance-2-0-mini-260615");
    assert!(!initial.has_video_api_key);

    let resp = h.call(SaveLighttySettings(protocol::SaveLighttySettingsInput {
        image_base_url: Some("https://api.finecat.life".into()),
        image_api_key: Some("sk-img-secret-999".into()),
        image_model: Some("gpt-image-2".into()),
        video_base_url: Some("https://api.finecat.life".into()),
        video_api_key: Some("sk-vid-secret-888".into()),
        video_model: Some("doubao-seedance-2-5-260628".into()),
        default_root: Some("/workpace".into()),
        claude_dir: Some("/home/demo/.claude".into()),
        singbox_log: Some("/var/log/sing-box.log".into()),
        singbox_expected_tag: Some("proxy-a".into()),
        monthly_fixed_cost_usd: Some("25".into()),
        ..Default::default()
    }));
    let wire = serde_json::to_string(&resp).unwrap();
    assert!(!wire.contains("sk-img-secret"), "image key must never echo back");
    assert!(!wire.contains("sk-vid-secret"), "video key must never echo back");
    let LighttySettings(saved) = resp else {
        panic!("expected LighttySettings, got {resp:?}");
    };
    assert!(saved.has_image_api_key);
    assert!(saved.has_video_api_key);
    assert_eq!(saved.video_model, "doubao-seedance-2-5-260628");
    assert_eq!(saved.default_image_provider, "api:finecat-image");
    assert_eq!(saved.default_video_provider, "api:finecat-video");
    assert_eq!(saved.default_root, "/workpace");
    assert_eq!(saved.monthly_fixed_cost_usd, "25");
    assert_eq!(fs::metadata(&providers_path).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(&config_path).unwrap().mode() & 0o777, 0o600);

    // 留空 Key 再次保存模型，必须保留原密钥与已有 mcp_servers
    let LighttySettings(saved2) = h.call(SaveLighttySettings(protocol::SaveLighttySettingsInput {
        video_model: Some("doubao-seedance-2-6-flash-261215".into()),
        ..Default::default()
    })) else {
        panic!("expected LighttySettings on second save");
    };
    assert!(saved2.has_image_api_key);
    assert!(saved2.has_video_api_key);
    assert_eq!(saved2.video_model, "doubao-seedance-2-6-flash-261215");
    let raw_providers: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&providers_path).unwrap()).unwrap();
    assert_eq!(raw_providers["api_providers"]["finecat-image"]["api_key"], "sk-img-secret-999");
    assert_eq!(raw_providers["api_providers"]["finecat-video"]["api_key"], "sk-vid-secret-888");
    assert!(raw_providers["mcp_servers"]["custom-mcp"].is_object());

    // 非法月费数字必须被拒绝
    let bad = h.call(SaveLighttySettings(protocol::SaveLighttySettingsInput {
        monthly_fixed_cost_usd: Some("not-a-number".into()),
        ..Default::default()
    }));
    assert!(matches!(bad, Error(HelperError::Io { .. })), "{bad:?}");

    h.close();
}

#[test]
fn canvas_mcp_agent_exposure_toggles_claude_codex_agy_pi_kimi_safely() {
    let dir = temp();
    let fake_home = dir.path().join("home");
    let fake_bin = dir.path().join("lightty-canvas-mcp");
    fs::write(&fake_bin, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&fake_bin, Permissions::from_mode(0o755)).unwrap();

    // 预置 5 个 Agent 的已有配置文件，验证切换勾选只增删 lightty-canvas，绝不破坏已有内容
    fs::create_dir_all(fake_home.join(".codex")).unwrap();
    fs::create_dir_all(fake_home.join(".gemini/config")).unwrap();
    fs::create_dir_all(fake_home.join(".pi/agent")).unwrap();
    fs::create_dir_all(fake_home.join(".kimi-code")).unwrap();

    let claude_cfg = fake_home.join(".claude.json");
    fs::write(
        &claude_cfg,
        r#"{"numStartups":42,"mcpServers":{"keep-me":{"command":"/bin/echo","args":["hi"]}}}"#,
    )
    .unwrap();

    let codex_cfg = fake_home.join(".codex/config.toml");
    fs::write(
        &codex_cfg,
        concat!(
            "# top comment\n",
            "model = \"gpt-5\"\n\n",
            "[mcp_servers.other]\n",
            "command = \"/usr/bin/other\"\n\n",
            "[mcp_servers.lightty-canvas]\n",
            "command = \"/old/path/lightty-canvas-mcp\"\n",
            "startup_timeout_sec = 30\n\n",
            "[mcp_servers.after]\n",
            "command = \"/usr/bin/after\"\n",
        ),
    )
    .unwrap();

    let agy_cfg = fake_home.join(".gemini/config/mcp_config.json");
    fs::write(&agy_cfg, r#"{"mcpServers":{"treg":{"command":"treg"}}}"#).unwrap();

    let pi_cfg = fake_home.join(".pi/agent/mcp.json");
    fs::write(&pi_cfg, r#"{"mcpServers":{"radius":{"command":"radius"}}}"#).unwrap();

    let kimi_cfg = fake_home.join(".kimi-code/mcp.json");
    fs::write(&kimi_cfg, r#"{"mcpServers":{}}"#).unwrap();

    let mut cmd = Command::new(BIN);
    cmd.env("HERDR_CONFIG_PATH", "/nonexistent/lightty-test/config.toml")
        .env("HOME", &fake_home)
        .env("LIGHTTY_CONFIG_PATH", fake_home.join(".config/lightty/config.json"))
        .env(
            "LIGHTTY_CANVAS_PROVIDERS_CONFIG",
            fake_home.join(".config/lightty/canvas-providers.json"),
        )
        .env("LIGHTTY_CANVAS_MCP_BIN", &fake_bin)
        .env("PATH", "/usr/bin:/bin");
    let mut h = Client::start(cmd);

    let LighttySettings(initial) = h.call(GetLighttySettings) else {
        panic!("expected LighttySettings");
    };
    assert_eq!(initial.canvas_mcp_bin, fake_bin.display().to_string());
    assert_eq!(initial.canvas_mcp_agents.len(), 5);
    fn by_id<'a>(
        list: &'a [protocol::CanvasMcpAgentStatus],
        id: &str,
    ) -> &'a protocol::CanvasMcpAgentStatus {
        list.iter()
            .find(|a| a.id == id)
            .unwrap_or_else(|| panic!("missing agent {id}"))
    }
    assert!(by_id(&initial.canvas_mcp_agents, "claude").detected);
    assert!(!by_id(&initial.canvas_mcp_agents, "claude").enabled);
    assert!(by_id(&initial.canvas_mcp_agents, "codex").detected);
    assert!(by_id(&initial.canvas_mcp_agents, "codex").enabled);
    assert!(!by_id(&initial.canvas_mcp_agents, "agy").enabled);
    assert!(!by_id(&initial.canvas_mcp_agents, "pi").enabled);
    assert!(!by_id(&initial.canvas_mcp_agents, "kimi").enabled);

    // 勾选 claude / agy / pi / kimi，取消勾选 codex
    let LighttySettings(updated) = h.call(SaveLighttySettings(protocol::SaveLighttySettingsInput {
        canvas_mcp_agents: Some(vec![
            "claude".into(),
            "agy".into(),
            "pi".into(),
            "kimi".into(),
        ]),
        ..Default::default()
    })) else {
        panic!("expected LighttySettings after toggle");
    };
    assert!(by_id(&updated.canvas_mcp_agents, "claude").enabled);
    assert!(!by_id(&updated.canvas_mcp_agents, "codex").enabled);
    assert!(by_id(&updated.canvas_mcp_agents, "agy").enabled);
    assert!(by_id(&updated.canvas_mcp_agents, "pi").enabled);
    assert!(by_id(&updated.canvas_mcp_agents, "kimi").enabled);

    let claude_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&claude_cfg).unwrap()).unwrap();
    assert_eq!(claude_json["numStartups"], 42);
    assert_eq!(claude_json["mcpServers"]["keep-me"]["command"], "/bin/echo");
    assert_eq!(
        claude_json["mcpServers"]["lightty-canvas"]["command"],
        fake_bin.display().to_string()
    );

    let codex_text = fs::read_to_string(&codex_cfg).unwrap();
    assert!(codex_text.contains("# top comment"));
    assert!(codex_text.contains("[mcp_servers.other]"));
    assert!(codex_text.contains("[mcp_servers.after]"));
    assert!(!codex_text.contains("lightty-canvas"));

    for p in [&agy_cfg, &pi_cfg, &kimi_cfg] {
        let j: serde_json::Value = serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap();
        assert_eq!(
            j["mcpServers"]["lightty-canvas"]["command"],
            fake_bin.display().to_string(),
            "expected lightty-canvas in {}",
            p.display()
        );
    }

    // 全部取消勾选，再重新勾选 codex：验证 JSON 删除干净且 TOML 正确追加
    let LighttySettings(codex_only) =
        h.call(SaveLighttySettings(protocol::SaveLighttySettingsInput {
            canvas_mcp_agents: Some(vec!["codex".into()]),
            ..Default::default()
        }))
    else {
        panic!("expected LighttySettings");
    };
    assert!(!by_id(&codex_only.canvas_mcp_agents, "claude").enabled);
    assert!(by_id(&codex_only.canvas_mcp_agents, "codex").enabled);
    let claude_after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&claude_cfg).unwrap()).unwrap();
    assert!(claude_after["mcpServers"].get("lightty-canvas").is_none());
    assert_eq!(claude_after["mcpServers"]["keep-me"]["command"], "/bin/echo");
    let codex_after = fs::read_to_string(&codex_cfg).unwrap();
    assert!(codex_after.contains("[mcp_servers.lightty-canvas]"));
    assert!(codex_after.contains(&fake_bin.display().to_string()));

    h.close();
}
