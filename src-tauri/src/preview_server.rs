use crate::{external_launch::parent, helper_client::HelperClient, usage_assets};
use axum::{
    Router,
    body::Body,
    extract::{Path as AxumPath, State},
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use percent_encoding::percent_decode_str;
use protocol::{GuestPosixPath, HelperError, HelperRequest, HelperResponse};
use serde::Serialize;
use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, Weak},
};
use tokio::{net::TcpListener, task::JoinHandle};
use url::Url;

#[derive(Serialize)]
pub struct PreviewSession {
    token: String,
    pub(crate) url: String,
    preview_root: GuestPosixPath,
}

#[derive(Serialize)]
pub struct UsageSession {
    pub(crate) token: String,
    pub(crate) url: String,
}

#[derive(Clone)]
struct Session {
    client: Weak<HelperClient>,
    root: GuestPosixPath,
}

struct ServerState {
    addr: SocketAddr,
    sessions: Mutex<HashMap<String, Session>>,
    usage_sessions: Mutex<HashMap<String, Weak<HelperClient>>>,
}

pub struct PreviewServer {
    state: Arc<ServerState>,
    task: JoinHandle<()>,
}

fn normalize(path: &str) -> Option<String> {
    if path.contains(['\0', '\\']) {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => (),
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn broad(root: &str) -> bool {
    matches!(root, "/" | "/root" | "/home" | "/mnt" | "/etc" | "/var")
        || root
            .strip_prefix("/home/")
            .is_some_and(|s| !s.contains('/'))
        || root
            .strip_prefix("/mnt/")
            .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_alphabetic())
}

fn relative<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    path.strip_prefix(root.trim_end_matches('/'))?
        .strip_prefix('/')
        .filter(|s| !s.is_empty())
}

fn select_root(
    workspace: &GuestPosixPath,
    file: &GuestPosixPath,
    override_root: Option<&GuestPosixPath>,
) -> io::Result<(GuestPosixPath, String)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "File must be inside the preview root");
    let absolute = |p: &GuestPosixPath| {
        normalize(p.as_str())
            .map(|s| format!("/{s}"))
            .ok_or_else(invalid)
    };
    let file = absolute(file)?;
    let mut root = absolute(override_root.unwrap_or(workspace))?;
    if override_root.is_none() && (broad(&root) || relative(&file, &root).is_none()) {
        root = parent(&file).into();
    }
    let rel = relative(&file, &root).ok_or_else(invalid)?.to_owned();
    Ok((root.try_into().map_err(io::Error::other)?, rel))
}

