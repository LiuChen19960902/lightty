use crossbeam_channel::{SendTimeoutError, Sender};
use protocol::{Frame, FrameKind, GuestPosixPath, HelperEvent};
use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll},
    io::{Errno, read, write},
};
use serde::Deserialize;
use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const SUBSCRIBE_REQ: &[u8] = br#"{"id":"wslgw-sub","method":"events.subscribe","params":{"subscriptions":[{"type":"workspace.focused"},{"type":"tab.focused"},{"type":"pane.focused"},{"type":"pane.updated"}]}}
"#;
const SNAPSHOT_REQ: &[u8] = br#"{"id":"wslgw-snap","method":"session.snapshot","params":{}}
"#;
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const RECONNECT_ACTIVE: Duration = Duration::from_secs(2);
const RECONNECT_IDLE: Duration = Duration::from_secs(5);
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub struct Stop {
    wake: Arc<OwnedFd>,
}

impl Stop {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            wake: Arc::new(eventfd(0, EventfdFlags::CLOEXEC)?),
        })
    }

    pub fn trigger(&self) {
        let _ = write(&*self.wake, &1u64.to_ne_bytes());
    }
}

pub fn default_socket_path() -> PathBuf {
    if let Some(config) = env::var_os("HERDR_CONFIG_PATH").filter(|v| !v.is_empty())
        && let Some(dir) = Path::new(&config).parent().filter(|p| !p.as_os_str().is_empty())
    {
        return dir.join("herdr.sock");
    }
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("herdr/herdr.sock");
    }
    PathBuf::from(crate::fs_ops::env_info().home.as_str()).join(".config/herdr/herdr.sock")
}

#[derive(Deserialize)]
struct SnapshotResponse {
    result: Option<SnapshotResult>,
}

#[derive(Deserialize)]
struct SnapshotResult {
    snapshot: Option<Snapshot>,
}

#[derive(Deserialize)]
struct Snapshot {
    focused_pane_id: Option<String>,
    focused_workspace_id: Option<String>,
    #[serde(default)]
    panes: Vec<PaneInfo>,
    #[serde(default)]
    workspaces: Vec<WorkspaceInfo>,
}

#[derive(Deserialize)]
struct PaneInfo {
    pane_id: String,
    #[serde(default)]
    focused: bool,
    cwd: Option<String>,
    foreground_cwd: Option<String>,
}

#[derive(Deserialize)]
struct WorkspaceInfo {
    workspace_id: String,
    label: Option<String>,
}

#[derive(Deserialize)]
struct EventEnvelope {
    #[serde(default)]
    event: String,
    #[serde(default)]
    data: EventData,
}

#[derive(Default, Deserialize)]
struct EventData {
    #[serde(rename = "type", default)]
    kind: String,
    pane: Option<PaneInfo>,
}

fn valid_dir(raw: &str) -> Option<GuestPosixPath> {
    if raw.ends_with(" (deleted)") {
        return None;
    }
    let path = Path::new(raw);
    if !path.is_absolute() || !path.is_dir() {
        return None;
    }
    GuestPosixPath::try_from(raw).ok()
}

fn pane_cwd(pane: &PaneInfo) -> Option<GuestPosixPath> {
    pane.foreground_cwd
        .as_deref()
        .and_then(valid_dir)
        .or_else(|| pane.cwd.as_deref().and_then(valid_dir))
}

fn read_bounded_line<R: BufRead>(reader: &mut R, limit: usize) -> io::Result<Option<String>> {
    let mut bytes = Vec::new();
    let mut chunk = reader.take(limit as u64 + 1);
    let n = chunk.read_until(b'\n', &mut bytes)?;
    if n == 0 {
        return Ok(None);
    }
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "herdr response exceeds size limit",
        ));
    }
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

