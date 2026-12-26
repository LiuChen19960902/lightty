fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_wsl_helper)");
    println!("cargo:rerun-if-env-changed=WSL_HELPER_BIN");
    if let Some(path) = std::env::var_os("WSL_HELPER_BIN") {
        let path = std::path::Path::new(&path);
        assert!(
            path.is_absolute() && path.is_file(),
            "WSL_HELPER_BIN must be an absolute path to the helper binary"
        );
        println!("cargo:rerun-if-changed={}", path.display());
        println!("cargo:rustc-cfg=has_wsl_helper");
    } else if std::env::var("PROFILE").as_deref() == Ok("release") {
        panic!("build the static helper first and set WSL_HELPER_BIN");
    }
    // Generate app permissions inside the Linux build directory so auto-generated files never pollute the source tree.
    let permission =
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("gateway.toml");
    std::fs::write(
        &permission,
        r#"
[[permission]]
identifier = "allow-gateway"
commands.allow = [
    "list_distros", "connect_distro", "disconnect_distro", "connect_remote", "disconnect_remote", "helper_request",
    "download_remote", "cancel_download", "show_download",
    "pty_spawn", "pty_write", "pty_resize", "pty_ack", "pty_close",
    "plugin:__TAURI_CHANNEL__|fetch",
    "open_terminal", "show_in_explorer", "open_external_url",
    "create_preview_session", "revoke_preview_session",
    "create_usage_session", "revoke_usage_session",
    "write_clipboard_text", "paste_terminal_clipboard", "prepare_terminal_drop", "notify_terminal", "run_canvas_node"
]
"#,
    )
    .unwrap();
    let manifest = tauri_build::AppManifest::new()
        .permissions_path_pattern(permission.into_os_string().into_string().unwrap().leak());
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("failed to generate Tauri permission manifest")
}