impl PreviewServer {
    pub async fn bind() -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let state = Arc::new(ServerState {
            addr: listener.local_addr()?,
            sessions: Mutex::default(),
            usage_sessions: Mutex::default(),
        });
        let router = Router::new()
            .route("/usage/{token}/{*rel_path}", get(serve_usage).post(serve_usage))
            .route("/preview/{token}/{*rel_path}", get(serve))
            .fallback(get(serve))
            .with_state(state.clone());
        let task = tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, router).await {
                eprintln!("Preview server exited: {e}");
            }
        });
        Ok(Self { state, task })
    }

    pub fn create(
        &self,
        client: &Arc<HelperClient>,
        workspace: &GuestPosixPath,
        file: &GuestPosixPath,
        root_override: Option<&GuestPosixPath>,
    ) -> io::Result<PreviewSession> {
        let (preview_root, rel) = select_root(workspace, file, root_override)?;
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
        let token = format!("{:032x}", u128::from_be_bytes(bytes));
        let mut url = Url::parse(&format!("http://{}/preview/{token}", self.state.addr)).unwrap();
        url.path_segments_mut().unwrap().extend(rel.split('/'));
        self.state.sessions.lock().unwrap().insert(
            token.clone(),
            Session {
                client: Arc::downgrade(client),
                root: preview_root.clone(),
            },
        );
        Ok(PreviewSession {
            token,
            url: url.into(),
            preview_root,
        })
    }

    pub fn create_usage(&self, client: &Arc<HelperClient>) -> io::Result<UsageSession> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
        let token = format!("{:032x}", u128::from_be_bytes(bytes));
        let url = format!("http://{}/usage/{token}/inspector.html", self.state.addr);
        self.state
            .usage_sessions
            .lock()
            .unwrap()
            .insert(token.clone(), Arc::downgrade(client));
        Ok(UsageSession { token, url })
    }

    pub fn revoke_usage(&self, token: &str) {
        self.state.usage_sessions.lock().unwrap().remove(token);
    }

    pub fn revoke(&self, token: &str) {
        self.state.sessions.lock().unwrap().remove(token);
    }

    pub fn revoke_client(&self, client: &Arc<HelperClient>) {
        let client = Arc::downgrade(client);
        self.state
            .sessions
            .lock()
            .unwrap()
            .retain(|_, s| !s.client.ptr_eq(&client));
        self.state
            .usage_sessions
            .lock()
            .unwrap()
            .retain(|_, c| !c.ptr_eq(&client));
    }

    pub fn clear(&self) {
        self.state.sessions.lock().unwrap().clear();
        self.state.usage_sessions.lock().unwrap().clear();
    }

    pub fn shutdown(&self) {
        self.clear();
        self.task.abort();
    }
}

fn mime(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map_or("", |(_, ext)| ext);
    match ext.to_ascii_lowercase().as_str() {
        "js" | "mjs" => "text/javascript",
        "ts" => "text/typescript",
        "svg" => "image/svg+xml",
        "wasm" => "application/wasm",
        _ => mime_guess::from_ext(ext)
            .first_raw()
            .unwrap_or("application/octet-stream"),
    }
}

fn resolve(state: &ServerState, headers: &HeaderMap, path: &str) -> Option<(Session, String)> {
    let host = state.addr.to_string();
    if headers.get(header::HOST)?.to_str().ok()? != host {
        return None;
    }
    let (token, raw) = if let Some(tail) = path.strip_prefix("/preview/") {
        tail.split_once('/')?
    } else {
        if path == "/preview" {
            return None;
        }
        let referer = headers.get(header::REFERER)?.to_str().ok()?;
        let tail = referer.strip_prefix(&format!("http://{host}/preview/"))?;
        let (token, source) = tail.split_once('/')?;
        let source = source.split(['?', '#']).next()?;
        if normalize(&percent_decode_str(source).decode_utf8().ok()?)?.is_empty() {
            return None;
        }
        (token, path)
    };
    let session = state.sessions.lock().unwrap().get(token)?.clone();
    let decoded = percent_decode_str(raw).decode_utf8().ok()?;
    Some((session, normalize(&decoded)?))
}

/// Cap per-request bytes for open-ended Range requests (e.g. `<video>` initial `bytes=0-`)
/// so seeking or cancelling playback cannot pin helper preview workers on hundreds of MiB.
const MAX_OPEN_RANGE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CLOSED_RANGE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ByteRange {
    FromTo { start: u64, end: u64 },
    From { start: u64 },
    Suffix { len: u64 },
}

fn parse_range(headers: &HeaderMap) -> Option<ByteRange> {
    let raw = headers.get(header::RANGE)?.to_str().ok()?.trim();
    let spec = raw.strip_prefix("bytes=")?.trim();
    // Handle single contiguous ranges only; multi-range requests fall back to full response.
    if spec.contains(',') {
        return None;
    }
    let (left, right) = spec.split_once('-')?;
    let left = left.trim();
    let right = right.trim();
    if left.is_empty() {
        let len = right.parse::<u64>().ok()?;
        (len > 0).then_some(ByteRange::Suffix { len })
    } else if right.is_empty() {
        let start = left.parse::<u64>().ok()?;
        Some(ByteRange::From { start })
    } else {
        let start = left.parse::<u64>().ok()?;
        let end = right.parse::<u64>().ok()?;
        (start <= end).then_some(ByteRange::FromTo { start, end })
    }
}