fn query_snapshot(sock_path: &Path) -> io::Result<Option<(GuestPosixPath, Option<String>)>> {
    let mut stream = UnixStream::connect(sock_path)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    stream.write_all(SNAPSHOT_REQ)?;
    stream.flush()?;
    let mut reader = BufReader::new(stream);
    let Some(line) = read_bounded_line(&mut reader, MAX_LINE_BYTES)? else {
        return Ok(None);
    };
    let resp: SnapshotResponse =
        serde_json::from_str(&line).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let Some(snap) = resp.result.and_then(|r| r.snapshot) else {
        return Ok(None);
    };
    let pane = snap
        .focused_pane_id
        .as_deref()
        .and_then(|id| snap.panes.iter().find(|p| p.pane_id == id))
        .or_else(|| snap.panes.iter().find(|p| p.focused));
    let Some(cwd) = pane.and_then(pane_cwd) else {
        return Ok(None);
    };
    let label = snap
        .focused_workspace_id
        .as_deref()
        .and_then(|id| snap.workspaces.iter().find(|w| w.workspace_id == id))
        .and_then(|w| w.label.as_deref())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    Ok(Some((cwd, label)))
}

fn emit_focus(
    out: &Sender<Frame>,
    last: &mut Option<(GuestPosixPath, Option<String>)>,
    cwd: GuestPosixPath,
    workspace_label: Option<String>,
) -> bool {
    if last.as_ref() == Some(&(cwd.clone(), workspace_label.clone())) {
        return true;
    }
    *last = Some((cwd.clone(), workspace_label.clone()));
    let Ok(frame) = Frame::json(
        FrameKind::PushEvent,
        0,
        &HelperEvent::HerdrFocusChanged {
            cwd,
            workspace_label,
        },
    ) else {
        return true;
    };
    !matches!(
        out.send_timeout(frame, Duration::from_millis(200)),
        Err(SendTimeoutError::Disconnected(_))
    )
}

fn wait_stop(stop: &OwnedFd, duration: Duration) -> bool {
    let Ok(ts) = Timespec::try_from(duration) else {
        return false;
    };
    let mut fds = [PollFd::new(stop, PollFlags::IN)];
    match poll(&mut fds, Some(&ts)) {
        Ok(_) => !fds[0].revents().is_empty(),
        Err(Errno::INTR) => false,
        Err(_) => true,
    }
}

fn is_stopped(stop: &OwnedFd) -> bool {
    wait_stop(stop, Duration::ZERO)
}

