import { Text } from "@codemirror/state";
import { Channel, invoke } from "@tauri-apps/api/core";
import { isVideoPath } from "../canvas/types.ts";
import { loadLang, msg, type Lang } from "../i18n.ts";
import type {
  DirCacheEntry,
  DirEntryItem,
  Distro,
  DistroSessionState,
  EnvInfo,
  FsChanged,
  GitChangeItem,
  HelperFailure,
  HerdrFocusChanged,
  HerdrRailInstallInput,
  LineEnding,
  Operations,
  PreviewKind,
  ProjectSpace,
  PtyCwdChanged,
  Ready,
  Remote,
  RemoteConnection,
  SaveLighttySettingsInput,
  Stamp,
  Tab,
  TerminalTab,
  TextLoad,
  VisibleTreeRow,
} from "../types/domain";

export const basename = (path: string) => path.split("/").at(-1) || "/";
export const parent = (path: string) => path.slice(0, path.lastIndexOf("/")) || "/";
const join = (dir: string, name: string) => (dir === "/" ? "" : dir) + "/" + name;
export const within = (path: string, root: string) =>
  root === "/" || path === root || path.startsWith(root + "/");
export const isDir = (e: DirEntryItem) => e.kind === "directory" || e.kind === "symlink_directory";
export const writable = (tab: Tab) => tab.meta.status === "utf8" && !tab.meta.readonly;
export const sizeLabel = (n: number) =>
  n < 1024 ? n + " B" : n < 1048576 ? (n / 1024).toFixed(1) + " KiB" : (n / 1048576).toFixed(2) + " MiB";
export const extension = (path: string) => basename(path).split(".").at(-1)!.toLowerCase();

export function paneWidths(width: number, sidebar: number | null, inspector: number | null) {
  const available = width - 240;
  const tree =
    sidebar === null ? 0 : Math.max(180, Math.min(sidebar, available - (inspector === null ? 0 : 300)));
  const dock = inspector === null ? 0 : Math.max(300, Math.min(inspector, available - tree));
  return { tree, dock };
}

export function absolutePath(path: string, lang: Lang = "en") {
  const m = msg(lang);
  if (!path.startsWith("/") || path.includes("\0")) throw new Error(m.errLinuxAbsPath);
  if (path.split("/").some((part) => part === "." || part === ".."))
    throw new Error(m.errNoDotSegments);
  return path.replace(/\/+/g, "/").replace(/\/$/, "") || "/";
}

