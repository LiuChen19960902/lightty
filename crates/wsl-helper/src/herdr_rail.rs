use protocol::{
    HelperError, HelperRequest, HelperResponse, HerdrRailInstallOutcome, HerdrRailStatusOutcome,
};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs::{self, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

const PLUGIN_ID: &str = "finecat.rail";
const REQUIRED_DEPS: [&str; 4] = ["python3", "curl", "jq", "perl"];
const DEFAULT_HERDR_INSTALL_CMD: &str =
    r#"tmp="$(mktemp)" && trap 'rm -f "$tmp"' EXIT && curl -fsSL https://herdr.dev/install.sh -o "$tmp" && sh "$tmp""#;

const DEFAULT_BASE_URL: &str = "https://api.finecat.life";
const LEGACY_PLACEHOLDER_BASE_URL: &str = "https://api.example.com/v1";
const PLACEHOLDER_API_KEY: &str = "your-api-key";
const PLACEHOLDER_MODEL: &str = "your-model-name";

const PLUGIN_MANIFEST: &[u8] = include_bytes!("../../../plugins/herdr-rail/herdr-plugin.toml");
const RAIL_PY: &[u8] = include_bytes!("../../../plugins/herdr-rail/bin/rail.py");
const POLYGLOT_TRANSLATE: &[u8] =
    include_bytes!("../../../plugins/herdr-rail/bin/polyglot-translate");

const KEYBINDINGS_BLOCK: &str = r#"# rail：alt+e / prefix+e 开关右侧翻译栏，写中文译成英文并追加到当前 pane 输入框
[[keys.command]]
key = "alt+e"
type = "plugin_action"
command = "finecat.rail.toggle"
description = "rail: 开关右侧翻译栏"

[[keys.command]]
key = "prefix+e"
type = "plugin_action"
command = "finecat.rail.toggle"
description = "rail: 开关右侧翻译栏"
"#;

const ENV_TEMPLATE: &str = r#"# herdr-rail 内置翻译后端配置（权限 0600）
# 填入你的 API Key 与模型名后即可使用 Alt+E 打开右侧翻译栏。
TRANSLATE_BASE_URL="https://api.finecat.life"
TRANSLATE_API_KEY="your-api-key"
TRANSLATE_MODEL="your-model-name"
# 可选：逗号分隔的回退模型列表
# TRANSLATE_MODEL_FALLBACKS="fallback-model-1,fallback-model-2"
"#;

struct RailEnv {
    home: PathBuf,
    config_path: PathBuf,
    install_dir: PathBuf,
    env_path: PathBuf,
    herdr_bin_override: Option<PathBuf>,
    herdr_install_cmd: String,
    path_dirs: Vec<PathBuf>,
}

impl RailEnv {
    fn from_process() -> Self {
        let home = non_empty_env("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(crate::fs_ops::env_info().home.as_str()));
        let xdg_config = non_empty_env("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let xdg_data = non_empty_env("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let config_path = non_empty_env("HERDR_CONFIG_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| xdg_config.join("herdr/config.toml"));
        let install_dir = non_empty_env("RAIL_INSTALL_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| xdg_data.join("herdr-rail"));
        let env_path = non_empty_env("POLYGLOT_LLM_ENV")
            .map(PathBuf::from)
            .unwrap_or_else(|| xdg_config.join("polyglot-llm/.env"));
        let herdr_bin_override = non_empty_env("HERDR_BIN_PATH").map(PathBuf::from);
        let herdr_install_cmd = non_empty_env("HERDR_INSTALL_CMD")
            .and_then(|v| v.into_string().ok())
            .unwrap_or_else(|| DEFAULT_HERDR_INSTALL_CMD.to_string());
        let path_dirs: Vec<PathBuf> = match non_empty_env("PATH") {
            Some(raw) => env::split_paths(&raw).filter(|p| !p.as_os_str().is_empty()).collect(),
            None => vec![
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
            ],
        };
        Self {
            home,
            config_path,
            install_dir,
            env_path,
            herdr_bin_override,
            herdr_install_cmd,
            path_dirs,
        }
    }

    fn find_in_path(&self, name: &str) -> Option<PathBuf> {
        self.path_dirs
            .iter()
            .map(|dir| dir.join(name))
            .find(|p| is_executable(p))
    }

    fn find_herdr(&self) -> Option<PathBuf> {
        if let Some(ref explicit) = self.herdr_bin_override
            && is_executable(explicit)
        {
            return Some(explicit.clone());
        }
        if let Some(found) = self.find_in_path("herdr") {
            return Some(found);
        }
        for rel in [".local/bin/herdr", ".cargo/bin/herdr"] {
            let candidate = self.home.join(rel);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
        None
    }

    fn missing_deps(&self) -> Vec<String> {
        REQUIRED_DEPS
            .iter()
            .filter(|cmd| self.find_in_path(cmd).is_none())
            .map(|cmd| (*cmd).to_string())
            .collect()
    }
}

fn non_empty_env(name: &str) -> Option<OsString> {
    env::var_os(name).filter(|v| !v.is_empty())
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
        .unwrap_or(false)
}

fn io_err(message: impl Into<String>) -> HelperError {
    HelperError::Io {
        message: message.into(),
    }
}

fn run_herdr_cmd(herdr: &Path, args: &[&str]) -> Result<std::process::Output, HelperError> {
    Command::new(herdr)
        .args(args)
        .output()
        .map_err(|e| io_err(format!("failed to run {}: {e}", herdr.display())))
}

fn query_herdr_version(herdr: &Path) -> Option<String> {
    let out = Command::new(herdr).arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn query_plugin_source(herdr: &Path) -> Option<String> {
    let out = Command::new(herdr).args(["plugin", "list"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let needle = format!("- {PLUGIN_ID} ");
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with(&needle) {
            continue;
        }
        if let Some(start) = trimmed.rfind('[')
            && let Some(end) = trimmed.rfind(']')
            && end > start
        {
            return Some(trimmed[start + 1..end].to_string());
        }
        return Some("installed".to_string());
    }
    None
}

fn has_keybindings(config_path: &Path) -> bool {
    fs::read_to_string(config_path)
        .map(|s| s.contains("finecat.rail.toggle"))
        .unwrap_or(false)
}

fn unquote_env_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return trimmed[1..trimmed.len() - 1].replace("'\\''", "'");
    }
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\'
                && let Some(next) = chars.next()
            {
                out.push(next);
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    trimmed.to_string()
}

fn parse_env_line(line: &str) -> Option<(&str, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let body = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
    let (key, val) = body.split_once('=')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    Some((key, unquote_env_value(val)))
}

fn read_env_map(path: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(text) = fs::read_to_string(path) else {
        return map;
    };
    for line in text.lines() {
        if let Some((k, v)) = parse_env_line(line) {
            map.insert(k.to_string(), v);
        }
    }
    map
}

fn clean_non_placeholder(val: Option<&String>, placeholder: &str) -> String {
    match val.map(|s| s.trim()) {
        Some(v) if !v.is_empty() && v != placeholder => v.to_string(),
        _ => String::new(),
    }
}

fn inspect_status(env: &RailEnv) -> HerdrRailStatusOutcome {
    let missing_deps = env.missing_deps();
    let herdr_path = env.find_herdr();
    let herdr_installed = herdr_path.is_some();
    let herdr_version = herdr_path.as_deref().and_then(query_herdr_version);
    let plugin_source = herdr_path.as_deref().and_then(query_plugin_source);
    let plugin_installed = plugin_source.is_some();
    let keybindings_configured = has_keybindings(&env.config_path);

    let env_map = read_env_map(&env.env_path);
    let raw_base_url = clean_non_placeholder(
        env_map.get("TRANSLATE_BASE_URL"),
        LEGACY_PLACEHOLDER_BASE_URL,
    );
    let base_url = if raw_base_url.is_empty() {
        DEFAULT_BASE_URL.to_string()
    } else {
        raw_base_url
    };
    let model = clean_non_placeholder(env_map.get("TRANSLATE_MODEL"), PLACEHOLDER_MODEL);
    let fallbacks = env_map
        .get("TRANSLATE_MODEL_FALLBACKS")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let has_api_key = !clean_non_placeholder(env_map.get("TRANSLATE_API_KEY"), PLACEHOLDER_API_KEY)
        .is_empty();
    let env_configured = !base_url.is_empty() && has_api_key && !model.is_empty();

    HerdrRailStatusOutcome {
        missing_deps,
        herdr_installed,
        herdr_bin: herdr_path.map(|p| p.display().to_string()),
        herdr_version,
        plugin_installed,
        plugin_source,
        keybindings_configured,
        config_path: env.config_path.display().to_string(),
        install_dir: env.install_dir.display().to_string(),
        env_path: env.env_path.display().to_string(),
        env_configured,
        base_url,
        model,
        fallbacks,
        has_api_key,
    }
}

fn validate_env_field(name: &str, value: &str) -> Result<(), HelperError> {
    if value.contains('\n') || value.contains('\r') || value.contains('\0') {
        return Err(io_err(format!(
            "{name} must not contain newline or NUL characters"
        )));
    }
    Ok(())
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn write_atomic_with_mode(path: &Path, bytes: &[u8], mode: u32) -> Result<(), HelperError> {
    let parent = path
        .parent()
        .ok_or_else(|| io_err(format!("invalid path: {}", path.display())))?;
    fs::create_dir_all(parent)
        .map_err(|e| io_err(format!("failed to create {}: {e}", parent.display())))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));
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
        io_err(format!("failed to install {}: {e}", path.display()))
    })?;
    Ok(())
}

fn deploy_embedded_plugin(install_dir: &Path) -> Result<(), HelperError> {
    let bin_dir = install_dir.join("bin");
    fs::create_dir_all(&bin_dir)
        .map_err(|e| io_err(format!("failed to create {}: {e}", bin_dir.display())))?;
    write_atomic_with_mode(&install_dir.join("herdr-plugin.toml"), PLUGIN_MANIFEST, 0o644)?;
    write_atomic_with_mode(&bin_dir.join("rail.py"), RAIL_PY, 0o755)?;
    write_atomic_with_mode(&bin_dir.join("polyglot-translate"), POLYGLOT_TRANSLATE, 0o755)?;
    Ok(())
}

fn ensure_keybindings(config_path: &Path) -> Result<bool, HelperError> {
    if has_keybindings(config_path) {
        return Ok(false);
    }
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| io_err(format!("failed to create {}: {e}", parent.display())))?;
    }
    let existing = fs::read_to_string(config_path).unwrap_or_default();
    let mut next = existing;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    if !next.is_empty() {
        next.push('\n');
    }
    next.push_str(KEYBINDINGS_BLOCK);
    write_atomic_with_mode(config_path, next.as_bytes(), 0o644)?;
    Ok(true)
}

fn update_env_file(
    env_path: &Path,
    base_url: Option<&str>,
    api_key: Option<&str>,
    model: Option<&str>,
    fallbacks: Option<&str>,
) -> Result<bool, HelperError> {
    let mut updates: Vec<(&str, String)> = Vec::new();
    if let Some(v) = base_url.map(str::trim).filter(|v| !v.is_empty()) {
        updates.push(("TRANSLATE_BASE_URL", v.to_string()));
    }
    if let Some(v) = api_key.map(str::trim).filter(|v| !v.is_empty()) {
        updates.push(("TRANSLATE_API_KEY", v.to_string()));
    }
    if let Some(v) = model.map(str::trim).filter(|v| !v.is_empty()) {
        updates.push(("TRANSLATE_MODEL", v.to_string()));
    }
    if let Some(v) = fallbacks.map(str::trim) {
        updates.push(("TRANSLATE_MODEL_FALLBACKS", v.to_string()));
    }

    if let Some(parent) = env_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| io_err(format!("failed to create {}: {e}", parent.display())))?;
        fs::set_permissions(parent, Permissions::from_mode(0o700))
            .map_err(|e| io_err(format!("failed to chmod {}: {e}", parent.display())))?;
    }

    if updates.is_empty() {
        if env_path.is_file() {
            return Ok(false);
        }
        write_atomic_with_mode(env_path, ENV_TEMPLATE.as_bytes(), 0o600)?;
        return Ok(true);
    }

    let existing = fs::read_to_string(env_path).unwrap_or_default();
    let updated_keys: BTreeMap<&str, &str> = updates
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .collect();
    let mut pending = updated_keys.clone();
    let mut lines: Vec<String> = Vec::new();

    if existing.is_empty() {
        lines.push("# herdr-rail 内置翻译后端配置（权限 0600）".to_string());
    } else {
        for line in existing.lines() {
            if let Some((key, _)) = parse_env_line(line)
                && updated_keys.contains_key(key)
            {
                // 若存在重复同名键，仅在首次出现处写入新值并剔除旧重复行，避免 bash source 后值覆盖前值。
                if let Some(new_val) = pending.remove(key) {
                    lines.push(format!("{key}={}", shell_quote(new_val)));
                }
                continue;
            }
            lines.push(line.to_string());
        }
    }

    for (key, val) in &updates {
        if pending.remove(key).is_some() {
            lines.push(format!("{key}={}", shell_quote(val)));
        }
    }

    let mut content = lines.join("\n");
    content.push('\n');
    write_atomic_with_mode(env_path, content.as_bytes(), 0o600)?;
    Ok(true)
}

