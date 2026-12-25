mod mcp_stdio;
mod providers;
mod schema;
mod store;

use providers::{execute_generator_node, list_available_providers};
use schema::layout_graph;
use serde_json::json;
use std::io::{self, BufReader, BufWriter};
use std::process::ExitCode;
use store::{canvas_file, load_canvas, mutate_canvas, resolve_project_root};

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            return args.get(i + 1).cloned();
        }
        if let Some(val) = args[i].strip_prefix(&format!("{flag}=")) {
            return Some(val.to_owned());
        }
        i += 1;
    }
    None
}

fn run_cli(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        None | Some("serve") => {
            let stdin = BufReader::new(io::stdin().lock());
            let stdout = BufWriter::new(io::stdout().lock());
            mcp_stdio::serve_stdio(stdin, stdout).map_err(|e| format!("MCP I/O error: {e}"))
        }
        Some("--self-check") => Ok(()),
        Some("providers") => {
            println!("{}", json!({ "providers": list_available_providers() }));
            Ok(())
        }
        Some("inspect") => {
            let project = flag_value(&args[1..], "--project");
            let root = resolve_project_root(project.as_deref())?;
            let doc = load_canvas(&root)?;
            println!(
                "{}",
                json!({
                    "project_root": root.display().to_string(),
                    "canvas_path": canvas_file(&root).display().to_string(),
                    "graph": doc
                })
            );
            Ok(())
        }
        Some("layout") => {
            let project = flag_value(&args[1..], "--project")
                .ok_or("missing argument: --project <dir>")?;
            let root = resolve_project_root(Some(&project))?;
            let (doc, count) = mutate_canvas(&root, |d| {
                layout_graph(d);
                Ok(d.nodes.len())
            })?;
            println!("{}", json!({ "revision": doc.revision, "nodes": count }));
            Ok(())
        }
        Some("run-node") => {
            let project = flag_value(&args[1..], "--project")
                .ok_or("missing argument: --project <dir>")?;
            let node = flag_value(&args[1..], "--node").ok_or("missing argument: --node <id>")?;
            let root = resolve_project_root(Some(&project))?;
            let res = execute_generator_node(&root, &node)?;
            println!("{res}");
            Ok(())
        }
        Some(other) => Err(format!(
            "unknown subcommand: {other}. Usage: lightty-canvas-mcp [serve | run-node --project <dir> --node <id> | layout --project <dir> | inspect [--project <dir>] | providers]"
        )),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run_cli(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{}", json!({ "error": msg }));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcp_stdio::{call_tool, handle_message, serve_stdio};
    use providers::extract_paths_from_tool_result;
    use schema::resolve_upstream_inputs;
    use std::ffi::OsString;
    use std::fs;
    use std::io::Cursor;
    use std::sync::Mutex;

    /// Serialize tests that touch process environment variables to avoid concurrent set_var/var races in Rust 2024.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvGuard {
        saved: Vec<(&'static str, Option<OsString>)>,
    }

    impl EnvGuard {
        fn set(pairs: &[(&'static str, Option<&std::ffi::OsStr>)]) -> Self {
            let mut saved = Vec::with_capacity(pairs.len());
            for &(k, v) in pairs {
                saved.push((k, std::env::var_os(k)));
                unsafe {
                    match v {
                        Some(val) => std::env::set_var(k, val),
                        None => std::env::remove_var(k),
                    }
                }
            }
            Self { saved }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (k, orig) in self.saved.drain(..).rev() {
                unsafe {
                    match orig {
                        Some(val) => std::env::set_var(k, val),
                        None => std::env::remove_var(k),
                    }
                }
            }
        }
    }

    #[test]
    fn crud_connect_layout_and_upstream_resolution() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().display().to_string();

        let p = call_tool(
            "canvas_upsert_node",
            &json!({
                "node_type": "prompt",
                "node_id": "p1",
                "title": "Main Prompt",
                "data": { "text": "Cyberpunk rainy night cafe" },
                "project_root": root
            }),
        )
        .unwrap();
        assert_eq!(p["created"], true);

        let ref_path = tmp.path().join("ref.png").display().to_string();
        call_tool(
            "canvas_upsert_node",
            &json!({
                "node_type": "image",
                "node_id": "ref1",
                "title": "Reference Image",
                "data": { "path": ref_path },
                "project_root": root
            }),
        )
        .unwrap();

        call_tool(
            "canvas_upsert_node",
            &json!({
                "node_type": "generator",
                "node_id": "g1",
                "title": "Image Generator",
                "data": { "media_kind": "image", "provider": "mcp:demo-image", "model": "gpt-image-2" },
                "project_root": root
            }),
        )
        .unwrap();

        let e1 = call_tool(
            "canvas_connect",
            &json!({ "source_id": "p1", "target_id": "g1", "project_root": root }),
        )
        .unwrap();
        assert_eq!(e1["edge"]["source_handle"], "text");
        assert_eq!(e1["edge"]["target_handle"], "prompt");

        let e2 = call_tool(
            "canvas_connect",
            &json!({ "source_id": "ref1", "target_id": "g1", "project_root": root }),
        )
        .unwrap();
        assert_eq!(e2["edge"]["target_handle"], "ref_image");

        // Duplicate connections are deduplicated automatically
        let e1_dup = call_tool(
            "canvas_connect",
            &json!({ "source_id": "p1", "target_id": "g1", "project_root": root }),
        )
        .unwrap();
        assert_eq!(e1_dup["edge"]["id"], e1["edge"]["id"]);

        let doc = load_canvas(tmp.path()).unwrap();
        assert_eq!(doc.nodes.len(), 3);
        assert_eq!(doc.edges.len(), 2);

        let up = resolve_upstream_inputs(&doc, "g1").unwrap();
        assert_eq!(up.prompt, "Cyberpunk rainy night cafe");
        assert_eq!(up.image_paths, vec![ref_path]);

        call_tool("canvas_layout", &json!({ "project_root": root })).unwrap();
        let laid = load_canvas(tmp.path()).unwrap();
        let pos = |id: &str| laid.nodes.iter().find(|n| n.id == id).unwrap().position.x;
        assert!(pos("g1") > pos("p1"));
        assert!(pos("g1") > pos("ref1"));

        let disc = call_tool(
            "canvas_disconnect",
            &json!({ "source_id": "ref1", "target_id": "g1", "project_root": root }),
        )
        .unwrap();
        assert_eq!(disc["removed"], 1);

        let del = call_tool(
            "canvas_delete_node",
            &json!({ "node_id": "ref1", "project_root": root }),
        )
        .unwrap();
        assert_eq!(del["deleted"], true);
        assert_eq!(load_canvas(tmp.path()).unwrap().nodes.len(), 2);
    }

    #[test]
    fn extract_paths_handles_json_and_plain_text() {
        let j = json!({ "content": [{ "type": "text", "text": "{\"saved_paths\": [\"/tmp/a.png\", \"/workspace/b.webp\"]}" }] });
        assert_eq!(
            extract_paths_from_tool_result(&j),
            vec!["/tmp/a.png", "/workspace/b.webp"]
        );
        let t = json!({ "content": [{ "type": "text", "text": "Saved to /workspace/proj/.lightty/assets/out.png done" }] });
        assert_eq!(
            extract_paths_from_tool_result(&t),
            vec!["/workspace/proj/.lightty/assets/out.png"]
        );
        let spaced = json!({ "content": [{ "type": "text", "text": "Image generated:\nImage 1: /mnt/e/My Project/.lightty/assets/cat 1.png" }] });
        assert_eq!(
            extract_paths_from_tool_result(&spaced),
            vec!["/mnt/e/My Project/.lightty/assets/cat 1.png"]
        );
    }

    #[test]
    fn resolve_project_root_uses_own_herdr_pane_and_git_root() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("own-proj");
        let sub = proj.join("src");
        fs::create_dir_all(proj.join(".git")).unwrap();
        fs::create_dir_all(&sub).unwrap();
        let other = tmp.path().join("focused-other");
        fs::create_dir_all(&other).unwrap();
        let sock_path = tmp.path().join("herdr.sock");

        let listener = UnixListener::bind(&sock_path).unwrap();
        let sub_str = sub.display().to_string();
        let other_str = other.display().to_string();
        let srv = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let _ = reader.read_line(&mut req);
                // Focus is on pane-1 (another project); caller is pane-2 inside repo subdirectory src/
                let resp = json!({
                    "id": "canvas-snap",
                    "result": {
                        "snapshot": {
                            "focused_pane_id": "pane-1",
                            "panes": [
                                { "pane_id": "pane-1", "focused": true, "cwd": other_str },
                                { "pane_id": "pane-2", "focused": false, "foreground_cwd": sub_str }
                            ]
                        }
                    }
                });
                let _ = writeln!(stream, "{resp}");
                let _ = stream.flush();
            }
        });

        let _env_lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = EnvGuard::set(&[
            ("HERDR_SOCKET_PATH", Some(sock_path.as_os_str())),
            ("HERDR_PANE_ID", Some(std::ffi::OsStr::new("pane-2"))),
            ("LIGHTTY_CANVAS_PROJECT_ROOT", None),
            ("LIGHTTY_CANVAS_DISABLE_HERDR", None),
        ]);
        let resolved = resolve_project_root(None).unwrap();
        let _ = srv.join();
        assert_eq!(resolved, proj);
    }

    #[test]
    fn project_root_for_stops_at_home_and_falls_back_to_start() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let plain = home.join("plain/deeper");
        fs::create_dir_all(home.join(".git")).unwrap();
        fs::create_dir_all(&plain).unwrap();
        let _env_lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = EnvGuard::set(&[("HOME", Some(home.as_os_str()))]);
        // When $HOME is a dotfiles repo, ordinary subdirectories under it must not roll up to $HOME
        assert_eq!(store::project_root_for(&plain), plain);
        // Launching directly in $HOME still resolves to $HOME itself
        assert_eq!(store::project_root_for(&home), home);
    }

    #[test]
    fn mutate_refuses_to_overwrite_corrupt_canvas() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().display().to_string();
        let canvas = canvas_file(tmp.path());
        fs::create_dir_all(canvas.parent().unwrap()).unwrap();
        let corrupt = "{ \"nodes\": [ { \"id\": \"keep-me\", ";
        fs::write(&canvas, corrupt).unwrap();

        let err = call_tool(
            "canvas_upsert_node",
            &json!({ "node_type": "prompt", "data": { "text": "x" }, "project_root": root }),
        )
        .unwrap_err();
        assert!(err.contains("refused to write"), "unexpected error: {err}");
        assert_eq!(fs::read_to_string(&canvas).unwrap(), corrupt);
        assert!(load_canvas(tmp.path()).is_err());

        // Empty file (between frontend create_entry and initial write) is still treated as an empty canvas
        fs::write(&canvas, "").unwrap();
        call_tool(
            "canvas_upsert_node",
            &json!({ "node_type": "prompt", "data": { "text": "x" }, "project_root": root }),
        )
        .unwrap();
        assert_eq!(load_canvas(tmp.path()).unwrap().nodes.len(), 1);
    }

    #[test]
    fn mcp_stdio_handshake_list_and_call_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().display().to_string();
        let input = format!(
            "{}\n{}\n{}\n{}\n",
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"canvas_upsert_node","arguments":{"node_type":"prompt","node_id":"p1","data":{"text":"hello"},"project_root":root}}})
        );
        let mut out = Vec::new();
        serve_stdio(Cursor::new(input.as_bytes()), &mut out).unwrap();
        let lines: Vec<serde_json::Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        // notifications/initialized must not produce a response, leaving 3 responses total
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "lightty-canvas");
        assert_eq!(lines[1]["id"], 2);
        assert!(lines[1]["result"]["tools"].as_array().unwrap().len() >= 8);
        assert_eq!(lines[2]["id"], 3);
        assert_eq!(lines[2]["result"]["isError"], false);
        assert_eq!(lines[2]["result"]["structuredContent"]["created"], true);
        assert!(handle_message(&json!({"jsonrpc":"2.0","method":"notifications/cancelled"})).is_none());
    }

    #[test]
    fn execute_generator_bridges_mock_stdio_mcp_server() {
        let tmp = tempfile::tempdir().unwrap();
        let mock_script = tmp.path().join("mock-mcp.sh");
        // Pure POSIX sh mock stdio MCP server (zero Python dependency)
        fs::write(
            &mock_script,
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"mock-img","version":"0.1.0"}}}'
      ;;
    *'"method":"tools/call"'*)
      out=$(printf '%s' "$line" | sed -n 's/.*"output_path":"\([^"]*\)".*/\1/p')
      mkdir -p "$(dirname "$out")"
      printf '\211PNG\r\n\032\nMOCK' > "$out"
      printf '{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"saved %s"}],"isError":false}}\n' "$out"
      ;;
  esac
