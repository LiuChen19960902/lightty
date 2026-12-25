use super::Backend;
use crate::{
    distro_discovery::{authorize, hidden_wsl, list, select_smoke_distro},
    helper_client::HelperClient,
};
use protocol::{
    EntryKind, GuestPosixPath, HelperError, HelperEvent, HelperRequest::*, HelperResponse as Reply,
    LineEnding, TextLoadOutcome,
};
use std::{
    io::{self, Write},
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::ipc::{Channel, InvokeResponseBody, IpcResponse};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc,
    time::timeout,
};
use url::Url;
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    System::{
        Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE},
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::GetCurrentProcess,
    },
};

pub fn run(requested: io::Result<Option<String>>) -> i32 {
    // Preserve redirected pipes from cmd.exe so the caller receives output.
    unsafe {
        let stdout = GetStdHandle(STD_OUTPUT_HANDLE);
        if stdout.is_null() || stdout == INVALID_HANDLE_VALUE {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .and_then(|rt| {
            rt.block_on(async {
                let requested = requested?;
                let distros = list().await?;
                let distro = select_smoke_distro(&distros, requested.as_deref())?.to_owned();
                smoke(&distro).await
            })
        });
    let code = match result {
        Ok(()) => {
            println!("SMOKE_TEST_RESULT=PASS");
            0
        }
        Err(e) => {
            println!("FAIL {e}\nSMOKE_TEST_RESULT=FAIL");
            1
        }
    };
    let _ = io::stdout().flush();
    code
}

fn report_memory() {
    let mut stats = PROCESS_MEMORY_COUNTERS_EX::default();
    let bytes = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // Pass the extended struct size so PrivateUsage is populated.
    if unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut stats).cast(), bytes) } != 0 {
        println!(
            "HOST WorkingSet={}B PrivateUsage={}B",
            stats.WorkingSetSize, stats.PrivateUsage
        );
    }
}

fn check(ok: bool, what: &str) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::other(what.to_owned()))
    }
}

fn path(s: &str) -> GuestPosixPath {
    s.try_into().expect("smoke-test path must be absolute")
}

async fn smoke(distro: &str) -> io::Result<()> {
    println!("PASS Lxss {distro} running");
    let backend = Backend::new().await?;
    let (tx, mut rx) = mpsc::channel(16);
    let start = Instant::now();
    let result = async {
        let env = backend
            .switch(async {
                HelperClient::connect(distro, false, move |ev| {
                    let _ = tx.try_send(ev);
                })
                .await
                .map(Arc::new)
            })
            .await?;
        check(
            env.home.as_str().starts_with('/') && env.default_root.as_str().starts_with('/'),
            "GetEnvInfo",
        )?;
        println!(
            "PASS connect {:.2} ms uid={} default_root={}",
            start.elapsed().as_secs_f64() * 1000.,
            env.uid,
            env.default_root.as_str()
        );
        let client = backend.client(distro).await.map_err(io::Error::other)?;
        for (dir, budget, require_non_empty) in [
            (env.default_root.as_str(), 10., false),
            ("/usr/bin", 80., true),
        ] {
            let start = Instant::now();
            let response = client
                .request(ListDir {
                    path: path(dir),
                    include_hidden: false,
                })
                .await?;
            let ms = start.elapsed().as_secs_f64() * 1000.;
            let Reply::DirList { entries } = response else {
                return Err(io::Error::other(format!("ListDir {dir}: {response:?}")));
            };
            if require_non_empty {
                check(!entries.is_empty(), dir)?;
            }
            let measurement = format!(
                "ListDir {dir} entries={} {ms:.2} ms budget={budget} ms",
                entries.len()
            );
            check(ms <= budget, &measurement)?;
            println!("PASS {measurement}");
        }
        let Reply::SshHosts {
            hosts,
            mosh_available,
        } = client.request(ListSshHosts).await?
        else {
            return Err(io::Error::other("ListSshHosts"));
        };
        println!(
            "PASS ListSshHosts count={} mosh_available={mosh_available}",
            hosts.len()
        );
        let root = format!("/tmp/wslgw-smoke-{}", std::process::id());
        // Clean up only the exclusive temp directory created by this run, even on check failure.
        let created = client
            .request(CreateEntry {
                path: path(&root),
                is_dir: true,
            })
            .await?;
        check(
            created == Reply::Ack,
            &format!("create {root}: {created:?}"),
        )?;
        let tests = async {
            terminal(&client, &mut rx, &env.default_root, &root).await?;
            fixture(&backend, &client, &root, distro, rx).await
        }
        .await;
        let deleted = client
            .request(DeleteEntry {
                path: path(&root),
                recursive: true,
            })
            .await?;
        check(deleted == Reply::Ack, "fixture cleanup")?;
        println!("PASS cleanup {root}");
        tests
    }
    .await;
    backend.shutdown().await;
    report_memory();
    result?;
    println!("PASS shutdown");
    Ok(())
}

