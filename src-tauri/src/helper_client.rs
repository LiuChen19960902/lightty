use crate::distro_discovery;
use futures_util::{Stream, stream};
use protocol::{
    FLAG_ATTACHMENT, Frame, FrameKind, GuestPosixPath, HelperError, HelperEvent, HelperRequest,
    HelperResponse, MAGIC, PtyRemote, SshTarget, attach_response, read_magic, shell_quote,
    write_request,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};
use tokio_util::io::SyncIoBridge;

#[cfg(has_wsl_helper)]
const IMAGE: &[u8] = include_bytes!(env!("WSL_HELPER_BIN"));
#[cfg(not(has_wsl_helper))]
const IMAGE: &[u8] = &[];

const RPC_TIMEOUT: Duration = Duration::from_secs(15);
const HERDR_INSTALL_RPC_TIMEOUT: Duration = Duration::from_secs(180);
const USAGE_RPC_TIMEOUT: Duration = Duration::from_secs(300);
const PROBE: &str = r#"
u=$(id -u) || exit 1
for d in "/tmp/lightty-$u" "${HOME:-/tmp}/.cache/lightty"; do
    [ ! -L "$d" ] && [ "$(stat -c %u:%a "$d" 2>/dev/null)" = "$u:700" ] || continue
    p="$d/$1"
    [ -f "$p" ] && [ ! -L "$p" ] && [ -x "$p" ] && exec "$p"
done
exit 127
"#;

// stdin can only be consumed once. If the first directory is mounted noexec, copy the verified temp file.
const UPLOAD: &str = r#"
umask 077
u=$(id -u) || exit 1
src=
tmp=
trap 'if [ -n "$src" ]; then rm -f "$src"; fi; if [ -n "$tmp" ]; then rm -f "$tmp"; fi' EXIT
for d in "/tmp/lightty-$u" "${HOME:-/tmp}/.cache/lightty"; do
    mkdir -p "$d" || continue
    [ ! -L "$d" ] && [ "$(stat -c %u "$d")" = "$u" ] || continue
    chmod 700 "$d" 2>/dev/null || true
    [ ! -L "$d" ] && [ "$(stat -c %u:%a "$d")" = "$u:700" ] || continue
    p="$d/$1"
    tmp="$p.tmp.$$"
    if [ -z "$src" ]; then
        cat > "$tmp" || exit 1
        src="$tmp"
    else
        cp "$src" "$tmp" || exit 1
    fi
    [ "$(wc -c < "$tmp")" -eq "$2" ] || exit 1
    chmod 755 "$tmp" && "$tmp" --self-check && mv -f "$tmp" "$p" && exit 0
done
exit 1
"#;

fn drain_stderr(child: &mut Child) -> JoinHandle<String> {
    let stderr = child.stderr.take();
    tokio::spawn(async move {
        let Some(mut pipe) = stderr else {
            return String::new();
        };
        let mut tail = Vec::new();
        let mut chunk = [0; 2048];
        while let Ok(n) = pipe.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            tail.extend_from_slice(&chunk[..n]);
            tail.drain(..tail.len().saturating_sub(8192));
        }
        String::from_utf8_lossy(&tail).trim().to_string()
    })
}

async fn diagnostic(stderr: JoinHandle<String>, reason: impl std::fmt::Display) -> io::Error {
    let detail = timeout(Duration::from_secs(1), stderr)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    io::Error::other(if detail.is_empty() {
        reason.to_string()
    } else {
        format!("{reason}: {detail}")
    })
}

struct Connection {
    child: Child,
    stderr: JoinHandle<String>,
}

async fn probe(mut command: Command) -> io::Result<Option<Connection>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let stderr = drain_stderr(&mut child);
    let mut magic = [0; 8];
    let mut used = 0;
    while used < magic.len() {
        let n = child
            .stdout
            .as_mut()
            .unwrap()
            .read(&mut magic[used..])
            .await?;
        if n == 0 {
            let status = child.wait().await?;
            match status.code() {
                Some(127) if used == 0 => return Ok(None),
                Some(126) => {
                    return Err(
                        diagnostic(stderr, "Remote directory requires a Linux x86_64 host; terminal remains available").await,
                    );
                }
                _ => return Err(diagnostic(stderr, format!("Helper handshake failed ({status})")).await),
            }
        }
        used += n;
    }
    if read_magic(&magic[..]).is_err() {
        return Err(diagnostic(stderr, "Invalid helper handshake; check shell startup scripts for extra output").await);
    }
    child.stdin.as_mut().unwrap().write_all(MAGIC).await?;
    Ok(Some(Connection { child, stderr }))
}

