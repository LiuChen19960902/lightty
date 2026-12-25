//! Pluggable image/video generation provider runner (pure Rust stdio MCP client + external API key adapter).

use crate::schema::{
    CanvasEdge, CanvasNode, Position, auto_position, default_data_for_type, new_id, now_iso,
    resolve_upstream_inputs,
};
use crate::store::{assets_dir, load_canvas, mutate_canvas};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_MCP_TIMEOUT_SECS: u64 = 300;
const MCP_INIT_TIMEOUT_SECS: u64 = 30;
const MCP_EXIT_GRACE_SECS: u64 = 3;

fn local_config_path() -> PathBuf {
    if let Ok(override_path) = env::var("LIGHTTY_CONFIG_PATH") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    home_dir().join(".config/lightty/config.json")
}

/// Resolves the default generation provider for a specific media kind (`image` or `video`).
pub fn resolve_default_provider_for_kind(media_kind: &str) -> String {
    if media_kind == "video" {
        if let Ok(v) = env::var("LIGHTTY_CANVAS_DEFAULT_VIDEO_PROVIDER") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
        let local_cfg = load_json_safe(&local_config_path());
        if let Some(v) = local_cfg
            .get("canvasDefaultVideoProvider")
            .or_else(|| local_cfg.get("canvas_default_video_provider"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return v.to_owned();
        }
        let providers_cfg = load_json_safe(&providers_config_path());
        if let Some(v) = providers_cfg
            .get("default_video_provider")
            .or_else(|| providers_cfg.get("defaultVideoProvider"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return v.to_owned();
        }
        if let Some(api_providers) = providers_cfg
            .get("api_providers")
            .and_then(Value::as_object)
        {
            let mut names: Vec<&String> = api_providers.keys().collect();
            names.sort();
            for name in names {
                let supports_video = api_providers
                    .get(name)
                    .and_then(|s| s.get("media_kinds"))
                    .and_then(Value::as_array)
                    .is_some_and(|kinds| kinds.iter().any(|k| k.as_str() == Some("video")));
                if supports_video {
                    return format!("api:{name}");
                }
            }
        }
    }
    resolve_default_provider()
}

/// Resolves the default generation provider in priority order:
/// `LIGHTTY_CANVAS_DEFAULT_PROVIDER` > `~/.config/lightty/config.json` (`canvasDefaultProvider`)
/// > `canvas-providers.json` (`default_provider`) > first configured provider > `""`.
pub fn resolve_default_provider() -> String {
    if let Ok(v) = env::var("LIGHTTY_CANVAS_DEFAULT_PROVIDER") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    let local_cfg = load_json_safe(&local_config_path());
    if let Some(v) = local_cfg
        .get("canvasDefaultProvider")
        .or_else(|| local_cfg.get("canvas_default_provider"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return v.to_owned();
    }
    let providers_cfg = load_json_safe(&providers_config_path());
    if let Some(v) = providers_cfg
        .get("default_provider")
        .or_else(|| providers_cfg.get("defaultProvider"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return v.to_owned();
    }
    if let Some(servers) = providers_cfg
        .get("mcp_servers")
        .or_else(|| providers_cfg.get("mcpServers"))
        .and_then(Value::as_object)
    {
        let mut names: Vec<&String> = servers.keys().collect();
        names.sort();
        if let Some(first) = names.first() {
            return format!("mcp:{first}");
        }
    }
    if let Some(api_providers) = providers_cfg
        .get("api_providers")
        .and_then(Value::as_object)
    {
        let mut names: Vec<&String> = api_providers.keys().collect();
        names.sort();
        if let Some(first) = names.first() {
            return format!("api:{first}");
        }
    }
    String::new()
}

#[derive(Debug, Clone)]
pub struct McpServerSpec {
    pub command: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub source: String,
}

fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/root"))
}

fn providers_config_path() -> PathBuf {
    if let Ok(override_path) = env::var("LIGHTTY_CANVAS_PROVIDERS_CONFIG") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    home_dir().join(".config/lightty/canvas-providers.json")
}

fn load_json_safe(path: &Path) -> Value {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or(Value::Null)
}

/// When launched from a non-interactive shell (such as `wsl.exe --exec /bin/sh`), parse static
/// `export KEY=VALUE` assignments as plain read-only text (without executing shell scripts) to
/// backfill missing secret env vars for child MCP servers and API providers.
fn load_fallback_env() -> HashMap<String, String> {
    let home = home_dir();
    let mut files = vec![
        home.join(".bashrc"),
        home.join(".profile"),
        home.join(".bash_profile"),
        home.join(".zshrc"),
        home.join(".config/lightty/canvas.env"),
    ];
    let providers_cfg = load_json_safe(&providers_config_path());
    if let Some(extra) = providers_cfg.get("env_file").and_then(Value::as_str)
        && !extra.trim().is_empty()
    {
        files.push(PathBuf::from(extra.trim()));
    }
    if let Some(arr) = providers_cfg.get("env_files").and_then(Value::as_array) {
        for item in arr {
            if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                files.push(PathBuf::from(s));
            }
        }
    }
    let mut vars = HashMap::new();
    for path in files {
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let is_env_file = path.extension().and_then(|e| e.to_str()) == Some("env");
        for raw in content.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let assign = if let Some(rest) = line.strip_prefix("export ") {
                rest.trim()
            } else if is_env_file {
                line
            } else {
                continue;
            };
            let Some((raw_k, raw_v)) = assign.split_once('=') else {
                continue;
            };
            let key = raw_k.trim();
            if key.is_empty()
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                continue;
            }
            let mut val = raw_v.trim();
            // Strip trailing comments only when unquoted
            if !(val.starts_with('\'') || val.starts_with('"')) {
                if let Some((before, _)) = val.split_once(" #") {
                    val = before.trim();
                }
            }
            if val.len() >= 2
                && ((val.starts_with('"') && val.ends_with('"'))
                    || (val.starts_with('\'') && val.ends_with('\'')))
            {
                val = &val[1..val.len() - 1];
            }
            // Skip lines containing dynamic variable expansions or command substitutions (e.g. PATH="$HOME/bin:$PATH")
            if val.is_empty() || val.contains('$') || val.contains('`') {
                continue;
            }
            vars.insert(key.to_owned(), val.to_owned());
        }
    }
    vars
}