fn install(
    env: &RailEnv,
    install_herdr: bool,
    configure_keybindings: bool,
    base_url: Option<String>,
    api_key: Option<String>,
    model: Option<String>,
    fallbacks: Option<String>,
) -> Result<HerdrRailInstallOutcome, HelperError> {
    // 1. 先校验输入字段，防止非法控制字符写入 .env
    if let Some(ref v) = base_url {
        validate_env_field("base_url", v)?;
    }
    if let Some(ref v) = api_key {
        validate_env_field("api_key", v)?;
    }
    if let Some(ref v) = model {
        validate_env_field("model", v)?;
    }
    if let Some(ref v) = fallbacks {
        validate_env_field("fallbacks", v)?;
    }

    // 2. 检查必需依赖
    let missing = env.missing_deps();
    if !missing.is_empty() {
        return Err(io_err(format!(
            "Missing required Linux commands: {}. Install them first (e.g. sudo apt-get update && sudo apt-get install -y {}).",
            missing.join(", "),
            missing.join(" ")
        )));
    }

    // 3. 确保 herdr 已安装
    let mut installed_herdr = false;
    let herdr_bin = match env.find_herdr() {
        Some(path) => path,
        None => {
            if !install_herdr {
                return Err(io_err(
                    "herdr is not installed. Enable automatic herdr installation or install it from https://herdr.dev.",
                ));
            }
            // 优先使用 bash -o pipefail，确保自定义或管道式安装命令中上游 curl 失败不会被右侧 sh 吞掉。
            let output = if let Some(bash) = env.find_in_path("bash") {
                Command::new(bash)
                    .args(["-o", "pipefail", "-c", &env.herdr_install_cmd])
                    .output()
            } else {
                let sh = env
                    .find_in_path("sh")
                    .unwrap_or_else(|| PathBuf::from("/bin/sh"));
                Command::new(sh)
                    .args(["-c", &env.herdr_install_cmd])
                    .output()
            }
            .map_err(|e| io_err(format!("failed to run herdr installer: {e}")))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let detail = if !stderr.trim().is_empty() {
                    stderr.trim()
                } else {
                    stdout.trim()
                };
                return Err(io_err(format!("herdr installer failed: {detail}")));
            }
            installed_herdr = true;
            env.find_herdr().ok_or_else(|| {
                io_err("herdr installer finished, but herdr binary was not found in PATH or ~/.local/bin")
            })?
        }
    };

    // 4. 释放内嵌插件到标准 XDG 数据目录（彻底脱离源码与 Lightty）
    deploy_embedded_plugin(&env.install_dir)?;

    // 5. 替换已有插件注册并链接标准目录
    if let Some(source) = query_plugin_source(&herdr_bin) {
        let remove_args = if source.starts_with("local:") {
            ["plugin", "unlink", PLUGIN_ID]
        } else {
            ["plugin", "uninstall", PLUGIN_ID]
        };
        let out = run_herdr_cmd(&herdr_bin, &remove_args)?;
        if !out.status.success() {
            let detail = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(io_err(format!(
                "failed to replace existing {PLUGIN_ID} plugin: {detail}"
            )));
        }
    }
    let install_dir_str = env.install_dir.to_string_lossy().into_owned();
    let link_out = run_herdr_cmd(&herdr_bin, &["plugin", "link", &install_dir_str, "--enabled"])?;
    if !link_out.status.success() {
        let detail = String::from_utf8_lossy(&link_out.stderr).trim().to_string();
        return Err(io_err(format!("failed to link {PLUGIN_ID} plugin: {detail}")));
    }

    // 6. 幂等写入 alt+e / prefix+e 快捷键并通知运行中的 herdr 重载
    let updated_keybindings = if configure_keybindings {
        ensure_keybindings(&env.config_path)?
    } else {
        false
    };
    let reloaded_herdr = Command::new(&herdr_bin)
        .args(["server", "reload-config"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    // 7. 安全更新 0600 .env 配置（保留已有 API Key 与用户其他键）
    let updated_env = update_env_file(
        &env.env_path,
        base_url.as_deref(),
        api_key.as_deref(),
        model.as_deref(),
        fallbacks.as_deref(),
    )?;

    Ok(HerdrRailInstallOutcome {
        status: inspect_status(env),
        installed_herdr,
        installed_plugin: true,
        updated_keybindings,
        updated_env,
        reloaded_herdr,
    })
}

pub fn handle(request: HelperRequest) -> Result<HelperResponse, HelperError> {
    let env = RailEnv::from_process();
    match request {
        HelperRequest::GetHerdrRailStatus => Ok(HelperResponse::HerdrRailStatus(inspect_status(&env))),
        HelperRequest::InstallHerdrRail {
            install_herdr,
            configure_keybindings,
            base_url,
            api_key,
            model,
            fallbacks,
        } => install(
            &env,
            install_herdr,
            configure_keybindings,
            base_url,
            api_key,
            model,
            fallbacks,
        )
        .map(HelperResponse::HerdrRailInstalled),
        _ => unreachable!("non-herdr-rail request dispatched to herdr_rail worker"),
    }
}