async fn bootstrap<F: Future<Output = io::Result<Command>> + Send>(
    image: &[u8],
    host: Option<&SshTarget>,
    shell: impl Fn(&'static str) -> F,
) -> io::Result<Connection> {
    if image.is_empty() {
        return Err(io::Error::other("Set WSL_HELPER_BIN and rebuild"));
    }
    let name = format!(
        "helper-{:016x}",
        u64::from_be_bytes(Sha256::digest(image)[..8].try_into().unwrap())
    );
    let build = |mut cmd: Command, script: &str| {
        let upload = script == UPLOAD;
        if let Some(host) = host {
            let script = if upload {
                script.to_owned()
            } else {
                format!(
                    r#"[ "$(uname -s):$(uname -m)" = "Linux:x86_64" ] || exit 126
{script}"#
                )
            };
            let len = if upload {
                format!(" {}", image.len())
            } else {
                String::new()
            };
            cmd.args([
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=2",
                "--",
                host.as_str(),
            ])
            .arg(format!(
                "sh -c {} lightty {name}{len}",
                shell_quote(&script)
            ))
            .stderr(Stdio::piped());
        } else {
            cmd.arg("lightty").arg(&name);
            if upload {
                cmd.arg(image.len().to_string());
            }
        }
        cmd
    };
    if let Some(child) = probe(build(shell(PROBE).await?, PROBE)).await? {
        return Ok(child);
    }
    let mut upload = build(shell(UPLOAD).await?, UPLOAD)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let stderr = drain_stderr(&mut upload);
    let written = upload.stdin.take().unwrap().write_all(image).await;
    if !upload.wait().await?.success() || written.is_err() {
        return Err(diagnostic(stderr, "Helper upload or self-check failed").await);
    }
    probe(build(shell(PROBE).await?, PROBE))
        .await?
        .ok_or_else(|| io::Error::other("Uploaded helper binary not found"))
}

#[derive(serde::Serialize, Debug)]
pub struct PtyInfo {
    pub pty_id: u32,
    pub shell: String,
    pub cwd: GuestPosixPath,
}

struct Route {
    frames: mpsc::Sender<Frame>,
    on_data: Option<Channel<InvokeResponseBody>>,
}

type Routes = Arc<Mutex<HashMap<u32, Route>>>;

pub struct HelperClient {
    pub distro: String,
    child: tokio::sync::Mutex<Child>,
    stderr: tokio::sync::Mutex<Option<JoinHandle<String>>>,
    writer: JoinHandle<()>,
    reader: tokio::sync::Mutex<Option<JoinHandle<()>>>,
    outgoing: mpsc::Sender<Vec<u8>>,
    routes: Routes,
    next: AtomicU32,
}

// Revoke routing synchronously when dropping an HTTP body, timing out, or cancelling an RPC; subsequent frames with that ID are skipped.
pub struct Pending {
    id: u32,
    routes: Routes,
    frames: mpsc::Receiver<Frame>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.routes.lock().unwrap().remove(&self.id);
    }
}

impl Pending {
    async fn receive(&mut self) -> io::Result<Frame> {
        self.frames
            .recv()
            .await
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "Helper connection interrupted"))
    }

    async fn chunk(&mut self) -> io::Result<Option<Vec<u8>>> {
        let frame = self.receive().await?;
        match (frame.kind, frame.flags) {
            (FrameKind::StreamChunk, 0) => Ok(Some(frame.payload)),
            (FrameKind::StreamEnd, 0) if frame.payload.is_empty() => Ok(None),
            (FrameKind::StreamEnd, 0) => Err(io::Error::other(format!(
                "Preview stream interrupted: {:?}",
                frame.decode::<HelperError>()?
            ))),
            _ => Err(io::Error::other("Expected stream chunk or stream end frame")),
        }
    }

    pub fn stream(self, size: u64) -> impl Stream<Item = io::Result<Vec<u8>>> {
        stream::try_unfold((self, size), |(mut pending, left)| async move {
            match timeout(RPC_TIMEOUT, pending.chunk()).await?? {
                Some(bytes) if bytes.len() as u64 <= left => {
                    let remaining = left - bytes.len() as u64;
                    Ok(Some((bytes, (pending, remaining))))
                }
                None if left == 0 => Ok(None),
                _ => Err(io::Error::other("Preview stream length mismatch")),
            }
        })
    }
}