fn env_or_fallback(name: &str, fallback: &HashMap<String, String>) -> Option<String> {
    env::var(name)
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| fallback.get(name).cloned().filter(|s| !s.is_empty()))
}

/// Discover the target stdio MCP server in priority order from Lightty config or standard MCP configs.
pub fn discover_mcp_server(name: &str) -> Option<McpServerSpec> {
    let home = home_dir();
    let candidates = [
        (providers_config_path(), "mcp_servers"),
        (home.join(".gemini/config/mcp_config.json"), "mcpServers"),
        (
            home.join(".gemini/antigravity/mcp_config.json"),
            "mcpServers",
        ),
        (home.join(".claude.json"), "mcpServers"),
    ];

    for (cfg_path, key) in candidates {
        let data = load_json_safe(&cfg_path);
        let servers = data
            .get(key)
            .or_else(|| data.get("mcpServers"))
            .or_else(|| data.get("mcp_servers"))
            .and_then(Value::as_object);
        let Some(servers) = servers else {
            continue;
        };
        let Some(entry) = servers.get(name).and_then(Value::as_object) else {
            continue;
        };
        let Some(cmd) = entry
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let args = entry
            .get("args")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .or_else(|| (!v.is_null()).then(|| v.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut env_map = HashMap::new();
        if let Some(raw_env) = entry.get("env").and_then(Value::as_object) {
            for (k, v) in raw_env {
                if let Some(s) = v.as_str() {
                    env_map.insert(k.clone(), s.to_owned());
                } else if !v.is_null() {
                    env_map.insert(k.clone(), v.to_string());
                }
            }
        }
        return Some(McpServerSpec {
            command: cmd.to_owned(),
            args,
            env: env_map,
            source: cfg_path.display().to_string(),
        });
    }

    None
}

/// List generation providers available in the current environment (never returns plaintext API keys).
pub fn list_available_providers() -> Vec<Value> {
    let mut items = Vec::new();
    let mut seen_ids = HashSet::new();

    let cfg_path = providers_config_path();
    let cfg = load_json_safe(&cfg_path);
    if let Some(servers) = cfg
        .get("mcp_servers")
        .or_else(|| cfg.get("mcpServers"))
        .and_then(Value::as_object)
    {
        let mut names: Vec<&String> = servers.keys().collect();
        names.sort();
        for name in names {
            let id = format!("mcp:{name}");
            seen_ids.insert(id.clone());
            let spec = servers.get(name).and_then(Value::as_object);
            let media_kinds = spec
                .and_then(|s| s.get("media_kinds"))
                .cloned()
                .unwrap_or_else(|| json!(["image", "video"]));
            let mut row = json!({
                "id": id,
                "kind": "mcp",
                "media_kinds": media_kinds,
                "available": true,
                "source": cfg_path.display().to_string()
            });
            if let Some(default_model) = spec
                .and_then(|s| s.get("default_model"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                row["default_model"] = Value::String(default_model.to_owned());
            }
            items.push(row);
        }
    }

    let default_provider = resolve_default_provider();
    if let Some(server_name) = default_provider.strip_prefix("mcp:") {
        let server_name = server_name.split(':').next().unwrap_or("").trim();
        let id = format!("mcp:{server_name}");
        if !server_name.is_empty() && !seen_ids.contains(&id) {
            let discovered = discover_mcp_server(server_name);
            items.push(json!({
                "id": id,
                "kind": "mcp",
                "media_kinds": ["image", "video"],
                "available": discovered.is_some(),
                "source": discovered.map(|s| s.source)
            }));
        }
    }

    if let Some(api_providers) = cfg.get("api_providers").and_then(Value::as_object) {
        let mut names: Vec<&String> = api_providers.keys().collect();
        names.sort();
        for name in names {
            let Some(spec) = api_providers.get(name).and_then(Value::as_object) else {
                continue;
            };
            let has_key = spec
                .get("api_key")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
                || spec
                    .get("api_key_env")
                    .and_then(Value::as_str)
                    .is_some_and(|k| env::var(k).is_ok_and(|v| !v.is_empty()));
            items.push(json!({
                "id": format!("api:{name}"),
                "kind": "api",
                "media_kinds": spec.get("media_kinds").cloned().unwrap_or_else(|| json!(["image"])),
                "available": has_key,
                "base_url": spec.get("base_url").cloned().unwrap_or(Value::Null),
                "default_model": spec.get("default_model").cloned().unwrap_or(Value::Null)
            }));
        }
    }

    let has_openai_env = env::var("FINECAT_API_KEY").is_ok_and(|v| !v.is_empty())
        || env::var("LIGHTTY_IMAGE_API_KEY").is_ok_and(|v| !v.is_empty())
        || env::var("OPENAI_API_KEY").is_ok_and(|v| !v.is_empty());
    items.push(json!({
        "id": "api:finecat-image",
        "kind": "api",
        "media_kinds": ["image"],
        "available": has_openai_env,
        "base_url": env::var("FINECAT_API_BASE")
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| env::var("LIGHTTY_IMAGE_API_BASE").ok().filter(|s| !s.is_empty()))
            .or_else(|| env::var("OPENAI_API_BASE").ok().filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "https://api.finecat.life".into()),
        "default_model": env::var("LIGHTTY_IMAGE_MODEL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "gpt-image-2".into())
    }));

    items
}

fn has_media_ext(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [
        ".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".avif", ".mp4", ".webm", ".mov", ".mkv",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

fn scan_media_paths_in_str(text: &str, out: &mut Vec<String>) {
    // Prefer line-based extraction first (e.g. `Image 1: /path/with spaces/a.png` or whole-line paths) to support paths with spaces
    for raw_line in text.lines() {
        let line = raw_line.trim().trim_matches(|c| matches!(c, '"' | '\''));
        if let Some(slash_idx) = line.find('/') {
            let candidate = line[slash_idx..]
                .trim_end_matches(|c: char| matches!(c, '"' | '\'' | ',' | ')' | ']' | '}'))
                .trim();
            if candidate.len() > 5
                && has_media_ext(candidate)
                && !candidate.contains('\n')
                && !out.iter().any(|p| p == candidate)
            {
                out.push(candidate.to_owned());
            }
        }
    }

    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' {
            let mut end = i + 1;
            while end < bytes.len() {
                let b = bytes[end];
                if b.is_ascii_whitespace()
                    || matches!(
                        b,
                        b'"' | b'\'' | b'<' | b'>' | b'|' | b',' | b')' | b']' | b'}'
                    )
                {
                    break;
                }
                end += 1;
            }
            let cand = &text[i..end];
            if cand.len() > 5 && has_media_ext(cand) && !out.iter().any(|p| p == cand) {
                out.push(cand.to_owned());
            }
            i = end;
        } else {
            i += 1;
        }
    }
}

fn collect_paths_from_value(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    collect_paths_from_value(&parsed, out);
                    return;
                }
            }
            scan_media_paths_in_str(s, out);
        }
        Value::Array(arr) => {
            for item in arr {
                collect_paths_from_value(item, out);
            }
        }
        Value::Object(map) => {
            for key in [
                "path",
                "paths",
                "output_path",
                "output_paths",
                "file_path",
                "files",
                "saved_paths",
            ] {
                if let Some(v) = map.get(key) {
                    collect_paths_from_value(v, out);
                }
            }
            for v in map.values() {
                collect_paths_from_value(v, out);
            }
        }
        _ => {}
    }
}

