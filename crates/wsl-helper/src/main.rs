mod fs_ops;
mod git_ops;
mod herdr;
mod herdr_rail;
mod local_config;
mod preview_guard;
mod pty;
mod settings;
mod ssh_config;
mod usage;
mod usage_audit;
mod usage_risk;
mod usage_root;
mod usage_singbox;
mod usage_time;
mod watcher;

use crossbeam_channel::{SendTimeoutError, Sender, bounded};
use fs_ops::at;
use protocol::{
    Frame, FrameKind, GuestPosixPath, HelperError, HelperRequest, HelperResponse, MAX_CHUNK,
    read_magic, read_rpc, response_parts, write_magic,
};
use pty::Action;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::fd::AsFd;
use std::path::Path;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

type Response = Result<HelperResponse, HelperError>;

fn error_frame(id: u32, message: &str) -> Frame {
    let response = HelperResponse::Error(HelperError::Io {
        message: message.into(),
    });
    Frame::json(FrameKind::RpcResponse, id, &response).expect("static error response should encode")
}

fn reply(out: &Sender<Frame>, id: u32, result: Response) {
    let response = result.unwrap_or_else(HelperResponse::Error);
    let (head, body) =
        response_parts(id, response).unwrap_or_else(|_| (error_frame(id, "failed to encode response"), None));
    if out.send(head).is_err() {
        return;
    }
    if let Some(data) = body {
        for chunk in data.chunks(MAX_CHUNK) {
            if out
                .send(Frame::new(FrameKind::StreamChunk, id, chunk.to_vec()))
                .is_err()
            {
                return;
            }
        }
        let _ = out.send(Frame::end(id, None).unwrap());
    }
}

fn preview(
    out: &Sender<Frame>,
    id: u32,
    root: GuestPosixPath,
    path: String,
    offset: u64,
    max_bytes: Option<u64>,
) {
    let (mut file, total_size) = match preview_guard::open(root.as_ref(), &path) {
        Ok(info) => info,
        Err(err) => return reply(out, id, Err(err)),
    };
    let mut remaining = if offset >= total_size {
        0
    } else {
        if offset > 0
            && let Err(e) = file.seek(SeekFrom::Start(offset))
        {
            return reply(out, id, Err(at(root.as_ref())(e)));
        }
        (total_size - offset).min(max_bytes.unwrap_or(u64::MAX))
    };
    reply(
        out,
        id,
        Ok(HelperResponse::StreamOpened {
            size: remaining,
            total_size: Some(total_size),
            mime_hint: None,
        }),
    );
    while remaining > 0 {
        let mut bytes = vec![0; remaining.min(MAX_CHUNK as u64) as usize];
        if let Err(e) = file.read_exact(&mut bytes) {
            let _ = out.send(Frame::end(id, Some(at(root.as_ref())(e))).unwrap());
            return;
        }
        remaining -= bytes.len() as u64;
        if out
            .send(Frame::new(FrameKind::StreamChunk, id, bytes))
            .is_err()
        {
            return;
        }
    }
    let _ = out.send(Frame::end(id, None).unwrap());
}