done
"#,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&mock_script, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let providers_cfg = tmp.path().join("providers.json");
        fs::write(
            &providers_cfg,
            serde_json::to_string(&json!({
                "mcp_servers": {
                    "mock-img": {
                        "command": mock_script.display().to_string(),
                        "args": []
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let _env_lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = EnvGuard::set(&[(
            "LIGHTTY_CANVAS_PROVIDERS_CONFIG",
            Some(providers_cfg.as_os_str()),
        )]);

        let proj = tmp.path().join("project");
        fs::create_dir_all(&proj).unwrap();
        let root = proj.display().to_string();

        call_tool(
            "canvas_upsert_node",
            &json!({ "node_type": "prompt", "node_id": "p1", "data": { "text": "Draw a small kitten" }, "project_root": root }),
        )
        .unwrap();
        call_tool(
            "canvas_upsert_node",
            &json!({ "node_type": "generator", "node_id": "g1", "data": { "media_kind": "image", "provider": "mcp:mock-img" }, "project_root": root }),
        )
        .unwrap();
        call_tool(
            "canvas_connect",
            &json!({ "source_id": "p1", "target_id": "g1", "project_root": root }),
        )
        .unwrap();

        let res = execute_generator_node(&proj, "g1").unwrap();
        assert_eq!(res["status"], "done");
        let out_path = res["output_paths"][0].as_str().unwrap();
        assert!(std::path::Path::new(out_path).is_file());
        assert!(out_path.starts_with(&proj.join(".lightty/assets").display().to_string()));

        let doc = load_canvas(&proj).unwrap();
        assert_eq!(doc.nodes.len(), 3);
        assert!(doc.nodes.iter().any(|n| n.node_type == "image"
            && n.data.get("path").and_then(|v| v.as_str()) == Some(out_path)));
    }

    #[test]
    fn execute_generator_times_out_hung_mcp_provider_and_marks_error() {
        let tmp = tempfile::tempdir().unwrap();
        let hung_script = tmp.path().join("hung-mcp.sh");
        fs::write(
            &hung_script,
            "#!/bin/sh\nsleep 30\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hung_script, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let providers_cfg = tmp.path().join("providers.json");
        fs::write(
            &providers_cfg,
            serde_json::to_string(&json!({
                "mcp_servers": {
                    "hung-img": {
                        "command": hung_script.display().to_string(),
                        "args": []
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let _env_lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let timeout_val = OsString::from("1");
        let _guard = EnvGuard::set(&[
            (
                "LIGHTTY_CANVAS_PROVIDERS_CONFIG",
                Some(providers_cfg.as_os_str()),
            ),
            ("LIGHTTY_CANVAS_MCP_TIMEOUT_SECS", Some(&timeout_val)),
        ]);

        let proj = tmp.path().join("project");
        fs::create_dir_all(&proj).unwrap();
        let root = proj.display().to_string();
        call_tool(
            "canvas_upsert_node",
            &json!({ "node_type": "prompt", "node_id": "p1", "data": { "text": "test timeout" }, "project_root": root }),
        )
        .unwrap();
        call_tool(
            "canvas_upsert_node",
            &json!({ "node_type": "generator", "node_id": "g1", "data": { "media_kind": "image", "provider": "mcp:hung-img" }, "project_root": root }),
        )
        .unwrap();
        call_tool(
            "canvas_connect",
            &json!({ "source_id": "p1", "target_id": "g1", "project_root": root }),
        )
        .unwrap();

        let err = execute_generator_node(&proj, "g1").unwrap_err();
        assert!(err.contains("timed out"), "unexpected error: {err}");
        let doc = load_canvas(&proj).unwrap();
        let g = doc.nodes.iter().find(|n| n.id == "g1").unwrap();
        assert_eq!(g.status, "error");
        assert!(g.error.as_deref().unwrap_or("").contains("timed out"));
    }

    #[test]
    fn provider_resolution_has_no_hardcoded_personal_server_and_reads_configs_with_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let missing_providers = tmp.path().join("missing-providers.json");
        let missing_local = tmp.path().join("missing-config.json");
        let _env_lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

        // 1. Clean environment without configs lists zero providers and no hardcoded default
        {
            let _guard = EnvGuard::set(&[
                (
                    "LIGHTTY_CANVAS_PROVIDERS_CONFIG",
                    Some(missing_providers.as_os_str()),
                ),
                ("LIGHTTY_CONFIG_PATH", Some(missing_local.as_os_str())),
                ("LIGHTTY_CANVAS_DEFAULT_PROVIDER", None),
            ]);
            let listed = providers::list_available_providers();
            assert!(
                listed.iter().all(|p| p["kind"] != "mcp"),
                "expected no hardcoded MCP providers in clean environment, got: {listed:?}"
            );
            assert_eq!(providers::resolve_default_provider(), "");
        }

        // 2. canvas-providers.json supplies default_provider, custom MCP server, and env_files
        let providers_cfg = tmp.path().join("canvas-providers.json");
        let env_file = tmp.path().join("secret.env");
        fs::write(&env_file, "CUSTOM_IMG_KEY=secret-from-env-file\n").unwrap();
        let mock_script = tmp.path().join("check-env-mcp.sh");
        fs::write(
            &mock_script,
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"custom-img","version":"0.1.0"}}}'
      ;;
    *'"method":"tools/call"'*)
      out=$(printf '%s' "$line" | sed -n 's/.*"output_path":"\([^"]*\)".*/\1/p')
      mkdir -p "$(dirname "$out")"
      printf '%s' "$CUSTOM_IMG_KEY" > "$out"
      printf '{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"saved %s"}],"isError":false}}\n' "$out"
      ;;
  esac
done
"#,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&mock_script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(
            &providers_cfg,
            serde_json::to_string(&json!({
                "default_provider": "mcp:custom-img",
                "env_files": [env_file.display().to_string()],
                "mcp_servers": {
                    "custom-img": {
                        "command": mock_script.display().to_string(),
                        "args": [],
                        "media_kinds": ["image"],
                        "default_model": "img-v1"
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        {
            let _guard = EnvGuard::set(&[
                (
                    "LIGHTTY_CANVAS_PROVIDERS_CONFIG",
                    Some(providers_cfg.as_os_str()),
                ),
                ("LIGHTTY_CONFIG_PATH", Some(missing_local.as_os_str())),
                ("LIGHTTY_CANVAS_DEFAULT_PROVIDER", None),
                ("CUSTOM_IMG_KEY", None),
            ]);
            assert_eq!(providers::resolve_default_provider(), "mcp:custom-img");
            let listed = providers::list_available_providers();
            let custom = listed
                .iter()
                .find(|p| p["id"] == "mcp:custom-img")
                .expect("expected configured mcp:custom-img in provider list");
            assert_eq!(custom["available"], true);

            // Empty provider on node falls back to resolved default and inherits env_files
            let proj = tmp.path().join("proj");
            fs::create_dir_all(&proj).unwrap();
            let root = proj.display().to_string();
            call_tool(
                "canvas_upsert_node",
                &json!({ "node_type": "generator", "node_id": "g1", "data": { "media_kind": "image", "provider": "", "prompt": "sunrise" }, "project_root": root }),
            )
            .unwrap();
            let res = execute_generator_node(&proj, "g1").unwrap();
            let out_path = res["output_paths"][0].as_str().unwrap();
            assert_eq!(fs::read_to_string(out_path).unwrap(), "secret-from-env-file");
        }

        // 3. config.json overrides canvas-providers.json; env var overrides both
        let local_cfg = tmp.path().join("config.json");
        fs::write(&local_cfg, r#"{"canvasDefaultProvider":"mcp:from-local"}"#).unwrap();
        {
            let _guard = EnvGuard::set(&[
                (
                    "LIGHTTY_CANVAS_PROVIDERS_CONFIG",
                    Some(providers_cfg.as_os_str()),
                ),
                ("LIGHTTY_CONFIG_PATH", Some(local_cfg.as_os_str())),
                ("LIGHTTY_CANVAS_DEFAULT_PROVIDER", None),
            ]);
            assert_eq!(providers::resolve_default_provider(), "mcp:from-local");
        }
        {
            let env_val = OsString::from("api:from-env");
            let _guard = EnvGuard::set(&[
                (
                    "LIGHTTY_CANVAS_PROVIDERS_CONFIG",
                    Some(providers_cfg.as_os_str()),
                ),
                ("LIGHTTY_CONFIG_PATH", Some(local_cfg.as_os_str())),
                ("LIGHTTY_CANVAS_DEFAULT_PROVIDER", Some(&env_val)),
            ]);
            assert_eq!(providers::resolve_default_provider(), "api:from-env");
        }
    }
}
