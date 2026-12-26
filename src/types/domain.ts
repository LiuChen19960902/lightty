import type { Text } from "@codemirror/state";

export interface Distro {
  guid: string;
  name: string;
  version: number;
  default_uid: number;
  is_default: boolean;
  is_system_distro: boolean;
  running: boolean;
}
export interface EnvInfo {
  uid: number;
  home: string;
  default_root: string;
}
export type Ready = {
  kind: "Ready";
  distro: string;
  envInfo: EnvInfo;
  spaces: ProjectSpace[];
  space: ProjectSpace;
};
export type DistroSessionState =
  | { kind: "Idle" | "Discovering" | "NoDistros" }
  | { kind: "AllStopped"; distros: Distro[] }
  | { kind: "Connecting"; distro: string; isBooting: boolean }
  | Ready
  | { kind: "Error"; distro?: string; message: string };

export type EntryKind =
  "directory" | "symlink_directory" | "file" | "symlink_file" | "broken_symlink" | "other";
export interface Stamp {
  size: number;
  mtime_ns: string;
}
export interface DirEntryItem extends Stamp {
  path: string;
  name: string;
  kind: EntryKind;
  readonly: boolean;
  is_hidden: boolean;
  symlink_target: string | null;
}
export interface DirCacheEntry {
  status: "loading" | "loaded" | "error";
  entries: DirEntryItem[];
  error?: string;
}
export type VisibleTreeRow =
  { depth: number; path: string; entry: DirEntryItem } | { depth: number; path: string; message: string };
export type LineEnding = "lf" | "crlf" | "mixed";
export type TextMetadata = Stamp &
  (
    | { status: "utf8"; line_ending: LineEnding; has_bom: boolean; mode: number; readonly: boolean }
    | { status: "lossy_non_utf8"; detected_hint: string }
    | { status: "binary" }
    | { status: "too_large"; limit_bytes: number }
  );
export type TextLoad = TextMetadata &
  (
    | { status: "utf8"; content: string }
    | { status: "lossy_non_utf8"; preview_content: string }
    | { status: "binary" | "too_large" }
  );
export type PreviewKind = "html" | "svg" | "image" | "video" | "markdown";
export type PreviewSession = { token: string; url: string; preview_root: string };
export type ViewMode = "edit" | "split" | "preview";
export type TabId = number;
export interface GitChangeItem {
  path: string;
  rel_path: string;
  index_status: string;
  worktree_status: string;
  old_rel_path: string | null;
}
export interface GitStatusData {
  is_repo: boolean;
  repo_root: string | null;
  branch: string | null;
  entries: GitChangeItem[];
  truncated: boolean;
}
export interface DiffData {
  repoRoot: string;
  relPath: string;
  staged: boolean;
  untracked: boolean;
  status: string;
  diff: string;
  isBinary: boolean;
  truncated: boolean;
  loading: boolean;
  error?: string;
  layout: "unified" | "split";
}
export interface ServicePreviewData {
  url: string;
  nonce: number;
}
export interface CanvasTabData {
  canvasPath: string;
  followRoot: boolean;
  nonce: number;
}
export interface Tab {
  target: string;
  id: TabId;
  path: string;
  meta: TextMetadata;
  text: Text;
  saved: Text;
  ending: LineEnding;
  isDirty: boolean;
  hasDiskConflict: boolean;
  saving: boolean;
  generation: number;
  rev: number;
  mode: ViewMode;
  preview?: PreviewKind;
  diff?: DiffData;
  service?: ServicePreviewData;
  canvas?: CanvasTabData;
}

export type FsChanged = { distro: string; event: "fs_changed"; dirs: string[]; paths: string[] };
export type HerdrFocusChanged = {
  distro: string;
  event: "herdr_focus_changed";
  cwd: string;
  workspace_label: string | null;
};
export type PtyInfo = { pty_id: number; cwd: string; shell: string };
export type PtyCwdChanged = { distro: string; event: "pty_cwd_changed"; pty_id: number; cwd: string };
export type PtyExited = {
  event: "pty_exited";
  distro: string;
  pty_id: number;
  exit_code: number | null;
  signal: number | null;
};
export type Remote = { host: string; transport: "mosh" | "ssh" };
export type SshHost = { alias: string; user: string | null; port: number | null };
export type RemoteConnection =
  { kind: "connecting" } | { kind: "offline"; reason: string } | { kind: "online"; env: EnvInfo };
export type TerminalTab = {
  remote?: Remote & { tmux_session: string | null };
  defaultCwd?: boolean;
  attention?: boolean;
  id: number;
  cwd: string;
  title: string;
  state: { kind: "starting" } | { kind: "live"; info: PtyInfo } | { kind: "exited"; reason: string };
};

export interface ProjectSpace {
  target: string;
  remote?: Remote;
  defaultRoot?: boolean;
  id: number;
  name: string;
  rootPath: string;
  activated: boolean;
  cache: Map<string, DirCacheEntry>;
  expandedDirs: Set<string>;
  rows: VisibleTreeRow[];
  selected?: DirEntryItem;
  scrollTargetPath?: string;
  scrollTargetSeq?: number;
  treeOffset: number;
  showHidden: boolean;
  followFocus: boolean;
  sidebarView: "files" | "git";
  gitStatus?: GitStatusData;
  gitLoading: boolean;
  gitError?: string;
  sidebarCollapsed: boolean;
  tabs: Tab[];
  activeId?: number;
  openSequence: number;
  inspectorCollapsed: boolean;
  terminals: TerminalTab[];
  activeTerminalId?: number;
}