/// Robustly extract local output file paths from an MCP tools/call JSON result.
pub fn extract_paths_from_tool_result(result: &Value) -> Vec<String> {
    let mut found = Vec::new();
    if let Some(structured) = result.get("structuredContent") {
        collect_paths_from_value(structured, &mut found);
    }
    if let Some(content) = result.get("content").and_then(Value::as_array) {
        for item in content {
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                collect_paths_from_value(&Value::String(text.to_owned()), &mut found);
            }
        }
    } else {
        collect_paths_from_value(result, &mut found);
    }
    found
}

fn send_jsonrpc_line(writer: &mut impl Write, msg: &Value) -> Result<(), String> {
    let mut raw = serde_json::to_vec(msg).map_err(|e| format!("failed to serialize JSON-RPC message: {e}"))?;
    raw.push(b'\n');
    writer
        .write_all(&raw)
        .and_then(|_| writer.flush())
        .map_err(|e| format!("failed to write to child MCP stdin: {e}"))
}

fn mcp_timeout_duration() -> Duration {
    let secs = env::var("LIGHTTY_CANVAS_MCP_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_MCP_TIMEOUT_SECS);
    Duration::from_secs(secs)
}

fn read_jsonrpc_response(
    rx: &Receiver<Result<String, String>>,
    expected_id: u64,
    deadline: Instant,
    stage: &str,
) -> Result<Value, String> {
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(format!("child MCP server timed out during {stage}"));
        };
        match rx.recv_timeout(remaining) {
            Ok(Ok(line)) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                    // Ignore non-JSON log lines printed by the child process
                    continue;
                };
                if msg.get("id").and_then(Value::as_u64) == Some(expected_id) {
                    if let Some(err) = msg.get("error") {
                        return Err(format!("child MCP returned error: {err}"));
                    }
                    return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
                }
            }
            Ok(Err(io_err)) => return Err(format!("failed to read child MCP stdout: {io_err}")),
            Err(RecvTimeoutError::Timeout) => {
                return Err(format!("child MCP server timed out during {stage}"));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err("child MCP server closed stdout prematurely".into());
            }
        }
    }
}

fn kill_child_tree(child: &mut Child) {
    if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn wait_child_bounded(child: &mut Child, grace: Duration) {
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_child_tree(child);
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                kill_child_tree(child);
                return;
            }
        }
    }
}

fn sanitize_node_slug(node_id: &str) -> String {
    let slug: String = node_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "gen".into()
    } else {
        trimmed.to_owned()
    }
}