fn subscribe_once(
    sock_path: &Path,
    out: &Sender<Frame>,
    stop: &OwnedFd,
    last: &mut Option<(GuestPosixPath, Option<String>)>,
) -> io::Result<bool> {
    let mut stream = UnixStream::connect(sock_path)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    stream.write_all(SUBSCRIBE_REQ)?;
    stream.flush()?;

    // Read the subscription ack line while preserving trailing bytes for subsequent event parsing.
    let mut pending = Vec::new();
    let mut tmp = [0u8; 4096];
    let ack_end = loop {
        if let Some(pos) = pending.iter().position(|&b| b == b'\n') {
            break pos;
        }
        if pending.len() > MAX_LINE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "herdr subscription handshake response too long",
            ));
        }
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            return Ok(false);
        }
        pending.extend_from_slice(&tmp[..n]);
    };
    pending.drain(..=ack_end);

    if let Ok(Some((cwd, label))) = query_snapshot(sock_path)
        && !emit_focus(out, last, cwd, label)
    {
        return Ok(true);
    }

    stream.set_nonblocking(true)?;

    loop {
        if is_stopped(stop) {
            return Ok(true);
        }
        if !pending.contains(&b'\n') {
            let mut fds = [
                PollFd::new(stop, PollFlags::IN),
                PollFd::new(&stream, PollFlags::IN),
            ];
            match poll(&mut fds, None) {
                Err(Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
                Ok(_) => {}
            }
            if !fds[0].revents().is_empty() {
                let _ = read(stop, &mut [0; 8]);
                return Ok(true);
            }
            let mut eof = false;
            loop {
                match stream.read(&mut tmp) {
                    Ok(0) => {
                        eof = true;
                        break;
                    }
                    Ok(n) => {
                        if pending.len() + n > MAX_LINE_BYTES {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "herdr event buffer overflow",
                            ));
                        }
                        pending.extend_from_slice(&tmp[..n]);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
            if eof && !pending.contains(&b'\n') {
                return Ok(false);
            }
        }

        let mut need_snapshot = false;
        let mut updated_cwd: Option<GuestPosixPath> = None;
        while let Some(pos) = pending.iter().position(|&b| b == b'\n') {
            let line = String::from_utf8_lossy(&pending[..pos]).into_owned();
            pending.drain(..=pos);
            let Ok(env) = serde_json::from_str::<EventEnvelope>(&line) else {
                continue;
            };
            let kind = if !env.event.is_empty() {
                env.event.as_str()
            } else {
                env.data.kind.as_str()
            };
            match kind {
                "workspace_focused"
                | "workspace.focused"
                | "tab_focused"
                | "tab.focused"
                | "pane_focused"
                | "pane.focused" => {
                    need_snapshot = true;
                }
                "pane_updated" | "pane.updated" => {
                    if let Some(pane) = env.data.pane
                        && pane.focused
                        && let Some(cwd) = pane_cwd(&pane)
                    {
                        updated_cwd = Some(cwd);
                    }
                }
                _ => {}
            }
        }

        if need_snapshot {
            if let Ok(Some((cwd, label))) = query_snapshot(sock_path)
                && !emit_focus(out, last, cwd, label)
            {
                return Ok(true);
            }
        } else if let Some(cwd) = updated_cwd {
            let label = last.as_ref().and_then(|(_, l)| l.clone());
            if !emit_focus(out, last, cwd, label) {
                return Ok(true);
            }
        }
    }
}

pub fn run(sock_path: PathBuf, out: Sender<Frame>, stop: Stop) {
    let mut last = None;
    let mut ever_connected = false;
    loop {
        if is_stopped(&stop.wake) {
            break;
        }
        match subscribe_once(&sock_path, &out, &stop.wake, &mut last) {
            Ok(true) => break,
            Ok(false) => {
                ever_connected = true;
            }
            Err(_) => {}
        }
        let delay = if ever_connected {
            RECONNECT_ACTIVE
        } else {
            RECONNECT_IDLE
        };
        if wait_stop(&stop.wake, delay) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::bounded;
    use std::{
        os::unix::net::UnixListener,
        sync::{Arc, Mutex},
        thread,
    };

    #[test]
    fn tracks_focus_switches_and_ignores_background_pane_updates() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let ws_a = dir.path().join("alpha");
        let ws_b = dir.path().join("beta");
        let ws_bg = dir.path().join("background");
        std::fs::create_dir(&ws_a).unwrap();
        std::fs::create_dir(&ws_b).unwrap();
        std::fs::create_dir(&ws_bg).unwrap();

        let sock = dir.path().join("herdr.sock");
        let listener = UnixListener::bind(&sock).unwrap();

        let state = Arc::new(Mutex::new((
            "w1".to_string(),
            "alpha".to_string(),
            "w1:p1".to_string(),
            ws_a.to_string_lossy().into_owned(),
        )));
        let (sub_ready_tx, sub_ready_rx) = bounded::<UnixStream>(1);
        let server_state = state.clone();
        let server = thread::spawn(move || {
            for incoming in listener.incoming().flatten() {
                let mut stream = incoming;
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                if line.contains("events.subscribe") {
                    let _ = stream
                        .write_all(br#"{"id":"wslgw-sub","result":{"type":"subscription_started"}}"#);
                    let _ = stream.write_all(b"\n");
                    let _ = stream.flush();
                    let _ = sub_ready_tx.send(stream);
                } else if line.contains("session.snapshot") {
                    let (wid, label, pid, cwd) = server_state.lock().unwrap().clone();
                    let resp = serde_json::json!({
                        "id": "wslgw-snap",
                        "result": {
                            "type": "session_snapshot",
                            "snapshot": {
                                "focused_workspace_id": wid,
                                "focused_pane_id": pid,
                                "workspaces": [{ "workspace_id": wid, "label": label }],
                                "panes": [{ "pane_id": pid, "focused": true, "cwd": cwd, "foreground_cwd": cwd }]
                            }
                        }
                    });
                    let _ = stream.write_all(resp.to_string().as_bytes());
                    let _ = stream.write_all(b"\n");
                    let _ = stream.flush();
                }
            }
        });

        let (out_tx, out_rx) = bounded::<Frame>(8);
        let stop = Stop::new().unwrap();
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || run(sock, out_tx, worker_stop));

        let mut sub_stream = sub_ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        // 1. Initial snapshot should immediately push the focused directory
        let f1 = out_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            f1.decode::<HelperEvent>().unwrap(),
            HelperEvent::HerdrFocusChanged {
                cwd: GuestPosixPath::try_from(ws_a.to_str().unwrap()).unwrap(),
                workspace_label: Some("alpha".into()),
            }
        );

        // 2. Background unfocused pane updates must be ignored (herdr push events use underscores)
        let bg_ev = serde_json::json!({
            "event": "pane_updated",
            "data": {
                "type": "pane_updated",
                "pane": {
                    "pane_id": "w9:p1",
                    "focused": false,
                    "cwd": ws_bg.to_str().unwrap(),
                    "foreground_cwd": ws_bg.to_str().unwrap()
                }
            }
        });
        sub_stream.write_all(bg_ev.to_string().as_bytes()).unwrap();
        sub_stream.write_all(b"\n").unwrap();
        sub_stream.flush().unwrap();
        assert!(out_rx.recv_timeout(Duration::from_millis(120)).is_err());

        // 3. Switch workspace (burst of focus events coalesces into a single push)
        *state.lock().unwrap() = (
            "w2".into(),
            "beta".into(),
            "w2:p1".into(),
            ws_b.to_string_lossy().into_owned(),
        );
        sub_stream
            .write_all(
                br#"{"event":"workspace_focused","data":{"type":"workspace_focused","workspace_id":"w2"}}
{"event":"pane_focused","data":{"type":"pane_focused","workspace_id":"w2","pane_id":"w2:p1"}}
"#,
            )
            .unwrap();
        sub_stream.flush().unwrap();
        let f2 = out_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            f2.decode::<HelperEvent>().unwrap(),
            HelperEvent::HerdrFocusChanged {
                cwd: GuestPosixPath::try_from(ws_b.to_str().unwrap()).unwrap(),
                workspace_label: Some("beta".into()),
            }
        );

        // 4. Direct cd inside the focused pane (pane_updated with focused=true)
        let fg_ev = serde_json::json!({
            "event": "pane_updated",
            "data": {
                "type": "pane_updated",
                "pane": {
                    "pane_id": "w2:p1",
                    "focused": true,
                    "cwd": ws_b.to_str().unwrap(),
                    "foreground_cwd": ws_a.to_str().unwrap()
                }
            }
        });
        sub_stream.write_all(fg_ev.to_string().as_bytes()).unwrap();
        sub_stream.write_all(b"\n").unwrap();
        sub_stream.flush().unwrap();
        let f3 = out_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            f3.decode::<HelperEvent>().unwrap(),
            HelperEvent::HerdrFocusChanged {
                cwd: GuestPosixPath::try_from(ws_a.to_str().unwrap()).unwrap(),
                workspace_label: Some("beta".into()),
            }
        );

        stop.trigger();
        worker.join().unwrap();
        drop(sub_stream);
        drop(server);
    }
}