fn file_request(request: HelperRequest) -> Response {
    use HelperRequest::*;
    use HelperResponse::*;
    Ok(match request {
        GetEnvInfo => EnvInfo(fs_ops::env_info()),
        ListSshHosts => ssh_config::discover(),
        ListDir {
            path,
            include_hidden,
        } => DirList {
            entries: fs_ops::list_dir(path.as_ref(), include_hidden).map_err(at(path.as_ref()))?,
        },
        StatPath { path } => Stat {
            entry: fs_ops::stat(path.clone()).map_err(at(path.as_ref()))?,
        },
        ReadTextFile {
            path,
            max_editable_bytes,
        } => TextLoaded(
            fs_ops::read_text(path.as_ref(), max_editable_bytes).map_err(at(path.as_ref()))?,
        ),
        WriteTextFile {
            path,
            content,
            line_ending,
            has_bom,
            expected_mtime_ns,
            expected_size,
            force_overwrite,
        } => TextWritten(fs_ops::write_text(
            path.as_ref(),
            content,
            line_ending,
            has_bom,
            expected_mtime_ns,
            expected_size,
            force_overwrite,
        )?),
        CreateEntry { path, is_dir } => {
            fs_ops::create(path.as_ref(), is_dir).map_err(at(path.as_ref()))?;
            Ack
        }
        RenameEntry { from, to } => {
            fs_ops::rename(from.as_ref(), to.as_ref()).map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    at(to.as_ref())(e)
                } else {
                    at(from.as_ref())(e)
                }
            })?;
            Ack
        }
        DeleteEntry { path, recursive } => {
            fs_ops::delete(path.as_ref(), recursive).map_err(at(path.as_ref()))?;
            Ack
        }
        HelperRequest::GitStatus { path } => HelperResponse::GitStatus(git_ops::status(&path)?),
        HelperRequest::GitDiff {
            repo_root,
            rel_path,
            staged,
            untracked,
        } => HelperResponse::GitDiff(git_ops::diff(&repo_root, &rel_path, staged, untracked)?),
        HelperRequest::StageTempFile { ext, data } => HelperResponse::TempFileStaged {
            path: fs_ops::stage_temp_file(&ext, &data).map_err(at(Path::new("/tmp")))?,
        },
        HelperRequest::GetLighttySettings | HelperRequest::SaveLighttySettings(_) => {
            settings::handle(request)?
        }
        OpenPreviewStream { .. }
        | SyncWatches { .. }
        | PtySpawn { .. }
        | PtyResize { .. }
        | PtyClose { .. }
        | UsageAuditSummary { .. }
        | UsageAuditToolDetail { .. }
        | UsageAuditSearch { .. }
        | UsageRootTokens { .. }
        | GetHerdrRailStatus
        | InstallHerdrRail { .. } => unreachable!("non-file operations are handled on dedicated channels"),
    })
}

fn serve() -> io::Result<()> {
    let mut output = BufWriter::new(File::from(io::stdout().as_fd().try_clone_to_owned()?));
    write_magic(&mut output)?;
    read_magic(io::stdin().lock())?;

    // Single writer thread with a short queue to cap large-stream prefetch. Dedicated file thread executes mutations in arrival order.
    let (out, frames) = bounded::<Frame>(4);
    let (pool, control) = pty::Pool::new(out.clone())?;
    let herdr_stop = herdr::Stop::new()?;
    {
        let herdr_out = out.clone();
        let stop = herdr_stop.clone();
        thread::spawn(move || herdr::run(herdr::default_socket_path(), herdr_out, stop));
    }
    let stop = control.clone();
    let (done, drained) = bounded(1);
    thread::spawn(move || {
        for frame in frames {
            if frame
                .write(&mut output)
                .and_then(|_| output.flush())
                .is_err()
            {
                stop.stop(Ok(()));
                break;
            }
        }
        let _ = done.send(());
    });
    thread::spawn(move || control.stop(dispatch(out, &control)));
    let result = pool.run();
    herdr_stop.trigger();
    // The host may stop reading stdout when closing stdin; do not wait indefinitely for the writer to unblock.
    let _ = drained.recv_timeout(Duration::from_millis(50));
    result
}