impl HelperClient {
    pub async fn connect(
        distro: &str,
        allow_boot: bool,
        notify: impl Fn(HelperEvent) + Send + 'static,
    ) -> io::Result<Self> {
        let child = timeout(
            Duration::from_secs(30),
            bootstrap(IMAGE, None, |script| async move {
                // Re-query distro state before launching the helper instead of relying on stale discovery state.
                distro_discovery::authorize(&distro_discovery::list().await?, distro, allow_boot)?;
                let mut cmd = distro_discovery::hidden_wsl();
                cmd.args(["-d", distro, "--exec", "/bin/sh", "-c", script]);
                Ok(cmd)
            }),
        )
        .await??;
        Ok(Self::start(distro, child, notify))
    }

    pub async fn connect_remote(
        distro: &str,
        host: &SshTarget,
        notify: impl Fn(HelperEvent) + Send + 'static,
    ) -> io::Result<Self> {
        let child = timeout(
            Duration::from_secs(45),
            bootstrap(IMAGE, Some(host), |_| async move {
                distro_discovery::authorize(&distro_discovery::list().await?, distro, false)?;
                let mut command = distro_discovery::hidden_wsl();
                command.args(["-d", distro, "--exec", "ssh"]);
                Ok(command)
            }),
        )
        .await
        .map_err(|_| io::Error::other("Remote SSH helper connection timed out"))??;
        Ok(Self::start(&host.target(distro), child, notify))
    }

    pub async fn disconnected(&self) -> String {
        self.outgoing.closed().await;
        let reason = "SSH connection disconnected";
        if let Some(stderr) = self.stderr.lock().await.take() {
            return diagnostic(stderr, reason).await.to_string();
        }
        reason.to_owned()
    }

    fn start(
        distro: &str,
        Connection { mut child, stderr }: Connection,
        notify: impl Fn(HelperEvent) + Send + 'static,
    ) -> Self {
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = SyncIoBridge::new(child.stdout.take().unwrap());
        let (outgoing, mut rx) = mpsc::channel::<Vec<u8>>(8);
        let writer = tokio::spawn(async move {
            while let Some(bytes) = rx.recv().await {
                if stdin.write_all(&bytes).await.is_err() {
                    break;
                }
            }
        });
        let routes: Routes = Arc::default();
        let subscriptions = routes.clone();
        let stop = writer.abort_handle();
        let reader = tokio::task::spawn_blocking(move || {
            let mut terminals = HashMap::<u32, Channel<InvokeResponseBody>>::new();
            while let Ok(Some(frame)) = Frame::read(&mut stdout) {
                let id = frame.req_id;
                match frame.kind {
                    FrameKind::PtyData => {
                        if let Some(sink) = terminals.get(&id) {
                            let _ = sink.send(InvokeResponseBody::Raw(frame.payload));
                        }
                        continue;
                    }
                    FrameKind::PushEvent => {
                        if let Ok(event) = frame.decode() {
                            if let HelperEvent::PtyExited { pty_id, .. } = &event {
                                terminals.remove(pty_id);
                            }
                            notify(event);
                        }
                        continue;
                    }
                    _ => {}
                }
                let route = subscriptions
                    .lock()
                    .unwrap()
                    .get_mut(&id)
                    .map(|r| (r.frames.clone(), r.on_data.take()));
                if let Some((tx, on_data)) = route {
                    // The shell can emit prompt output immediately after PtySpawned; register before the async caller resumes.
                    if let Some(sink) = on_data
                        && let Ok(HelperResponse::PtySpawned { pty_id, .. }) = frame.decode()
                    {
                        terminals.insert(pty_id, sink);
                    }
                    // A slow client may buffer at most 8 chunks; timeout cancels only that stream.
                    if let Err(mpsc::error::TrySendError::Full(frame)) = tx.try_send(frame) {
                        let result = tokio::runtime::Handle::current().block_on(async {
                            tx.send_timeout(frame, Duration::from_millis(100)).await
                        });
                        if result.is_err() {
                            subscriptions.lock().unwrap().remove(&id);
                        }
                    }
                }
            }
            subscriptions.lock().unwrap().clear();
            stop.abort();
        });
        Self {
            distro: distro.into(),
            child: tokio::sync::Mutex::new(child),
            stderr: tokio::sync::Mutex::new(Some(stderr)),
            writer,
            reader: tokio::sync::Mutex::new(Some(reader)),
            outgoing,
            routes,
            next: AtomicU32::new(1),
        }
    }