fn run_mcp_provider(
    provider_id: &str,
    prompt: &str,
    image_paths: &[String],
    video_paths: &[String],
    gen_data: &Map<String, Value>,
    out_dir: &Path,
    node_id: &str,
) -> Result<Vec<String>, String> {
    let parts: Vec<&str> = provider_id.split(':').collect();
    let Some(server_name) = parts.get(1).copied().filter(|s| !s.is_empty()) else {
        return Err("missing MCP server name in provider (expected mcp:<server>)".into());
    };
    let explicit_tool = parts.get(2).copied().filter(|s| !s.is_empty());

    let Some(spec) = discover_mcp_server(server_name) else {
        return Err(format!(
            "MCP server '{server_name}' not found. Configure it in ~/.config/lightty/canvas-providers.json."
        ));
    };

    fs::create_dir_all(out_dir).map_err(|e| format!("failed to create assets directory: {e}"))?;

    let tool_name = explicit_tool.unwrap_or_else(|| {
        gen_data
            .get("tool_name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("generate_image")
    });

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let slug = sanitize_node_slug(node_id);
    let n = gen_data
        .get("n")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 4);
    let output_target = if n == 1 {
        out_dir
            .join(format!("{slug}-{ts}.png"))
            .display()
            .to_string()
    } else {
        out_dir.display().to_string()
    };

    let mut arguments = Map::new();
    arguments.insert("prompt".into(), Value::String(prompt.to_owned()));
    if matches!(tool_name, "generate_image" | "edit_image") {
        arguments.insert("output_path".into(), Value::String(output_target));
        if let Some(m) = gen_data
            .get("model")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            arguments.insert("model".into(), Value::String(m.to_owned()));
        }
        if let Some(s) = gen_data
            .get("size")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            arguments.insert("size".into(), Value::String(s.to_owned()));
        }
        if let Some(q) = gen_data
            .get("quality")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            arguments.insert("quality".into(), Value::String(q.to_owned()));
        }
        if n != 1 {
            arguments.insert("n".into(), json!(n));
        }
        if !image_paths.is_empty() {
            let val = if image_paths.len() == 1 {
                Value::String(image_paths[0].clone())
            } else {
                json!(image_paths)
            };
            arguments.insert("image_paths".into(), val);
            if let Some(f) = gen_data
                .get("input_fidelity")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                arguments.insert("input_fidelity".into(), Value::String(f.to_owned()));
            }
        }
    } else {
        arguments.insert(
            "output_path".into(),
            Value::String(out_dir.display().to_string()),
        );
        if !image_paths.is_empty() {
            arguments.insert("image_paths".into(), json!(image_paths));
        }
        if !video_paths.is_empty() {
            arguments.insert("video_paths".into(), json!(video_paths));
        }
        if let Some(extra) = gen_data.get("extra_args").and_then(Value::as_object) {
            for (k, v) in extra {
                arguments.insert(k.clone(), v.clone());
            }
        }
    }

    let before_files: HashSet<PathBuf> = fs::read_dir(out_dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file())
        .collect();

    let fallback_env = load_fallback_env();
    let mut cmd = Command::new(&spec.command);
    cmd.args(&spec.args);
    for (k, v) in &fallback_env {
        if env::var_os(k).is_none() {
            cmd.env(k, v);
        }
    }
    cmd.envs(&spec.env)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to start MCP server '{}' ({}): {e}", server_name, spec.command))?;

    let mut stdin = child.stdin.take().ok_or("failed to open child MCP stdin")?;
    let stdout = child.stdout.take().ok_or("failed to open child MCP stdout")?;
    let stderr = child.stderr.take();
    let (stderr_tx, stderr_rx) = mpsc::channel::<String>();
    let _stderr_handle = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut s) = stderr {
            let _ = std::io::Read::read_to_string(&mut s, &mut buf);
        }
        let _ = stderr_tx.send(buf);
    });
    let (stdout_tx, stdout_rx) = mpsc::channel::<Result<String, String>>();
    let _stdout_handle = std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    if stdout_tx.send(Ok(line.clone())).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = stdout_tx.send(Err(e.to_string()));
                    break;
                }
            }
        }
    });

    let total_timeout = mcp_timeout_duration();
    let overall_deadline = Instant::now() + total_timeout;
    let init_deadline = Instant::now()
        + Duration::from_secs(MCP_INIT_TIMEOUT_SECS).min(total_timeout);

    let call_result = (|| -> Result<Value, String> {
        send_jsonrpc_line(
            &mut stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "lightty-canvas-mcp", "version": env!("CARGO_PKG_VERSION") }
                }
            }),
        )?;
        let _init = read_jsonrpc_response(&stdout_rx, 1, init_deadline, "initialize")?;
        send_jsonrpc_line(
            &mut stdin,
            &json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized",
                "params": {}
            }),
        )?;
        send_jsonrpc_line(
            &mut stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": tool_name,
                    "arguments": Value::Object(arguments)
                }
            }),
        )?;
        read_jsonrpc_response(&stdout_rx, 2, overall_deadline, tool_name)
    })();

    drop(stdin);
    drop(stdout_rx);
    if call_result.is_err() {
        kill_child_tree(&mut child);
    } else {
        wait_child_bounded(&mut child, Duration::from_secs(MCP_EXIT_GRACE_SECS));
    }
    let stderr_text = stderr_rx
        .recv_timeout(Duration::from_millis(250))
        .unwrap_or_default();
    let stderr_hint = stderr_text
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("Traceback") && !l.starts_with("File "))
        .unwrap_or("")
        .to_owned();

    let result = match call_result {
        Ok(val) => val,
        Err(err) => {
            return Err(if stderr_hint.is_empty() {
                err
            } else {
                format!("{err} ({stderr_hint})")
            });
        }
    };

    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        let msg = result
            .get("content")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|c| c.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_else(|| result.to_string());
        let detail = if stderr_hint.is_empty() || msg.contains(&stderr_hint) {
            msg
        } else {
            format!("{msg}: {stderr_hint}")
        };
        return Err(format!(
            "MCP tool {server_name}:{tool_name} failed: {detail}"
        ));
    }

    let mut paths: Vec<String> = extract_paths_from_tool_result(&result)
        .into_iter()
        .filter(|p| Path::new(p).is_file())
        .collect();

    if paths.is_empty() {
        let mut added: Vec<PathBuf> = fs::read_dir(out_dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| p.is_file() && !before_files.contains(p))
            .collect();
        added.sort();
        paths = added
            .into_iter()
            .map(|p| p.display().to_string())
            .collect();
    }

    if paths.is_empty() {
        return Err(format!(
            "MCP tool {server_name}:{tool_name} did not return any usable output file path"
        ));
    }
    Ok(paths)
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if !clean.len().is_multiple_of(4) {
        return Err("invalid base64 length".into());
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for chunk in clean.chunks_exact(4) {
        let a = val(chunk[0]).ok_or("invalid base64 character")?;
        let b = val(chunk[1]).ok_or("invalid base64 character")?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2]).ok_or("invalid base64 character")?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3]).ok_or("invalid base64 character")?;
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn normalize_v1_base(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if let Some(rest) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        && !rest.contains('/')
    {
        return format!("{trimmed}/v1");
    }
    trimmed.to_owned()
}