async fn terminal(
    client: &HelperClient,
    events: &mut mpsc::Receiver<HelperEvent>,
    initial_cwd: &GuestPosixPath,
    root: &str,
) -> io::Result<()> {
    // Place the end marker after a full flow-control window so missed ACKs force a timeout; split the marker to exclude command echo.
    const COMMAND: &[u8] = br#"unset HISTFILE; stty -echo; printf '\nWSLGW%s|%s|%s|%s|%s|%s\n' PTY "$$" "$(pwd)" "$TERM" "$COLORTERM" "$(stty size)"; head -c 270336 /dev/zero; printf '\nWSLGW%s\n' DONE
"#;
    const DONE: &[u8] = b"WSLGWDONE";
    let (tx, mut data) = mpsc::unbounded_channel();
    let channel = Channel::new(move |body| {
        let _ = tx.send(body);
        Ok(())
    });
    let info = client
        .pty_spawn(Some(initial_cwd.clone()), 80, 24, 800, 480, channel, None)
        .await?;
    let id = info.pty_id;
    let probe = timeout(Duration::from_secs(12), async {
        check(info.cwd == *initial_cwd, "pty_spawn cwd")?;
        client.pty_resize(id, 112, 34, 1120, 680).await?;
        client.pty_write(id, COMMAND).await?;
        let mut output = Vec::new();
        let mut zeros = 0;
        while !output.windows(DONE.len()).any(|w| w == DONE) {
            let Some(InvokeResponseBody::Raw(chunk)) = data.recv().await else {
                return Err(io::Error::other("pty_spawn expected Raw channel data"));
            };
            check(
                (1..=protocol::MAX_CHUNK).contains(&chunk.len()),
                "PTY chunk",
            )?;
            zeros += chunk.iter().filter(|b| **b == 0).count();
            output.extend(chunk.iter().copied().filter(|b| *b != 0));
            check(
                output.len() <= protocol::MAX_PAYLOAD,
                "unexpected PTY output",
            )?;
            client.pty_ack(id, chunk.len() as u32).await?;
        }
        check(zeros == 270336, "PTY credit replenishment")?;
        let credited = output.len() + zeros;
        let output = String::from_utf8_lossy(&output);
        let expected_suffix = format!("|{}|xterm-256color|truecolor|34 112", initial_cwd.as_str());
        let pid = output
            .lines()
            .find_map(|line| line.strip_prefix("WSLGWPTY|"))
            .and_then(|line| line.strip_suffix(&expected_suffix))
            .and_then(|pid| pid.parse::<u32>().ok())
            .filter(|pid| *pid > 1)
            .ok_or_else(|| io::Error::other("PTY pwd, TERM, COLORTERM or stty size"))?;
        let stat = StatPath {
            path: path(&format!("/proc/{pid}")),
        };
        check(
            matches!(
                client.request(stat.clone()).await?,
                Reply::Stat { entry: Some(_) }
            ),
            "PTY PID before close",
        )?;
        println!(
            "PASS pty_spawn id={id} shell={} pid={pid} {} xterm-256color truecolor \
             pty_resize=112x34 Raw zeros={zeros}B pty_write pty_ack={credited}B",
            info.shell,
            initial_cwd.as_str()
        );
        client
            .pty_write(id, format!("cd '{root}'\n").as_bytes())
            .await?;
        timeout(Duration::from_secs(3), async {
            while let Some(event) = events.recv().await {
                if let HelperEvent::PtyCwdChanged { pty_id, cwd } = event
                    && pty_id == id
                    && cwd.as_str() == root
                {
                    println!("PASS PtyCwdChanged id={id} cwd={root}");
                    return Ok(());
                }
            }
            Err(io::Error::other("missing PtyCwdChanged"))
        })
        .await??;
        Ok::<_, io::Error>((pid, stat))
    })
    .await;
    client.pty_close(id).await?;
    let (pid, stat) = probe??;
    timeout(Duration::from_secs(3), async {
        while let Some(event) = events.recv().await {
            if let HelperEvent::PtyExited {
                pty_id,
                exit_code,
                signal,
            } = event
                && pty_id == id
            {
                return check(exit_code.is_some() || signal.is_some(), "PtyExited status");
            }
        }
        Err(io::Error::other("missing PtyExited"))
    })
    .await??;
    check(
        matches!(client.request(stat).await?, Reply::Stat { entry: None }),
        "PTY shell still exists",
    )?;
    println!("PASS pty_close PtyExited pid={pid} gone");
    Ok(())
}