fn dispatch(out: Sender<Frame>, control: &pty::Control) -> io::Result<()> {
    let mut input = io::stdin().lock();
    let (files, requests) = bounded(16);
    let file_out = out.clone();
    thread::spawn(move || {
        for (id, request) in requests {
            reply(&file_out, id, file_request(request));
        }
    });
    // Run Git queries on a dedicated thread so large repos or 9p dirs do not block file browsing and editing.
    let (git_tx, git_rx) = bounded(8);
    let git_out = out.clone();
    thread::spawn(move || {
        for (id, request) in git_rx {
            reply(&git_out, id, file_request(request));
        }
    });
    // Use separate threads for both usage data planes so behavior audit and Root Token never block each other, PTYs, or file ops.
    let (audit_tx, audit_rx) = bounded(8);
    let audit_out = out.clone();
    thread::spawn(move || {
        let mut worker = usage::AuditWorker::new();
        for (id, request) in audit_rx {
            reply(&audit_out, id, worker.handle(request));
        }
    });
    let (root_tx, root_rx) = bounded(8);
    let root_out = out.clone();
    thread::spawn(move || {
        let mut worker = usage::RootTokenWorker::new();
        for (id, request) in root_rx {
            reply(&root_out, id, worker.handle(request));
        }
    });
    // Isolate herdr/rail setup onto its own worker thread so optional herdr downloads never stall file ops or PTYs.
    let (rail_tx, rail_rx) = bounded(4);
    let rail_out = out.clone();
    thread::spawn(move || {
        for (id, request) in rail_rx {
            reply(&rail_out, id, herdr_rail::handle(request));
        }
    });
    let (watches, commands) = bounded(8);
    let watch_out = out.clone();
    thread::spawn(move || watcher::run(commands, watch_out));

    let (streams, jobs) = bounded(8);
    for _ in 0..2 {
        let jobs = jobs.clone();
        let out = out.clone();
        thread::spawn(move || {
            for (id, root, path, offset, max_bytes) in jobs {
                preview(&out, id, root, path, offset, max_bytes);
            }
        });
    }
    drop(jobs);

    'read: while let Some(frame) = Frame::read(&mut input)? {
        let id = frame.req_id;
        match frame.kind {
            FrameKind::PtyData => {
                control.send(Action::Data(id, frame.payload))?;
                continue;
            }
            FrameKind::PtyWindow => {
                control.send(Action::Credit(
                    id,
                    u32::from_le_bytes(frame.payload.try_into().unwrap()),
                ))?;
                continue;
            }
            _ => {}
        }
        let (_, request) = read_rpc(frame, &mut input)?;
        let queued = match request {
            HelperRequest::PtySpawn {
                cwd,
                cols,
                rows,
                xpixel,
                ypixel,
                remote,
            } => {
                control.send(Action::Spawn(id, cwd, cols, rows, xpixel, ypixel, remote))?;
                continue;
            }
            HelperRequest::PtyResize {
                pty_id,
                cols,
                rows,
                xpixel,
                ypixel,
            } => {
                control.send(Action::Resize(id, pty_id, cols, rows, xpixel, ypixel))?;
                continue;
            }
            HelperRequest::PtyClose { pty_id } => {
                control.send(Action::Close(id, pty_id))?;
                continue;
            }
            HelperRequest::OpenPreviewStream {
                preview_root,
                relative_path,
                offset,
                max_bytes,
            } => streams
                .try_send((id, preview_root, relative_path, offset, max_bytes))
                .is_ok(),
            HelperRequest::SyncWatches { dirs } => watches.try_send((id, dirs)).is_ok(),
            HelperRequest::GitStatus { .. } | HelperRequest::GitDiff { .. } => {
                git_tx.try_send((id, request)).is_ok()
            }
            HelperRequest::UsageAuditSummary { .. }
            | HelperRequest::UsageAuditToolDetail { .. }
            | HelperRequest::UsageAuditSearch { .. } => audit_tx.try_send((id, request)).is_ok(),
            HelperRequest::UsageRootTokens { .. } => root_tx.try_send((id, request)).is_ok(),
            HelperRequest::GetHerdrRailStatus | HelperRequest::InstallHerdrRail { .. } => {
                rail_tx.try_send((id, request)).is_ok()
            }
            _ => files.try_send((id, request)).is_ok(),
        };
        if !queued {
            // Still watch for stdin hangup under output backpressure so neither peer deadlocks if the host stops reading.
            let mut busy = error_frame(id, "request queue is full");
            while let Err(SendTimeoutError::Timeout(frame)) =
                out.send_timeout(busy, Duration::from_millis(10))
            {
                let mut fds = [PollFd::new(&input, PollFlags::empty())];
                poll(&mut fds, Some(&Timespec::default()))?;
                if fds[0].revents().contains(PollFlags::HUP) {
                    break 'read;
                }
                busy = frame;
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    if let Some(arg) = args.next() {
        if arg == "--self-check" && args.next().is_none() {
            return ExitCode::SUCCESS;
        }
        eprintln!("Usage: wsl-helper [--self-check]");
        return ExitCode::from(2);
    }
    match serve() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("helper communication failed: {e}");
            ExitCode::FAILURE
        }
    }
}
