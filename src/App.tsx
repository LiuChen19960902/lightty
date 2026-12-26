import { lazy, Suspense, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { AlertCircle, BarChart3, FileCode2, FolderOpen, RefreshCw, Server, X } from "lucide-react";
import { WorkspaceStore, paneWidths, sizeLabel, writable } from "./state/workspaceStore";
import { shortcut } from "./terminal/transport";
import type { Distro, FsChanged, HerdrFocusChanged, LineEnding, Tab } from "./types/domain";
import { TopToolbar, ThemeSwitch, LangSwitch } from "./components/TopToolbar";
import { FileTreeSidebar } from "./components/FileTreeSidebar";
import { TabBar } from "./components/TabBar";
import { RemoteHostDialog } from "./components/RemoteHostDialog";
import { SettingsDialog } from "./components/SettingsDialog";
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
const CanvasWorkspace = lazy(() => import("./canvas/CanvasWorkspace"));

function DistroPicker() {
  const { session, distros, t } = store;
  const busy = session.kind === "Connecting" || session.kind === "Discovering" || session.kind === "Idle";
  const systems = distros.filter((d) => d.is_system_distro);
  function card(d: Distro) {
    return (
      <div key={d.guid} className="distro-card">
        <Server />
        <div>
          <strong>{d.name}</strong>
          <small>
            {t.wslVersion(d.version)} · {d.running ? t.running : t.stopped}
            {d.is_default ? " · " + t.defaultBadge : ""}
          </small>
        </div>
        <button className="primary" onClick={() => store.run(store.connect(d, !d.running))}>
          {d.running ? t.connect : t.startAndConnect}
        </button>
      </div>
    );
  }
  return (
    <>
      <header className="toolbar idle">
        <Server />
        <strong>Lightty</strong>
        <LangSwitch store={store} />
        <ThemeSwitch store={store} />
      </header>
      <div className="distro-list">
        {busy ? (
          <p>
            {session.kind === "Connecting"
              ? session.isBooting
                ? t.startingDistro(session.distro)
                : t.connectingDistro(session.distro)
              : t.loadingDistros}
          </p>
        ) : (
          <>
            <h1>
              {t.wslDistributions}
              <button title={t.refreshDistros} onClick={() => store.run(store.discover())}>
                <RefreshCw />
              </button>
            </h1>
            {session.kind === "Error" && <div className="notice">{session.message}</div>}
            {session.kind === "NoDistros" && <p>{t.noDistrosMessage}</p>}
            {distros.filter((d) => !d.is_system_distro).map(card)}
            {systems.length > 0 && (
              <details>
                <summary>{t.systemDistros(systems.length)}</summary>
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
  const { t: tr } = store;
  const t = store.inspectorOpen ? store.active : undefined;
  const encoding =
    t?.meta.status === "utf8"
      ? t.meta.has_bom
        ? "UTF-8 BOM"
        : "UTF-8"
      : t?.meta.status === "lossy_non_utf8"
        ? tr.readOnlyNonUtf8
        : "";
  const locationText =
    (t?.canvas ? t.canvas.canvasPath : t?.service ? t.service.url || tr.localServicePreview : t?.path) ??
    store.activeTerminal?.cwd ??
    store.root;
  return (
    <footer className="status">
      <span className="connected">
        <i />
        {store.space.remote?.host ?? store.ready!.distro}
      </span>
      <span className="file-path" title={locationText}>
        {locationText}
      </span>
      {t && !t.diff && !t.service && !t.canvas && (
        <>
          {t.saving && <span>{tr.saving}</span>}
          {position && <span>{position}</span>}
          {encoding && <span>{encoding}</span>}
          {t.meta.status === "utf8" && (
            <select
              aria-label={tr.lineEndings}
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
  const { t } = store;
  return (
    <div className="empty">
      <FileCode2 />
      <strong>{meta.status === "too_large" ? t.fileTooLarge : t.binaryFile}</strong>
      <span>
        {sizeLabel(meta.size)}
        {meta.status === "too_large" && t.limitPrefix(sizeLabel(meta.limit_bytes))}
      </span>
      <div>
        {(tab.preview === "image" || tab.preview === "video") && (
          <button
            onClick={() => {
              tab.mode = "preview";
              store.changed();
            }}
          >
            {tab.preview === "video" ? t.previewVideo : t.previewImage}
          </button>
        )}
        {!store.space.remote && (
          <button onClick={() => store.run(store.reveal(tab.path))}>
            <FolderOpen />
            {t.showInExplorer}
          </button>
        )}
      </div>
    </div>
  );
}

function Workbench() {
  const [position, setPosition] = useState("");
  const [viewport, setViewport] = useState(innerWidth);
  const usageFrameRef = useRef<HTMLIFrameElement>(null);
  const { space, t } = store;
  const [treeWidth, setTreeWidth] = useState(250);
  const [dockWidth, setDockWidth] = useState<number>();
  useEffect(() => {
    const resize = () => setViewport(innerWidth);
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  function syncUsageLang() {
    const session = store.usageSession;
    const win = usageFrameRef.current?.contentWindow;
    if (!session || !win) return;
    try {
      win.postMessage({ type: "lightty:usage-lang", lang: store.lang }, new URL(session.url).origin);
    } catch {
      // Ignore unreachable iframe origins.
    }
  }
  useEffect(() => {
    syncUsageLang();
  }, [store.lang, store.usageSession]);
  const widths = paneWidths(
    viewport,
    space.sidebarCollapsed ? null : treeWidth,
    store.inspectorOpen ? (dockWidth ?? Math.round(viewport * 0.42)) : null,
  );
  const tab = store.active;
  const isDiff = !!tab?.diff;
  const isService = !!tab?.service;
  const isCanvas = !!tab?.canvas;
  const info =
    !isDiff && !isService && !isCanvas && tab && (tab.meta.status === "too_large" || tab.meta.status === "binary");
  const preview =
    !isDiff &&
    !isService &&
    !isCanvas &&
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
          aria-label={t.editorAndPreview}
          hidden={!store.inspectorOpen}
          style={{ width: widths.dock }}
        >
          <div
            role="separator"
            aria-label={t.resizeEditorWidth}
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
              {t.fileChangedOrDeletedNotice}
              {writable(tab) && <button onClick={() => store.run(store.save(tab))}>{t.resolveConflict}</button>}
            </div>
          )}
          {tab?.meta.status === "lossy_non_utf8" && (
            <div className="notice">
              <AlertCircle />
              {t.readOnlyNonUtf8Notice}
            </div>
          )}
          {!isDiff && !isService && tab?.meta.status === "utf8" && tab.meta.readonly && (
            <div className="notice">{t.readOnlyFileNotice}</div>
          )}
          <div className="panes">
            {isCanvas && tab && (
              <Suspense fallback={<div className="empty">{t.loadingCanvas}</div>}>
                <CanvasWorkspace key={tab.id} store={store} tab={tab} />
              </Suspense>
            )}
            {isService && tab && <ServicePreview key={tab.id} store={store} tab={tab} />}
            {isDiff && tab && <DiffView key={tab.id} store={store} tab={tab} />}
            {info && (!preview || tab.mode !== "preview") && <Info tab={tab} />}
            <section
              className="editing"
              hidden={!tab || isDiff || isService || isCanvas || !!info || (!!preview && tab.mode === "preview")}
            >
              {store.tabs.some((t) => !t.diff && !t.service && !t.canvas) && (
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
            aria-label={t.resizeTreeWidth}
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
        <section className="usage-stage" aria-label={t.usageDashboard} hidden={!store.usageOpen}>
          {store.usageSession ? (
            <iframe
              ref={usageFrameRef}
              key={store.usageSession.token}
              className="usage-iframe"
              title={t.usageDashboardTitle}
              sandbox="allow-scripts allow-same-origin allow-forms"
              src={store.usageSession.url}
              onLoad={syncUsageLang}
            />
          ) : store.usageError ? (
            <div className="empty">
              <AlertCircle />
              <strong>{t.unableToOpenUsage}</strong>
              <span>{store.usageError}</span>
              <div>
                <button className="primary" onClick={() => store.run(store.openUsageDashboard(true))}>
                  {t.retry}
                </button>
                <button onClick={() => store.closeUsageDashboard()}>{t.backToWorkspace}</button>
              </div>
            </div>
          ) : (
            <div className="empty">
              <BarChart3 />
              <strong>{t.initializingUsage}</strong>
              <span>{t.usageInitSub}</span>
            </div>
          )}
        </section>
      )}
      {store.remoteDialog && <RemoteHostDialog store={store} />}
      {store.settingsDialog && <SettingsDialog store={store} />}
      {store.projectDialog && <ProjectSpaceDialog store={store} />}
      <StatusBar position={position} />
    </>
  );
}

export default function App() {
  useSyncExternalStore(store.subscribe, store.snapshot);
  useEffect(() => {
    document.documentElement.lang = store.lang === "zh" ? "zh-CN" : "en";
  }, [store.lang]);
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
        store.settingsDialog ||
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
            title={store.t.close}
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