    async fn begin(
        &self,
        request: HelperRequest,
        on_data: Option<Channel<InvokeResponseBody>>,
    ) -> io::Result<(HelperResponse, Pending)> {
        let (tx, frames) = mpsc::channel(8);
        let id = loop {
            let id = self.next.fetch_add(1, Ordering::Relaxed);
            if id != 0
                && let std::collections::hash_map::Entry::Vacant(slot) =
                    self.routes.lock().unwrap().entry(id)
            {
                slot.insert(Route {
                    frames: tx,
                    on_data,
                });
                break id;
            }
        };
        let mut pending = Pending {
            id,
            frames,
            routes: self.routes.clone(),
        };
        let mut bytes = Vec::new();
        write_request(&mut bytes, id, request)?;
        self.outgoing
            .send(bytes)
            .await
            .map_err(|_| io::Error::other("Helper disconnected"))?;
        let head = pending.receive().await?;
        if head.kind != FrameKind::RpcResponse || !matches!(head.flags, 0 | FLAG_ATTACHMENT) {
            return Err(io::Error::other("Invalid helper response header"));
        }
        let mut response = head.decode()?;
        if head.flags == FLAG_ATTACHMENT {
            let mut body = Vec::new();
            while let Some(chunk) = pending.chunk().await? {
                if body.len() + chunk.len() > 64 * 1024 * 1024 {
                    return Err(io::Error::other("Helper attachment exceeds 64 MiB"));
                }
                body.extend(chunk);
            }
            attach_response(&mut response, body)?;
        }
        Ok((response, pending))
    }

    pub async fn request(&self, request: HelperRequest) -> io::Result<HelperResponse> {
        if matches!(request, HelperRequest::OpenPreviewStream { .. }) {
            return Err(io::Error::other("Use a preview session instead"));
        }
        if matches!(
            request,
            HelperRequest::PtySpawn { .. }
                | HelperRequest::PtyResize { .. }
                | HelperRequest::PtyClose { .. }
        ) {
            return Err(io::Error::other("Use terminal commands instead"));
        }
        if matches!(
            request,
            HelperRequest::UsageAuditSummary { .. }
                | HelperRequest::UsageAuditToolDetail { .. }
                | HelperRequest::UsageAuditSearch { .. }
                | HelperRequest::UsageRootTokens { .. }
        ) {
            return Err(io::Error::other("Use a usage dashboard session instead"));
        }
        let wait = if matches!(request, HelperRequest::InstallHerdrRail { .. }) {
            HERDR_INSTALL_RPC_TIMEOUT
        } else {
            RPC_TIMEOUT
        };
        Ok(timeout(wait, self.begin(request, None)).await??.0)
    }

    pub async fn usage_request(&self, request: HelperRequest) -> io::Result<String> {
        if !matches!(
            request,
            HelperRequest::UsageAuditSummary { .. }
                | HelperRequest::UsageAuditToolDetail { .. }
                | HelperRequest::UsageAuditSearch { .. }
                | HelperRequest::UsageRootTokens { .. }
        ) {
            return Err(io::Error::other("Invalid usage dashboard request"));
        }
        match timeout(USAGE_RPC_TIMEOUT, self.begin(request, None))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Usage collection timed out"))??
            .0
        {
            HelperResponse::JsonPayload { json } => Ok(json),
            HelperResponse::Error(HelperError::Io { message }) => Err(io::Error::other(message)),
            HelperResponse::Error(err) => Err(io::Error::other(format!("{err:?}"))),
            other => Err(io::Error::other(format!("Invalid usage dashboard response: {other:?}"))),
        }
    }