export interface GitDiffOutcome {
  diff: string;
  is_binary: boolean;
  truncated: boolean;
}
export interface HerdrRailStatus {
  missing_deps: string[];
  herdr_installed: boolean;
  herdr_bin: string | null;
  herdr_version: string | null;
  plugin_installed: boolean;
  plugin_source: string | null;
  keybindings_configured: boolean;
  config_path: string;
  install_dir: string;
  env_path: string;
  env_configured: boolean;
  base_url: string;
  model: string;
  fallbacks: string;
  has_api_key: boolean;
}
export interface HerdrRailInstallOutcome {
  status: HerdrRailStatus;
  installed_herdr: boolean;
  installed_plugin: boolean;
  updated_keybindings: boolean;
  updated_env: boolean;
  reloaded_herdr: boolean;
}
export interface HerdrRailInstallInput {
  installHerdr: boolean;
  configureKeybindings: boolean;
  baseUrl?: string;
  apiKey?: string;
  model?: string;
  fallbacks?: string;
}
export interface CanvasMcpAgentStatus {
  id: string;
  name: string;
  config_path: string;
  detected: boolean;
  enabled: boolean;
}
export interface LighttySettings {
  canvas_providers_path: string;
  config_path: string;
  image_base_url: string;
  image_model: string;
  has_image_api_key: boolean;
  video_base_url: string;
  video_model: string;
  has_video_api_key: boolean;
  default_image_provider: string;
  default_video_provider: string;
  canvas_mcp_bin: string;
  canvas_mcp_agents: CanvasMcpAgentStatus[];
  default_root: string;
  claude_dir: string;
  singbox_log: string;
  singbox_expected_tag: string;
  browser_wrapper: string;
  monthly_fixed_cost_usd: string;
}
export interface SaveLighttySettingsInput {
  imageBaseUrl?: string;
  imageApiKey?: string;
  imageModel?: string;
  videoBaseUrl?: string;
  videoApiKey?: string;
  videoModel?: string;
  defaultImageProvider?: string;
  defaultVideoProvider?: string;
  canvasMcpAgents?: string[];
  defaultRoot?: string;
  claudeDir?: string;
  singboxLog?: string;
  singboxExpectedTag?: string;
  browserWrapper?: string;
  monthlyFixedCostUsd?: string;
}

export interface Operations {
  list_ssh_hosts: [Record<string, never>, { result: "ssh_hosts"; hosts: SshHost[]; mosh_available: boolean }];
  list_dir: [{ path: string; include_hidden: boolean }, { result: "dir_list"; entries: DirEntryItem[] }];
  stat_path: [{ path: string }, { result: "stat"; entry: DirEntryItem | null }];
  read_text_file: [{ path: string }, { result: "text_loaded" } & TextLoad];
  write_text_file: [
    {
      path: string;
      content: string;
      line_ending: LineEnding;
      has_bom: boolean;
      expected_size: number;
      expected_mtime_ns: string;
      force_overwrite: boolean;
    },
    { result: "text_written" } & Stamp,
  ];
  sync_watches: [{ dirs: string[] }, Ack];
  create_entry: [{ path: string; is_dir: boolean }, Ack];
  rename_entry: [{ from: string; to: string }, Ack];
  delete_entry: [{ path: string; recursive: boolean }, Ack];
  git_status: [{ path: string }, { result: "git_status" } & GitStatusData];
  git_diff: [
    { repo_root: string; rel_path: string; staged: boolean; untracked: boolean },
    { result: "git_diff"; diff: string; is_binary: boolean; truncated: boolean },
  ];
  get_herdr_rail_status: [Record<string, never>, { result: "herdr_rail_status" } & HerdrRailStatus];
  install_herdr_rail: [
    {
      install_herdr: boolean;
      configure_keybindings: boolean;
      base_url?: string;
      api_key?: string;
      model?: string;
      fallbacks?: string;
    },
    { result: "herdr_rail_installed" } & HerdrRailInstallOutcome,
  ];
  get_lightty_settings: [Record<string, never>, { result: "lightty_settings" } & LighttySettings];
  save_lightty_settings: [
    {
      image_base_url?: string;
      image_api_key?: string;
      image_model?: string;
      video_base_url?: string;
      video_api_key?: string;
      video_model?: string;
      default_image_provider?: string;
      default_video_provider?: string;
      canvas_mcp_agents?: string[];
      default_root?: string;
      claude_dir?: string;
      singbox_log?: string;
      singbox_expected_tag?: string;
      browser_wrapper?: string;
      monthly_fixed_cost_usd?: string;
    },
    { result: "lightty_settings" } & LighttySettings,
  ];
}
type Ack = { result: "ack" };
export type HelperFailure = { result: "error" } & (
  | { kind: "write_conflict"; current_size: number; current_mtime_ns: string }
  | { kind: "already_exists" | "not_found" | "permission_denied"; path: string }
  | { kind: "io"; message: string }
  | { kind: "preview_access_forbidden"; reason: string }
);