async fn asset(session: Session, path: String, range: Option<ByteRange>) -> Result<Response, StatusCode> {
    let client = session.client.upgrade().ok_or(StatusCode::FORBIDDEN)?;
    let content_type = mime(&path);

    let (offset, max_bytes, is_suffix) = match range {
        None => (0, None, false),
        Some(ByteRange::From { start }) => (start, Some(MAX_OPEN_RANGE_BYTES), false),
        Some(ByteRange::FromTo { start, end }) => (
            start,
            Some(
                end.saturating_sub(start)
                    .saturating_add(1)
                    .min(MAX_CLOSED_RANGE_BYTES),
            ),
            false,
        ),
        Some(ByteRange::Suffix { .. }) => (0, Some(0), true),
    };

    let (response, pending) = client
        .preview_range(session.root.clone(), path.clone(), offset, max_bytes)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;

    match response {
        HelperResponse::StreamOpened {
            size, total_size, ..
        } => {
            let total = total_size.unwrap_or(size);
            if is_suffix {
                drop(pending);
                let Some(ByteRange::Suffix { len }) = range else {
                    unreachable!();
                };
                if total == 0 {
                    return Ok(Response::builder()
                        .status(StatusCode::RANGE_NOT_SATISFIABLE)
                        .header(header::CONTENT_RANGE, "bytes */0")
                        .body(Body::empty())
                        .unwrap());
                }
                let count = len.min(total).min(MAX_CLOSED_RANGE_BYTES);
                let start = total - count;
                let (resp2, pending2) = client
                    .preview_range(session.root, path, start, Some(count))
                    .await
                    .map_err(|_| StatusCode::BAD_GATEWAY)?;
                let HelperResponse::StreamOpened { size: actual, .. } = resp2 else {
                    return Err(StatusCode::BAD_GATEWAY);
                };
                let end = start + actual.saturating_sub(1);
                return Ok(Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, content_type)
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header(header::CONTENT_LENGTH, actual)
                    .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"))
                    .body(Body::from_stream(pending2.stream(actual)))
                    .unwrap());
            }

            if range.is_some() {
                if total == 0 || offset >= total || size == 0 {
                    drop(pending);
                    return Ok(Response::builder()
                        .status(StatusCode::RANGE_NOT_SATISFIABLE)
                        .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                        .body(Body::empty())
                        .unwrap());
                }
                let end = offset + size - 1;
                return Ok(Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, content_type)
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header(header::CONTENT_LENGTH, size)
                    .header(header::CONTENT_RANGE, format!("bytes {offset}-{end}/{total}"))
                    .body(Body::from_stream(pending.stream(size)))
                    .unwrap());
            }

            Ok(Response::builder()
                .header(header::CONTENT_TYPE, content_type)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, size)
                .body(Body::from_stream(pending.stream(size)))
                .unwrap())
        }
        HelperResponse::Error(HelperError::NotFound { .. }) => Err(StatusCode::NOT_FOUND),
        HelperResponse::Error(
            HelperError::PreviewAccessForbidden { .. } | HelperError::PermissionDenied { .. },
        ) => Err(StatusCode::FORBIDDEN),
        _ => Err(StatusCode::BAD_GATEWAY),
    }
}

async fn serve(
    State(state): State<Arc<ServerState>>,
    uri: Uri,
    headers: HeaderMap,
) -> impl IntoResponse {
    let range = parse_range(&headers);
    let response = match resolve(&state, &headers, uri.path()) {
        Some((session, path)) => asset(session, path, range).await,
        None => Err(StatusCode::FORBIDDEN),
    };
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "same-origin"),
        ],
        response,
    )
}