    pub async fn pty_spawn(
        &self,
        cwd: Option<GuestPosixPath>,
        cols: u16,
        rows: u16,
        xpixel: u16,
        ypixel: u16,
        on_data: Channel<InvokeResponseBody>,
        remote: Option<PtyRemote>,
    ) -> io::Result<PtyInfo> {
        let request = HelperRequest::PtySpawn {
            cwd,
            cols,
            rows,
            xpixel,
            ypixel,
            remote,
        };
        match timeout(RPC_TIMEOUT, self.begin(request, Some(on_data)))
            .await??
            .0
        {
            HelperResponse::PtySpawned { pty_id, shell, cwd } => Ok(PtyInfo { pty_id, shell, cwd }),
            other => Err(terminal_error(other)),
        }
    }

    async fn terminal_command(&self, request: HelperRequest) -> io::Result<()> {
        match timeout(RPC_TIMEOUT, self.begin(request, None)).await??.0 {
            HelperResponse::Ack => Ok(()),
            other => Err(terminal_error(other)),
        }
    }

    pub async fn pty_resize(
        &self,
        pty_id: u32,
        cols: u16,
        rows: u16,
        xpixel: u16,
        ypixel: u16,
    ) -> io::Result<()> {
        self.terminal_command(HelperRequest::PtyResize {
            pty_id,
            cols,
            rows,
            xpixel,
            ypixel,
        })
        .await
    }

    pub async fn pty_close(&self, pty_id: u32) -> io::Result<()> {
        self.terminal_command(HelperRequest::PtyClose { pty_id })
            .await
    }

    async fn send_frame(&self, frame: Frame) -> io::Result<()> {
        let mut wire = Vec::with_capacity(protocol::HEADER_LEN + frame.payload.len());
        frame.write(&mut wire)?;
        timeout(RPC_TIMEOUT, self.outgoing.send(wire))
            .await?
            .map_err(|_| io::Error::other("Helper disconnected"))
    }

    pub async fn pty_write(&self, pty_id: u32, data: &[u8]) -> io::Result<()> {
        self.send_frame(Frame::new(FrameKind::PtyData, pty_id, data.to_vec()))
            .await
    }

    pub async fn pty_ack(&self, pty_id: u32, bytes: u32) -> io::Result<()> {
        self.send_frame(Frame::pty_window(pty_id, bytes)).await
    }

    #[cfg(test)]
    pub async fn preview(
        &self,
        preview_root: protocol::GuestPosixPath,
        relative_path: String,
    ) -> io::Result<(HelperResponse, Pending)> {
        self.preview_range(preview_root, relative_path, 0, None)
            .await
    }

    pub async fn preview_range(
        &self,
        preview_root: protocol::GuestPosixPath,
        relative_path: String,
        offset: u64,
        max_bytes: Option<u64>,
    ) -> io::Result<(HelperResponse, Pending)> {
        timeout(
            RPC_TIMEOUT,
            self.begin(
                HelperRequest::OpenPreviewStream {
                    preview_root,
                    relative_path,
                    offset,
                    max_bytes,
                },
                None,
            ),
        )
        .await?
    }

    pub async fn shutdown(&self) -> io::Result<()> {
        self.writer.abort();
        let mut child = self.child.lock().await;
        let status = match timeout(Duration::from_secs(1), child.wait()).await {
            Ok(status) => {
                if status?.success() {
                    Ok(())
                } else {
                    Err(io::Error::other("Helper exited abnormally"))
                }
            }
            Err(_) => {
                child.kill().await?;
                Err(io::Error::new(io::ErrorKind::TimedOut, "Helper exit timed out"))
            }
        };
        if let Some(reader) = self.reader.lock().await.take() {
            timeout(Duration::from_secs(1), reader).await??;
        }
        status
    }
}

