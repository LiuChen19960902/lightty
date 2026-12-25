use protocol::{
    CanvasMcpAgentStatus, HelperError, HelperRequest, HelperResponse, LighttySettingsOutcome,
    SaveLighttySettingsInput,
};
use serde_json::{Map, Value, json};
use std::{
    collections::HashSet,
    env,
    fs::{self, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const DEFAULT_FINECAT_BASE_URL: &str = "https://api.finecat.life";
const DEFAULT_IMAGE_MODEL: &str = "gpt-image-2";
const DEFAULT_VIDEO_MODEL: &str = "doubao-seedance-2-0-mini-260615";
const CANVAS_MCP_SERVER_NAME: &str = "lightty-canvas";

fn io_err(message: impl Into<String>) -> HelperError {
    HelperError::Io {
        message: message.into(),
    }
}

fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(crate::fs_ops::env_info().home.as_str()))
}

fn config_path() -> PathBuf {
    env::var_os("LIGHTTY_CONFIG_PATH")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config/lightty/config.json"))
}

fn canvas_providers_path() -> PathBuf {
    env::var_os("LIGHTTY_CANVAS_PROVIDERS_CONFIG")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config/lightty/canvas-providers.json"))
}

fn load_json_object(path: &Path) -> Map<String, Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn write_json_atomic_0600(path: &Path, obj: &Map<String, Value>) -> Result<(), HelperError> {
    let parent = path
        .parent()
        .ok_or_else(|| io_err(format!("invalid path: {}", path.display())))?;
    fs::create_dir_all(parent)
        .map_err(|e| io_err(format!("failed to create {}: {e}", parent.display())))?;
    fs::set_permissions(parent, Permissions::from_mode(0o700))
        .map_err(|e| io_err(format!("failed to chmod {}: {e}", parent.display())))?;
    let mut bytes = serde_json::to_vec_pretty(&Value::Object(obj.clone()))
        .map_err(|e| io_err(format!("failed to serialize settings: {e}")))?;
    bytes.push(b'\n');

    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("settings.json");
    let tmp = parent.join(format!(".{name}.tmp.{}", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| io_err(format!("failed to create {}: {e}", tmp.display())))?;
    file.write_all(&bytes)
        .and_then(|_| file.flush())
        .map_err(|e| {
            let _ = fs::remove_file(&tmp);
            io_err(format!("failed to write {}: {e}", tmp.display()))
        })?;
    drop(file);
    fs::set_permissions(&tmp, Permissions::from_mode(0o600)).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        io_err(format!("failed to chmod {}: {e}", tmp.display()))
    })?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        io_err(format!("failed to save {}: {e}", path.display()))
    })?;
    Ok(())
}

fn write_bytes_atomic_preserving_mode(
    path: &Path,
    bytes: &[u8],
    default_mode: u32,
) -> Result<(), HelperError> {
    let parent = path
        .parent()
        .ok_or_else(|| io_err(format!("invalid path: {}", path.display())))?;
    fs::create_dir_all(parent)
        .map_err(|e| io_err(format!("failed to create {}: {e}", parent.display())))?;
    let mode = fs::metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o777)
        .unwrap_or(default_mode);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let tmp = parent.join(format!(".{name}.tmp.{}", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(&tmp)
        .map_err(|e| io_err(format!("failed to create {}: {e}", tmp.display())))?;
    file.write_all(bytes)
        .and_then(|_| file.flush())
        .map_err(|e| {
            let _ = fs::remove_file(&tmp);
            io_err(format!("failed to write {}: {e}", tmp.display()))
        })?;
    drop(file);
    fs::set_permissions(&tmp, Permissions::from_mode(mode)).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        io_err(format!("failed to chmod {}: {e}", tmp.display()))
    })?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        io_err(format!("failed to save {}: {e}", path.display()))
    })?;
    Ok(())
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path)
        .ok()
        .is_some_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
}