async fn fixture(
    backend: &Backend,
    client: &Arc<HelperClient>,
    root: &str,
    distro: &str,
    mut events: mpsc::Receiver<HelperEvent>,
) -> io::Result<()> {
    authorize(&list().await?, distro, false)?;
    let init = timeout(
        Duration::from_secs(8),
        hidden_wsl()
            .args([
                "-d",
                distro,
                "--exec",
                "/bin/sh",
                "-ec",
                r#"
cd "$1"
mkdir pages shared assets
printf 'old' > script.sh
chmod 755 script.sh
ln -s script.sh link.sh
printf '<link href="../shared/base.css">' > pages/index.html
printf 'body{}' > shared/base.css
printf 'export default 1' > assets/app.js
printf '<svg/>' > icon.svg
printf 'secret' > .env
printf 'example' > .env.example
ln -s /etc/passwd escape
"#,
                "wslgw",
                root,
            ])
            .output(),
    )
    .await??;
    check(
        init.status.success(),
        &String::from_utf8_lossy(&init.stderr),
    )?;
    let link = path(&format!("{root}/link.sh"));
    let watch = client
        .request(SyncWatches {
            dirs: vec![path(root)],
        })
        .await?;
    check(watch == Reply::Ack, "SyncWatches")?;
    let write = WriteTextFile {
        path: link.clone(),
        content: "echo test\n".into(),
        line_ending: LineEnding::Crlf,
        has_bom: true,
        expected_mtime_ns: None,
        expected_size: Some(3),
        force_overwrite: false,
    };
    let saved = client.request(write.clone()).await?;
    check(
        matches!(saved, Reply::TextWritten(_)),
        &format!("WriteTextFile {saved:?}"),
    )?;
    check(
        matches!(
            client.request(write).await?,
            Reply::Error(HelperError::WriteConflict { .. })
        ),
        "WriteConflict",
    )?;
    let stat = client.request(StatPath { path: link.clone() }).await?;
    check(
        matches!(stat,Reply::Stat{entry:Some(e)} if e.kind==EntryKind::SymlinkFile && e.symlink_target.as_deref()==Some("script.sh")),
        "symlink",
    )?;
    let read = client
        .request(ReadTextFile {
            path: path(&format!("{root}/script.sh")),
            max_editable_bytes: 1024,
        })
        .await?;
    check(
        matches!(read,Reply::TextLoaded(TextLoadOutcome::Utf8{content,mode:0o755,has_bom:true,line_ending:LineEnding::Crlf,..}) if content=="echo test\r\n"),
        "ReadTextFile",
    )?;
    println!("PASS WriteTextFile ReadTextFile 0755 symlink CRLF UTF-8 BOM WriteConflict");
    timeout(Duration::from_secs(3), async {
        while let Some(HelperEvent::FsChanged { dirs, paths }) = events.recv().await {
            if dirs.contains(&path(root)) && paths.contains(&path(&format!("{root}/script.sh"))) {
                return Ok(());
            }
        }
        Err(io::Error::other("FsChanged channel closed"))
    })
    .await??;
    println!("PASS SyncWatches FsChanged");
    let session = backend.preview.create(
        client,
        &path(root),
        &path(&format!("{root}/pages/index.html")),
        None,
    )?;
    #[derive(serde::Deserialize)]
    struct Session {
        token: String,
        url: String,
    }
    let session: Session = session.body().map_err(io::Error::other)?.deserialize()?;
    let url = Url::parse(&session.url).map_err(io::Error::other)?;
    let addr = &url[url::Position::BeforeHost..url::Position::AfterPort];
    let prefix = format!("/preview/{}", session.token);
    for (target, referer, status, body) in [
        (url.path(), None, 200, "<link href=\"../shared/base.css\">"),
        (
            &format!("{prefix}/pages/../shared/base.css"),
            None,
            200,
            "body{}",
        ),
        (
            "/assets/app.js",
            Some(session.url.as_str()),
            200,
            "export default 1",
        ),
        (&format!("{prefix}/icon.svg"), None, 200, "<svg/>"),
        (&format!("{prefix}/.env.example"), None, 200, "example"),
        ("/assets/app.js", None, 403, ""),
        (&format!("{prefix}/.env"), None, 403, ""),
        (&format!("{prefix}/escape"), None, 403, ""),
        (&format!("{prefix}/../outside"), None, 403, ""),
    ] {
        timeout(
            Duration::from_secs(5),
            http(addr, target, referer, status, body),
        )
        .await??;
    }
    backend.preview.revoke(&session.token);
    timeout(
        Duration::from_secs(5),
        http(addr, url.path(), None, 403, ""),
    )
    .await??;
    println!(
        "PASS HTTP 200 HTML no-store CSS Referer JS SVG .env.example, 403 unauthenticated .env traversal symlink revoked"
    );
    Ok(())
}

async fn http(
    addr: &str,
    target: &str,
    referer: Option<&str>,
    status: u16,
    body: &str,
) -> io::Result<()> {
    let mut socket = TcpStream::connect(addr).await?;
    let referer = referer
        .map(|s| format!("Referer: {s}\r\n"))
        .unwrap_or_default();
    let request =
        format!("GET {target} HTTP/1.1\r\nHost: {addr}\r\n{referer}Connection: close\r\n\r\n");
    socket.write_all(request.as_bytes()).await?;
    let mut response = String::new();
    socket.read_to_string(&mut response).await?;
    let (headers, content) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| io::Error::other("HTTP headers"))?;
    check(
        headers.starts_with(&format!("HTTP/1.1 {status} "))
            && headers
                .to_ascii_lowercase()
                .contains("cache-control: no-store")
            && content == body,
        &format!(
            "HTTP expected {status}, got {}",
            headers.lines().next().unwrap_or_default()
        ),
    )
}
