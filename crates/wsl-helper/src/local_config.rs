use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Optional per-machine local settings read from `~/.config/lightty/config.json`
/// (or `LIGHTTY_CONFIG_PATH`), overridden by explicit `LIGHTTY_*` environment variables.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalConfig {
    #[serde(default)]
    pub default_root: Option<String>,
    #[serde(default)]
    pub claude_dir: Option<String>,
    #[serde(default)]
    pub singbox_log: Option<String>,
    #[serde(default)]
    pub singbox_expected_tag: Option<String>,
    #[serde(default)]
    pub browser_wrapper: Option<String>,
    #[serde(default)]
    pub monthly_fixed_cost_usd: Option<f64>,
    #[serde(default)]
    pub canvas_default_provider: Option<String>,
}

fn non_empty_trimmed(val: Option<&str>) -> Option<String> {
    val.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl LocalConfig {
    /// Loads optional local settings from a specific JSON path.
    /// Missing or malformed files return `LocalConfig::default()`.
    pub fn load_from_path(path: &Path) -> Self {
        let Ok(raw) = std::fs::read(path) else {
            return Self::default();
        };
        let Ok(mut cfg) = serde_json::from_slice::<Self>(&raw) else {
            return Self::default();
        };
        cfg.default_root = non_empty_trimmed(cfg.default_root.as_deref());
        cfg.claude_dir = non_empty_trimmed(cfg.claude_dir.as_deref());
        cfg.singbox_log = non_empty_trimmed(cfg.singbox_log.as_deref());
        cfg.singbox_expected_tag = non_empty_trimmed(cfg.singbox_expected_tag.as_deref());
        cfg.browser_wrapper = non_empty_trimmed(cfg.browser_wrapper.as_deref());
        cfg.monthly_fixed_cost_usd = cfg
            .monthly_fixed_cost_usd
            .filter(|v| v.is_finite() && *v > 0.0);
        cfg.canvas_default_provider = non_empty_trimmed(cfg.canvas_default_provider.as_deref());
        cfg
    }

    /// Loads optional local settings from `LIGHTTY_CONFIG_PATH` or `$HOME/.config/lightty/config.json`.
    pub fn load_default() -> Self {
        let path = std::env::var_os("LIGHTTY_CONFIG_PATH")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                crate::usage_time::home_dir_path().join(".config/lightty/config.json")
            });
        Self::load_from_path(&path)
    }

    /// Resolves a string setting with explicit override winning over config file value.
    pub fn resolve_str<'a>(
        override_val: Option<&'a str>,
        config_val: Option<&'a str>,
    ) -> Option<String> {
        non_empty_trimmed(override_val).or_else(|| non_empty_trimmed(config_val))
    }

    /// Resolves a string setting from an environment variable with fallback to the local config file.
    pub fn resolve_env_str(env_key: &str, config_val: Option<&str>) -> Option<String> {
        let env_val = std::env::var(env_key).ok();
        Self::resolve_str(env_val.as_deref(), config_val)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn loads_valid_config_tolerates_missing_or_malformed_and_prefers_env_override() {
        let dir = tempfile::tempdir().unwrap();

        // Missing file returns empty defaults
        let missing = LocalConfig::load_from_path(&dir.path().join("missing.json"));
        assert_eq!(missing, LocalConfig::default());

        // Malformed JSON returns empty defaults without panicking
        let broken = dir.path().join("broken.json");
        fs::write(&broken, "{ not valid json").unwrap();
        assert_eq!(LocalConfig::load_from_path(&broken), LocalConfig::default());

        // Valid JSON populates fields and trims blank values
        let cfg_path = dir.path().join("config.json");
        fs::write(
            &cfg_path,
            r#"{
                "defaultRoot": "/srv/projects",
                "claudeDir": "/home/demo/.claude",
                "singboxLog": "/home/demo/.local/state/sing-box.log",
                "singboxExpectedTag": "isolated-out",
                "browserWrapper": "/opt/safe/chromium",
                "monthlyFixedCostUsd": 22.5,
                "canvasDefaultProvider": "mcp:img-gen"
            }"#,
        )
        .unwrap();
        let loaded = LocalConfig::load_from_path(&cfg_path);
        assert_eq!(loaded.default_root.as_deref(), Some("/srv/projects"));
        assert_eq!(loaded.claude_dir.as_deref(), Some("/home/demo/.claude"));
        assert_eq!(
            loaded.singbox_log.as_deref(),
            Some("/home/demo/.local/state/sing-box.log")
        );
        assert_eq!(loaded.singbox_expected_tag.as_deref(), Some("isolated-out"));
        assert_eq!(loaded.browser_wrapper.as_deref(), Some("/opt/safe/chromium"));
        assert_eq!(loaded.monthly_fixed_cost_usd, Some(22.5));
        assert_eq!(loaded.canvas_default_provider.as_deref(), Some("mcp:img-gen"));

        // Explicit non-empty override wins; blank override falls back to config
        assert_eq!(
            LocalConfig::resolve_str(Some("/override"), loaded.default_root.as_deref()).as_deref(),
            Some("/override")
        );
        assert_eq!(
            LocalConfig::resolve_str(Some("   "), loaded.default_root.as_deref()).as_deref(),
            Some("/srv/projects")
        );
        assert_eq!(LocalConfig::resolve_str(None, Some("  ")), None);
    }
}
