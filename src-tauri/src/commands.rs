use crate::{
    distro_discovery::{self, DistroInfo},
    download,
    external_launch::{self, Selection},
    helper_client::{HelperClient, PtyInfo},
    host_bridge::{self, ClipboardContent},
    preview_server::{PreviewServer, PreviewSession, UsageSession},
};
use protocol::{
    EnvInfo, GuestPosixPath, HelperEvent, HelperRequest, HelperResponse, PtyRemote, SshTarget,
};
use serde::Serialize;
use std::{collections::HashMap, io, num::NonZeroU32, sync::Arc};
use tauri::{
    AppHandle, Emitter, Manager, State,
    ipc::{Channel, InvokeBody, InvokeResponseBody, Request},
};
use tokio::sync::{Mutex, oneshot};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Serialize)]
struct DistroEvent {
    distro: String,
    #[serde(flatten)]
    event: HelperEvent,
}

#[derive(Clone, Serialize)]
struct RemoteDisconnected {
    target: String,
    reason: String,
}

enum Remote {
    Connecting(oneshot::Sender<()>),
    Ready(Arc<HelperClient>, EnvInfo),
}

pub struct Backend {
    remotes: Mutex<HashMap<String, Remote>>,
    active: Mutex<Option<Arc<HelperClient>>>,
    preview: PreviewServer,
    download: Mutex<Option<(u32, CancellationToken)>>,
    downloaded: Mutex<Option<std::path::PathBuf>>,
}

impl Backend {
    pub async fn new() -> io::Result<Self> {
        Ok(Self {
            active: Mutex::new(None),
            remotes: Mutex::default(),
            preview: PreviewServer::bind().await?,
            download: Mutex::default(),
            downloaded: Mutex::default(),
        })
    }

    async fn client(&self, target: &str) -> Result<Arc<HelperClient>, String> {
        if !target.starts_with("ssh://") {
            return self.local(target).await;
        }
        match self.remotes.lock().await.get(target) {
            Some(Remote::Ready(client, _)) => Ok(client.clone()),
            _ => Err("Remote directory is not connected".into()),
        }
    }

    async fn mount(
        &self,
        distro: &str,
        host: &SshTarget,
        start: impl Future<Output = io::Result<HelperClient>>,
        disconnected: impl FnOnce(Arc<HelperClient>, String) + Send + 'static,
    ) -> Result<EnvInfo, String> {
        let target = host.target(distro);
        let (cancel, mut cancelled) = oneshot::channel();
        {
            let active = self.active.lock().await;
            if active.as_ref().is_none_or(|c| c.distro != distro) {
                return Err("Connect to a local distro first".into());
            }
            let mut remotes = self.remotes.lock().await;
            match remotes.get(&target) {
                Some(Remote::Ready(_, info)) => return Ok(info.clone()),
                Some(Remote::Connecting(_)) => return Err("Remote directory is already connecting".into()),
                None => {
                    remotes.insert(target.clone(), Remote::Connecting(cancel));
                }
            }
        }
        // Do not hold the local PTY lock during SSH handshake. Cancel pending handshakes if the space closes or distro switches.
        let connect = async {
            let client = Arc::new(start.await.map_err(message)?);
            match client.request(HelperRequest::GetEnvInfo).await {
                Ok(HelperResponse::EnvInfo(info)) => Ok((client, info)),
                reply => {
                    let _ = client.shutdown().await;
                    Err(format!("Failed to read remote environment: {reply:?}"))
                }
            }
        };
        let result = tokio::select! {
            _ = &mut cancelled => return Err("Connection cancelled".into()),
            result = connect => result,
        };
        let mut remotes = self.remotes.lock().await;
        if !matches!(
            cancelled.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ) {
            drop(remotes);
            if let Ok((client, _)) = result {
                let _ = client.shutdown().await;
            }
            return Err("Connection cancelled".into());
        }
        remotes.remove(&target);
        let (client, info) = result?;
        remotes.insert(target, Remote::Ready(client.clone(), info.clone()));
        tokio::spawn(async move {
            let reason = client.disconnected().await;
            disconnected(client, reason);
        });
        Ok(info)
    }

