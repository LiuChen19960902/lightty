import { lazy, Suspense, useEffect, useState, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { AlertCircle, BarChart3, FileCode2, FolderOpen, RefreshCw, Server, X } from "lucide-react";
import { WorkspaceStore, paneWidths, sizeLabel, writable } from "./state/workspaceStore";
import { shortcut } from "./terminal/transport";
import type { Distro, FsChanged, HerdrFocusChanged, LineEnding, Tab } from "./types/domain";
import { TopToolbar, ThemeSwitch } from "./components/TopToolbar";
import { FileTreeSidebar } from "./components/FileTreeSidebar";
import { TabBar } from "./components/TabBar";
import { RemoteHostDialog } from "./components/RemoteHostDialog";
import { ProjectSpaceDialog } from "./components/ProjectSpaceDialog";
import { ConflictDialog } from "./components/ConflictDialog";
import { DiffView } from "./diff/DiffView";
import { PreviewPane } from "./preview/PreviewPane";
import { ServicePreview } from "./preview/ServicePreview";
import "./styles/tokens.css";

const SharedCodeMirror = lazy(() =>
  import("./editor/SharedCodeMirror").then((m) => ({ default: m.SharedCodeMirror })),
);
const store = new WorkspaceStore();
const TerminalWorkspace = lazy(() => import("./terminal/TerminalWorkspace"));

function DistroPicker() {
  const { session, distros } = store;
  const busy = session.kind === "Connecting" || session.kind === "Discovering" || session.kind === "Idle";
  const systems = distros.filter((d) => d.is_system_distro);
  function card(d: Distro) {
    return (
      <div key={d.guid} className="distro-card">
        <Server />
        <div>
          <strong>{d.name}</strong>
          <small>
            WSL {d.version} · {d.running ? "运行中" : "已停止"}
            {d.is_default ? " · 默认" : ""}
          </small>
        </div>
        <button className="primary" onClick={() => store.run(store.connect(d, !d.running))}>
          {d.running ? "连接" : "启动并连接"}
        </button>
      </div>
    );
  }
  return (
    <>
      <header className="toolbar idle">
        <Server />
        <strong>Lightty</strong>
        <ThemeSwitch store={store} />
      </header>
      <div className="distro-list">
        {busy ? (
          <p>
            {session.kind === "Connecting"
              ? (session.isBooting ? "正在启动 " : "正在连接 ") + session.distro
              : "正在读取发行版…"}
          </p>
        ) : (
          <>
            <h1>
              WSL 发行版
              <button title="刷新发行版" onClick={() => store.run(store.discover())}>
                <RefreshCw />
              </button>
            </h1>
            {session.kind === "Error" && <div className="notice">{session.message}</div>}
            {session.kind === "NoDistros" && <p>未找到已安装的 WSL 发行版。安装后点击刷新。</p>}
            {distros.filter((d) => !d.is_system_distro).map(card)}
            {systems.length > 0 && (
              <details>
                <summary>系统发行版 · {systems.length}</summary>
                {systems.map(card)}
              </details>
            )}
          </>
        )}
      </div>
    </>
  );
}

function StatusBar({ position }: { position: string }) {
  const t = store.inspectorOpen ? store.active : undefined;
  const encoding =
    t?.meta.status === "utf8"
      ? t.meta.has_bom
        ? "UTF-8 BOM"
        : "UTF-8"
      : t?.meta.status === "lossy_non_utf8"
        ? "只读非 UTF-8"
        : "";
  return (
    <footer className="status">
      <span className="connected">
        <i />
        {store.space.remote?.host ?? store.ready!.distro}
      </span>
      <span className="file-path" title={(t?.service ? t.service.url || "本地服务预览" : t?.path) ?? store.activeTerminal?.cwd ?? store.root}>
        {(t?.service ? t.service.url || "本地服务预览" : t?.path) ?? store.activeTerminal?.cwd ?? store.root}
      </span>
      {t && !t.diff && !t.service && (
        <>
          {t.saving && <span>正在保存</span>}
          {position && <span>{position}</span>}
          {encoding && <span>{encoding}</span>}
          {t.meta.status === "utf8" && (
            <select
              aria-label="行尾序列"
              disabled={!writable(t)}
              value={t.ending}
              onChange={(e) => store.edit(t, t.text, e.target.value as LineEnding)}
            >
              <option value="lf">LF</option>
              <option value="crlf">CRLF</option>
              <option value="mixed">MIXED</option>
            </select>
          )}
          <span>{sizeLabel(t.meta.size)}</span>
        </>
      )}
    </footer>
  );
}

function Info({ tab }: { tab: Tab }) {
  const { meta } = tab;
  return (
    <div className="empty">
      <FileCode2 />
      <strong>{meta.status === "too_large" ? "文件超过编辑上限" : "二进制文件"}</strong>
      <span>
        {sizeLabel(meta.size)}
        {meta.status === "too_large" && " · 上限 " + sizeLabel(meta.limit_bytes)}
      </span>
      <div>
        {tab.preview === "image" && (
          <button
            onClick={() => {
              tab.mode = "preview";
              store.changed();
            }}
          >
            预览图片
          </button>
        )}
        {!store.space.remote && (
          <button onClick={() => store.run(store.reveal(tab.path))}>
            <FolderOpen />
            在资源管理器中显示
          </button>
        )}
      </div>
    </div>
  );
}

function Workbench() {
  const [position, setPosition] = useState("");
  const [viewport, setViewport] = useState(innerWidth);
  const { space } = store;
  const [treeWidth, setTreeWidth] = useState(250);
  const [dockWidth, setDockWidth] = useState<number>();
  useEffect(() => {
    const resize = () => setViewport(innerWidth);
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  const widths = paneWidths(
    viewport,
    space.sidebarCollapsed ? null : treeWidth,
    store.inspectorOpen ? (dockWidth ?? Math.round(viewport * 0.42)) : null,
  );
  const tab = store.active;
  const isDiff = !!tab?.diff;
  const isService = !!tab?.service;
  const info = !isDiff && !isService && tab && (tab.meta.status === "too_large" || tab.meta.status === "binary");
  const preview =
    !isDiff &&
    !isService &&
    store.online &&
    tab?.preview &&
    tab.mode !== "edit" &&
    (tab.preview !== "markdown" || !info);
  return (
    <>
      <TopToolbar store={store} />
      <div className="workspace" hidden={store.usageOpen}>
        <Suspense fallback={<main className="terminal-workspace" aria-busy="true" />}>
          <TerminalWorkspace store={store} />
        </Suspense>
        <section
          className="inspector"
          aria-label="编辑与预览"
          hidden={!store.inspectorOpen}
          style={{ width: widths.dock }}
        >
          <div
            role="separator"
            aria-label="调整编辑与预览宽度"
            aria-orientation="vertical"
            className="resize"
            onPointerDown={(e) => e.currentTarget.setPointerCapture(e.pointerId)}
            onPointerMove={(e) => {
              if (e.currentTarget.hasPointerCapture(e.pointerId))
                setDockWidth(
                  paneWidths(
                    viewport,
                    space.sidebarCollapsed ? null : widths.tree,
                    viewport - widths.tree - e.clientX,
                  ).dock,
                );
            }}
            onDoubleClick={() => setDockWidth(undefined)}
          />
          <TabBar store={store} />
          {tab?.hasDiskConflict && (
            <div className="notice">
              <AlertCircle />
              磁盘上的文件已更改或被删除。
              {writable(tab) && <button onClick={() => store.run(store.save(tab))}>处理冲突</button>}
            </div>
          )}
          {tab?.meta.status === "lossy_non_utf8" && (
            <div className="notice">
              <AlertCircle />
              只读非 UTF-8 · 仅显示有损预览，已禁用保存。
            </div>
          )}
          {!isDiff && !isService && tab?.meta.status === "utf8" && tab.meta.readonly && (
            <div className="notice">文件只读，已禁用保存。</div>
          )}
          <div className="panes">
            {isService && tab && <ServicePreview key={tab.id} store={store} tab={tab} />}
            {isDiff && tab && <DiffView key={tab.id} store={store} tab={tab} />}
            {info && (!preview || tab.mode !== "preview") && <Info tab={tab} />}
            <section
              className="editing"
              hidden={!tab || isDiff || isService || !!info || (!!preview && tab.mode === "preview")}
            >
              {store.tabs.some((t) => !t.diff && !t.service) && (
                <Suspense fallback={null}>
                  <SharedCodeMirror store={store} position={setPosition} />
                </Suspense>
              )}
            </section>
            {tab && preview && <PreviewPane key={tab.id} store={store} tab={tab} />}
          </div>
        </section>
        <aside className="project-sidebar" hidden={space.sidebarCollapsed} style={{ width: widths.tree }}>
          <div
            role="separator"
            aria-label="调整项目树宽度"
            aria-orientation="vertical"
            className="resize"
            onPointerDown={(e) => e.currentTarget.setPointerCapture(e.pointerId)}
            onPointerMove={(e) => {
              if (e.currentTarget.hasPointerCapture(e.pointerId))
                setTreeWidth(
                  paneWidths(viewport, viewport - e.clientX, store.inspectorOpen ? widths.dock : null).tree,
                );
            }}
            onDoubleClick={() => setTreeWidth(250)}
          />
          <FileTreeSidebar key={space.id} store={store} />
        </aside>
      </div>
      {(store.usageOpen || store.usageSession) && (
        <section className="usage-stage" aria-label="用量看板" hidden={!store.usageOpen}>
          {store.usageSession ? (
            <iframe
              key={store.usageSession.token}
              className="usage-iframe"
              title="AI Agent 用量与行为审计看板"
              sandbox="allow-scripts allow-same-origin allow-forms"
              src={store.usageSession.url}
            />
          ) : store.usageError ? (
            <div className="empty">
              <AlertCircle />
              <strong>无法打开用量看板</strong>
              <span>{store.usageError}</span>
              <div>
                <button className="primary" onClick={() => store.run(store.openUsageDashboard(true))}>
                  重试
                </button>
                <button onClick={() => store.closeUsageDashboard()}>返回工作区</button>
              </div>
            </div>
          ) : (
            <div className="empty">
              <BarChart3 />
              <strong>正在初始化用量看板…</strong>
              <span>仅按需读取本地 WSL 只读日志，终端与编辑器保持后台运行。</span>
            </div>
          )}
        </section>
      )}
      {store.remoteDialog && <RemoteHostDialog store={store} />}
      {store.projectDialog && <ProjectSpaceDialog store={store} />}
      <StatusBar position={position} />
    </>
  );
}

export default function App() {
  useSyncExternalStore(store.subscribe, store.snapshot);
  useEffect(() => {
    const subscription = listen<FsChanged>("FsChanged", (e) => store.onFsChanged(e.payload));
    const herdr = listen<HerdrFocusChanged>("HerdrFocusChanged", (e) => store.onHerdrFocus(e.payload));
    const remote = listen<{ target: string; reason: string }>("RemoteDisconnected", (e) =>
      store.onDisconnected(e.payload.target, e.payload.reason),
    );
    store.run(remote);
    store.run(herdr);
    store.run(subscription);
    if (store.session.kind === "Idle") store.run(store.discover());
    function key(e: KeyboardEvent) {
      if (
        !store.ready ||
        store.usageOpen ||
        store.projectDialog ||
        store.remoteDialog ||
        store.question ||
        store.conflict ||
        !(e.target instanceof Element)
      )
        return;
      if (e.target.closest(".xterm")) return;
      const action = shortcut(e, !!e.target.closest(".terminal-stage"));
      if (!action) return;
      e.preventDefault();
      const repeatable = action === "zoom-in" || action === "zoom-out";
      if (e.repeat && !repeatable) return;
      if (action === "zoom-in") store.zoomTerminal(1);
      if (action === "zoom-out") store.zoomTerminal(-1);
      if (action === "zoom-reset") store.resetTerminalZoom();
      if (action === "sidebar") store.toggleSidebar();
      if (action === "close-file" && store.active) store.run(store.close(store.active));
      if (action === "save" && store.active) store.run(store.save(store.active));
    }
    function focus() {
      if (store.active) store.run(store.inspect(store.active));
    }
    function leave(e: BeforeUnloadEvent) {
      if (store.tabs.some((t) => t.isDirty)) {
        e.preventDefault();
        e.returnValue = true;
      }
    }
    function onUsageMessage(e: MessageEvent) {
      const session = store.usageSession;
      if (!session || !e.data || typeof e.data !== "object") return;
      try {
        if (e.origin !== new URL(session.url).origin) return;
      } catch {
        return;
      }
      const msg = e.data as { type?: unknown; tz?: unknown; altTz?: unknown; text?: unknown };
      if (msg.type === "lightty:usage-tz" && typeof msg.tz === "string") {
        store.setUsageTz(msg.tz, typeof msg.altTz === "string" ? msg.altTz : undefined);
      } else if (msg.type === "lightty:usage-copy" && typeof msg.text === "string") {
        void invoke("write_clipboard_text", { text: msg.text }).catch(() => {});
      }
    }
    window.addEventListener("keydown", key, true);
    window.addEventListener("focus", focus);
    window.addEventListener("beforeunload", leave);
    window.addEventListener("message", onUsageMessage);
    return () => {
      void remote.then((off) => off()).catch(() => {});
      void herdr.then((off) => off()).catch(() => {});
      void subscription.then((off) => off()).catch(() => {});
      window.removeEventListener("keydown", key, true);
      window.removeEventListener("focus", focus);
      window.removeEventListener("beforeunload", leave);
      window.removeEventListener("message", onUsageMessage);
    };
  }, []);
  return (
    <div
      className="shell"
      data-theme={store.dark ? "dark" : "light"}
      onContextMenu={(e) => {
        if (
          e.target instanceof Element &&
          !e.target.closest(".xterm") &&
          e.target.closest("input, textarea, .cm-editor, .markdown")
        )
          return;
        e.preventDefault();
      }}
    >
      {store.ready ? <Workbench /> : <DistroPicker />}
      {store.error && (
        <div role="alert" className="toast">
          <AlertCircle />
          {store.error}
          <button
            title="关闭"
            onClick={() => {
              store.error = "";
              store.changed();
            }}
          >
            <X />
          </button>
        </div>
      )}
      <ConflictDialog store={store} />
    </div>
  );
}
