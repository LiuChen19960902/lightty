import { useLayoutEffect, useRef } from "react";
import {
  BarChart3,
  Globe,
  Languages,
  Layers,
  Moon,
  PanelRight,
  PanelRightOpen,
  Pencil,
  Plus,
  Network,
  SquareTerminal,
  Star,
  Sun,
  Workflow,
  X,
} from "lucide-react";
import { basename, type WorkspaceStore } from "../state/workspaceStore";

export function LangSwitch({ store }: { store: WorkspaceStore }) {
  const { t, lang } = store;
  const label = lang === "zh" ? t.switchToEnglish : t.switchToChinese;
  return (
    <button
      className="lang-switch"
      title={label}
      aria-label={label}
      onClick={() => store.toggleLang()}
    >
      <span className={lang === "en" ? "is-active" : undefined}>EN</span>
      <span className="lang-sep">/</span>
      <span className={lang === "zh" ? "is-active" : undefined}>中</span>
    </button>
  );
}

export function ThemeSwitch({ store }: { store: WorkspaceStore }) {
  const { t } = store;
  return (
    <button
      title={store.dark ? t.lightMode : t.darkMode}
      onClick={() => {
        store.dark = !store.dark;
        localStorage.setItem("theme", store.dark ? "dark" : "light");
        store.changed();
      }}
    >
      {store.dark ? <Sun /> : <Moon />}
    </button>
  );
}

export function TopToolbar({ store }: { store: WorkspaceStore }) {
  const strip = useRef<HTMLDivElement>(null);
  const { space, t } = store;
  useLayoutEffect(() => {
    strip.current
      ?.querySelector('[aria-selected="true"]')
      ?.parentElement?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [space, space.name, store.spaces.length]);
  return (
    <header className="toolbar">

      <div
        className="spaces-strip"
        ref={strip}
        role="tablist"
        aria-label={t.projectSpaces}
        onWheel={(e) => {
          e.currentTarget.scrollLeft += e.deltaY;
        }}
      >
        {store.spaces.map((project) => {
          const active = project === space;
          return (
            <div className={"space-pill" + (active ? " current" : "")} key={project.id}>
              <button
                role="tab"
                aria-selected={active}
                title={
                  project.name + "\n" + (project.remote ? project.remote.host + " · " : "") + project.rootPath
                }
                onClick={() => {
                  if (!active || !project.activated) store.switchSpace(project);
                  else if (store.usageOpen) store.closeUsageDashboard();
                }}
                onDoubleClick={() => store.run(store.renameSpace())}
              >
                {project.remote ? <Network /> : <Layers />}
                <span>{project.name}</span>
                {project.remote && (
                  <small className="host-badge">
                    {project.name === project.remote.host
                      ? project.remote.transport.toUpperCase()
                      : project.remote.host}
                  </small>
                )}
                {project.tabs.some((tab) => tab.isDirty) && <i aria-label={t.unsavedFiles} />}
              </button>
              {active && (
                <>
                  <button
                    title={t.renameProject}
                    aria-label={t.renameProject}
                    onClick={() => store.run(store.renameSpace())}
                  >
                    <Pencil />
                  </button>
                  <button
                    title={store.spaces.length === 1 ? t.keepAtLeastOneProject : t.closeProject}
                    aria-label={t.closeProject}
                    disabled={store.spaces.length === 1}
                    onClick={() => store.run(store.closeSpace())}
                  >
                    <X />
                  </button>
                </>
              )}
            </div>
          );
        })}
      </div>
      <button
        className="add-space"
        title={t.newProject}
        onClick={() => {
          store.projectDialog = true;
          store.changed();
        }}
      >
        <Plus />
        {t.newProject}
      </button>
      <button
        className="remote-action"
        title={t.connectSshMoshHost}
        onClick={() => {
          store.remoteDialog = true;
          store.changed();
        }}
      >
        <Network />
        {t.remoteHost}
      </button>
      <button
        className={"usage-action" + (store.usageOpen ? " is-active" : "")}
        aria-pressed={store.usageOpen}
        title={store.usageOpen ? t.backToWorkspace : t.openUsageDashboardTitle}
        onClick={() => store.run(store.toggleUsageDashboard())}
      >
        <BarChart3 />
        <span>{t.usage}</span>
      </button>
      {space.tabs.length > 0 && space.inspectorCollapsed && (
        <button className="restore-dock" title={t.expandEditorAndPreview} onClick={() => store.toggleInspector()}>
          <PanelRightOpen />
          <span>{space.tabs.length}</span>
          {space.tabs.some((tab) => tab.isDirty) && <i aria-label={t.unsavedFiles} />}
        </button>
      )}
      <button
        className={"service-action" + (store.active?.canvas && store.inspectorOpen ? " is-active" : "")}
        title={t.openCanvasTitle}
        onClick={() => {
          store.closeUsageDashboard();
          store.openCanvas();
        }}
      >
        <Workflow />
        <span>{t.canvas}</span>
      </button>
      {!space.remote && (
        <button
          className="service-action"
          title={t.previewLocalServiceTitle}
          onClick={() => {
            store.closeUsageDashboard();
            store.openServicePreview();
          }}
        >
          <Globe />
          <span>{t.servicePreview}</span>
        </button>
      )}
      <button
        className={"service-action" + (store.herdrRailDialog ? " is-active" : "")}
        title={t.herdrRailTitle}
        onClick={() => {
          store.herdrRailDialog = true;
          store.changed();
        }}
      >
        <Languages />
        <span>{t.herdrRail}</span>
      </button>
      <button
        className="launch"
        title={t.openExternalTerminalTitle(store.targetDir)}
        onClick={() => store.run(store.externalTerminal())}
      >
        <SquareTerminal />
        <span>{t.externalTerminal}</span>
      </button>

      <LangSwitch store={store} />
      <ThemeSwitch store={store} />
      <button
        title={t.toggleProjectTree}
        aria-expanded={!space.sidebarCollapsed}
        onClick={() => store.toggleSidebar()}
      >
        <PanelRight />
      </button>
    </header>
  );
}

export function Bookmarks({
  store,
  path: current = store.root,
  go,
  onlyStars = false,
}: {
  store: WorkspaceStore;
  path?: string;
  go?: (path: string) => void;
  onlyStars?: boolean;
}) {
  const local = !!go || !store.space.remote;
  const { home, default_root } =
    !local && store.connection?.kind === "online" ? store.connection.env : store.ready!.envInfo;
  const stars = go && store.space.remote ? store.readStars(store.ready!.distro) : store.stars;
  const customRoot = default_root && default_root !== home && default_root !== "/" ? default_root : "";
  const paths = onlyStars
    ? [...new Set(stars)]
    : [...new Set([...(customRoot ? [customRoot] : []), home, "/", ...stars])];
  if (!paths.length) return null;
  return (
    <nav className="bookmarks" aria-label={store.t.quickPaths}>
      {paths.map((path) => (
        <button
          key={path}
          title={path}
          className={customRoot && path === customRoot ? "pinned" : ""}
          aria-current={current === path ? "location" : undefined}
          onClick={() => (go ? go(path) : store.run(store.navigate(path)))}
        >
          {customRoot && path === customRoot ? (
            basename(path)
          ) : path === home ? (
            "$HOME"
          ) : path === "/" ? (
            "/"
          ) : (
            <>
              <Star />
              {basename(path)}
            </>
          )}
        </button>
      ))}
    </nav>
  );
}
