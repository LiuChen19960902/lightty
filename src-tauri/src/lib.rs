mod commands {
    include!("commands.rs");
    // Smoke test reuses private session switching and preview server without exposing test commands to the frontend.
    #[cfg(windows)]
    pub(super) mod smoke_test {
        include!("smoke_test.rs");
    }
}
mod distro_discovery;
mod download;
mod external_launch;
mod helper_client;
mod host_bridge;
mod preview_server;
mod usage_assets;

use commands::Backend;
use tauri::{Manager, RunEvent, async_runtime::block_on};

pub fn run() {
    #[cfg(windows)]
    if let Some(requested) = distro_discovery::smoke_test_request(std::env::args_os().skip(1)) {
        std::process::exit(commands::smoke_test::run(requested));
    }
    tauri::Builder::default()
        .setup(|app| {
            app.manage(block_on(Backend::new())?);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_distros,
            commands::connect_distro,
            commands::disconnect_distro,
            commands::connect_remote,
            commands::disconnect_remote,
            commands::helper_request,
            commands::download_remote,
            commands::cancel_download,
            commands::show_download,
            commands::pty_spawn,
            commands::pty_write,
            commands::pty_resize,
            commands::pty_ack,
            commands::pty_close,
            commands::open_terminal,
            commands::show_in_explorer,
            commands::open_external_url,
            commands::create_preview_session,
            commands::revoke_preview_session,
            commands::create_usage_session,
            commands::revoke_usage_session,
            commands::write_clipboard_text,
            commands::paste_terminal_clipboard,
            commands::prepare_terminal_drop,
            commands::notify_terminal,
            commands::run_canvas_node
        ])
        .build(tauri::generate_context!())
        .expect("failed to launch Lightty")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                block_on(app.state::<Backend>().shutdown());
            }
        });
}

#[test]
fn only_main_app_has_gateway_access() {
    use tauri::ipc::Origin;
    let mut context: tauri::Context<tauri::Wry> = tauri::generate_context!();
    let authority = context.runtime_authority_mut();
    let preview = Origin::Remote {
        url: "http://127.0.0.1:35498/preview/token/site.html"
            .parse()
            .unwrap(),
    };
    let local_service = Origin::Remote {
        url: "http://localhost:5173/".parse().unwrap(),
    };
    for cmd in [
        "list_distros",
        "connect_distro",
        "disconnect_distro",
        "connect_remote",
        "disconnect_remote",
        "helper_request",
        "download_remote",
        "cancel_download",
        "show_download",
        "pty_spawn",
        "pty_write",
        "pty_resize",
        "pty_ack",
        "pty_close",
        "plugin:__TAURI_CHANNEL__|fetch",
        "open_terminal",
        "show_in_explorer",
        "open_external_url",
        "create_preview_session",
        "revoke_preview_session",
        "create_usage_session",
        "revoke_usage_session",
        "write_clipboard_text",
        "paste_terminal_clipboard",
        "prepare_terminal_drop",
        "notify_terminal",
        "run_canvas_node",
        "plugin:event|listen",
        "plugin:event|unlisten",
    ] {
        assert!(
            authority
                .resolve_access(cmd, "main", "main", &Origin::Local)
                .is_some(),
            "{cmd}"
        );
        assert!(
            authority
                .resolve_access(cmd, "other", "other", &Origin::Local)
                .is_none(),
            "{cmd}"
        );
        assert!(
            authority
                .resolve_access(cmd, "main", "main", &preview)
                .is_none(),
            "{cmd}"
        );
        assert!(
            authority
                .resolve_access(cmd, "main", "main", &local_service)
                .is_none(),
            "{cmd}"
        );
    }
}