fn query_param(uri: &Uri, key: &str) -> String {
    uri.query()
        .and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.into_owned())
        })
        .unwrap_or_default()
}

fn json_error_body(message: &str) -> String {
    let mut out = String::with_capacity(message.len() + 16);
    out.push_str(r#"{"error":""#);
    for ch in message.chars() {
        match ch {
            '"' => out.push_str(r#"\""#),
            '\\' => out.push_str(r#"\\"#),
            '\n' => out.push_str(r#"\n"#),
            '\r' => out.push_str(r#"\r"#),
            '\t' => out.push_str(r#"\t"#),
            c if (c as u32) < 0x20 => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push_str(r#""}"#);
    out
}

fn json_response(status: StatusCode, body: String) -> Response {
    let len = body.len();
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CONTENT_LENGTH, len)
        .body(Body::from(body))
        .unwrap()
}

async fn handle_usage(
    state: &ServerState,
    method: &Method,
    headers: &HeaderMap,
    token: &str,
    rel_path: &str,
    uri: &Uri,
) -> Result<Response, StatusCode> {
    let host = state.addr.to_string();
    if headers.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(host.as_str()) {
        return Err(StatusCode::FORBIDDEN);
    }
    let client = state
        .usage_sessions
        .lock()
        .unwrap()
        .get(token)
        .and_then(Weak::upgrade)
        .ok_or(StatusCode::FORBIDDEN)?;

    let api_request = match (method.as_str(), rel_path) {
        ("GET", "api/summary") => Some(HelperRequest::UsageAuditSummary {
            force_refresh: false,
        }),
        ("POST", "api/refresh") => Some(HelperRequest::UsageAuditSummary {
            force_refresh: true,
        }),
        ("GET", "api/tool") => Some(HelperRequest::UsageAuditToolDetail {
            id: query_param(uri, "id"),
        }),
        ("GET", "api/search") => Some(HelperRequest::UsageAuditSearch {
            query: query_param(uri, "q"),
        }),
        ("GET", "api/root/summary") => Some(HelperRequest::UsageRootTokens {
            force_refresh: false,
        }),
        ("POST", "api/root/refresh") => Some(HelperRequest::UsageRootTokens {
            force_refresh: true,
        }),
        _ => None,
    };

    if let Some(req) = api_request {
        return Ok(match client.usage_request(req).await {
            Ok(json) => json_response(StatusCode::OK, json),
            Err(err) => {
                let err_json = json_error_body(&err.to_string());
                json_response(StatusCode::INTERNAL_SERVER_ERROR, err_json)
            }
        });
    }

    if method != Method::GET {
        return Err(StatusCode::METHOD_NOT_ALLOWED);
    }
    let Some((bytes, content_type)) = usage_assets::get(rel_path) else {
        return Err(StatusCode::NOT_FOUND);
    };
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, bytes.len())
        .body(Body::from(bytes))
        .unwrap())
}

async fn serve_usage(
    State(state): State<Arc<ServerState>>,
    AxumPath((token, rel_path)): AxumPath<(String, String)>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> impl IntoResponse {
    let response = handle_usage(&state, &method, &headers, &token, &rel_path, &uri).await;
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "same-origin"),
        ],
        response,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_root_shrinks_only_for_broad_or_unrelated_directories() {
        for base in [
            "/",
            "/root",
            "/home",
            "/home/lee",
            "/mnt",
            "/mnt/c",
            "/etc",
            "/var",
        ] {
            let dir = format!("{}/site/pages", base.trim_end_matches('/'));
            let file = format!("{dir}/index.html").try_into().unwrap();
            let root = base.try_into().unwrap();
            let (chosen, rel) = select_root(&root, &file, None).unwrap();
            assert_eq!(chosen.as_str(), dir);
            assert_eq!(rel, "index.html");
            assert_eq!(select_root(&root, &file, Some(&root)).unwrap().0, root);
        }
        let project = "/workspace/project/".try_into().unwrap();
        let file = "/workspace/project/pages/index.html".try_into().unwrap();
        assert_eq!(
            select_root(&project, &file, None).unwrap(),
            (
                "/workspace/project".try_into().unwrap(),
                "pages/index.html".into()
            )
        );
        let other = "/workspace/pro".try_into().unwrap();
        assert!(select_root(&project, &file, Some(&other)).is_err());
        assert_eq!(
            select_root(&other, &file, None).unwrap().0.as_str(),
            "/workspace/project/pages"
        );
    }

    #[test]
    fn browser_asset_types() {
        for (ext, expected) in [
            ("html", "text/html"),
            ("css", "text/css"),
            ("js", "text/javascript"),
            ("MJS", "text/javascript"),
            ("ts", "text/typescript"),
            ("json", "application/json"),
            ("svg", "image/svg+xml"),
            ("wasm", "application/wasm"),
            ("png", "image/png"),
            ("webp", "image/webp"),
            ("unknown", "application/octet-stream"),
        ] {
            assert_eq!(mime(&format!("a.{ext}")), expected);
        }
    }
}

#[cfg(all(test, unix))]
pub(crate) mod http_tests {
    use super::*;
    use crate::helper_client::tests::{guest, local};
    use std::{fs, os::unix::fs::symlink, time::Duration};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        time::timeout,
    };

    // Send raw HTTP requests to preserve `..` segments that browsers and URL libraries collapse early.
    pub(crate) async fn fetch(
        addr: SocketAddr,
        path: &str,
        referer: Option<&str>,
        status: u16,
        mime: &str,
    ) -> Vec<u8> {
        let mut socket = TcpStream::connect(addr).await.unwrap();
        let source = referer
            .map(|s| format!("Referer: {s}\r\n"))
            .unwrap_or_default();
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n{source}Connection: close\r\n\r\n");
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut data = Vec::new();
        timeout(Duration::from_secs(4), socket.read_to_end(&mut data))
            .await
            .unwrap()
            .unwrap();
        let split = data.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&data[..split]).to_lowercase();
        assert!(
            head.starts_with(&format!("http/1.1 {status} ")),
            "{path} -> {head}"
        );
        assert!(head.contains("cache-control: no-store"), "{head}");
        if status == 200 {
            assert!(head.contains(&format!("content-type: {mime}")), "{head}");
            assert!(head.contains(&format!("content-length: {}", data.len() - split - 4)));
        }
        data.split_off(split + 4)
    }

    #[tokio::test]
    async fn http_scope_referer_sensitive_paths_and_revocation() {
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
        let root = tmp.path().join("site");
        for sub in ["pages", "assets", "shared", ".ssh"] {
            fs::create_dir_all(root.join(sub)).unwrap();
        }
        for (path, data) in [
            ("pages/index.html", "<link href='../shared/base.css'>"),
            ("shared/base.css", "body{}"),
            ("assets/app.js", "export default 42"),
            (".env", "private"),
            (".env.example", "sample"),
            (".ssh/id_rsa", "private"),
            ("pages/caf\u{00E9} space#%.html", "escaped"),
        ] {
            fs::write(root.join(path), data).unwrap();
        }
        let outside = tmp.path().join("outside");
        fs::write(&outside, "outside").unwrap();
        symlink(&outside, root.join("escape")).unwrap();
        let client = local(|_| {}).await;
        let server = PreviewServer::bind().await.unwrap();
        let addr = server.state.addr;
        let session = server
            .create(
                &client,
                &guest(&root),
                &guest(&root.join("pages/index.html")),
                None,
            )
            .unwrap();
        assert_eq!(session.token.len(), 32);
        assert!(session.token.bytes().all(|b| b.is_ascii_hexdigit()));
        let prefix = format!("/preview/{}", session.token);
        assert_eq!(
            session.url,
            format!("http://{addr}{prefix}/pages/index.html")
        );
        let url = Url::parse(&session.url).unwrap();
        let html = fetch(addr, url.path(), None, 200, "text/html").await;
        assert_eq!(html, b"<link href='../shared/base.css'>");
        let css = url.join("../shared/base.css").unwrap();
        for path in [css.path(), &format!("{prefix}/pages/../shared/base.css")] {
            assert_eq!(fetch(addr, path, None, 200, "text/css").await, b"body{}");
        }
        assert_eq!(
            fetch(
                addr,
                "/assets/app.js",
                Some(&session.url),
                200,
                "text/javascript"
            )
            .await,
            b"export default 42"
        );
        for path in ["/assets/app.js", "/index.html", "/preview/fake/index.html"] {
            fetch(addr, path, None, 403, "").await;
        }
        for fake in [
            "https://example.org/",
            &format!("http://127.0.0.1:1{}", url.path()),
            &format!("http://{addr}/preview/bad/x"),
            &format!("http://{addr}{prefix}/../outside"),
            &format!("http://{addr}{prefix}/%2e%2e/outside"),
            &format!("http://{addr}.test{}", url.path()),
        ] {
            fetch(addr, "/assets/app.js", Some(fake), 403, "").await;
        }
        for path in [
            ".env",
            "%2eenv",
            ".ssh/id_rsa",
            "escape",
            "../outside",
            "%2E%2E%2foutside",
            "pages/../../outside",
            "%00",
            "..%5Coutside",
        ] {
            fetch(
                addr,
                &format!("{prefix}/{path}"),
                Some(&session.url),
                403,
                "",
            )
            .await;
        }
        fetch(addr, &format!("{prefix}/missing"), None, 404, "").await;
        assert_eq!(
            fetch(
                addr,
                &format!("{prefix}/.env.example"),
                None,
                200,
                "application/octet-stream"
            )
            .await,
            b"sample"
        );
        let special = server
            .create(
                &client,
                &guest(&root),
                &guest(&root.join("pages/caf\u{00E9} space#%.html")),
                None,
            )
            .unwrap();
        let encoded = Url::parse(&special.url).unwrap();
        assert_eq!(
            fetch(addr, encoded.path(), None, 200, "text/html").await,
            b"escaped"
        );
        server.revoke(&session.token);
        fetch(addr, url.path(), Some(&special.url), 403, "").await;
        fetch(addr, "/assets/app.js", Some(&session.url), 403, "").await;
        server.clear();
        fetch(addr, encoded.path(), None, 403, "").await;
        server.shutdown();
        client.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn simultaneous_http_streams_and_rpc_preserve_every_byte() {
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
        let file = tmp.path().join("data.wasm");
        let bytes: Vec<u8> = (0..2_100_007).map(|i| (i % 251) as u8).collect();
        fs::write(&file, &bytes).unwrap();
        let client = local(|_| {}).await;
        let server = PreviewServer::bind().await.unwrap();
        let session = server
            .create(&client, &guest(tmp.path()), &guest(&file), None)
            .unwrap();
        let url = Url::parse(&session.url).unwrap();
        let read = || fetch(server.state.addr, url.path(), None, 200, "application/wasm");
        let (a, b, rpc) = tokio::join!(
            read(),
            read(),
            client.request(protocol::HelperRequest::GetEnvInfo)
        );
        assert_eq!(a, bytes);
        assert_eq!(b, bytes);
        assert!(matches!(rpc.unwrap(), HelperResponse::EnvInfo(_)));
        server.shutdown();
        client.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn usage_routes_require_valid_token_and_serve_assets_and_api() {
        let client = local(|_| {}).await;
        let server = PreviewServer::bind().await.unwrap();
        let addr = server.state.addr;
        let session = server.create_usage(&client).unwrap();
        assert_eq!(session.token.len(), 32);
        let prefix = format!("/usage/{}", session.token);

        let html = fetch(addr, &format!("{prefix}/inspector.html"), None, 200, "text/html").await;
        assert!(String::from_utf8_lossy(&html).contains("Root Token"));
        let js = fetch(addr, &format!("{prefix}/shared/motion.js"), None, 200, "text/javascript").await;
        assert!(String::from_utf8_lossy(&js).contains("./api/summary"));
        let i18n_js = fetch(addr, &format!("{prefix}/shared/i18n.js"), None, 200, "text/javascript").await;
        assert!(String::from_utf8_lossy(&i18n_js).contains("applyDomI18n"));
        fetch(addr, "/usage/fake-token/inspector.html", None, 403, "").await;
        fetch(addr, &format!("{prefix}/missing.js"), None, 404, "").await;
        fetch(addr, &format!("{prefix}/api/search?q="), None, 200, "application/json").await;

        server.revoke_usage(&session.token);
        fetch(addr, &format!("{prefix}/inspector.html"), None, 403, "").await;
        server.shutdown();
        client.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn preview_supports_http_range_for_video_seeking() {
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
        let file = tmp.path().join("clip.mp4");
        fs::write(&file, b"0123456789abcdef").unwrap();
        let client = local(|_| {}).await;
        let server = PreviewServer::bind().await.unwrap();
        let session = server
            .create(&client, &guest(tmp.path()), &guest(&file), None)
            .unwrap();
        let url = Url::parse(&session.url).unwrap();
        let addr = server.state.addr;

        async fn fetch_range(addr: SocketAddr, path: &str, range: &str) -> (u16, String, Vec<u8>) {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            let req = format!(
                "GET {path} HTTP/1.1\r\nHost: {addr}\r\nRange: {range}\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(req.as_bytes()).await.unwrap();
            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).await.unwrap();
            let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let head = std::str::from_utf8(&raw[..split]).unwrap().to_owned();
            let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
            (status, head, raw[split + 4..].to_vec())
        }

        let (st, head, body) = fetch_range(addr, url.path(), "bytes=4-9").await;
        assert_eq!(st, 206);
        assert!(head.contains("content-range: bytes 4-9/16"));
        assert!(head.contains("accept-ranges: bytes"));
        assert_eq!(body, b"456789");

        let (st, head, body) = fetch_range(addr, url.path(), "bytes=12-").await;
        assert_eq!(st, 206);
        assert!(head.contains("content-range: bytes 12-15/16"));
        assert_eq!(body, b"cdef");

        let (st, head, body) = fetch_range(addr, url.path(), "bytes=-4").await;
        assert_eq!(st, 206);
        assert!(head.contains("content-range: bytes 12-15/16"));
        assert_eq!(body, b"cdef");

        let (st, head, _) = fetch_range(addr, url.path(), "bytes=99-120").await;
        assert_eq!(st, 416);
        assert!(head.contains("content-range: bytes */16"));

        // Open-ended Range (bytes=0-) on large files must cap at MAX_OPEN_RANGE_BYTES so preview workers stay free
        let big = tmp.path().join("big.mp4");
        let big_len = (MAX_OPEN_RANGE_BYTES as usize) + 1024;
        fs::write(&big, vec![0xABu8; big_len]).unwrap();
        let big_session = server
            .create(&client, &guest(tmp.path()), &guest(&big), None)
            .unwrap();
        let big_url = Url::parse(&big_session.url).unwrap();
        let (st, head, body) = fetch_range(addr, big_url.path(), "bytes=0-").await;
        assert_eq!(st, 206);
        assert_eq!(body.len() as u64, MAX_OPEN_RANGE_BYTES);
        assert!(head.contains(&format!(
            "content-range: bytes 0-{}/{}",
            MAX_OPEN_RANGE_BYTES - 1,
            big_len
        )));

        server.shutdown();
        client.shutdown().await.unwrap();
    }
}