    async fn unmount(&self, target: &str, expected: Option<&Arc<HelperClient>>) -> bool {
        let remote = {
            let mut remotes = self.remotes.lock().await;
            if let Some(expected) = expected
                && !matches!(remotes.get(target),Some(Remote::Ready(c,_)) if Arc::ptr_eq(c,expected))
            {
                return false;
            }
            remotes.remove(target)
        };
        if let Some(remote) = remote {
            self.close_remote(remote).await;
            return true;
        }
        false
    }

    async fn close_remote(&self, remote: Remote) {
        match remote {
            Remote::Connecting(cancel) => {
                let _ = cancel.send(());
            }
            Remote::Ready(client, _) => {
                self.preview.revoke_client(&client);
                let _ = client.shutdown().await;
            }
        }
    }

    async fn local(&self, distro: &str) -> Result<Arc<HelperClient>, String> {
        self.active
            .lock()
            .await
            .as_ref()
            .filter(|c| c.distro == distro)
            .cloned()
            .ok_or_else(|| "Distro is not connected or has switched".into())
    }

    async fn stop(&self, active: &mut Option<Arc<HelperClient>>) -> io::Result<()> {
        self.preview.clear();
        let remotes = std::mem::take(&mut *self.remotes.lock().await);
        futures_util::future::join_all(remotes.into_values().map(|r| self.close_remote(r))).await;
        if let Some(old) = active.take() {
            old.shutdown().await?
        }
        Ok(())
    }

    async fn disconnect(&self) -> io::Result<()> {
        self.stop(&mut *self.active.lock().await).await
    }

    async fn switch(
        &self,
        start: impl Future<Output = io::Result<Arc<HelperClient>>>,
    ) -> io::Result<EnvInfo> {
        let mut active = self.active.lock().await;
        self.stop(&mut active).await?;
        let client = start.await?;
        match client.request(HelperRequest::GetEnvInfo).await {
            Ok(HelperResponse::EnvInfo(info)) => {
                *active = Some(client);
                Ok(info)
            }
            result => {
                client.shutdown().await?;
                Err(io::Error::other(format!("Failed to read distro environment: {result:?}")))
            }
        }
    }

    pub async fn shutdown(&self) {
        if let Some((_, token)) = self.download.lock().await.as_ref() {
            token.cancel();
        }
        self.preview.shutdown();
        if let Err(e) = self.disconnect().await {
            eprintln!("Failed to disconnect helper: {e}");
        }
    }
}

fn message(e: io::Error) -> String {
    e.to_string()
}