fn find_in_path(bin: &str) -> Option<PathBuf> {
    let raw = env::var_os("PATH")?;
    for dir in env::split_paths(&raw) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(bin);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn resolve_canvas_mcp_bin(home: &Path) -> String {
    if let Some(override_bin) = env::var_os("LIGHTTY_CANVAS_MCP_BIN").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(override_bin);
        if is_executable_file(&p) {
            return p.display().to_string();
        }
    }
    let local_bin = home.join(".local/bin/lightty-canvas-mcp");
    if is_executable_file(&local_bin) {
        return local_bin.display().to_string();
    }
    if let Some(found) = find_in_path("lightty-canvas-mcp") {
        return found.display().to_string();
    }
    String::new()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AgentConfigFormat {
    Json,
    CodexToml,
}

struct AgentSpec {
    id: &'static str,
    name: &'static str,
    config_path: PathBuf,
    format: AgentConfigFormat,
    detected: bool,
}

fn agent_specs(home: &Path) -> Vec<AgentSpec> {
    let claude_path = home.join(".claude.json");
    let codex_dir = home.join(".codex");
    let agy_dir = home.join(".gemini/config");
    let pi_dir = home.join(".pi");
    let kimi_code_dir = home.join(".kimi-code");
    let kimi_legacy_dir = home.join(".kimi");
    let kimi_path = if kimi_code_dir.is_dir() || !kimi_legacy_dir.is_dir() {
        kimi_code_dir.join("mcp.json")
    } else {
        kimi_legacy_dir.join("mcp.json")
    };

    vec![
        AgentSpec {
            id: "claude",
            name: "Claude Code",
            detected: claude_path.exists()
                || home.join(".claude").is_dir()
                || find_in_path("claude").is_some(),
            config_path: claude_path,
            format: AgentConfigFormat::Json,
        },
        AgentSpec {
            id: "codex",
            name: "Codex",
            detected: codex_dir.is_dir() || find_in_path("codex").is_some(),
            config_path: codex_dir.join("config.toml"),
            format: AgentConfigFormat::CodexToml,
        },
        AgentSpec {
            id: "agy",
            name: "Antigravity (agy)",
            detected: agy_dir.is_dir()
                || home.join(".gemini/antigravity-cli").is_dir()
                || find_in_path("agy").is_some(),
            config_path: agy_dir.join("mcp_config.json"),
            format: AgentConfigFormat::Json,
        },
        AgentSpec {
            id: "pi",
            name: "Pi",
            detected: pi_dir.is_dir() || find_in_path("pi").is_some(),
            config_path: pi_dir.join("agent/mcp.json"),
            format: AgentConfigFormat::Json,
        },
        AgentSpec {
            id: "kimi",
            name: "Kimi Code",
            detected: kimi_code_dir.is_dir()
                || kimi_legacy_dir.is_dir()
                || find_in_path("kimi").is_some(),
            config_path: kimi_path,
            format: AgentConfigFormat::Json,
        },
    ]
}

fn is_toml_section_header(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('[') && t.ends_with(']')
}

fn is_codex_canvas_header(line: &str) -> bool {
    let t = line.trim();
    t == "[mcp_servers.lightty-canvas]"
        || t == "[mcp_servers.\"lightty-canvas\"]"
        || t.starts_with("[mcp_servers.lightty-canvas.")
        || t.starts_with("[mcp_servers.\"lightty-canvas\".")
}

fn agent_canvas_command(spec: &AgentSpec) -> Option<String> {
    match spec.format {
        AgentConfigFormat::Json => {
            let obj = load_json_object(&spec.config_path);
            let entry = obj
                .get("mcpServers")
                .and_then(Value::as_object)?
                .get(CANVAS_MCP_SERVER_NAME)?;
            let cmd = entry
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            Some(cmd)
        }
        AgentConfigFormat::CodexToml => {
            let text = fs::read_to_string(&spec.config_path).ok()?;
            let mut in_section = false;
            let mut found = false;
            let mut cmd = String::new();
            for line in text.lines() {
                if is_toml_section_header(line) {
                    in_section = is_codex_canvas_header(line);
                    if in_section {
                        found = true;
                    }
                    continue;
                }
                if in_section
                    && let Some((k, v)) = line.split_once('=')
                    && k.trim() == "command"
                {
                    cmd = v.trim().trim_matches('"').trim_matches('\'').to_owned();
                }
            }
            if found { Some(cmd) } else { None }
        }
    }
}

fn read_canvas_mcp_agents(home: &Path) -> Vec<CanvasMcpAgentStatus> {
    agent_specs(home)
        .into_iter()
        .map(|spec| {
            let enabled = agent_canvas_command(&spec).is_some();
            CanvasMcpAgentStatus {
                id: spec.id.to_owned(),
                name: spec.name.to_owned(),
                config_path: spec.config_path.display().to_string(),
                detected: spec.detected,
                enabled,
            }
        })
        .collect()
}

fn strip_codex_canvas_section(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut skipping = false;
    for line in text.lines() {
        if is_toml_section_header(line) {
            if is_codex_canvas_header(line) {
                skipping = true;
                while out.last().is_some_and(|l| l.trim().is_empty()) {
                    out.pop();
                }
                continue;
            }
            if skipping {
                skipping = false;
                if !out.is_empty() && !out.last().is_some_and(|l| l.trim().is_empty()) {
                    out.push("");
                }
            }
        }
        if !skipping {
            out.push(line);
        }
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    if out.is_empty() {
        String::new()
    } else {
        let mut s = out.join("\n");
        s.push('\n');
        s
    }
}

fn toml_escape_string(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn sync_agent_canvas_mcp(spec: &AgentSpec, want: bool, command_bin: &str) -> Result<(), HelperError> {
    let existing = agent_canvas_command(spec);
    let currently_enabled = existing.is_some();

    if !want && !currently_enabled {
        return Ok(());
    }
    if want && let Some(ref cur_cmd) = existing {
        // 已有配置且命令有效时保持原文件不动，避免无意义改写用户配置
        let valid = !cur_cmd.is_empty() && (!cur_cmd.starts_with('/') || Path::new(cur_cmd).is_file());
        if valid {
            return Ok(());
        }
    }

    match spec.format {
        AgentConfigFormat::Json => {
            let mut root = if spec.config_path.exists() {
                let raw = fs::read_to_string(&spec.config_path).map_err(|e| {
                    io_err(format!("failed to read {}: {e}", spec.config_path.display()))
                })?;
                if raw.trim().is_empty() {
                    Map::new()
                } else {
                    serde_json::from_str::<Value>(&raw)
                        .map_err(|e| {
                            io_err(format!(
                                "failed to parse {}: {e}",
                                spec.config_path.display()
                            ))
                        })?
                        .as_object()
                        .cloned()
                        .ok_or_else(|| {
                            io_err(format!(
                                "{} must contain a JSON object",
                                spec.config_path.display()
                            ))
                        })?
                }
            } else {
                Map::new()
            };

            let mut servers = root
                .get("mcpServers")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();

            if want {
                let mut entry = servers
                    .get(CANVAS_MCP_SERVER_NAME)
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                entry.insert("command".into(), Value::String(command_bin.to_owned()));
                if !entry.contains_key("args") {
                    entry.insert("args".into(), json!([]));
                }
                if spec.id == "claude" {
                    entry.insert("type".into(), Value::String("stdio".into()));
                } else if spec.id == "pi" {
                    if !entry.contains_key("timeout") {
                        entry.insert("timeout".into(), json!(360));
                    }
                    if !entry.contains_key("description") {
                        entry.insert(
                            "description".into(),
                            Value::String(
                                "Drive Lightty project infinite canvas nodes (prompt, image, video, generator), edges, auto-layout, and media generation.".into(),
                            ),
                        );
                    }
                }
                servers.insert(CANVAS_MCP_SERVER_NAME.into(), Value::Object(entry));
                root.insert("mcpServers".into(), Value::Object(servers));
            } else {
                servers.remove(CANVAS_MCP_SERVER_NAME);
                root.insert("mcpServers".into(), Value::Object(servers));
            }

            let mut bytes = serde_json::to_vec_pretty(&Value::Object(root)).map_err(|e| {
                io_err(format!(
                    "failed to serialize {}: {e}",
                    spec.config_path.display()
                ))
            })?;
            bytes.push(b'\n');
            write_bytes_atomic_preserving_mode(&spec.config_path, &bytes, 0o600)?;
        }
        AgentConfigFormat::CodexToml => {
            let existing_text = if spec.config_path.exists() {
                fs::read_to_string(&spec.config_path).map_err(|e| {
                    io_err(format!("failed to read {}: {e}", spec.config_path.display()))
                })?
            } else {
                String::new()
            };
            let mut cleaned = strip_codex_canvas_section(&existing_text);
            if want {
                if !cleaned.is_empty() {
                    cleaned.push('\n');
                }
                let escaped = toml_escape_string(command_bin);
                cleaned.push_str(&format!(
                    "[mcp_servers.lightty-canvas]\ncommand = \"{escaped}\"\nargs = []\nstartup_timeout_sec = 30\ntool_timeout_sec = 360\n"
                ));
            }
            write_bytes_atomic_preserving_mode(&spec.config_path, cleaned.as_bytes(), 0o600)?;
        }
    }
    Ok(())
}

fn str_field(obj: &Map<String, Value>, keys: &[&str]) -> String {
    for k in keys {
        if let Some(s) = obj.get(*k).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    String::new()
}

fn provider_has_key(spec: Option<&Map<String, Value>>) -> bool {
    let Some(s) = spec else {
        return false;
    };
    if s.get("api_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|v| !v.is_empty())
    {
        return true;
    }
    s.get("api_key_env")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .is_some_and(|k| env::var(k).is_ok_and(|v| !v.trim().is_empty()))
}

fn read_settings() -> LighttySettingsOutcome {
    let prov_path = canvas_providers_path();
    let cfg_path = config_path();
    let prov = load_json_object(&prov_path);
    let cfg = load_json_object(&cfg_path);

    let api_providers = prov.get("api_providers").and_then(Value::as_object);
    let img_spec = api_providers
        .and_then(|m| m.get("finecat-image"))
        .and_then(Value::as_object);
    let vid_spec = api_providers
        .and_then(|m| m.get("finecat-video"))
        .and_then(Value::as_object);

    let image_base_url = img_spec
        .map(|s| str_field(s, &["base_url"]))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_FINECAT_BASE_URL.to_string());
    let image_model = img_spec
        .map(|s| str_field(s, &["default_model"]))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_IMAGE_MODEL.to_string());
    let has_image_api_key = provider_has_key(img_spec);

    let video_base_url = vid_spec
        .map(|s| str_field(s, &["base_url"]))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_FINECAT_BASE_URL.to_string());
    let video_model = vid_spec
        .map(|s| str_field(s, &["default_model"]))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_VIDEO_MODEL.to_string());
    let has_video_api_key = provider_has_key(vid_spec);

    let default_image_provider = str_field(&prov, &["default_provider", "defaultProvider"]);
    let default_video_provider =
        str_field(&prov, &["default_video_provider", "defaultVideoProvider"]);

    let monthly_fixed_cost_usd = cfg
        .get("monthlyFixedCostUsd")
        .or_else(|| cfg.get("monthly_fixed_cost_usd"))
        .and_then(|v| {
            v.as_f64()
                .filter(|n| n.is_finite() && *n > 0.0)
                .map(|n| {
                    if (n.fract()).abs() < f64::EPSILON {
                        format!("{}", n as u64)
                    } else {
                        n.to_string()
                    }
                })
        })
        .unwrap_or_default();

    let home = home_dir();
    let canvas_mcp_bin = resolve_canvas_mcp_bin(&home);
    let canvas_mcp_agents = read_canvas_mcp_agents(&home);

    LighttySettingsOutcome {
        canvas_providers_path: prov_path.display().to_string(),
        config_path: cfg_path.display().to_string(),
        image_base_url,
        image_model,
        has_image_api_key,
        video_base_url,
        video_model,
        has_video_api_key,
        default_image_provider,
        default_video_provider,
        canvas_mcp_bin,
        canvas_mcp_agents,
        default_root: str_field(&cfg, &["defaultRoot", "default_root"]),
        claude_dir: str_field(&cfg, &["claudeDir", "claude_dir"]),
        singbox_log: str_field(&cfg, &["singboxLog", "singbox_log"]),
        singbox_expected_tag: str_field(&cfg, &["singboxExpectedTag", "singbox_expected_tag"]),
        browser_wrapper: str_field(&cfg, &["browserWrapper", "browser_wrapper"]),
        monthly_fixed_cost_usd,
    }
}

fn upsert_api_provider(
    api_providers: &mut Map<String, Value>,
    name: &str,
    media_kind: &str,
    default_base: &str,
    default_model: &str,
    base_url: Option<&str>,
    api_key: Option<&str>,
    model: Option<&str>,
) {
    let mut entry = api_providers
        .get(name)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    entry.insert("media_kinds".into(), json!([media_kind]));
    if let Some(u) = base_url.map(str::trim).filter(|s| !s.is_empty()) {
        entry.insert("base_url".into(), Value::String(u.to_owned()));
    } else if !entry.contains_key("base_url") {
        entry.insert("base_url".into(), Value::String(default_base.to_owned()));
    }
    if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
        entry.insert("default_model".into(), Value::String(m.to_owned()));
    } else if !entry.contains_key("default_model") {
        entry.insert(
            "default_model".into(),
            Value::String(default_model.to_owned()),
        );
    }
    if let Some(k) = api_key.map(str::trim).filter(|s| !s.is_empty()) {
        entry.insert("api_key".into(), Value::String(k.to_owned()));
    }
    api_providers.insert(name.to_owned(), Value::Object(entry));
}