fn guess_image_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => "image/png",
    }
}

fn curl_auth_stdin(api_key: &str) -> String {
    let escaped = api_key.replace('\\', "\\\\").replace('"', "\\\"");
    format!("header = \"Authorization: Bearer {escaped}\"\n")
}

fn save_image_api_response(
    stdout: &[u8],
    out_dir: &Path,
    node_id: &str,
) -> Result<Vec<String>, String> {
    let payload: Value = serde_json::from_slice(stdout)
        .map_err(|e| format!("failed to parse image generation API response: {e}"))?;
    if let Some(err) = payload.get("error") {
        return Err(format!("image generation API returned error: {err}"));
    }
    let items = payload
        .get("data")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("image generation API returned no image data")?;

    fs::create_dir_all(out_dir).map_err(|e| format!("failed to create assets directory: {e}"))?;
    let slug = sanitize_node_slug(node_id);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut saved = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let target = out_dir.join(format!("{slug}-{ts}-{}.png", idx + 1));
        if let Some(b64) = item.get("b64_json").and_then(Value::as_str) {
            let bytes = decode_base64(b64)?;
            fs::write(&target, bytes).map_err(|e| format!("failed to write generated image: {e}"))?;
            saved.push(target.display().to_string());
        } else if let Some(url) = item.get("url").and_then(Value::as_str) {
            let status = Command::new("curl")
                .args([
                    "-sS",
                    "-L",
                    "--max-time",
                    "120",
                    "-o",
                    &target.display().to_string(),
                    url,
                ])
                .status()
                .map_err(|e| format!("failed to download generated image: {e}"))?;
            if !status.success() {
                return Err("failed to download generated image".into());
            }
            saved.push(target.display().to_string());
        }
    }
    if saved.is_empty() {
        return Err("image generation API response contained neither b64_json nor url".into());
    }
    Ok(saved)
}

