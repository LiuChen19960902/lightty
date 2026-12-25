use serde::{Deserialize, Serialize};

fn pty_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    std::num::NonZeroU32::deserialize(d).map(std::num::NonZeroU32::get)
}

mod timestamp {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Decimal(String),
        Signed(i64),
        Unsigned(u64),
    }

    impl Wire {
        fn parse<E: Error>(self) -> Result<i128, E> {
            match self {
                Self::Decimal(s) => s.parse().map_err(E::custom),
                Self::Signed(n) => Ok(n.into()),
                Self::Unsigned(n) => Ok(n.into()),
            }
        }
    }

    pub fn serialize<S: Serializer>(n: &i128, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(n)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i128, D::Error> {
        Wire::deserialize(d)?.parse()
    }

    pub mod optional {
        use super::*;

        pub fn serialize<S: Serializer>(
            n: &Option<i128>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match n {
                Some(n) => super::serialize(n, serializer),
                None => serializer.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i128>, D::Error> {
            Option::<Wire>::deserialize(d)?.map(Wire::parse).transpose()
        }
    }
}

/// Validated Linux absolute path, guaranteed to start with '/' and contain no '\0' bytes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct GuestPosixPath(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Directory,
    SymlinkFile,
    SymlinkDirectory,
    BrokenSymlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirEntryItem {
    pub name: String,
    pub path: GuestPosixPath,
    pub kind: EntryKind,
    pub size: u64,
    #[serde(with = "timestamp")]
    pub mtime_ns: i128,
    pub readonly: bool,
    pub is_hidden: bool,
    pub symlink_target: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineEnding {
    Lf,
    Crlf,
    Mixed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TextLoadOutcome {
    Utf8 {
        content: String,
        line_ending: LineEnding,
        has_bom: bool,
        size: u64,
        #[serde(with = "timestamp")]
        mtime_ns: i128,
        mode: u32,
        readonly: bool,
    },
    LossyNonUtf8 {
        preview_content: String,
        detected_hint: String,
        size: u64,
        #[serde(with = "timestamp")]
        mtime_ns: i128,
    },
    Binary {
        size: u64,
        #[serde(with = "timestamp")]
        mtime_ns: i128,
    },
    TooLarge {
        size: u64,
        limit_bytes: u64,
        #[serde(with = "timestamp")]
        mtime_ns: i128,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HelperRequest {
    ListSshHosts,
    PtySpawn {
        #[serde(default)]
        remote: Option<crate::PtyRemote>,
        cwd: Option<GuestPosixPath>,
        cols: u16,
        rows: u16,
        #[serde(default, skip_serializing_if = "is_zero")]
        xpixel: u16,
        #[serde(default, skip_serializing_if = "is_zero")]
        ypixel: u16,
    },
    PtyResize {
        #[serde(deserialize_with = "pty_id")]
        pty_id: u32,
        cols: u16,
        rows: u16,
        #[serde(default, skip_serializing_if = "is_zero")]
        xpixel: u16,
        #[serde(default, skip_serializing_if = "is_zero")]
        ypixel: u16,
    },
    PtyClose {
        #[serde(deserialize_with = "pty_id")]
        pty_id: u32,
    },
    GetEnvInfo,
    ListDir {
        path: GuestPosixPath,
        include_hidden: bool,
    },
    StatPath {
        path: GuestPosixPath,
    },
    ReadTextFile {
        path: GuestPosixPath,
        #[serde(default = "default_editable_bytes")]
        max_editable_bytes: u64,
    },
    WriteTextFile {
        path: GuestPosixPath,
        content: String,
        line_ending: LineEnding,
        has_bom: bool,
        #[serde(default, with = "timestamp::optional")]
        expected_mtime_ns: Option<i128>,
        expected_size: Option<u64>,
        force_overwrite: bool,
    },
    CreateEntry {
        path: GuestPosixPath,
        is_dir: bool,
    },
    RenameEntry {
        from: GuestPosixPath,
        to: GuestPosixPath,
    },
    DeleteEntry {
        path: GuestPosixPath,
        recursive: bool,
    },
    /// Idempotent watch-set reconciliation: converges the active NonRecursive inotify watches to `dirs`.
    SyncWatches {
        dirs: Vec<GuestPosixPath>,
    },
    /// Validates preview boundaries and starts streaming 64 KiB `StreamChunk` payloads, supporting offset/length slicing for video Range seeks.
    OpenPreviewStream {
        preview_root: GuestPosixPath,
        relative_path: String,
        #[serde(default)]
        offset: u64,
        #[serde(default)]
        max_bytes: Option<u64>,
    },
    /// Queries branch and changed-file list for the Git repository containing `path` (`is_repo=false` outside a repo).
    GitStatus {
        path: GuestPosixPath,
    },
    /// Reads a single file's unified Git diff (supports staged, worktree, and untracked files).
    GitDiff {
        repo_root: GuestPosixPath,
        rel_path: String,
        #[serde(default)]
        staged: bool,
        #[serde(default)]
        untracked: bool,
    },
    /// Stages a binary image from the host clipboard or drag-and-drop into a temp file for terminals and herdr.
    StageTempFile {
        ext: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        data: Vec<u8>,
    },
    /// Fetches or incrementally refreshes the AI agent behavior audit summary (stripping large tool-argument bodies).
    UsageAuditSummary {
        #[serde(default)]
        force_refresh: bool,
    },
    /// Fetches full argument details for a single tool call.
    UsageAuditToolDetail {
        id: String,
    },
    /// Runs full-text search across all tool calls (including full arguments) and returns matching IDs.
    UsageAuditSearch {
        query: String,
    },
    /// Fetches or incrementally refreshes the Root Token usage and cache-cooldown snapshot.
    UsageRootTokens {
        #[serde(default)]
        force_refresh: bool,
    },
    /// Inspects herdr, herdr-rail plugin, keybindings, and non-secret translation config status.
    GetHerdrRailStatus,
    /// Installs/updates herdr (optional) and the embedded herdr-rail plugin into standard XDG user directories.
    InstallHerdrRail {
        #[serde(default = "default_true")]
        install_herdr: bool,
        #[serde(default = "default_true")]
        configure_keybindings: bool,
        #[serde(default)]
        base_url: Option<String>,
        #[serde(default)]
        api_key: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        fallbacks: Option<String>,
    },
    /// Reads non-secret Lightty workbench, Claude audit, and canvas image/video provider settings.
    GetLighttySettings,
    /// Atomically updates ~/.config/lightty/canvas-providers.json and config.json (0600) while preserving untouched secrets and MCP servers.
    SaveLighttySettings(SaveLighttySettingsInput),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HelperError {
    NotFound {
        path: String,
    },
    PermissionDenied {
        path: String,
    },
    AlreadyExists {
        path: String,
    },
    PreviewAccessForbidden {
        reason: String,
    },
    WriteConflict {
        #[serde(with = "timestamp")]
        current_mtime_ns: i128,
        current_size: u64,
    },
    Io {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum HelperEvent {
    PtyCwdChanged {
        #[serde(deserialize_with = "pty_id")]
        pty_id: u32,
        cwd: GuestPosixPath,
    },
    PtyExited {
        #[serde(deserialize_with = "pty_id")]
        pty_id: u32,
        exit_code: Option<i32>,
        signal: Option<i32>,
    },
    FsChanged {
        dirs: Vec<GuestPosixPath>,
        paths: Vec<GuestPosixPath>,
    },
    HerdrFocusChanged {
        cwd: GuestPosixPath,
        workspace_label: Option<String>,
    },
}

pub const DEFAULT_EDITABLE_BYTES: u64 = 5 * 1024 * 1024;
pub const MAX_STAGED_IMAGE_BYTES: usize = 16 * 1024 * 1024;

fn is_zero(value: &u16) -> bool {
    *value == 0
}

fn default_editable_bytes() -> u64 {
    DEFAULT_EDITABLE_BYTES
}

fn default_true() -> bool {
    true
}

impl TryFrom<String> for GuestPosixPath {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if !value.starts_with('/') || value.contains('\0') {
            return Err("requires an absolute Linux path without NUL bytes");
        }
        Ok(Self(value))
    }
}

impl TryFrom<&str> for GuestPosixPath {
    type Error = &'static str;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.to_owned().try_into()
    }
}

impl GuestPosixPath {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<std::path::Path> for GuestPosixPath {
    fn as_ref(&self) -> &std::path::Path {
        std::path::Path::new(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvInfo {
    pub uid: u32,
    pub home: GuestPosixPath,
    pub default_root: GuestPosixPath,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteOutcome {
    pub size: u64,
    #[serde(with = "timestamp")]
    pub mtime_ns: i128,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitChangeItem {
    pub path: GuestPosixPath,
    pub rel_path: String,
    pub index_status: String,
    pub worktree_status: String,
    pub old_rel_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStatusOutcome {
    pub is_repo: bool,
    pub repo_root: Option<GuestPosixPath>,
    pub branch: Option<String>,
    pub entries: Vec<GitChangeItem>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitDiffOutcome {
    pub diff: String,
    pub is_binary: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HerdrRailStatusOutcome {
    pub missing_deps: Vec<String>,
    pub herdr_installed: bool,
    pub herdr_bin: Option<String>,
    pub herdr_version: Option<String>,
    pub plugin_installed: bool,
    pub plugin_source: Option<String>,
    pub keybindings_configured: bool,
    pub config_path: String,
    pub install_dir: String,
    pub env_path: String,
    pub env_configured: bool,
    pub base_url: String,
    pub model: String,
    pub fallbacks: String,
    pub has_api_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HerdrRailInstallOutcome {
    pub status: HerdrRailStatusOutcome,
    pub installed_herdr: bool,
    pub installed_plugin: bool,
    pub updated_keybindings: bool,
    pub updated_env: bool,
    pub reloaded_herdr: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanvasMcpAgentStatus {
    pub id: String,
    pub name: String,
    pub config_path: String,
    pub detected: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LighttySettingsOutcome {
    pub canvas_providers_path: String,
    pub config_path: String,
    pub image_base_url: String,
    pub image_model: String,
    pub has_image_api_key: bool,
    pub video_base_url: String,
    pub video_model: String,
    pub has_video_api_key: bool,
    pub default_image_provider: String,
    pub default_video_provider: String,
    #[serde(default)]
    pub canvas_mcp_bin: String,
    #[serde(default)]
    pub canvas_mcp_agents: Vec<CanvasMcpAgentStatus>,
    pub default_root: String,
    pub claude_dir: String,
    pub singbox_log: String,
    pub singbox_expected_tag: String,
    pub browser_wrapper: String,
    pub monthly_fixed_cost_usd: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveLighttySettingsInput {
    #[serde(default)]
    pub image_base_url: Option<String>,
    #[serde(default)]
    pub image_api_key: Option<String>,
    #[serde(default)]
    pub image_model: Option<String>,
    #[serde(default)]
    pub video_base_url: Option<String>,
    #[serde(default)]
    pub video_api_key: Option<String>,
    #[serde(default)]
    pub video_model: Option<String>,
    #[serde(default)]
    pub default_image_provider: Option<String>,
    #[serde(default)]
    pub default_video_provider: Option<String>,
    #[serde(default)]
    pub canvas_mcp_agents: Option<Vec<String>>,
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
    pub monthly_fixed_cost_usd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum HelperResponse {
    SshHosts {
        hosts: Vec<crate::SshHostInfo>,
        mosh_available: bool,
    },
    PtySpawned {
        #[serde(deserialize_with = "pty_id")]
        pty_id: u32,
        shell: String,
        cwd: GuestPosixPath,
    },
    EnvInfo(EnvInfo),
    DirList {
        entries: Vec<DirEntryItem>,
    },
    Stat {
        entry: Option<DirEntryItem>,
    },
    TextLoaded(TextLoadOutcome),
    TextWritten(WriteOutcome),
    Ack,
    StreamOpened {
        size: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total_size: Option<u64>,
        mime_hint: Option<String>,
    },
    GitStatus(GitStatusOutcome),
    GitDiff(GitDiffOutcome),
    TempFileStaged {
        path: GuestPosixPath,
    },
    /// Large JSON payload for usage dashboards (automatically sent as a streaming attachment when exceeding single-frame limits).
    JsonPayload {
        json: String,
    },
    HerdrRailStatus(HerdrRailStatusOutcome),
    HerdrRailInstalled(HerdrRailInstallOutcome),
    LighttySettings(LighttySettingsOutcome),
    Error(HelperError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_messages_roundtrip_with_nonzero_ids() {
        fn check<T: Serialize + serde::de::DeserializeOwned + Eq + std::fmt::Debug>(value: T) {
            let mut json = serde_json::to_value(&value).unwrap();
            assert_eq!(serde_json::from_value::<T>(json.clone()).unwrap(), value);
            if let Some(id) = json.get_mut("pty_id") {
                *id = 0.into();
                assert!(serde_json::from_value::<T>(json).is_err());
            }
        }
        let cwd = GuestPosixPath::try_from("/workspace").unwrap();
        check(HelperRequest::PtySpawn {
            remote: None,
            cwd: Some(cwd.clone()),
            cols: 90,
            rows: 25,
            xpixel: 900,
            ypixel: 500,
        });
        check(HelperRequest::PtySpawn {
            remote: None,
            cwd: None,
            cols: 80,
            rows: 24,
            xpixel: 0,
            ypixel: 0,
        });
        check(HelperRequest::PtyResize {
            pty_id: 1,
            cols: 120,
            rows: 30,
            xpixel: 1080,
            ypixel: 600,
        });
        check(HelperRequest::StageTempFile {
            ext: "png".into(),
            data: vec![],
        });
        check(HelperResponse::TempFileStaged {
            path: GuestPosixPath::try_from("/tmp/lightty-0/clipboard/a.png").unwrap(),
        });
        check(HelperRequest::PtyClose { pty_id: 1 });
        check(HelperEvent::PtyCwdChanged {
            pty_id: 1,
            cwd: cwd.clone(),
        });
        check(HelperResponse::PtySpawned {
            pty_id: 1,
            shell: "/bin/bash".into(),
            cwd,
        });
        check(HelperEvent::PtyExited {
            pty_id: 1,
            exit_code: Some(3),
            signal: None,
        });
        check(HelperEvent::PtyExited {
            pty_id: 1,
            exit_code: None,
            signal: Some(1),
        });
        check(HelperEvent::HerdrFocusChanged {
            cwd: GuestPosixPath::try_from("/workspace").unwrap(),
            workspace_label: Some("workspace".into()),
        });
        check(HelperEvent::HerdrFocusChanged {
            cwd: GuestPosixPath::try_from("/").unwrap(),
            workspace_label: None,
        });
    }

    #[test]
    fn posix_paths_are_checked_at_both_boundaries() {
        for bad in ["", "x", "C:\\a", "/abc\0def", "\0/"] {
            assert!(GuestPosixPath::try_from(bad).is_err());
            let json = serde_json::json!({"op":"stat_path","path":bad});
            assert!(serde_json::from_value::<HelperRequest>(json).is_err());
        }
        for path in ["/", "/workspace", "//a/../b", "/with space/😀\n"] {
            let guest = GuestPosixPath::try_from(path).unwrap();
            assert_eq!(serde_json::to_value(&guest).unwrap(), path);
            assert_eq!(guest.as_str(), path);
        }
    }

    #[test]
    fn read_defaults_to_five_mib() {
        let req: HelperRequest =
            serde_json::from_str(r#"{"op":"read_text_file","path":"/a"}"#).unwrap();
        assert!(matches!(
            req,
            HelperRequest::ReadTextFile {
                max_editable_bytes: 5_242_880,
                ..
            }
        ));
    }

    #[test]
    fn tagged_responses_roundtrip_without_timestamp_rounding() {
        let path = GuestPosixPath::try_from("/").unwrap();
        let time = 1_800_000_000_000_000_001;
        let values = [
            HelperResponse::EnvInfo(EnvInfo {
                uid: 0,
                home: path.clone(),
                default_root: path,
            }),
            HelperResponse::Stat { entry: None },
            HelperResponse::DirList { entries: vec![] },
            HelperResponse::TextWritten(WriteOutcome {
                size: 10,
                mtime_ns: time,
            }),
            HelperResponse::TextLoaded(TextLoadOutcome::Binary {
                size: 1,
                mtime_ns: -22,
            }),
            HelperResponse::StreamOpened {
                size: 0,
                total_size: Some(0),
                mime_hint: None,
            },
            HelperResponse::Ack,
            HelperResponse::Error(HelperError::WriteConflict {
                current_size: 1,
                current_mtime_ns: time,
            }),
            HelperResponse::HerdrRailStatus(HerdrRailStatusOutcome {
                missing_deps: vec![],
                herdr_installed: true,
                herdr_bin: Some("/home/u/.local/bin/herdr".into()),
                herdr_version: Some("herdr 0.9.5".into()),
                plugin_installed: true,
                plugin_source: Some("local:/home/u/.local/share/herdr-rail".into()),
                keybindings_configured: true,
                config_path: "/home/u/.config/herdr/config.toml".into(),
                install_dir: "/home/u/.local/share/herdr-rail".into(),
                env_path: "/home/u/.config/polyglot-llm/.env".into(),
                env_configured: true,
                base_url: "https://api.example.com/v1".into(),
                model: "gpt-4.1-mini".into(),
                fallbacks: String::new(),
                has_api_key: true,
            }),
        ];
        for value in values {
            let json = serde_json::to_vec(&value).unwrap();
            assert_eq!(
                serde_json::from_slice::<HelperResponse>(&json).unwrap(),
                value
            );
        }
    }
}