fn apply_optional_str(obj: &mut Map<String, Value>, key: &str, val: Option<&str>) {
    let Some(raw) = val else {
        return;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        obj.remove(key);
    } else {
        obj.insert(key.to_owned(), Value::String(trimmed.to_owned()));
    }
}

fn save_settings(input: SaveLighttySettingsInput) -> Result<LighttySettingsOutcome, HelperError> {
    // 1. 先校验月费数字，避免写到一半才报错
    let parsed_cost: Option<Option<f64>> = match input.monthly_fixed_cost_usd.as_deref() {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Some(None)
            } else {
                let n: f64 = trimmed
                    .parse()
                    .map_err(|_| io_err("monthlyFixedCostUsd must be a valid positive number"))?;
                if !n.is_finite() || n <= 0.0 {
                    return Err(io_err("monthlyFixedCostUsd must be a positive number"));
                }
                Some(Some(n))
            }
        }
    };

    // 2. 更新 ~/.config/lightty/canvas-providers.json（保留 mcp_servers、其他 provider 与未修改的 Key）
    let touch_image = input.image_base_url.is_some()
        || input.image_api_key.is_some()
        || input.image_model.is_some();
    let touch_video = input.video_base_url.is_some()
        || input.video_api_key.is_some()
        || input.video_model.is_some();
    let touch_providers = touch_image
        || touch_video
        || input.default_image_provider.is_some()
        || input.default_video_provider.is_some();

    if touch_providers {
        let prov_path = canvas_providers_path();
        let mut prov = load_json_object(&prov_path);
        let mut api_providers = prov
            .get("api_providers")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();

        if touch_image {
            upsert_api_provider(
                &mut api_providers,
                "finecat-image",
                "image",
                DEFAULT_FINECAT_BASE_URL,
                DEFAULT_IMAGE_MODEL,
                input.image_base_url.as_deref(),
                input.image_api_key.as_deref(),
                input.image_model.as_deref(),
            );
        }
        if touch_video {
            upsert_api_provider(
                &mut api_providers,
                "finecat-video",
                "video",
                DEFAULT_FINECAT_BASE_URL,
                DEFAULT_VIDEO_MODEL,
                input.video_base_url.as_deref(),
                input.video_api_key.as_deref(),
                input.video_model.as_deref(),
            );
        }

        let has_img_key = provider_has_key(
            api_providers
                .get("finecat-image")
                .and_then(Value::as_object),
        );
        let has_vid_key = provider_has_key(
            api_providers
                .get("finecat-video")
                .and_then(Value::as_object),
        );
        prov.insert("api_providers".into(), Value::Object(api_providers));

        if let Some(ref p) = input.default_image_provider {
            apply_optional_str(&mut prov, "default_provider", Some(p.as_str()));
        } else if has_img_key && str_field(&prov, &["default_provider", "defaultProvider"]).is_empty()
        {
            prov.insert(
                "default_provider".into(),
                Value::String("api:finecat-image".into()),
            );
        }

        if let Some(ref p) = input.default_video_provider {
            apply_optional_str(&mut prov, "default_video_provider", Some(p.as_str()));
        } else if has_vid_key
            && str_field(&prov, &["default_video_provider", "defaultVideoProvider"]).is_empty()
        {
            prov.insert(
                "default_video_provider".into(),
                Value::String("api:finecat-video".into()),
            );
        }

        write_json_atomic_0600(&prov_path, &prov)?;
    }

    // 3. 更新 ~/.config/lightty/config.json（保留未知扩展键）
    let touch_config = input.default_root.is_some()
        || input.claude_dir.is_some()
        || input.singbox_log.is_some()
        || input.singbox_expected_tag.is_some()
        || input.browser_wrapper.is_some()
        || parsed_cost.is_some();

    if touch_config {
        let cfg_path = config_path();
        let mut cfg = load_json_object(&cfg_path);
        apply_optional_str(&mut cfg, "defaultRoot", input.default_root.as_deref());
        apply_optional_str(&mut cfg, "claudeDir", input.claude_dir.as_deref());
        apply_optional_str(&mut cfg, "singboxLog", input.singbox_log.as_deref());
        apply_optional_str(
            &mut cfg,
            "singboxExpectedTag",
            input.singbox_expected_tag.as_deref(),
        );
        apply_optional_str(&mut cfg, "browserWrapper", input.browser_wrapper.as_deref());
        if let Some(cost_opt) = parsed_cost {
            match cost_opt {
                Some(n) => {
                    cfg.insert("monthlyFixedCostUsd".into(), json!(n));
                }
                None => {
                    cfg.remove("monthlyFixedCostUsd");
                }
            }
        }
        write_json_atomic_0600(&cfg_path, &cfg)?;
    }

    // 4. 按用户勾选的 Agent 列表同步对外暴露的 lightty-canvas MCP 配置
    if let Some(ref targets) = input.canvas_mcp_agents {
        let home = home_dir();
        let resolved = resolve_canvas_mcp_bin(&home);
        let command_bin = if resolved.is_empty() {
            "lightty-canvas-mcp"
        } else {
            resolved.as_str()
        };
        let target_set: HashSet<&str> = targets.iter().map(String::as_str).collect();
        for spec in agent_specs(&home) {
            sync_agent_canvas_mcp(&spec, target_set.contains(spec.id), command_bin)?;
        }
    }

    Ok(read_settings())
}

pub fn handle(request: HelperRequest) -> Result<HelperResponse, HelperError> {
    match request {
        HelperRequest::GetLighttySettings => Ok(HelperResponse::LighttySettings(read_settings())),
        HelperRequest::SaveLighttySettings(input) => {
            save_settings(input).map(HelperResponse::LighttySettings)
        }
        _ => unreachable!("non-settings request dispatched to settings handler"),
    }
}