export function oscDirectory(value: string) {
  if (!/^file:\/\//i.test(value)) return;
  try {
    return absolutePath(decodeURIComponent(new URL(value).pathname));
  } catch {
    return;
  }
}

const LOCAL_SERVICE_HOSTS = new Set(["127.0.0.1", "localhost", "::1", "[::1]"]);

export function normalizeLocalServiceUrl(raw: string, lang: Lang = "en"): string {
  const m = msg(lang);
  const input = raw.trim();
  if (!input) throw new Error(m.errEmptyServiceUrl);
  let candidate = input;
  const portMatch = /^:?(\d{1,5})([/?#].*)?$/.exec(input);
  if (portMatch) {
    const port = Number(portMatch[1]);
    if (port < 1 || port > 65535) throw new Error(m.errPortRange);
    candidate = `http://127.0.0.1:${port}${portMatch[2] ?? "/"}`;
  } else if (!/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(input)) {
    candidate = "http://" + input;
  }
  let url: URL;
  try {
    url = new URL(candidate);
  } catch {
    throw new Error(m.errInvalidServiceUrl);
  }
  if (!["http:", "https:"].includes(url.protocol)) {
    throw new Error(m.errHttpOnlyService);
  }
  if (url.username || url.password) {
    throw new Error(m.errNoServiceAuth);
  }
  if (!LOCAL_SERVICE_HOSTS.has(url.hostname.toLowerCase())) {
    throw new Error(m.errLocalhostOnly);
  }
  return url.href;
}

export function isLocalServiceUrl(raw: string): boolean {
  if (!/^https?:\/\//i.test(raw.trim())) return false;
  try {
    normalizeLocalServiceUrl(raw);
    return true;
  } catch {
    return false;
  }
}

export function servicePreviewLabel(url: string, lang: Lang = "en"): string {
  if (!url) return msg(lang).servicePreview;
  try {
    const parsed = new URL(url);
    return parsed.host + (parsed.pathname && parsed.pathname !== "/" ? parsed.pathname : "");
  } catch {
    return url;
  }
}

export function sshTarget(input: string, lang: Lang = "en") {
  const host = input.trim();
  if (host.length > 128 || !/^[A-Za-z0-9._][A-Za-z0-9._-]*(?:@[A-Za-z0-9._][A-Za-z0-9._-]*)?$/.test(host))
    throw new Error(msg(lang).errInvalidSshTarget);
  return host;
}

export function normalizeStoredTz(raw: string | null | undefined, fallback: string): string {
  const value = (raw ?? "").trim();
  if (!value || value.length > 64) return fallback;
  if (value === "local") return "local";
  if (value === "bj") return "Asia/Shanghai";
  if (value === "la") return "America/Los_Angeles";
  if (!/^[A-Za-z0-9_./+-]+$/.test(value)) return fallback;
  try {
    new Intl.DateTimeFormat("en-US", { timeZone: value });
    return value;
  } catch {
    return fallback;
  }
}
function projectSpace(
  id: number,
  rootPath: string,
  name: string,
  distro: string,
  remote?: Remote,
  defaultRoot = false,
  followFocus = true,
): ProjectSpace {
  return {
    id,
    rootPath,
    name,
    target: remote ? "ssh://" + distro + "/" + remote.host : distro,
    remote,
    defaultRoot,
    activated: false,
    cache: new Map(),
    expandedDirs: new Set(),
    rows: [],
    treeOffset: 0,
    showHidden: false,
    followFocus,
    sidebarView: "files",
    gitLoading: false,
    sidebarCollapsed: false,
    tabs: [],
    openSequence: 0,
    inspectorCollapsed: false,
    terminals: [],
  };
}

export function startupDistro(distros: Distro[], last: string | null) {
  const running = distros.filter((d) => d.running && !d.is_system_distro);
  return running.find((d) => d.name === last) ?? running.find((d) => d.is_default) ?? running[0];
}

export function projectTree(
  root: string,
  cache: Map<string, DirCacheEntry>,
  expanded: Set<string>,
  lang: Lang = "en",
) {
  const m = msg(lang);
  const rows: VisibleTreeRow[] = [];
  function add(path: string, depth: number) {
    const dir = cache.get(path);
    if (dir?.status === "error" || !dir?.entries.length) {
      rows.push({ depth, path, message: dir?.error ?? (dir?.status === "loaded" ? m.emptyFolder : m.loading) });
      return;
    }
    for (const entry of dir.entries) {
      rows.push({ depth, path: entry.path, entry });
      if (isDir(entry) && expanded.has(entry.path)) add(entry.path, depth + 1);
    }
  }
  add(root, 0);
  return rows;
}

export function watchDirs(root: string, expanded: Set<string>, paths: string[], background: string[] = []) {
  return [...new Set([root, ...paths.map(parent), ...expanded, ...background.map(parent)])].slice(0, 256);
}

function closingImpact(spaces: ProjectSpace[], lang: Lang = "en") {
  const dirty = spaces.flatMap((s) => s.tabs).filter((t) => t.isDirty).length;
  const live = spaces.flatMap((s) => s.terminals).filter((t) => t.state.kind !== "exited").length;
  return msg(lang).closingImpact(live, dirty);
}

export function previewKind(path: string): PreviewKind | undefined {
  const ext = extension(path);
  if (["html", "htm"].includes(ext)) return "html";
  if (["md", "markdown", "mdx"].includes(ext)) return "markdown";
  if (ext === "svg") return "svg";
  if (isVideoPath(path)) return "video";
  if (["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "avif"].includes(ext)) return "image";
}

export function imageURL(src: string, sessionURL: string) {
  const base = new URL(sessionURL);
  const prefix = base.pathname.split("/").slice(0, 3).join("/") + "/";
  if (!src || src.startsWith("//") || src.includes("\\") || /^[a-z][\w+.-]*:/i.test(src)) return "";
  try {
    const url = new URL(src.startsWith("/") ? prefix + src.slice(1) : src, base);
    return url.origin === base.origin && url.pathname.startsWith(prefix) ? url.href : "";
  } catch {
    return "";
  }
}

class RequestFailure extends Error {
  kind: HelperFailure["kind"];
  constructor(e: HelperFailure, lang: Lang = "en") {
    const m = msg(lang);
    const failureLabels = {
      not_found: m.failureNotFound,
      permission_denied: m.failurePermissionDenied,
      already_exists: m.failureAlreadyExists,
    };
    super(
      e.kind === "io"
        ? e.message
        : e.kind === "preview_access_forbidden"
          ? e.reason
          : e.kind === "write_conflict"
            ? m.failureWriteConflict
            : failureLabels[e.kind] + " · " + e.path,
    );
    this.kind = e.kind;
  }
}
const describe = (e: unknown) => (e instanceof Error ? e.message : String(e));
const sameStamp = (a: Stamp, b: Stamp) => a.size === b.size && a.mtime_ns === b.mtime_ns;
export type Question = { title: string; detail: string; value?: string; action: string; danger?: boolean };

function documentData(data: TextLoad) {
  const { content, preview_content, ...meta }: TextLoad & { content?: string; preview_content?: string } =
    data;
  const ending = meta.status === "utf8" ? meta.line_ending : "lf";
  // Preserve per-line CRs for mixed line endings so the helper writes them back verbatim.
  const text = Text.of((content ?? preview_content ?? "").split(ending === "mixed" ? /\n/ : /\r?\n/));
  return { text, saved: text, meta, ending, isDirty: false, hasDiskConflict: false };
}

export const TERMINAL_FONT_DEFAULT = 13;
export const TERMINAL_FONT_MIN = 9;
export const TERMINAL_FONT_MAX = 28;

export function clampTerminalFontSize(value: number) {
  if (!Number.isFinite(value)) return TERMINAL_FONT_DEFAULT;
  return Math.max(TERMINAL_FONT_MIN, Math.min(TERMINAL_FONT_MAX, Math.round(value)));
}

function loadTerminalFontSize() {
  try {
    const raw = localStorage.getItem("terminalFontSize");
    return raw ? clampTerminalFontSize(Number(raw)) : TERMINAL_FONT_DEFAULT;
  } catch {
    return TERMINAL_FONT_DEFAULT;
  }
}

function loadRecentServiceUrls(): string[] {
  try {
    const parsed = JSON.parse(localStorage.getItem("recentServiceUrls") ?? "[]");
    if (!Array.isArray(parsed)) return [];
    const urls: string[] = [];
    for (const item of parsed) {
      if (typeof item === "string" && isLocalServiceUrl(item) && !urls.includes(item)) {
        urls.push(item);
      }
    }
    return urls.slice(0, 6);
  } catch {
    return [];
  }
}

export type SettingsTab = "rail" | "media" | "workbench";

type DownloadProgress = { written: number; total: number; skipped: number };
type DownloadJob = DownloadProgress & {
  id: number;
  name: string;
  status: "preparing" | "running" | "cancelling" | "done" | "failed";
  error?: string;
  speed: number;
};

export class WorkspaceStore {
  private revision = 0;
  private listeners = new Set<() => void>();
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  snapshot = () => this.revision;
  changed = () => {
    this.revision++;
    this.listeners.forEach((fn) => fn());
  };

  session: DistroSessionState = { kind: "Idle" };
  distros: Distro[] = [];
  terminalFocus = 0;
  projectDialog = false;
  remoteDialog = false;
  settingsDialog = false;
  settingsTab: SettingsTab = "rail";
  usageOpen = false;
  usageLoading = false;
  usageError = "";
  usageSession?: { token: string; url: string; distro: string };
  usageTz: string = normalizeStoredTz(localStorage.getItem("usageTz"), "local");
  usageAltTz: string = normalizeStoredTz(localStorage.getItem("usageAltTz"), "UTC");
  private remotes = new Map<string, RemoteConnection>();
  get connection() {
    return this.remotes.get(this.space.target);
  }
  get online() {
    return !this.space.remote || this.connection?.kind === "online";
  }
  dark = localStorage.getItem("theme") === "dark";
  lang: Lang = loadLang();
  get t() {
    return msg(this.lang);
  }
  setLang(lang: Lang) {
    if (this.lang === lang) return;
    this.lang = lang;
    try {
      localStorage.setItem("lang", lang);
    } catch {
      // Ignore restricted storage environments.
    }
    if (typeof document !== "undefined") {
      document.documentElement.lang = lang === "zh" ? "zh-CN" : "en";
    }
    for (const s of this.spaces) {
      s.rows = projectTree(s.rootPath, s.cache, s.expandedDirs, this.lang);
    }
    this.changed();
  }
  toggleLang() {
    this.setLang(this.lang === "zh" ? "en" : "zh");
  }
  terminalFontSize = loadTerminalFontSize();
  recentServiceUrls = loadRecentServiceUrls();
  stars: string[] = [];
  error = "";
  question?: Question & { answer: (value?: string) => void };
  conflict?: Tab;

  private nextId = 0;
  private watchKeys = new Map<string, string>();
  private checks = new Map<number, number>();
  private herdrFocus = new Map<string, { cwd: string; workspace_label: string | null }>();
  private gitTimers = new Map<number, ReturnType<typeof setTimeout>>();

  get ready() {
    return this.session.kind === "Ready" ? this.session : undefined;
  }
  get spaces() {
    return this.ready?.spaces ?? [];
  }
  get space() {
    return this.ready!.space;
  }
  // A single EditorView tracks history by globally unique tab ID; background projects also count toward cache retention.
  get tabs() {
    return this.spaces.flatMap((s) => s.tabs);
  }
  get active() {
    return this.ready?.space.tabs.find((t) => t.id === this.space.activeId);
  }
  get terminals() {
    return this.ready?.space.terminals ?? [];
  }
  get activeTerminalId() {
    return this.ready?.space.activeTerminalId;
  }
  get activeTerminal() {
    return this.terminals.find((t) => t.id === this.activeTerminalId);
  }
  get inspectorOpen() {
    return this.space.tabs.length > 0 && !this.space.inspectorCollapsed;
  }
  toggleSidebar() {
    this.space.sidebarCollapsed = !this.space.sidebarCollapsed;
    this.changed();
  }
  toggleInspector() {
    this.space.inspectorCollapsed = !this.space.inspectorCollapsed;
    if (this.space.inspectorCollapsed) this.terminalFocus++;
    this.changed();
  }
  openSettings(tab: SettingsTab = "rail") {
    this.settingsTab = tab;
    this.settingsDialog = true;
    this.changed();
  }
  setUsageTz(tz: string, altTz?: string) {
    this.usageTz = normalizeStoredTz(tz, "local");
    if (altTz !== undefined) {
      this.usageAltTz = normalizeStoredTz(altTz, "UTC");
    }
    try {
      localStorage.setItem("usageTz", this.usageTz);
      localStorage.setItem("usageAltTz", this.usageAltTz);
    } catch {
      // Ignore restricted storage environments.
    }
  }
  closeUsageDashboard() {
    if (!this.usageOpen) return;
    this.usageOpen = false;
    this.terminalFocus++;
    this.changed();
  }
  async toggleUsageDashboard() {
    if (this.usageOpen) {
      this.closeUsageDashboard();
      return;
    }
    await this.openUsageDashboard();
  }
  async openUsageDashboard(forceReload = false) {
    const ready = this.ready;
    if (!ready) return;
    this.usageOpen = true;
    this.usageError = "";
    if (!forceReload && this.usageSession && this.usageSession.distro === ready.distro) {
      this.changed();
      return;
    }
    if (this.usageLoading) {
      this.changed();
      return;
    }
    if (this.usageSession) {
      const oldToken = this.usageSession.token;
      this.usageSession = undefined;
      void invoke("revoke_usage_session", { token: oldToken }).catch(() => {});
    }
    this.usageLoading = true;
    this.changed();
    try {
      const created = await invoke<{ token: string; url: string }>("create_usage_session", {
        distro: ready.distro,
      });
      if (this.ready !== ready) {
        void invoke("revoke_usage_session", { token: created.token }).catch(() => {});
        return;
      }
      const params = new URLSearchParams({
        tz: this.usageTz,
        altTz: this.usageAltTz,
        lang: this.lang,
      });
      const url = `${created.url}?${params.toString()}`;
      this.usageSession = { token: created.token, url, distro: ready.distro };
    } catch (e) {
      if (this.ready === ready) {
        this.usageError = describe(e);
      }
    } finally {
      if (this.ready === ready) {
        this.usageLoading = false;
        this.changed();
      }
    }
  }
  zoomTerminal(delta: number) {
    const next = clampTerminalFontSize(this.terminalFontSize + delta);
    if (next === this.terminalFontSize) return;
    this.terminalFontSize = next;
    try {
      localStorage.setItem("terminalFontSize", String(next));
    } catch {
      // Ignore restricted storage environments.
    }
    this.changed();
  }
  resetTerminalZoom() {
    if (this.terminalFontSize === TERMINAL_FONT_DEFAULT) return;
    this.terminalFontSize = TERMINAL_FONT_DEFAULT;
    try {
      localStorage.setItem("terminalFontSize", String(TERMINAL_FONT_DEFAULT));
    } catch {
      // Ignore restricted storage environments.
    }
    this.changed();
  }

  toggleFollowFocus() {
    const space = this.space;
    space.followFocus = !space.followFocus;
    this.persistSpaces();
    if (space.followFocus) {
      const target = this.herdrFocus.get(space.target)?.cwd ?? this.activeTerminal?.cwd;
      if (target) this.followDir(target, space);
    }
    this.changed();
  }
  followDir(path: string, space = this.space) {
    if (!this.ready || !space.followFocus || space !== this.space || !this.online) return;
    let target: string;
    try {
      target = absolutePath(path);
    } catch {
      return;
    }
    if (space.rootPath === target) return;
    this.setRoot(target);
  }
  onHerdrFocus(event: HerdrFocusChanged) {
    if (!this.ready) return;
    let cwd: string;
    try {
      cwd = absolutePath(event.cwd);
    } catch {
      return;
    }
    this.herdrFocus.set(event.distro, { cwd, workspace_label: event.workspace_label });
    if (this.space.target === event.distro) this.followDir(cwd, this.space);
  }
  oscCwd(tab: TerminalTab, cwd: string) {
    if (!this.ready || tab.cwd === cwd) return;
    tab.defaultCwd = false;
    tab.cwd = cwd;
    if (tab.id === this.activeTerminalId && this.terminals.includes(tab)) {
      this.followDir(cwd, this.space);
    }
    this.changed();
  }
  ptyCwd(tab: TerminalTab, event: PtyCwdChanged) {
    if (
      !tab.remote &&
      this.ready?.distro === event.distro &&
      tab.state.kind === "live" &&
      tab.state.info.pty_id === event.pty_id &&
      tab.cwd !== event.cwd
    ) {
      tab.cwd = event.cwd;
      if (tab.id === this.activeTerminalId && this.terminals.includes(tab)) {
        this.followDir(event.cwd, this.space);
      }
      this.changed();
    }
  }
  private tmuxName(host: string) {
    const slug = host.replace(/[^a-zA-Z0-9_-]/g, "_");
    const used = new Set(
      this.spaces
        .filter((s) => s.target === this.space.target)
        .flatMap((s) => s.terminals.map((t) => t.remote?.tmux_session)),
    );
    for (let i = 1; ; i++) {
      const suffix = i === 1 ? "" : "-" + i;
      const name = slug.slice(0, 64 - suffix.length) + suffix;
      if (!used.has(name)) return name;
    }
  }
  newTerminal(cwd?: string, replace?: TerminalTab, viaSsh = false) {
    if (!this.ready) return;
    const existing = replace ?? this.terminals[0];
    const remote = existing?.remote ?? this.space.remote;
    const tab: TerminalTab = {
      remote: remote && {
        ...remote,
        transport: viaSsh ? "ssh" : remote.transport,
        tmux_session:
          existing?.remote?.tmux_session ??
          (remote.transport === "mosh" ? this.tmuxName(remote.host) : null),
      },
      defaultCwd: this.space.defaultRoot && (cwd ?? this.targetDir) === this.root,
      id: ++this.nextId,
      cwd: cwd ?? this.targetDir,
      title: "",
      state: { kind: "starting" },
    };
    // Each project space holds a single terminal so hidden unreachable PTYs never accumulate.
    this.space.terminals = [tab];
    this.activateTerminal(tab);
  }
  activateTerminal(tab: TerminalTab) {
    this.space.activeTerminalId = tab.id;
    tab.attention = false;
    this.terminalFocus++;
    this.changed();
  }
  closeTerminal(tab: TerminalTab) {
    const index = this.terminals.indexOf(tab);
    if (index < 0) return;
    this.terminals.splice(index, 1);
    if (this.activeTerminalId === tab.id)
      this.space.activeTerminalId = (this.terminals[index] ?? this.terminals[index - 1])?.id;
    this.changed();
  }
  get root() {
    return this.ready?.space.rootPath ?? "/";
  }
  get targetDir() {
    return !this.space.selected
      ? this.root
      : isDir(this.space.selected)
        ? this.space.selected.path
        : parent(this.space.selected.path);
  }

  run = (task: Promise<unknown>) => {
    task.catch((error) => {
      if (error instanceof DOMException && error.name === "AbortError") return;
      this.error = describe(error);
      this.changed();
    });
  };
  ask(q: Question) {
    return new Promise<string | undefined>((resolve) => {
      this.question = {
        ...q,
        answer: (value) => {
          this.question = undefined;
          this.changed();
          resolve(value);
        },
      };
      this.changed();
    });
  }

  private async request<K extends keyof Operations>(
    op: K,
    args: Operations[K][0],
    target = this.space.target,
  ): Promise<Operations[K][1]> {
    const session = this.ready;
    if (!session) throw new DOMException("Not connected", "AbortError");
    const remote = this.remotes.get(target);
    if (target !== session.distro && remote?.kind !== "online")
      throw new Error(this.t.errRemoteNotConnected);
    const response = await invoke<Operations[K][1] | HelperFailure>("helper_request", {
      distro: target,
      request: { op, ...args },
    });
    if (session !== this.ready || remote !== this.remotes.get(target))
      throw new DOMException("Session switched", "AbortError");
    if (response.result === "error") throw new RequestFailure(response, this.lang);
    return response;
  }

  async discover() {
    this.session = { kind: "Discovering" };
    this.changed();
    try {
      this.distros = await invoke<Distro[]>("list_distros");
      const candidate = startupDistro(this.distros, localStorage.getItem("distro"));
      if (candidate) return this.connect(candidate, false);
      this.session = this.distros.length
        ? { kind: "AllStopped", distros: this.distros }
        : { kind: "NoDistros" };
    } catch (e) {
      this.session = { kind: "Error", message: describe(e) };
    }
    this.changed();
  }

  async connect(d: Distro, boot: boolean) {
    if (this.session.kind === "Connecting" || this.tabs.some((t) => t.saving)) return;
    const impact = closingImpact(this.spaces, this.lang);
    if (
      this.ready &&
      (boot || impact) &&
      !(await this.ask({
        title: this.t.askSwitchDistroTitle(boot, d.name),
        detail: (boot ? this.t.askBootDetailPrefix : "") + impact,
        action: boot ? this.t.startAndConnect : this.t.actionSwitchDistro,
        danger: !!impact,
      }))
    )
      return;
    this.session = { kind: "Connecting", distro: d.name, isBooting: boot };
    this.error = "";
    this.projectDialog = false;
    this.usageOpen = false;
    this.usageLoading = false;
    this.usageError = "";
    if (this.usageSession) {
      const oldToken = this.usageSession.token;
      this.usageSession = undefined;
      void invoke("revoke_usage_session", { token: oldToken }).catch(() => {});
    }
    this.checks.clear();
    this.watchKeys.clear();
    this.herdrFocus.clear();
    this.remoteDialog = false;
    this.settingsDialog = false;
    this.remotes.clear();
    this.changed();
    try {
      const envInfo = await invoke<EnvInfo>("connect_distro", { distro: d.name, allow_boot: boot });
      d.running = true;
      localStorage.setItem("distro", d.name);
      const session = this.restoreSpaces(d.name, envInfo);
      this.session = session;
      this.switchSpace(session.space);
    } catch (e) {
      this.session = { kind: "Error", distro: d.name, message: describe(e) };
      this.changed();
    }
  }

  private restoreSpaces(distro: string, envInfo: EnvInfo): Ready {
    const spaces: ProjectSpace[] = [];
    let index = 0;
    try {
      const saved = JSON.parse(localStorage.getItem("spaces:" + distro) ?? "null");
      if (Array.isArray(saved?.spaces)) {
        for (const [i, item] of saved.spaces.entries()) {
          if (typeof item?.name !== "string" || !item.name.trim() || typeof item.rootPath !== "string")
            continue;
          try {
            let remote: Remote | undefined;
            if (item.remote !== undefined) {
              if (typeof item.remote?.host !== "string" || !["mosh", "ssh"].includes(item.remote.transport))
                continue;
              remote = { host: sshTarget(item.remote.host), transport: item.remote.transport };
            }
            const space = projectSpace(
              ++this.nextId,
              absolutePath(item.rootPath),
              item.name.trim(),
              distro,
              remote,
              !!remote && item.defaultRoot === true,
              item.followFocus !== false,
            );
            if (i === saved.activeIndex) index = spaces.length;
            spaces.push(space);
          } catch {
            continue;
          }
        }
      }
    } catch {
      /* Ignore corrupted local records and keep the default project. */
    }
    if (!spaces.some((s) => !s.remote))
      spaces.push(projectSpace(++this.nextId, envInfo.default_root, basename(envInfo.default_root), distro));
    const space = spaces[index].remote ? spaces.find((s) => !s.remote)! : spaces[index];
    return { kind: "Ready", distro, envInfo, spaces, space };
  }
  private persistSpaces() {
    const { spaces, space, distro } = this.ready!;
    localStorage.setItem(
      "spaces:" + distro,
      JSON.stringify({
        spaces: spaces.map(({ rootPath, name, remote, defaultRoot, followFocus }) => ({
          rootPath,
          name,
          remote,
          defaultRoot: defaultRoot || undefined,
          followFocus: followFocus ? undefined : false,
        })),
        activeIndex: spaces.indexOf(space),
      }),
    );
  }
  readStars(target: string): string[] {
    try {
      const saved: unknown = JSON.parse(localStorage.getItem("stars:" + target) || "[]");
      return Array.isArray(saved) ? saved.filter((s) => typeof s === "string" && s.startsWith("/")) : [];
    } catch {
      return [];
    }
  }
  listSshHosts() {
    return this.request("list_ssh_hosts", {}, this.ready!.distro);
  }
  getHerdrRailStatus(target = this.space.target) {
    return this.request("get_herdr_rail_status", {}, target);
  }
  installHerdrRail(input: HerdrRailInstallInput, target = this.space.target) {
    const payload: {
      install_herdr: boolean;
      configure_keybindings: boolean;
      base_url?: string;
      api_key?: string;
      model?: string;
      fallbacks?: string;
    } = {
      install_herdr: input.installHerdr,
      configure_keybindings: input.configureKeybindings,
    };
    const baseUrl = input.baseUrl?.trim();
    if (baseUrl) payload.base_url = baseUrl;
    const apiKey = input.apiKey?.trim();
    if (apiKey) payload.api_key = apiKey;
    const model = input.model?.trim();
    if (model) payload.model = model;
    if (input.fallbacks !== undefined) payload.fallbacks = input.fallbacks.trim();
    return this.request("install_herdr_rail", payload, target);
  }
  getLighttySettings(target = this.space.target) {
    return this.request("get_lightty_settings", {}, target);
  }
  saveLighttySettings(input: SaveLighttySettingsInput, target = this.space.target) {
    const payload: Operations["save_lightty_settings"][0] = {};
    if (input.imageBaseUrl !== undefined) payload.image_base_url = input.imageBaseUrl.trim();
    const imageKey = input.imageApiKey?.trim();
    if (imageKey) payload.image_api_key = imageKey;
    if (input.imageModel !== undefined) payload.image_model = input.imageModel.trim();
    if (input.videoBaseUrl !== undefined) payload.video_base_url = input.videoBaseUrl.trim();
    const videoKey = input.videoApiKey?.trim();
    if (videoKey) payload.video_api_key = videoKey;
    if (input.videoModel !== undefined) payload.video_model = input.videoModel.trim();
    if (input.defaultImageProvider !== undefined)
      payload.default_image_provider = input.defaultImageProvider.trim();
    if (input.defaultVideoProvider !== undefined)
      payload.default_video_provider = input.defaultVideoProvider.trim();
    if (input.canvasMcpAgents !== undefined) payload.canvas_mcp_agents = [...input.canvasMcpAgents];
    if (input.defaultRoot !== undefined) payload.default_root = input.defaultRoot.trim();
    if (input.claudeDir !== undefined) payload.claude_dir = input.claudeDir.trim();
    if (input.singboxLog !== undefined) payload.singbox_log = input.singboxLog.trim();
    if (input.singboxExpectedTag !== undefined)
      payload.singbox_expected_tag = input.singboxExpectedTag.trim();
    if (input.browserWrapper !== undefined) payload.browser_wrapper = input.browserWrapper.trim();
    if (input.monthlyFixedCostUsd !== undefined)
      payload.monthly_fixed_cost_usd = input.monthlyFixedCostUsd.trim();
    return this.request("save_lightty_settings", payload, target);
  }
  onDisconnected(target: string, reason = this.t.sshDisconnected) {
    if (!this.remotes.has(target)) return;
    this.remotes.set(target, { kind: "offline", reason });
    this.watchKeys.delete(target);
    this.changed();
  }
  private resolveRoot(space: ProjectSpace, env: EnvInfo) {
    if (!space.defaultRoot) return;
    space.defaultRoot = false;
    space.rootPath = env.default_root;
    for (const tab of space.terminals) {
      if (tab.defaultCwd) {
        tab.cwd = space.rootPath;
        tab.defaultCwd = false;
      }
    }
  }
  async connectRemote() {
    const { target, remote } = this.space;
    if (!remote || this.connection?.kind === "connecting" || this.online) return;
    const pending: RemoteConnection = { kind: "connecting" };
    this.remotes.set(target, pending);
    this.changed();
    try {
      const env = await invoke<EnvInfo>("connect_remote", { distro: this.ready!.distro, host: remote.host });
      if (this.remotes.get(target) !== pending) return;
      this.remotes.set(target, { kind: "online", env });
      for (const project of this.spaces.filter((s) => s.target === target)) {
        this.resolveRoot(project, env);
        for (const tab of project.tabs) this.run(this.inspect(tab));
      }
      this.persistSpaces();
      this.syncWatches();
      if (this.space.target === target) {
        const focus = this.herdrFocus.get(target);
        if (focus && this.space.followFocus && this.space.rootPath !== focus.cwd) {
          this.setRoot(focus.cwd);
        } else {
          this.run(this.refresh());
        }
      }
      this.changed();
    } catch (e) {
      if (this.remotes.get(target) === pending) this.onDisconnected(target, describe(e));
    }
  }
  switchSpace(space: ProjectSpace, explicit = true) {
    if (!this.ready || !this.spaces.includes(space)) return;
    this.usageOpen = false;
    this.ready.space = space;
    this.stars = this.readStars(space.target);
    if (this.connection?.kind === "online") this.resolveRoot(space, this.connection.env);
    this.persistSpaces();
    if (!space.activated && (!space.remote || explicit)) {
      space.activated = true;
      this.newTerminal(space.rootPath);
    } else {
      this.terminalFocus++;
      this.changed();
      if (this.online && this.active) this.run(this.inspect(this.active));
    }
    if (this.online) this.run(this.refresh());
    else {
      this.syncWatches();
      if (explicit) this.run(this.connectRemote());
    }
  }
  createSpace(path: string, name = basename(path), remote?: Remote) {
    if (!this.ready) return;
    const root = remote && !path ? "/" : absolutePath(path, this.lang);
    const space = projectSpace(
      ++this.nextId,
      root,
      name.trim() || basename(root),
      this.ready.distro,
      remote,
      !!remote && !path,
    );
    this.spaces.push(space);
    this.projectDialog = false;
    this.remoteDialog = false;
    this.switchSpace(space);
  }
  createRemote(host: string, transport: Remote["transport"], path = "", name = "") {
    host = sshTarget(host, this.lang);
    this.createSpace(path.trim(), name.trim() || host, { host, transport });
  }
  async renameSpace() {
    const space = this.space;
    const name = await this.ask({
      title: this.t.renameProjectTitle,
      detail: space.rootPath,
      value: space.name,
      action: this.t.rename,
    });
    if (!name?.trim()) return;
    space.name = name.trim();
    this.persistSpaces();
    this.changed();
  }
  async closeSpace() {
    const space = this.space;
    if (this.spaces.length === 1) return;
    if (space.tabs.some((t) => t.saving)) throw new Error(this.t.errWaitActiveSaves);
    const impact = closingImpact([space], this.lang);
    if (
      impact &&
      !(await this.ask({
        title: this.t.askCloseProjectTitle(space.name),
        detail: impact + this.t.askCloseProjectSuffix,
        danger: true,
        action: this.t.actionCloseProject,
      }))
    )
      return;
    const index = this.spaces.indexOf(space);
    this.spaces.splice(index, 1);
    for (const tab of space.tabs) this.checks.delete(tab.id);
    if (space.remote && !this.spaces.some((s) => s.target === space.target)) {
      this.remotes.delete(space.target);
      this.watchKeys.delete(space.target);
      this.herdrFocus.delete(space.target);
      this.run(invoke("disconnect_remote", { distro: this.ready!.distro, host: space.remote.host }));
    }
    const next = this.spaces[index] ?? this.spaces[index - 1];
    this.switchSpace(
      !next.activated && next.remote ? (this.spaces.find((s) => !s.remote) ?? next) : next,
      false,
    );
  }
  private setRoot(path: string, syncCanvas = true) {
    const space = this.space;
    space.defaultRoot = false;
    space.rootPath = path;
    space.selected = undefined;
    space.treeOffset = 0;
    space.cache.clear();
    space.expandedDirs.clear();
    if (syncCanvas && space.tabs.some((t) => t.canvas?.followRoot)) {
      this.run(this.retargetCanvas(space, path));
    }
    this.persistSpaces();
    this.syncWatches();
    this.run(this.loadDir(path));
    if (space.sidebarView === "git") this.run(this.loadGitStatus(space));
  }
  setSidebarView(view: "files" | "git") {
    const space = this.space;
    space.sidebarView = view;
    space.sidebarCollapsed = false;
    this.changed();
    if (view === "git" && this.online) this.run(this.loadGitStatus(space));
  }
  private scheduleGitStatus(space: ProjectSpace) {
    if (this.gitTimers.has(space.id)) return;
    this.gitTimers.set(
      space.id,
      setTimeout(() => {
        this.gitTimers.delete(space.id);
        if (this.spaces.includes(space) && space.sidebarView === "git") {
          this.run(this.loadGitStatus(space));
        }
      }, 500),
    );
  }
  async loadGitStatus(space = this.space) {
    if (
      !this.ready ||
      space.gitLoading ||
      (space.remote && this.remotes.get(space.target)?.kind !== "online")
    )
      return;
    space.gitLoading = true;
    space.gitError = undefined;
    const targetPath = space.rootPath;
    this.changed();
    try {
      const res = await this.request("git_status", { path: targetPath }, space.target);
      if (!this.spaces.includes(space) || space.rootPath !== targetPath) return;
      const { result: _, ...data } = res;
      space.gitStatus = data;
    } catch (error) {
      if (!this.spaces.includes(space) || space.rootPath !== targetPath) return;
      space.gitError = describe(error);
    } finally {
      if (this.spaces.includes(space)) {
        space.gitLoading = false;
        this.changed();
      }
    }
  }
  async openDiff(
    repoRoot: string,
    relPath: string,
    fullPath: string,
    opts: { staged: boolean; untracked: boolean; status: string },
    space = this.space,
  ) {
    const existing = space.tabs.find(
      (t) =>
        t.diff &&
        t.diff.repoRoot === repoRoot &&
        t.diff.relPath === relPath &&
        t.diff.staged === opts.staged,
    );
    if (existing) {
      existing.diff!.untracked = opts.untracked;
      existing.diff!.status = opts.status;
      this.activate(existing, space);
      return this.refreshDiff(existing, space);
    }
    const empty = Text.of([""]);
    const tab: Tab = {
      target: space.target,
      id: ++this.nextId,
      path: fullPath,
      meta: { status: "utf8", line_ending: "lf", has_bom: false, mode: 0o444, readonly: true, size: 0, mtime_ns: "0" },
      text: empty,
      saved: empty,
      ending: "lf",
      isDirty: false,
      hasDiskConflict: false,
      saving: false,
      generation: 0,
      rev: 0,
      mode: "preview",
      diff: {
        repoRoot,
        relPath,
        staged: opts.staged,
        untracked: opts.untracked,
        status: opts.status,
        diff: "",
        isBinary: false,
        truncated: false,
        loading: true,
        layout: "unified",
      },
    };
    space.tabs.push(tab);
    this.activate(tab, space);
    return this.refreshDiff(tab, space);
  }
  async refreshDiff(tab: Tab, space = this.space) {
    const diff = tab.diff;
    if (!diff) return;
    diff.loading = true;
    diff.error = undefined;
    this.changed();
    try {
      const res = await this.request(
        "git_diff",
        {
          repo_root: diff.repoRoot,
          rel_path: diff.relPath,
          staged: diff.staged,
          untracked: diff.untracked,
        },
        space.target,
      );
      if (!space.tabs.includes(tab) || tab.diff !== diff) return;
      diff.diff = res.diff;
      diff.isBinary = res.is_binary;
      diff.truncated = res.truncated;
    } catch (error) {
      if (!space.tabs.includes(tab) || tab.diff !== diff) return;
      diff.error = describe(error);
    } finally {
      if (space.tabs.includes(tab) && tab.diff === diff) {
        diff.loading = false;
        this.changed();
      }
    }
  }
  async openDiffForFile(path: string, space = this.space) {
    if (!this.online) return;
    const status = await this.request("git_status", { path: parent(path) }, space.target);
    if (!status.is_repo || !status.repo_root) {
      throw new Error(this.t.errNotInGitRepo);
    }
    const root = status.repo_root;
    const prefix = root === "/" ? "/" : root + "/";
    if (!path.startsWith(prefix)) throw new Error(this.t.errOutsideGitRoot);
    const relPath = path.slice(prefix.length);
    const match: GitChangeItem | undefined = status.entries.find((e) => e.rel_path === relPath);
    const untracked = match?.index_status === "?" && match?.worktree_status === "?";
    const hasWorktree = !!match && match.worktree_status !== " " && match.worktree_status !== "?";
    const hasStaged = !!match && match.index_status !== " " && match.index_status !== "?";
    const staged = !untracked && !hasWorktree && hasStaged;
    const badge = untracked ? "?" : staged ? match!.index_status : match?.worktree_status || "M";
    return this.openDiff(root, relPath, path, { staged, untracked, status: badge }, space);
  }
  openFile(path: string, space = this.space) {
    return this.open(path, space);
  }
  async navigate(path: string) {
    const space = this.space;
    path = absolutePath(path, this.lang);
    const { entry } = await this.request("stat_path", { path });
    if (space !== this.space) return;
    if (!entry) throw new Error(this.t.errPathNotFound(path));
    if (isDir(entry)) this.setRoot(path);
    else {
      this.setRoot(parent(path));
      await this.select(entry);
    }
  }
  async folders(path: string, include_hidden: boolean) {
    const { entries } = await this.request("list_dir", { path, include_hidden }, this.ready!.distro);
    return entries.filter(isDir);
  }
  async makeFolder(dir: string, name: string) {
    if (!name.trim() || name.includes("/") || name.includes("\0") || name === "." || name === "..")
      throw new Error(this.t.errInvalidFolderName);
    const path = join(dir, name);
    await this.request("create_entry", { path, is_dir: true }, this.ready!.distro);
    return path;
  }
  private project(space: ProjectSpace) {
    space.rows = projectTree(space.rootPath, space.cache, space.expandedDirs, this.lang);
    if (this.ready?.space === space) this.changed();
  }
  async loadDir(path: string, space = this.space) {
    const pending: DirCacheEntry = { status: "loading", entries: space.cache.get(path)?.entries ?? [] };
    space.cache.set(path, pending);
    this.project(space);
    try {
      const { entries } = await this.request(
        "list_dir",
        { path, include_hidden: space.showHidden },
        space.target,
      );
      if (space.cache.get(path) !== pending) return;
      space.cache.set(path, { status: "loaded", entries });
    } catch (error) {
      if (space.cache.get(path) !== pending) return;
      space.cache.set(path, { status: "error", entries: [], error: describe(error) });
    }
    this.project(space);
  }

  private rememberServiceUrl(url: string) {
    if (!url) return;
    this.recentServiceUrls = [url, ...this.recentServiceUrls.filter((u) => u !== url)].slice(0, 6);
    try {
      localStorage.setItem("recentServiceUrls", JSON.stringify(this.recentServiceUrls));
    } catch {
      // Ignore restricted storage environments.
    }
  }

  openServicePreview(rawUrl?: string, space = this.space) {
    if (!this.ready) return;
    if (space.remote) throw new Error(this.t.errServiceLocalOnly);
    const url = rawUrl ? normalizeLocalServiceUrl(rawUrl, this.lang) : "";
    if (url) {
      const existing = space.tabs.find((t) => t.service?.url === url);
      if (existing) {
        existing.service!.nonce++;
        this.rememberServiceUrl(url);
        this.activate(existing, space);
        return existing;
      }
      const blank = space.tabs.find((t) => t.service && !t.service.url);
      if (blank) {
        blank.service!.url = url;
        blank.service!.nonce++;
        blank.path = url;
        this.rememberServiceUrl(url);
        this.activate(blank, space);
        return blank;
      }
    } else {
      const existing = space.tabs.find((t) => t.service && !t.service.url);
      if (existing) {
        this.activate(existing, space);
        return existing;
      }
      const anyService = space.tabs.find((t) => t.service);
      if (anyService && space.inspectorCollapsed) {
        this.activate(anyService, space);
        return anyService;
      }
    }
    const empty = Text.of([""]);
    const tab: Tab = {
      target: space.target,
      id: ++this.nextId,
      path: url || "service://local",
      text: empty,
      saved: empty,
      meta: { status: "binary", size: 0, mtime_ns: "0" },
      ending: "lf",
      isDirty: false,
      hasDiskConflict: false,
      saving: false,
      generation: 0,
      rev: 0,
      mode: "preview",
      service: { url, nonce: 1 },
    };
    space.tabs.push(tab);
    if (url) this.rememberServiceUrl(url);
    this.activate(tab, space);
    return tab;
  }

  navigateServicePreview(tab: Tab, rawUrl: string) {
    if (!tab.service) return;
    const url = normalizeLocalServiceUrl(rawUrl, this.lang);
    tab.service.url = url;
    tab.service.nonce++;
    tab.path = url;
    this.rememberServiceUrl(url);
    this.changed();
  }

  reloadServicePreview(tab: Tab) {
    if (!tab.service || !tab.service.url) return;
    tab.service.nonce++;
    this.changed();
  }

  /**
   * Resolve the canvas project root from any directory: walk upward to the nearest Git repo root
   * (containing a `.git` file or directory), never crossing or adopting `$HOME` or `/`; fall back
   * to the starting directory if no repo is found. This keeps the canvas anchored at the repo root
   * when an agent or user runs `cd src` instead of opening an empty canvas in a subdirectory.
   */
  async resolveCanvasProjectRoot(start: string, target = this.space.target): Promise<string> {
    const home = target === this.ready?.distro ? this.ready.envInfo.home : undefined;
    let dir = start;
    for (let depth = 0; depth < 32; depth++) {
      if (dir === "/" || (dir === home && dir !== start)) break;
      try {
        const { entry } = await this.request("stat_path", { path: join(dir, ".git") }, target);
        if (entry) return dir;
      } catch {
        // Treat permission errors as not a repo root and continue walking up
      }
      const up = parent(dir);
      if (up === dir) break;
      dir = up;
    }
    return start;
  }

  private canvasRetargetSeq = new WeakMap<ProjectSpace, number>();
  private canvasRootCache = new Map<string, string>();

  private async retargetCanvas(space: ProjectSpace, from: string) {
    const seq = (this.canvasRetargetSeq.get(space) ?? 0) + 1;
    this.canvasRetargetSeq.set(space, seq);
    const root = await this.resolveCanvasProjectRoot(from, space.target);
    // Discard stale results if directory changed again, space closed, or tree navigated outside the project.
    if (this.canvasRetargetSeq.get(space) !== seq || !this.spaces.includes(space) || space.rootPath !== from) return;
    this.canvasRootCache.set(space.target + "::" + from, root);
    const next = join(join(root, ".lightty"), "canvas.json");
    let changed = false;
    for (const tab of space.tabs) {
      if (tab.canvas?.followRoot && tab.canvas.canvasPath !== next) {
        tab.canvas.canvasPath = next;
        tab.canvas.nonce++;
        tab.path = next;
        changed = true;
      }
    }
    if (changed) {
      this.syncWatches();
      this.changed();
    }
  }

  openCanvas(space = this.space) {
    if (!this.ready) return;
    const existing = space.tabs.find((t) => t.canvas?.followRoot);
    if (existing) {
      existing.canvas!.nonce++;
      this.activate(existing, space);
      this.syncWatches();
      this.run(this.retargetCanvas(space, space.rootPath));
      return existing;
    }
    const provisionalRoot = this.canvasRootCache.get(space.target + "::" + space.rootPath) ?? space.rootPath;
    const canvasPath = join(join(provisionalRoot, ".lightty"), "canvas.json");
    const empty = Text.of([""]);
    const tab: Tab = {
      target: space.target,
      id: ++this.nextId,
      path: canvasPath,
      text: empty,
      saved: empty,
      meta: { status: "binary", size: 0, mtime_ns: "0" },
      ending: "lf",
      isDirty: false,
      hasDiskConflict: false,
      saving: false,
      generation: 0,
      rev: 0,
      mode: "preview",
      canvas: { canvasPath, followRoot: true, nonce: 1 },
    };
    space.tabs.push(tab);
    this.activate(tab, space);
    this.syncWatches();
    this.run(this.retargetCanvas(space, space.rootPath));
    return tab;
  }

  ensureCanvasWatch() {
    this.syncWatches(true);
  }

  async statCanvasFile(canvasPath: string, target = this.space.target): Promise<Stamp | null> {
    const { entry } = await this.request("stat_path", { path: canvasPath }, target);
    if (!entry || entry.kind !== "file") return null;
    return { size: entry.size, mtime_ns: entry.mtime_ns };
  }

  async readCanvasFile(
    canvasPath: string,
    target = this.space.target,
  ): Promise<{ content: string; stamp: Stamp } | null> {
    try {
      const res = await this.request("read_text_file", { path: canvasPath }, target);
      if (res.status !== "utf8") throw new Error(this.t.errCanvasNotUtf8);
      return { content: res.content, stamp: { size: res.size, mtime_ns: res.mtime_ns } };
    } catch (e) {
      if (e instanceof RequestFailure && e.kind === "not_found") return null;
      throw e;
    }
  }

  async writeCanvasFile(
    canvasPath: string,
    content: string,
    expectedStamp: Stamp | null,
    target = this.space.target,
  ): Promise<{ ok: true; stamp: Stamp } | { ok: false; conflict: true }> {
    const dir = parent(canvasPath);
    const { entry } = await this.request("stat_path", { path: dir }, target);
    if (!entry) {
      await this.request("create_entry", { path: dir, is_dir: true }, target);
      this.syncWatches(true);
    }
    let stamp = expectedStamp;
    if (!stamp) {
      // If the UI thinks the file does not exist yet but MCP already created it on disk, trigger conflict merge instead of blind overwrite.
      const existing = await this.statCanvasFile(canvasPath, target);
      if (existing) return { ok: false, conflict: true };
      try {
        await this.request("create_entry", { path: canvasPath, is_dir: false }, target);
      } catch (e) {
        if (e instanceof RequestFailure && e.kind === "already_exists") {
          return { ok: false, conflict: true };
        }
        throw e;
      }
      const created = await this.statCanvasFile(canvasPath, target);
      if (!created) return { ok: false, conflict: true };
      stamp = created;
    }
    try {
      const saved = await this.request(
        "write_text_file",
        {
          path: canvasPath,
          content,
          line_ending: "lf",
          has_bom: false,
          expected_size: stamp.size,
          expected_mtime_ns: stamp.mtime_ns,
          force_overwrite: false,
        },
        target,
      );
      return { ok: true, stamp: { size: saved.size, mtime_ns: saved.mtime_ns } };
    } catch (e) {
      if (e instanceof RequestFailure && e.kind === "write_conflict") {
        return { ok: false, conflict: true };
      }
      throw e;
    }
  }

  async locateFileInTree(rawPath: string, space = this.space) {
    if (!this.online) return;
    const path = absolutePath(rawPath, this.lang);
    const { entry } = await this.request("stat_path", { path }, space.target);
    if (!entry) throw new Error(this.t.errFileNotFound(path));
    space.sidebarCollapsed = false;
    space.sidebarView = "files";

    const targetDir = isDir(entry) ? path : parent(path);
    const hasHiddenSegment = (p: string, base: string) => {
      const rel = base === "/" ? p.slice(1) : p.slice(base.length + 1);
      return rel.split("/").some((seg) => seg.startsWith("."));
    };

    if (!within(path, space.rootPath)) {
      if (basename(path).startsWith(".") || hasHiddenSegment(path, "/")) {
        space.showHidden = true;
      }
      // Navigate the file tree to out-of-project files without rebinding the active canvas to an empty directory.
      this.setRoot(targetDir, false);
      await this.loadDir(targetDir, space);
    } else {
      if (hasHiddenSegment(path, space.rootPath) && !space.showHidden) {
        space.showHidden = true;
        space.cache.clear();
      }
      // Expand directories step by step from the project root down to the target file's parent
      const rel = space.rootPath === "/" ? targetDir.slice(1) : targetDir.slice(space.rootPath.length).replace(/^\/+/, "");
      const chain: string[] = [space.rootPath];
      let cur = space.rootPath;
      for (const seg of rel ? rel.split("/") : []) {
        cur = join(cur, seg);
        space.expandedDirs.add(cur);
        chain.push(cur);
      }
      this.syncWatches();
      for (const dir of chain) {
        await this.loadDir(dir, space);
      }
    }

    if (space !== this.space) return;
    const resolved =
      space.cache.get(parent(path))?.entries.find((item) => item.path === path) ?? entry;
    space.selected = resolved;
    space.scrollTargetPath = resolved.path;
    space.scrollTargetSeq = (space.scrollTargetSeq ?? 0) + 1;
    this.changed();
  }

  async runCanvasNode(nodeId: string, projectRoot = this.root, space = this.space) {
    if (!this.ready) throw new Error(this.t.errNotConnectedWsl);
    if (space.remote) throw new Error(this.t.errRemoteCanvasRun);
    return invoke<string>("run_canvas_node", {
      distro: this.ready.distro,
      project_root: projectRoot,
      node_id: nodeId,
    });
  }

  private syncWatches(force = false) {
    if (!this.ready) return;
    for (const target of new Set(this.spaces.map((s) => s.target).concat([...this.watchKeys.keys()]))) {
      if (target !== this.ready.distro && this.remotes.get(target)?.kind !== "online") continue;
      const others = this.tabs
        .filter((t) => !t.service && t.target === target && !this.space.tabs.includes(t))
        .map((t) => (t.canvas ? t.canvas.canvasPath : t.path));
      const activePaths = this.space.tabs
        .filter((t) => !t.service)
        .map((t) => (t.canvas ? t.canvas.canvasPath : t.path));
      const dirs =
        target === this.space.target
          ? watchDirs(this.root, this.space.expandedDirs, activePaths, others)
          : [...new Set(others.map(parent))].slice(0, 256);
      const key = JSON.stringify(dirs);
      if (!force && key === (this.watchKeys.get(target) ?? "[]")) continue;
      this.watchKeys.set(target, key);
      this.run(
        this.request("sync_watches", { dirs }, target).catch((e) => {
          if (this.watchKeys.get(target) === key) this.watchKeys.delete(target);
          throw e;
        }),
      );
    }
  }
  async refresh() {
    if (!this.online) return;
    const space = this.space;
    this.syncWatches();
    if (space.sidebarView === "git") this.run(this.loadGitStatus(space));
    for (const dir of [space.rootPath, ...space.expandedDirs]) {
      if (space !== this.ready?.space) return;
      if (dir !== space.rootPath && !space.expandedDirs.has(dir)) continue;
      await this.loadDir(dir, space);
    }
  }
  async select(entry: DirEntryItem) {
    this.space.selected = entry;
    this.changed();
    if (!isDir(entry)) {
      if (entry.kind === "other" || entry.kind === "broken_symlink")
        throw new Error(this.t.errCannotOpenSpecial);
      return this.open(entry.path);
    }
    if (this.space.expandedDirs.has(entry.path)) {
      for (const dir of this.space.expandedDirs)
        if (within(dir, entry.path)) this.space.expandedDirs.delete(dir);
      this.syncWatches();
      this.project(this.space);
    } else {
      this.space.expandedDirs.add(entry.path);
      this.syncWatches();
      await this.loadDir(entry.path);
    }
  }

  star(path: string) {
    this.stars = this.stars.includes(path) ? this.stars.filter((s) => s !== path) : [...this.stars, path];
    localStorage.setItem("stars:" + this.space.target, JSON.stringify(this.stars));
    this.changed();
  }

  activate(tab: Tab, space = this.space) {
    space.openSequence++;
    space.inspectorCollapsed = false;
    space.activeId = tab.id;
    space.selected =
      tab.service || tab.canvas
        ? undefined
        : space.cache.get(parent(tab.path))?.entries.find((entry) => entry.path === tab.path);
    this.changed();
  }
  private async open(path: string, space = this.space) {
    const tab = space.tabs.find((t) => !t.diff && !t.service && !t.canvas && t.path === path);
    if (tab) return this.activate(tab, space);
    const ticket = ++space.openSequence;
    const data = await this.request("read_text_file", { path }, space.target);
    if (!this.spaces.includes(space)) return;
    const opened = space.tabs.find((t) => !t.diff && !t.service && !t.canvas && t.path === path);
    if (opened) {
      if (ticket === space.openSequence) this.activate(opened, space);
      return;
    }
    const preview = previewKind(path);
    const doc: Tab = {
      target: space.target,
      id: ++this.nextId,
      path,
      ...documentData(data),
      saving: false,
      generation: 0,
      rev: 0,
      preview,
      mode: preview === "markdown" ? "split" : preview ? "preview" : "edit",
    };
    space.tabs.push(doc);
    this.syncWatches();
    if (ticket === space.openSequence) return this.activate(doc, space);
    if (!space.activeId) space.activeId = doc.id;
    this.changed();
  }

  async close(tab: Tab, space = this.space) {
    if (tab.saving) return;
    if (
      tab.isDirty &&
      !(await this.ask({
        title: this.t.askCloseFileTitle(basename(tab.path)),
        detail: this.t.askCloseFileDetail,
        action: this.t.actionDiscardChanges,
        danger: true,
      }))
    )
      return;
    const i = space.tabs.indexOf(tab);
    if (i < 0) return;
    space.tabs.splice(i, 1);
    this.checks.delete(tab.id);
    if (space.activeId === tab.id) {
      const next = space.tabs[i] ?? space.tabs[i - 1];
      if (next) this.activate(next, space);
      else {
        space.activeId = undefined;
        space.selected = undefined;
        if (this.space === space) this.terminalFocus++;
      }
    }
    this.syncWatches();
    this.changed();
  }

  edit(tab: Tab, text: Text, ending: LineEnding = tab.ending) {
    if (!writable(tab)) return;
    const dirty = !text.eq(tab.saved) || (tab.meta.status === "utf8" && ending !== tab.meta.line_ending);
    const changed = tab.ending !== ending || tab.isDirty !== dirty;
    tab.text = text;
    tab.ending = ending;
    tab.isDirty = dirty;
    if (changed || tab.preview === "markdown") this.changed();
  }

  async save(tab: Tab, mode: "save" | "force" | "copy" = "save") {
    if (tab.saving || tab.meta.status !== "utf8" || tab.meta.readonly) return;
    if (mode === "save" && tab.hasDiskConflict) {
      this.conflict = tab;
      this.changed();
      return;
    }
    let target = tab.path;
    let expected: Stamp = tab.meta;
    if (mode === "copy") {
      const name = await this.ask({
        title: this.t.saveAsNewFile,
        value: tab.path + ".copy",
        detail: this.t.askSaveAsDetail,
        action: this.t.actionSaveAs,
      });
      if (!name) return;
      if (!name.startsWith("/") || this.tabs.some((t) => t.target === tab.target && t.path === name))
        throw new Error(this.t.errUnusedAbsPath);
      target = name;
    }
    tab.saving = true;
    this.changed();
    try {
      if (mode === "copy") {
        await this.request("create_entry", { path: target, is_dir: false }, tab.target);
        const { entry } = await this.request("stat_path", { path: target }, tab.target);
        if (entry?.kind !== "file" || entry.size !== 0) throw new Error(this.t.errTargetChangedUnexpectedly);
        expected = entry;
      }
      const { text, ending } = tab;
      const saved = await this.request(
        "write_text_file",
        {
          path: target,
          content: text.toString(),
          line_ending: ending,
          has_bom: tab.meta.has_bom,
          expected_mtime_ns: expected.mtime_ns,
          expected_size: expected.size,
          force_overwrite: mode === "force",
        },
        tab.target,
      );
      if (mode === "copy") {
        tab.path = target;
        tab.preview = previewKind(target);
        if (!tab.preview) tab.mode = "edit";
        else if (tab.mode === "split" && tab.preview !== "markdown") tab.mode = "preview";
        this.syncWatches();
      }
      tab.meta = { ...tab.meta, size: saved.size, mtime_ns: saved.mtime_ns, line_ending: ending };
      tab.saved = text;
      tab.hasDiskConflict = false;
      tab.isDirty = !tab.text.eq(text) || tab.ending !== ending;
      tab.rev++;
    } catch (e) {
      if (e instanceof RequestFailure && e.kind === "write_conflict" && mode !== "copy") {
        tab.hasDiskConflict = true;
        if (this.space.tabs.includes(tab)) this.conflict = tab;
      } else throw e;
    } finally {
      tab.saving = false;
      this.changed();
    }
  }

  async inspect(tab: Tab, discard = false) {
    if (tab.service) return;
    if (tab.canvas) {
      tab.canvas.nonce++;
      this.changed();
      return;
    }
    if (tab.diff) {
      const owner = this.spaces.find((s) => s.tabs.includes(tab));
      if (owner) return this.refreshDiff(tab, owner);
      return;
    }
    if (tab.saving || (tab.target !== this.ready?.distro && this.remotes.get(tab.target)?.kind !== "online"))
      return;
    const ticket = (this.checks.get(tab.id) ?? 0) + 1;
    this.checks.set(tab.id, ticket);
    const path = tab.path,
      meta = tab.meta,
      original = tab.text;
    const valid = () =>
      !tab.saving && tab.path === path && tab.meta === meta && this.checks.get(tab.id) === ticket;
    if (!discard) {
      const { entry } = await this.request("stat_path", { path }, tab.target);
      if (!valid()) return;
      if (!entry || entry.kind === "broken_symlink") {
        tab.hasDiskConflict = true;
        this.changed();
        return;
      }
      // lstat returns symlink metadata; read the real target to compare revisions.
      if (entry.kind !== "symlink_file") {
        if (sameStamp(entry, meta)) return;
        if (tab.isDirty) {
          tab.hasDiskConflict = true;
          this.changed();
          return;
        }
      }
    }
    const data = await this.request("read_text_file", { path }, tab.target);
    if (!valid() || (!discard && sameStamp(data, meta))) return;
    if (tab.isDirty && (!discard || original !== tab.text)) tab.hasDiskConflict = true;
    else {
      Object.assign(tab, documentData(data));
      tab.generation++;
      tab.rev++;
    }
    this.changed();
  }

  onFsChanged(event: FsChanged) {
    if (
      !this.ready ||
      (event.distro !== this.ready.distro && this.remotes.get(event.distro)?.kind !== "online")
    )
      return;
    const dirs = new Set(event.dirs);
    if (this.space.target === event.distro) {
      for (const dir of dirs) {
        if (dir === this.root || this.space.expandedDirs.has(dir)) this.run(this.loadDir(dir));
      }
      if (this.space.sidebarView === "git") this.scheduleGitStatus(this.space);
    }
    let needResyncWatch = false;
    for (const tab of this.tabs) {
      if (tab.service || tab.target !== event.distro) continue;
      if (tab.canvas) {
        const cpath = tab.canvas.canvasPath;
        const rootDir = parent(parent(cpath));
        if (dirs.has(rootDir)) {
          // .lightty directory may have just been created by external MCP; force re-registering inotify watches.
          needResyncWatch = true;
        }
        if (dirs.has(parent(cpath)) || dirs.has(rootDir) || event.paths.includes(cpath)) {
          tab.canvas.nonce++;
        }
        continue;
      }
      if (!dirs.has(parent(tab.path)) && !event.paths.includes(tab.path)) continue;
      if (
        tab.preview === "html" &&
        (!event.paths.length || event.paths.some((p) => /\.(css|m?js)$/i.test(p)))
      )
        tab.rev++;
      this.run(this.inspect(tab));
    }
    if (needResyncWatch) {
      this.watchKeys.delete(event.distro);
      this.syncWatches();
    }
    this.changed();
  }

  async create(is_dir: boolean) {
    const space = this.space;
    const dir = this.targetDir;
    const name = await this.ask({
      title: is_dir ? this.t.newFolder : this.t.newFile,
      detail: dir,
      value: "",
      action: this.t.create,
    });
    if (!name) return;
    if (name.includes("/") || name === "." || name === "..")
      throw new Error(this.t.errInvalidEntryName);
    const path = join(dir, name);
    await this.request("create_entry", { path, is_dir }, space.target);
    if (!this.spaces.includes(space)) return;
    if (dir !== space.rootPath) space.expandedDirs.add(dir);
    this.syncWatches();
    await this.loadDir(dir, space);
    if (!is_dir) await this.open(path, space);
  }

  async rename(entry: DirEntryItem) {
    const space = this.space;
    const from = entry.path;
    const name = await this.ask({
      title: this.t.rename,
      detail: parent(from),
      value: entry.name,
      action: this.t.rename,
    });
    if (!name || name === entry.name) return;
    if (name.includes("/") || name === "." || name === "..") throw new Error(this.t.errInvalidName);
    const to = join(parent(from), name);
    const move = (p: string) => (within(p, from) ? to + p.slice(from.length) : p);
    await this.request("rename_entry", { from, to }, space.target);
    for (const t of this.tabs)
      if (!t.service && !t.canvas && t.target === space.target && within(t.path, from)) {
        t.path = move(t.path);
        t.preview = previewKind(t.path);
        if (!t.preview) t.mode = "edit";
        else if (t.mode === "split" && t.preview !== "markdown") t.mode = "preview";
      }
    space.selected = { ...entry, path: to, name };
    for (const owner of this.spaces) {
      if (owner.target !== space.target) continue;
      owner.rootPath = move(owner.rootPath);
      owner.expandedDirs = new Set([...owner.expandedDirs].map(move));
      if (owner.selected && within(owner.selected.path, from)) {
        const path = move(owner.selected.path);
        owner.selected = { ...owner.selected, path, name: basename(path) };
      }
      for (const dir of owner.cache.keys()) if (within(dir, from)) owner.cache.delete(dir);
    }
    this.persistSpaces();
    const stars = this.readStars(space.target).map(move);
    if (this.space.target === space.target) this.stars = stars;
    localStorage.setItem("stars:" + space.target, JSON.stringify(stars));
    await this.refresh();
  }

  async remove(entry: DirEntryItem) {
    const space = this.space;
    const affected = this.tabs.filter(
      (t) => !t.service && !t.canvas && t.target === space.target && within(t.path, entry.path),
    );
    if (affected.some((t) => t.saving)) throw new Error(this.t.errWaitActiveSaves);
    const detail = this.t.askDeleteDetail(entry.path, entry.kind === "directory");
    if (
      !(await this.ask({
        title: this.t.askDeleteTitle(entry.name),
        detail,
        action: this.t.deleteAction,
        danger: true,
      }))
    )
      return;
    await this.request(
      "delete_entry",
      { path: entry.path, recursive: entry.kind === "directory" },
      space.target,
    );
    for (const tab of affected) {
      if (tab.isDirty) tab.hasDiskConflict = true;
      else {
        const owner = this.spaces.find((s) => s.tabs.includes(tab));
        if (owner) await this.close(tab, owner);
      }
    }
    for (const dir of space.expandedDirs) if (within(dir, entry.path)) space.expandedDirs.delete(dir);
    space.selected = undefined;
    this.syncWatches();
    await this.loadDir(parent(entry.path), space);
  }

  externalTerminal() {
    return invoke("open_terminal", {
      distro: this.ready!.distro,
      workspace_root: this.root,
      remote: this.space.remote ?? null,
      selected: this.space.selected
        ? { path: this.space.selected.path, is_dir: isDir(this.space.selected) }
        : null,
    });
  }
  private downloadId = 0;
  download?: DownloadJob;

  async startDownload(entry?: DirEntryItem) {
    if (!this.canDownload(entry)) return;
    const target = this.space.target;
    const path = entry?.path ?? this.root;
    const job: DownloadJob = {
      id: ++this.downloadId,
      name: basename(path) + (entry?.kind === "file" ? "" : ".zip"),
      status: "preparing",
      written: 0,
      total: 0,
      skipped: 0,
      speed: 0,
    };
    this.download = job;
    this.changed();
    let start: number | undefined;
    const progress = new Channel<DownloadProgress>((update) => {
      if (this.download !== job || !this.downloading || job.status === "cancelling") return;
      const now = performance.now();
      start ??= now;
      Object.assign(job, update);
      job.status = "running";
      job.speed = (update.written * 1000) / Math.max(now - start, 1);
      this.changed();
    });
    try {
      const saved = await invoke<(DownloadProgress & { name: string }) | null>("download_remote", {
        id: job.id,
        target,
        path,
        on_progress: progress,
      });
      if (saved) Object.assign(job, saved, { status: "done" });
      else this.download = undefined;
    } catch (e) {
      job.status = "failed";
      job.error = describe(e);
    }
    this.changed();
  }

  showDownload() {
    return invoke("show_download");
  }

  dismissDownload() {
    if (this.downloading) return;
    this.download = undefined;
    this.changed();
  }

  async cancelDownload() {
    const job = this.download;
    if (!job || !this.downloading || job.status === "cancelling") return;
    const before = job.status;
    job.status = "cancelling";
    this.changed();
    try {
      await invoke("cancel_download", { id: job.id });
    } catch (e) {
      if (job.status === "cancelling") job.status = before;
      this.changed();
      throw e;
    }
  }

  get downloading() {
    return !!this.download && this.download.status !== "done" && this.download.status !== "failed";
  }

  canDownload(entry?: DirEntryItem) {
    return !this.downloading && !!this.space.remote && this.online &&
      (entry ? entry.kind === "file" || entry.kind === "directory" : this.root !== "/");
  }
  reveal(path: string, is_dir = false) {
    if (this.space.remote) return Promise.reject(new Error(this.t.errRemoteNoUnc));
    return invoke("show_in_explorer", { distro: this.ready!.distro, path, is_dir });
  }
}
