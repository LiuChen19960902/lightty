use protocol::{
    HelperError, HelperRequest, HelperResponse, LighttySettingsOutcome, SaveLighttySettingsInput,
};
use serde_json::{Map, Value, json};
use std::{
    env,
    fs::{self, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const DEFAULT_FINECAT_BASE_URL: &str = "https://api.finecat.life";
const DEFAULT_IMAGE_MODEL: &str = "gpt-image-2";
const DEFAULT_VIDEO_MODEL: &str = "doubao-seedance-2-0-mini-260615";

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

    let mut mcp_servers: Vec<String> = prov
        .get("mcp_servers")
        .or_else(|| prov.get("mcpServers"))
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    mcp_servers.sort();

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
        mcp_servers,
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