fn extract_video_task_id(val: &Value) -> Option<String> {
    val.get("id")
        .and_then(Value::as_str)
        .or_else(|| val.get("task_id").and_then(Value::as_str))
        .or_else(|| {
            val.get("data")
                .and_then(|d| d.get("task_id").or_else(|| d.get("id")))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn extract_video_url(val: &Value) -> Option<String> {
    val.get("url")
        .and_then(Value::as_str)
        .or_else(|| val.get("video_url").and_then(Value::as_str))
        .or_else(|| val.get("result").and_then(|r| r.get("url")).and_then(Value::as_str))
        .or_else(|| {
            val.get("content")
                .and_then(|c| c.get("video_url"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            val.get("data")
                .and_then(|d| d.get("url").or_else(|| d.get("video_url")))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn model_rejects_image_input(model: &str, api_spec: Option<&Map<String, Value>>) -> bool {
    if api_spec
        .and_then(|s| s.get("supports_image_input"))
        .and_then(Value::as_bool)
        == Some(false)
    {
        return true;
    }
    let lower = model.to_ascii_lowercase();
    lower.contains("-t2v") || lower.ends_with("_t2v") || lower.contains("text-to-video")
}

#[allow(clippy::too_many_arguments)]
fn run_video_api(
    v1_base: &str,
    api_key: &str,
    prompt: &str,
    image_paths: &[String],
    gen_data: &Map<String, Value>,
    api_spec: Option<&Map<String, Value>>,
    out_dir: &Path,
    node_id: &str,
) -> Result<Vec<String>, String> {
    let default_model = api_spec
        .and_then(|s| s.get("default_model"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("doubao-seedance-2-0-mini-260615");
    let raw_model = gen_data
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let model = match raw_model {
        Some(m) if !m.starts_with("gpt-image-") => m,
        _ => default_model,
    };

    if !image_paths.is_empty() && model_rejects_image_input(model, api_spec) {
        return Err(format!(
            "model '{model}' does not accept image inputs; disconnect upstream image nodes or switch to an image-to-video model"
        ));
    }

    let duration = gen_data
        .get("duration")
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        })
        .unwrap_or(4)
        .clamp(2, 30);
    let resolution = gen_data
        .get("resolution")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("480p");
    let ratio = gen_data
        .get("ratio")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("16:9");
    let mode = gen_data
        .get("mode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if image_paths.is_empty() { "t2v" } else { "i2v" });

    let mut body = json!({
        "model": model,
        "prompt": prompt,
        "seconds": duration.to_string(),
        "duration": duration,
        "resolution": resolution,
        "ratio": ratio
    });
    if let Some(audio) = gen_data.get("generate_audio").and_then(Value::as_bool) {
        body["generate_audio"] = Value::Bool(audio);
    }

    // 若用户选择了图生视频/首尾帧/多图参考并连入了上游图片节点，附带 base64 Data URI 供支持多模态的接口消费。
    if mode != "t2v" && !image_paths.is_empty() {
        let mut content = vec![json!({ "type": "text", "text": prompt })];
        for (idx, img_path) in image_paths.iter().enumerate() {
            let p = Path::new(img_path);
            if let Ok(bytes) = fs::read(p) {
                let mime = guess_image_mime(p);
                let data_uri = format!("data:{mime};base64,{}", encode_base64(&bytes));
                let role = match mode {
                    "first_last" => {
                        if idx == 0 {
                            "first_frame"
                        } else if idx == 1 {
                            "last_frame"
                        } else {
                            "reference_image"
                        }
                    }
                    "i2v" if idx == 0 => "first_frame",
                    _ => "reference_image",
                };
                if idx == 0 {
                    body["image"] = Value::String(data_uri.clone());
                }
                content.push(json!({
                    "type": "image_url",
                    "role": role,
                    "image_url": { "url": data_uri }
                }));
            }
        }
        if content.len() > 1 {
            body["content"] = Value::Array(content);
        }
    }

    let body_json = serde_json::to_string(&body).map_err(|e| e.to_string())?;
    let auth_cfg = curl_auth_stdin(api_key);

    // 1. 创建异步视频任务（POST /v1/videos）
    let mut create_child = Command::new("curl")
        .args([
            "-sS",
            "--max-time",
            "60",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/json",
            "-K",
            "-",
            "--data-raw",
            &body_json,
            &format!("{v1_base}/videos"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to invoke curl for video generation request: {e}"))?;
    if let Some(mut stdin) = create_child.stdin.take() {
        let _ = stdin.write_all(auth_cfg.as_bytes());
    }
    let create_out = create_child
        .wait_with_output()
        .map_err(|e| format!("failed waiting for video creation response: {e}"))?;
    if !create_out.status.success() {
        return Err(format!(
            "video generation request failed: {}",
            String::from_utf8_lossy(&create_out.stderr).trim()
        ));
    }
    let created: Value = serde_json::from_slice(&create_out.stdout).map_err(|e| {
        format!(
            "failed to parse video creation response: {e} ({})",
            String::from_utf8_lossy(&create_out.stdout)
                .chars()
                .take(200)
                .collect::<String>()
        )
    })?;
    if let Some(err) = created.get("error") {
        return Err(format!("video generation API returned error: {err}"));
    }
    let task_id = extract_video_task_id(&created)
        .ok_or_else(|| format!("video creation response missing task id: {created}"))?;

    // 2. 轮询任务状态（GET /v1/videos/{id}）
    let poll_ms = env::var("LIGHTTY_VIDEO_POLL_INTERVAL_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(4000)
        .clamp(10, 30_000);
    let timeout_secs = env::var("LIGHTTY_VIDEO_POLL_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(300)
        .clamp(5, 600);
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);

    let final_payload = loop {
        std::thread::sleep(Duration::from_millis(poll_ms));
        let mut poll_child = Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "30",
                "-K",
                "-",
                &format!("{v1_base}/videos/{task_id}"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to poll video task {task_id}: {e}"))?;
        if let Some(mut stdin) = poll_child.stdin.take() {
            let _ = stdin.write_all(auth_cfg.as_bytes());
        }
        let poll_out = poll_child
            .wait_with_output()
            .map_err(|e| format!("failed waiting for video status response: {e}"))?;
        if !poll_out.status.success() {
            if Instant::now() >= deadline {
                return Err(format!(
                    "video task {task_id} poll failed: {}",
                    String::from_utf8_lossy(&poll_out.stderr).trim()
                ));
            }
            continue;
        }
        let poll_json: Value = serde_json::from_slice(&poll_out.stdout)
            .map_err(|e| format!("failed to parse video status response for {task_id}: {e}"))?;
        let status = poll_json
            .get("status")
            .and_then(Value::as_str)
            .or_else(|| {
                poll_json
                    .get("data")
                    .and_then(|d| d.get("status"))
                    .and_then(Value::as_str)
            })
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(status.as_str(), "completed" | "succeeded" | "success" | "done") {
            break poll_json;
        }
        if matches!(
            status.as_str(),
            "failed" | "error" | "cancelled" | "canceled" | "expired"
        ) {
            return Err(format!(
                "video generation task {task_id} failed ({status}): {poll_json}"
            ));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "video generation task {task_id} timed out after {timeout_secs}s (last status: {status})"
            ));
        }
    };

    // 3. 下载成品 MP4（优先响应内直链，否则走标准 GET /v1/videos/{id}/content）
    fs::create_dir_all(out_dir).map_err(|e| format!("failed to create assets directory: {e}"))?;
    let slug = sanitize_node_slug(node_id);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let target = out_dir.join(format!("{slug}-{ts}.mp4"));
    let target_str = target.display().to_string();

    let download_ok = if let Some(direct_url) = extract_video_url(&final_payload) {
        Command::new("curl")
            .args(["-fsSL", "--max-time", "120", "-o", &target_str, &direct_url])
            .output()
            .map_err(|e| format!("failed to download generated video: {e}"))?
    } else {
        let mut dl_child = Command::new("curl")
            .args([
                "-fsSL",
                "--max-time",
                "120",
                "-K",
                "-",
                "-o",
                &target_str,
                &format!("{v1_base}/videos/{task_id}/content"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to download video content for {task_id}: {e}"))?;
        if let Some(mut stdin) = dl_child.stdin.take() {
            let _ = stdin.write_all(auth_cfg.as_bytes());
        }
        dl_child
            .wait_with_output()
            .map_err(|e| format!("failed waiting for video download: {e}"))?
    };

    if !download_ok.status.success() {
        let _ = fs::remove_file(&target);
        return Err(format!(
            "failed to download generated video for {task_id}: {}",
            String::from_utf8_lossy(&download_ok.stderr).trim()
        ));
    }
    let size = fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        let _ = fs::remove_file(&target);
        return Err(format!("downloaded video for {task_id} is empty"));
    }
    Ok(vec![target_str])
}

/// Calls direct HTTP image or video generation APIs (compatible with FineCat / OpenAI `/v1/images/*` & `/v1/videos`).
fn run_api_provider(
    provider_id: &str,
    media_kind: &str,
    prompt: &str,
    image_paths: &[String],
    gen_data: &Map<String, Value>,
    out_dir: &Path,
    node_id: &str,
) -> Result<Vec<String>, String> {
    let cfg = load_json_safe(&providers_config_path());
    let api_name = provider_id
        .split_once(':')
        .map(|(_, r)| r)
        .unwrap_or(if media_kind == "video" {
            "finecat-video"
        } else {
            "finecat-image"
        });
    let api_spec = cfg
        .get("api_providers")
        .and_then(|v| v.get(api_name))
        .and_then(Value::as_object);

    let fallback_env = load_fallback_env();
    let raw_base = api_spec
        .and_then(|s| s.get("base_url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| env_or_fallback("FINECAT_API_BASE", &fallback_env))
        .or_else(|| env_or_fallback("LIGHTTY_IMAGE_API_BASE", &fallback_env))
        .or_else(|| env_or_fallback("OPENAI_API_BASE", &fallback_env))
        .unwrap_or_else(|| "https://api.finecat.life".into());
    let v1_base = normalize_v1_base(&raw_base);

    let api_key = api_spec
        .and_then(|s| s.get("api_key"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            api_spec
                .and_then(|s| s.get("api_key_env"))
                .and_then(Value::as_str)
                .and_then(|k| env_or_fallback(k, &fallback_env))
        })
        .or_else(|| {
            if media_kind == "video" {
                env_or_fallback("LIGHTTY_VIDEO_API_KEY", &fallback_env)
            } else {
                None
            }
        })
        .or_else(|| env_or_fallback("FINECAT_API_KEY", &fallback_env))
        .or_else(|| env_or_fallback("LIGHTTY_IMAGE_API_KEY", &fallback_env))
        .or_else(|| env_or_fallback("OPENAI_API_KEY", &fallback_env))
        .ok_or_else(|| {
            format!("Provider '{provider_id}' is missing an API key. Configure it in Lightty Settings or ~/.config/lightty/canvas-providers.json.")
        })?;

    if media_kind == "video" {
        return run_video_api(
            &v1_base,
            &api_key,
            prompt,
            image_paths,
            gen_data,
            api_spec,
            out_dir,
            node_id,
        );
    }

    let model = gen_data
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            api_spec
                .and_then(|s| s.get("default_model"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("gpt-image-2");
    let size = gen_data
        .get("size")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("1024x1024");
    let n = gen_data
        .get("n")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 4);
    let quality = gen_data
        .get("quality")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "auto");
    let input_fidelity = gen_data
        .get("input_fidelity")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let auth_cfg = curl_auth_stdin(&api_key);
    let out = if !image_paths.is_empty() {
        // 有参考图时对齐 finecat-image 协议走 multipart /v1/images/edits
        let mut args: Vec<String> = vec![
            "-sS".into(),
            "--max-time".into(),
            "240".into(),
            "-X".into(),
            "POST".into(),
            "-K".into(),
            "-".into(),
            "-F".into(),
            format!("model={model}"),
            "-F".into(),
            format!("prompt={prompt}"),
            "-F".into(),
            format!("n={n}"),
        ];
        if size != "auto" {
            args.push("-F".into());
            args.push(format!("size={size}"));
        }
        if let Some(q) = quality {
            args.push("-F".into());
            args.push(format!("quality={q}"));
        }
        if let Some(f) = input_fidelity {
            args.push("-F".into());
            args.push(format!("input_fidelity={f}"));
        }
        let field_name = if image_paths.len() == 1 {
            "image"
        } else {
            "image[]"
        };
        for img_path in image_paths {
            let p = Path::new(img_path);
            if !p.is_file() {
                return Err(format!("reference image not found: {img_path}"));
            }
            let mime = guess_image_mime(p);
            args.push("-F".into());
            args.push(format!("{field_name}=@{img_path};type={mime}"));
        }
        args.push(format!("{v1_base}/images/edits"));
        let mut child = Command::new("curl")
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to invoke curl for image edit request: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(auth_cfg.as_bytes());
        }
        child
            .wait_with_output()
            .map_err(|e| format!("failed waiting for curl edit response: {e}"))?
    } else {
        let mut body = json!({
            "model": model,
            "prompt": prompt,
            "n": n
        });
        if size != "auto" {
            body["size"] = Value::String(size.to_owned());
        }
        if let Some(q) = quality {
            body["quality"] = Value::String(q.to_owned());
        }
        let body_json = serde_json::to_string(&body).map_err(|e| e.to_string())?;
        let mut child = Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "180",
                "-X",
                "POST",
                "-H",
                "Content-Type: application/json",
                "-K",
                "-",
                "--data-raw",
                &body_json,
                &format!("{v1_base}/images/generations"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to invoke curl for image generation request: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(auth_cfg.as_bytes());
        }
        child
            .wait_with_output()
            .map_err(|e| format!("failed waiting for curl response: {e}"))?
    };

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("image generation API request failed: {}", err.trim()));
    }
    save_image_api_response(&out.stdout, out_dir, node_id)
}

/// Execute the specified generator node, updating status live and creating/updating downstream media nodes.
pub fn execute_generator_node(project_root: &Path, node_id: &str) -> Result<Value, String> {
    let doc = load_canvas(project_root)?;
    let node = doc
        .nodes
        .iter()
        .find(|n| n.id == node_id)
        .ok_or_else(|| format!("node not found on canvas: {node_id}"))?;
    if node.node_type != "generator" {
        return Err(format!(
            "node {node_id} has type {}; only generator nodes can be executed directly",
            node.node_type
        ));
    }

    let upstream = resolve_upstream_inputs(&doc, node_id)?;
    if upstream.prompt.is_empty() {
        return Err("missing prompt: connect an upstream prompt node or enter a prompt on the generator node".into());
    }

    let gen_data = node.data.clone();
    let media_kind = gen_data
        .get("media_kind")
        .and_then(Value::as_str)
        .unwrap_or("image");
    let explicit_provider = gen_data
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "auto" && *s != "default");
    let resolved_provider = explicit_provider
        .map(str::to_owned)
        .unwrap_or_else(|| resolve_default_provider_for_kind(media_kind));
    if resolved_provider.is_empty() {
        return Err(
            "no generation provider configured: set default_provider in ~/.config/lightty/canvas-providers.json or specify provider (mcp:<name> / api:<name>) on the node"
                .into(),
        );
    }
    let provider_id = resolved_provider.as_str();

    let _ = mutate_canvas(project_root, |d| {
        if let Some(t) = d.nodes.iter_mut().find(|n| n.id == node_id) {
            t.status = "running".into();
            t.error = None;
            t.updated_at = now_iso();
        }
        Ok(())
    })?;

    let out_dir = assets_dir(project_root);
    let exec_result = if provider_id.starts_with("mcp:") {
        run_mcp_provider(
            provider_id,
            &upstream.prompt,
            &upstream.image_paths,
            &upstream.video_paths,
            &gen_data,
            &out_dir,
            node_id,
        )
    } else if provider_id.starts_with("api:") {
        run_api_provider(
            provider_id,
            media_kind,
            &upstream.prompt,
            &upstream.image_paths,
            &gen_data,
            &out_dir,
            node_id,
        )
    } else {
        Err(format!(
            "unsupported provider: {provider_id} (use mcp:<name> or api:<name>)"
        ))
    };

    let output_paths = match exec_result {
        Ok(paths) => paths,
        Err(err_msg) => {
            let _ = mutate_canvas(project_root, |d| {
                if let Some(t) = d.nodes.iter_mut().find(|n| n.id == node_id) {
                    t.status = "error".into();
                    t.error = Some(err_msg.clone());
                    t.updated_at = now_iso();
                }
                Ok(())
            });
            return Err(err_msg);
        }
    };

    let target_media_type = if media_kind == "video" {
        "video"
    } else {
        "image"
    };

    let (updated_doc, media_node_ids) = mutate_canvas(project_root, |d| {
        let ts = now_iso();
        let Some(gen_pos) = d
            .nodes
            .iter_mut()
            .find(|n| n.id == node_id)
            .map(|gen_node| {
                gen_node.status = "done".into();
                gen_node.error = None;
                gen_node.last_run_at = Some(ts.clone());
                gen_node.updated_at = ts.clone();
                gen_node.output_paths = Some(output_paths.clone());
                gen_node.position.clone()
            })
        else {
            return Ok(Vec::new());
        };

        let downstream_ids: Vec<String> = d
            .edges
            .iter()
            .filter(|e| e.source == node_id)
            .map(|e| e.target.clone())
            .collect();
        let mut reusable_ids: Vec<String> = Vec::new();
        for tid in downstream_ids {
            if d.nodes
                .iter()
                .any(|n| n.id == tid && n.node_type == target_media_type)
            {
                reusable_ids.push(tid);
            }
        }

        let mut created_or_updated = Vec::new();
        let base_x = gen_pos.x + 380.0;
        let base_y = gen_pos.y;

        for (idx, file_path) in output_paths.iter().enumerate() {
            if let Some(reuse_id) = reusable_ids.get(idx)
                && let Some(mnode) = d.nodes.iter_mut().find(|n| n.id == *reuse_id)
            {
                mnode
                    .data
                    .insert("path".into(), Value::String(file_path.clone()));
                mnode.status = "done".into();
                mnode.error = None;
                mnode.updated_at = ts.clone();
                created_or_updated.push(mnode.id.clone());
                continue;
            }
            let new_nid = new_id(target_media_type);
            let pos = if idx == 0 && reusable_ids.is_empty() {
                Position {
                    x: base_x,
                    y: base_y + idx as f64 * 320.0,
                }
            } else {
                auto_position(d, target_media_type)
            };
            let mut mdata = default_data_for_type(target_media_type)?;
            mdata.insert("path".into(), Value::String(file_path.clone()));
            let title = Path::new(file_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(target_media_type)
                .to_owned();
            d.nodes.push(CanvasNode {
                id: new_nid.clone(),
                node_type: target_media_type.to_owned(),
                title,
                position: pos,
                size: None,
                data: mdata,
                status: "done".into(),
                error: None,
                updated_at: ts.clone(),
                last_run_at: None,
                output_paths: None,
            });
            d.edges.push(CanvasEdge {
                id: format!("e-{node_id}-{new_nid}"),
                source: node_id.to_owned(),
                source_handle: Some("output".into()),
                target: new_nid.clone(),
                target_handle: Some("media".into()),
            });
            created_or_updated.push(new_nid);
        }
        Ok(created_or_updated)
    })?;

    Ok(json!({
        "project_root": project_root.display().to_string(),
        "node_id": node_id,
        "status": "done",
        "output_paths": output_paths,
        "media_node_ids": media_node_ids,
        "revision": updated_doc.revision
    }))
}