fn terminal_error(reply: HelperResponse) -> io::Error {
    match reply {
        HelperResponse::Error(HelperError::Io { message }) => io::Error::other(message),
        _ => io::Error::other("Invalid terminal response"),
    }
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;
    use protocol::{
        GuestPosixPath, HelperRequest::*, HelperResponse::*, LineEnding, TextLoadOutcome,
    };
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::OnceLock,
        time::Instant,
    };

    pub fn guest(path: &Path) -> GuestPosixPath {
        path.to_str().unwrap().try_into().unwrap()
    }

    fn helper_path() -> &'static Path {
        static BIN: OnceLock<PathBuf> = OnceLock::new();
        BIN.get_or_init(|| {
            if let Some(path) = option_env!("WSL_HELPER_BIN") {
                return path.into();
            }
            let status = std::process::Command::new(env!("CARGO"))
                .args(["build", "-p", "wsl-helper"])
                .status()
                .unwrap();
            assert!(status.success());
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("wsl-helper")
        })
    }

    pub async fn mock_ssh(
        home: &Path,
        host: &SshTarget,
        mode: &str,
        notify: impl Fn(HelperEvent) + Send + 'static,
    ) -> io::Result<HelperClient> {
        let image = fs::read(helper_path())?;
        let child = bootstrap(&image, Some(host), |_| {
            let mut cmd = Command::new("/bin/sh");
            cmd.env("HOME", home).env("MODE",mode).arg("-c").arg(r#"
set -eu
[ "$#" = 12 ] && [ "$1 $2 $3 $4 $5 $6 $7 $8 $9" = "-T -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=2" ] || exit 2
shift 9
[ "$1" = -- ] && [ "$2" = home ] || exit 3
case "$3" in
    "sh -c "*uname*) echo probe >> "$HOME/log" ;;
    "sh -c "*self-check*) echo upload >> "$HOME/log" ;;
    *) exit 4 ;;
esac
if [ "$MODE" = "fail" ]; then
    head -c 20000 /dev/zero | tr '\0' x >&2
    echo "Permission denied (publickey)" >&2
    exit 255
fi
if [ "$MODE" = "drop" ]; then
    printf 'WSLGW01\n'
    dd bs=1 count=8 of=/dev/null 2>/dev/null
    echo "Connection reset by peer" >&2
    exit 255
fi
payload=$(printf %s "$3" | sed "s|/tmp/lightty-|$HOME/tmp/lightty-|g")
if [ "$MODE" = "arm" ]; then payload=$(printf %s "$payload" | sed 's/uname -m/echo arm64/g'); fi
exec /bin/sh -c "$payload"
"#).arg("mock-ssh");
            std::future::ready(Ok(cmd))
        }).await?;
        Ok(HelperClient::start(&host.target("Ubuntu2"), child, notify))
    }

    #[tokio::test]
    async fn remote_disconnect_preserves_stderr_without_redial() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let host = "home".to_owned().try_into().unwrap();
        let client = mock_ssh(dir.path(), &host, "drop", |_| {}).await.unwrap();
        let reason = timeout(Duration::from_secs(3), client.disconnected())
            .await
            .unwrap();
        assert!(reason.contains("Connection reset by peer"));
        assert!(client.request(GetEnvInfo).await.is_err());
        assert_eq!(
            fs::read_to_string(dir.path().join("log")).unwrap(),
            "probe\n"
        );
        assert!(client.shutdown().await.is_err());
    }

    #[tokio::test]
    async fn remote_unsupported_arch_and_auth_failure_never_upload_or_retry() {
        for (mode, expected) in [
            ("arm", "Linux x86_64"),
            ("fail", "Permission denied (publickey)"),
        ] {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let err = mock_ssh(
                dir.path(),
                &"home".to_owned().try_into().unwrap(),
                mode,
                |_| {},
            )
            .await
            .err()
            .unwrap()
            .to_string();
            assert!(err.contains(expected) && err.len() < 8400, "{err}");
            assert_eq!(
                fs::read_to_string(dir.path().join("log")).unwrap(),
                "probe\n"
            );
        }
    }

    pub async fn local(notify: impl Fn(HelperEvent) + Send + 'static) -> Arc<HelperClient> {
        let mut cmd = Command::new(helper_path());
        cmd.env("HERDR_CONFIG_PATH", "/nonexistent/lightty-test/config.toml");
        let child = probe(cmd).await.unwrap().unwrap();
        Arc::new(HelperClient::start("Ubuntu2", child, notify))
    }

    fn binary_sink() -> (
        Channel<InvokeResponseBody>,
        mpsc::UnboundedReceiver<Vec<u8>>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
        let sink = Channel::new(move |body| {
            let InvokeResponseBody::Raw(bytes) = body else {
                panic!("terminal output was serialized as JSON")
            };
            assert!((1..=protocol::MAX_CHUNK).contains(&bytes.len()));
            tx.send(bytes).unwrap();
            Ok(())
        });
        (sink, rx)
    }

    #[tokio::test]
    async fn independent_binary_channels_replenish_credit_and_drop_on_exit() {
        timeout(Duration::from_secs(8), async {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let cwd = guest(dir.path());
            let (events, mut event) = mpsc::unbounded_channel();
            let client = local(move |e| events.send(e).unwrap()).await;
            let (sink, mut data) = binary_sink();
            let first = client.pty_spawn(Some(cwd.clone()), 80, 24, 800, 480, sink, None).await.unwrap();
            assert_eq!(first.cwd, cwd);
            let id = first.pty_id;
            assert!(client.pty_write(id, &[]).await.is_err());
            assert!(client.pty_write(id, &vec![0; protocol::MAX_CHUNK + 1]).await.is_err());
            client.pty_write(id, b"unset HISTFILE; head -c 327680 /dev/zero; printf '\\377'; exit 7\n").await.unwrap();
            let mut output = Vec::new();
            let mut large = false;
            while output.len() < 262144 {
                let chunk = data.recv().await.unwrap();
                large |= chunk.len() > 1024;
                output.extend(chunk);
            }
            assert!(large);
            assert_eq!(output.len(), 262144);
            let (sink, mut data2) = binary_sink();
            let second = client.pty_spawn(None, 80, 24, 0, 0, sink, None).await.unwrap();
            assert_ne!(second.pty_id, id);
            client.pty_resize(second.pty_id, 109, 31, 1090, 620).await.unwrap();
            client.pty_write(second.pty_id, b"unset HISTFILE; stty size\n").await.unwrap();
            let mut other = Vec::new();
            while !String::from_utf8_lossy(&other).contains("31 109") {
                other.extend(data2.recv().await.unwrap());
            }
            assert!(!other.contains(&0));
            client.pty_close(second.pty_id).await.unwrap();
            assert!(matches!(event.recv().await, Some(HelperEvent::PtyExited { pty_id, .. }) if pty_id == second.pty_id));
            assert!(data2.is_closed());
            assert!(matches!(client.request(GetEnvInfo).await.unwrap(), EnvInfo(_)));
            assert!(matches!(data.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
            client.pty_ack(id, 262144).await.unwrap();
            while let Some(chunk) = data.recv().await {
                output.extend(chunk);
            }
            assert_eq!(output.iter().filter(|&&b| b == 0).count(), 327680);
            assert!(output.contains(&255));
            assert_eq!(event.recv().await.unwrap(), HelperEvent::PtyExited { pty_id: id, exit_code: Some(7), signal: None });
            client.shutdown().await.unwrap();
        }).await.expect("terminal channel timed out");
    }

    #[tokio::test]
    async fn upload_once_then_exec_cached_helper_and_fallback_after_failed_self_check() {
        let image = fs::read(helper_path()).unwrap();
        for fallback in [false, true] {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let base = dir.path().to_str().unwrap();
            let cache = dir.path().join(".cache/lightty");
            if fallback {
                use std::os::unix::fs::PermissionsExt;
                fs::create_dir_all(&cache).unwrap();
                fs::set_permissions(&cache, fs::Permissions::from_mode(0o755)).unwrap();
            }
            let launches = AtomicU32::new(0);
            let shell = |script: &'static str| {
                launches.fetch_add(1, Ordering::Relaxed);
                let mut cmd = Command::new("/bin/sh");
                let mut script = script.replace(
                    "/tmp/lightty-",
                    &format!("{base}/volatile/lightty-"),
                );
                if fallback {
                    script = script.replace(
                        r#""$tmp" --self-check"#,
                        r#"[ "$d" = "$HOME/.cache/lightty" ] && "$tmp" --self-check"#,
                    );
                }
                cmd.env("HOME", base).arg("-c").arg(script);
                std::future::ready(Ok(cmd))
            };
            for count in [3, 4] {
                let child = bootstrap(&image, None, &shell).await.unwrap();
                let client = HelperClient::start("local", child, |_| {});
                assert!(matches!(
                    client.request(GetEnvInfo).await.unwrap(),
                    EnvInfo(_)
                ));
                client.shutdown().await.unwrap();
                assert_eq!(launches.load(Ordering::Relaxed), count);
            }
            assert_eq!(cache.exists(), fallback);
            if fallback {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    fs::metadata(cache).unwrap().permissions().mode() & 0o777,
                    0o700
                );
            }
        }
    }

    #[tokio::test]
    async fn malformed_handshake_and_non_cache_miss_never_trigger_upload() {
        for cmd in ["printf '12345678'", "exit 1"] {
            let result = bootstrap(b"test", None, |script| async move {
                assert_eq!(script, PROBE);
                let mut c = Command::new("/bin/sh");
                c.arg("-c").arg(cmd);
                Ok(c)
            })
            .await;
            assert!(result.is_err());
        }
    }

    #[tokio::test]
    async fn directory_attachment_and_cancelled_preview_leave_rpc_usable() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let suffix = "x".repeat(180);
        for i in 0..800 {
            fs::write(dir.path().join(format!("{i:04}-{suffix}")), []).unwrap();
        }
        let file = fs::File::create(dir.path().join("large.bin")).unwrap();
        file.set_len(4 * 1024 * 1024).unwrap();
        let client = local(|_| {}).await;
        let (opened, pending) = client
            .preview(guest(dir.path()), "large.bin".into())
            .await
            .unwrap();
        assert!(matches!(opened, StreamOpened { .. }));
        drop(pending);
        let DirList { entries } = client
            .request(ListDir {
                path: guest(dir.path()),
                include_hidden: false,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(entries.len(), 801);
        for (i, entry) in entries[..800].iter().enumerate() {
            assert_eq!(entry.name, format!("{i:04}-{suffix}"));
        }
        assert_eq!(entries[800].name, "large.bin");
        client.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn attachments_events_concurrent_calls_and_eof() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let path = guest(&dir.path().join("large.txt"));
        let content = "dir-and-body-\u{20AC}\n".repeat(52000);
        let (events, mut event) = mpsc::channel(8);
        let client = local(move |e| {
            let _ = events.try_send(e);
        })
        .await;
        assert_eq!(
            client
                .request(SyncWatches {
                    dirs: vec![guest(dir.path())]
                })
                .await
                .unwrap(),
            Ack
        );
        let written = client
            .request(WriteTextFile {
                path: path.clone(),
                content: content.clone(),
                line_ending: LineEnding::Lf,
                has_bom: false,
                expected_mtime_ns: None,
                expected_size: None,
                force_overwrite: false,
            })
            .await
            .unwrap();
        assert!(matches!(written, TextWritten(_)));
        let (read, stat) = tokio::join!(
            client.request(ReadTextFile {
                path: path.clone(),
                max_editable_bytes: protocol::DEFAULT_EDITABLE_BYTES
            }),
            client.request(StatPath { path: path.clone() })
        );
        assert!(matches!(stat.unwrap(), Stat { entry: Some(_) }));
        let TextLoaded(TextLoadOutcome::Utf8 { content: body, .. }) = read.unwrap() else {
            panic!()
        };
        assert_eq!(body, content);
        // Temp file write and final rename may span two debounce windows.
        timeout(Duration::from_secs(2), async {
            loop {
                let HelperEvent::FsChanged { dirs, paths } = event.recv().await.unwrap() else {
                    panic!("expected file change event")
                };
                assert_eq!(dirs, [guest(dir.path())]);
                if paths.contains(&path) {
                    break;
                }
            }
        })
        .await
        .expect("did not receive change notification for target file");
        let start = Instant::now();
        client.shutdown().await.unwrap();
        assert!(start.elapsed() < Duration::from_millis(100));
        assert!(client.request(GetEnvInfo).await.is_err());
    }
}