#[tauri::command]
pub async fn list_distros() -> Result<Vec<DistroInfo>, String> {
    distro_discovery::list().await.map_err(message)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn connect_distro(
    app: AppHandle,
    state: State<'_, Backend>,
    distro: String,
    allow_boot: bool,
) -> Result<EnvInfo, String> {
    state
        .switch(async {
            let name = distro.clone();
            HelperClient::connect(&distro, allow_boot, move |event| {
                let topic = match event {
                    HelperEvent::FsChanged { .. } => "FsChanged",
                    HelperEvent::PtyExited { .. } => "PtyExited",
                    HelperEvent::PtyCwdChanged { .. } => "PtyCwdChanged",
                    HelperEvent::HerdrFocusChanged { .. } => "HerdrFocusChanged",
                };
                let _ = app.emit_to(
                    "main",
                    topic,
                    DistroEvent {
                        distro: name.clone(),
                        event,
                    },
                );
            })
            .await
            .map(Arc::new)
        })
        .await
        .map_err(message)
}

#[tauri::command]
pub async fn disconnect_distro(state: State<'_, Backend>) -> Result<(), String> {
    state.disconnect().await.map_err(message)
}

#[tauri::command]
pub async fn connect_remote(
    app: AppHandle,
    state: State<'_, Backend>,
    distro: String,
    host: SshTarget,
) -> Result<EnvInfo, String> {
    let target = host.target(&distro);
    let events = app.clone();
    let connect = HelperClient::connect_remote(&distro, &host, move |event| {
        let topic = match event {
            HelperEvent::FsChanged { .. } => Some("FsChanged"),
            HelperEvent::HerdrFocusChanged { .. } => Some("HerdrFocusChanged"),
            _ => None,
        };
        if let Some(topic) = topic {
            let _ = events.emit_to(
                "main",
                topic,
                DistroEvent {
                    distro: target.clone(),
                    event,
                },
            );
        }
    });
    state
        .mount(&distro, &host, connect, move |client, reason| {
            tokio::spawn(async move {
                let state = app.state::<Backend>();
                if state.unmount(&client.distro, Some(&client)).await {
                    let _ = app.emit_to(
                        "main",
                        "RemoteDisconnected",
                        RemoteDisconnected {
                            target: client.distro.clone(),
                            reason,
                        },
                    );
                }
            });
        })
        .await
}

#[tauri::command]
pub async fn disconnect_remote(
    state: State<'_, Backend>,
    distro: String,
    host: SshTarget,
) -> Result<(), String> {
    state.unmount(&host.target(&distro), None).await;
    Ok(())
}

#[tauri::command]
pub async fn helper_request(
    state: State<'_, Backend>,
    distro: String,
    request: HelperRequest,
) -> Result<HelperResponse, String> {
    state
        .client(&distro)
        .await?
        .request(request)
        .await
        .map_err(message)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pty_spawn(
    state: State<'_, Backend>,
    distro: String,
    cwd: Option<GuestPosixPath>,
    cols: u16,
    rows: u16,
    xpixel: Option<u16>,
    ypixel: Option<u16>,
    remote: Option<PtyRemote>,
    on_data: Channel<InvokeResponseBody>,
) -> Result<PtyInfo, String> {
    state
        .local(&distro)
        .await?
        .pty_spawn(
            cwd,
            cols,
            rows,
            xpixel.unwrap_or(0),
            ypixel.unwrap_or(0),
            on_data,
            remote,
        )
        .await
        .map_err(message)
}

#[tauri::command]
pub async fn pty_write(state: State<'_, Backend>, request: Request<'_>) -> Result<(), String> {
    let InvokeBody::Raw(data) = request.body() else {
        return Err("Terminal input requires a binary request body".into());
    };
    let header = |name: &str| {
        request
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| format!("Missing request header {name}"))
    };
    let distro = percent_encoding::percent_decode_str(header("x-wsl-distro")?)
        .decode_utf8()
        .map_err(|_| "Invalid distro name encoding")?;
    let id = header("x-wsl-pty")?
        .parse::<NonZeroU32>()
        .map_err(|_| "Invalid terminal ID")?;
    state
        .local(&distro)
        .await?
        .pty_write(id.get(), data)
        .await
        .map_err(message)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pty_resize(
    state: State<'_, Backend>,
    distro: String,
    pty_id: NonZeroU32,
    cols: u16,
    rows: u16,
    xpixel: Option<u16>,
    ypixel: Option<u16>,
) -> Result<(), String> {
    state
        .local(&distro)
        .await?
        .pty_resize(
            pty_id.get(),
            cols,
            rows,
            xpixel.unwrap_or(0),
            ypixel.unwrap_or(0),
        )
        .await
        .map_err(message)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pty_ack(
    state: State<'_, Backend>,
    distro: String,
    pty_id: NonZeroU32,
    bytes: u32,
) -> Result<(), String> {
    state
        .local(&distro)
        .await?
        .pty_ack(pty_id.get(), bytes)
        .await
        .map_err(message)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pty_close(
    state: State<'_, Backend>,
    distro: String,
    pty_id: NonZeroU32,
) -> Result<(), String> {
    state
        .local(&distro)
        .await?
        .pty_close(pty_id.get())
        .await
        .map_err(message)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn open_terminal(
    state: State<'_, Backend>,
    distro: String,
    workspace_root: GuestPosixPath,
    selected: Option<Selection>,
    remote: Option<PtyRemote>,
) -> Result<(), String> {
    state.local(&distro).await?;
    external_launch::open_terminal(&distro, &workspace_root, selected.as_ref(), remote.as_ref())
        .map_err(message)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn show_in_explorer(
    state: State<'_, Backend>,
    distro: String,
    path: GuestPosixPath,
    is_dir: bool,
) -> Result<(), String> {
    state.local(&distro).await?;
    external_launch::show_in_explorer(&distro, &path, is_dir).map_err(message)
}

#[derive(Serialize)]
pub struct SavedDownload {
    name: String,
    #[serde(flatten)]
    progress: download::Progress,
}

#[tauri::command(rename_all = "snake_case")]
pub async fn download_remote(
    window: tauri::WebviewWindow,
    state: State<'_, Backend>,
    target: String,
    path: GuestPosixPath,
    id: u32,
    on_progress: Channel<download::Progress>,
) -> Result<Option<SavedDownload>, String> {
    if !target.starts_with("ssh://") {
        return Err("Download requires a remote workspace".into());
    }
    let client = state.client(&target).await?;
    let cancel = CancellationToken::new();
    {
        let mut job = state.download.lock().await;
        if job.is_some() {
            return Err("Download already in progress".into());
        }
        *job = Some((id, cancel.clone()));
    }
    // 窗口、磁盘写入和 ZIP 压缩均在阻塞线程上执行，文件流复用原来的 SSH 客户端。
    let result = tokio::task::spawn_blocking(move || {
        let mut last = None::<std::time::Instant>;
        tokio::runtime::Handle::current().block_on(download::save(
            &client,
            &path,
            |name| host_bridge::choose_download(&window, name),
            &cancel,
            |progress| {
                if last.is_none_or(|t| t.elapsed().as_millis() >= 120) {
                    last = Some(std::time::Instant::now());
                    let _ = on_progress.send(progress);
                }
            },
        ))
    })
    .await;
    state.download.lock().await.take();
    match result.map_err(|e| e.to_string())? {
        Ok((path, progress)) => {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            *state.downloaded.lock().await = Some(path);
            Ok(Some(SavedDownload { name, progress }))
        }
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(None),
        Err(e) => Err(message(e)),
    }
}

#[tauri::command]
pub async fn cancel_download(state: State<'_, Backend>, id: u32) -> Result<(), String> {
    if let Some((running, token)) = state.download.lock().await.as_ref()
        && *running == id
    {
        token.cancel();
    }
    Ok(())
}

#[tauri::command]
pub async fn show_download(state: State<'_, Backend>) -> Result<(), String> {
    let saved = state.downloaded.lock().await;
    let path = saved.as_deref().ok_or("No completed download")?;
    external_launch::show_download(path).map_err(message)
}

#[tauri::command]
pub async fn open_external_url(url: String) -> Result<(), String> {
    external_launch::open_external_url(&url).map_err(message)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn create_preview_session(
    state: State<'_, Backend>,
    distro: String,
    workspace_root: GuestPosixPath,
    file: GuestPosixPath,
    root_override: Option<GuestPosixPath>,
) -> Result<PreviewSession, String> {
    let client = state.client(&distro).await?;
    state
        .preview
        .create(&client, &workspace_root, &file, root_override.as_ref())
        .map_err(message)
}

#[tauri::command]
pub fn revoke_preview_session(state: State<'_, Backend>, token: String) {
    state.preview.revoke(&token)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn create_usage_session(
    state: State<'_, Backend>,
    distro: String,
) -> Result<UsageSession, String> {
    let client = state.local(&distro).await?;
    state.preview.create_usage(&client).map_err(message)
}

#[tauri::command]
pub fn revoke_usage_session(state: State<'_, Backend>, token: String) {
    state.preview.revoke_usage(&token)
}

#[tauri::command]
pub async fn write_clipboard_text(text: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || host_bridge::write_clipboard_text(&text))
        .await
        .map_err(|e| e.to_string())?
        .map_err(message)
}

async fn stage_image(
    state: &Backend,
    distro: &str,
    target: &str,
    ext: &str,
    data: Vec<u8>,
) -> Result<String, String> {
    let client = match state.client(target).await {
        Ok(client) => client,
        Err(_) => state.local(distro).await?,
    };
    match client
        .request(HelperRequest::StageTempFile {
            ext: ext.to_owned(),
            data,
        })
        .await
        .map_err(message)?
    {
        HelperResponse::TempFileStaged { path } => Ok(path.as_str().to_owned()),
        HelperResponse::Error(err) => Err(format!("Failed to stage image: {err:?}")),
        other => Err(format!("Invalid image staging response: {other:?}")),
    }
}

#[tauri::command(rename_all = "snake_case")]
pub async fn paste_terminal_clipboard(
    state: State<'_, Backend>,
    distro: String,
    target: String,
) -> Result<Option<String>, String> {
    let content = tokio::task::spawn_blocking(host_bridge::read_clipboard)
        .await
        .map_err(|e| e.to_string())?
        .map_err(message)?;
    match content {
        ClipboardContent::Text(text) => Ok(Some(text)),
        ClipboardContent::Image { ext, bytes } => {
            let path = stage_image(&state, &distro, &target, ext, bytes).await?;
            Ok(Some(host_bridge::format_terminal_paths(&[path])))
        }
        ClipboardContent::Empty => Ok(None),
    }
}

#[tauri::command(rename_all = "snake_case")]
pub async fn prepare_terminal_drop(
    state: State<'_, Backend>,
    distro: String,
    target: String,
    paths: Vec<String>,
) -> Result<Option<String>, String> {
    if paths.is_empty() {
        return Ok(None);
    }
    let remote_online = target.starts_with("ssh://") && state.client(&target).await.is_ok();
    let mut resolved = Vec::with_capacity(paths.len());
    for raw in paths {
        if remote_online {
            let probe = raw.clone();
            if let Ok(Ok(Some((ext, bytes)))) =
                tokio::task::spawn_blocking(move || host_bridge::read_local_image_file(&probe))
                    .await
                && let Ok(staged) = stage_image(&state, &distro, &target, ext, bytes).await
            {
                resolved.push(staged);
                continue;
            }
        }
        if let Some(posix) = host_bridge::windows_path_to_wsl(&raw, &distro) {
            resolved.push(posix);
        } else if !raw.trim().is_empty() {
            resolved.push(raw);
        }
    }
    if resolved.is_empty() {
        return Ok(None);
    }
    Ok(Some(host_bridge::format_terminal_paths(&resolved)))
}

#[tauri::command(rename_all = "snake_case")]
pub fn notify_terminal(window: tauri::WebviewWindow, play_sound: bool) {
    host_bridge::notify_attention(&window, play_sound);
}

// Resolve only from explicit env var, PATH, or ~/.local/bin; never fall back to scripts inside an opened project to avoid executing untrusted repo code.
const CANVAS_RUN_SCRIPT: &str = r#"set -eu
BIN="${LIGHTTY_CANVAS_MCP_BIN:-}"
if [ -z "$BIN" ] || [ ! -x "$BIN" ]; then
  BIN=$(command -v lightty-canvas-mcp 2>/dev/null || true)
fi
if [ -z "$BIN" ] && [ -x "$HOME/.local/bin/lightty-canvas-mcp" ]; then
  BIN="$HOME/.local/bin/lightty-canvas-mcp"
fi
if [ -z "$BIN" ]; then
  echo "lightty-canvas-mcp executable not found. Add lightty-canvas-mcp to PATH, place it in ~/.local/bin/, or set LIGHTTY_CANVAS_MCP_BIN" >&2
  exit 127
fi
exec "$BIN" run-node --project "$1" --node "$2"
"#;

#[tauri::command(rename_all = "snake_case")]
pub async fn run_canvas_node(
    state: State<'_, Backend>,
    distro: String,
    project_root: GuestPosixPath,
    node_id: String,
) -> Result<String, String> {
    let node_id = node_id.trim();
    if node_id.is_empty()
        || node_id.len() > 128
        || !node_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err("Invalid canvas node ID".into());
    }
    // Reuse the active local WSL session check; never auto-wake a stopped distro.
    state.local(&distro).await?;
    let mut cmd = distro_discovery::hidden_wsl();
    cmd.args([
        "-d",
        &distro,
        "--exec",
        "/bin/sh",
        "-c",
        CANVAS_RUN_SCRIPT,
        "sh",
        project_root.as_str(),
        node_id,
    ]);
    let output = tokio::time::timeout(std::time::Duration::from_secs(360), cmd.output())
        .await
        .map_err(|_| "Canvas node execution timed out (>330s); subprocess aborted".to_owned())?
        .map_err(message)?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Err(if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("Node execution failed (exit code {:?})", output.status.code())
        })
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn switch_stops_previous_process_before_new_handshake() {
    use crate::helper_client::tests::local;
    let state = Backend::new().await.unwrap();
    state
        .switch(async { Ok(local(|_| {}).await) })
        .await
        .unwrap();
    let first = state.client("Ubuntu2").await.unwrap();
    assert!(state.client("unknown").await.is_err());
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let channel = Channel::new(move |body| {
        let _ = tx.send(body);
        Ok(())
    });
    let info = first.pty_spawn(None, 80, 24, 0, 0, channel, None).await.unwrap();
    assert!(!rx.is_closed());
    state
        .switch(async {
            assert!(rx.is_closed());
            assert!(first.pty_write(info.pty_id, b"x").await.is_err());
            assert!(first.request(HelperRequest::GetEnvInfo).await.is_err());
            Ok(local(|_| {}).await)
        })
        .await
        .unwrap();
    let second = state.client("Ubuntu2").await.unwrap();
    assert!(matches!(
        second.request(HelperRequest::GetEnvInfo).await.unwrap(),
        HelperResponse::EnvInfo(_)
    ));
    state.shutdown().await;
    assert!(second.request(HelperRequest::GetEnvInfo).await.is_err());
    assert!(state.client("Ubuntu2").await.is_err());
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn ssh_mount_upload_cache_watch_preview_and_distro_teardown() {
    use crate::{
        helper_client::tests::{guest, local, mock_ssh},
        preview_server::http_tests::fetch,
    };
    use std::{fs, time::Duration};
    let state = Backend::new().await.unwrap();
    state
        .switch(async { Ok(local(|_| {}).await) })
        .await
        .unwrap();
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let home = dir.path();
    let root = home.join("site");
    fs::create_dir(&root).unwrap();
    let page = root.join("index.html");
    fs::write(&page, b"<html>ok").unwrap();
    fs::write(root.join(".env"), b"x").unwrap();
    let host: SshTarget = "home".to_owned().try_into().unwrap();
    let key = host.target("Ubuntu2");
    for (i, log) in ["probe\nupload\nprobe\n", "probe\nupload\nprobe\nprobe\n"]
        .iter()
        .enumerate()
    {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        state
            .mount(
                "Ubuntu2",
                &host,
                mock_ssh(home, &host, "ok", move |e| {
                    let _ = tx.send(e);
                }),
                |_, _| {},
            )
            .await
            .unwrap();
        state
            .mount(
                "Ubuntu2",
                &host,
                async { panic!("duplicate connect to the same host") },
                |_, _| {},
            )
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(home.join("log")).unwrap(), *log);
        let client = state.client(&key).await.unwrap();
        assert!(state.local(&key).await.is_err());
        assert!(
            matches!(client.request(HelperRequest::ListDir{path:guest(&root),include_hidden:false}).await.unwrap(),HelperResponse::DirList{entries} if entries.len()==1)
        );
        let session = state
            .preview
            .create(&client, &guest(&root), &guest(&page), None)
            .unwrap();
        let url = url::Url::parse(&session.url).unwrap();
        let addr = url.socket_addrs(|| None).unwrap()[0];
        assert_eq!(
            fetch(addr, url.path(), None, 200, "text/html").await,
            b"<html>ok"
        );
        fetch(
            addr,
            &url.path().replace("index.html", ".env"),
            None,
            403,
            "",
        )
        .await;
        client
            .request(HelperRequest::SyncWatches {
                dirs: vec![guest(&root)],
            })
            .await
            .unwrap();
        fs::write(&page, b"<html>ok").unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap(),
            Some(HelperEvent::FsChanged { .. })
        ));
        if i == 0 {
            assert!(state.unmount(&key, None).await);
        } else {
            state
                .switch(async { Ok(local(|_| {}).await) })
                .await
                .unwrap();
        }
        fetch(addr, url.path(), None, 403, "").await;
        assert!(state.client(&key).await.is_err());
        assert!(client.request(HelperRequest::GetEnvInfo).await.is_err());
    }
    state.shutdown().await;
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn slow_dial_does_not_block_local_rpc_or_survive_a_switch() {
    use crate::helper_client::tests::local;
    let state = Backend::new().await.unwrap();
    state
        .switch(async { Ok(local(|_| {}).await) })
        .await
        .unwrap();
    let host: SshTarget = "home".to_owned().try_into().unwrap();
    let (started, waiting) = oneshot::channel();
    let dial = state.mount(
        "Ubuntu2",
        &host,
        async {
            started.send(()).unwrap();
            std::future::pending().await
        },
        |_, _| panic!("unmounted connection must not emit disconnect event"),
    );
    let switch = async {
        waiting.await.unwrap();
        let client = state.local("Ubuntu2").await.unwrap();
        assert!(matches!(
            client.request(HelperRequest::GetEnvInfo).await.unwrap(),
            HelperResponse::EnvInfo(_)
        ));
        state
            .switch(async { Ok(local(|_| {}).await) })
            .await
            .unwrap();
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(4), async {
        tokio::join!(dial, switch)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap_err(), "Connection cancelled");
    assert!(state.client(&host.target("Ubuntu2")).await.is_err());
    state.shutdown().await;
}
