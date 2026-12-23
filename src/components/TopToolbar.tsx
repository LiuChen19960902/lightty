import { useLayoutEffect, useRef } from "react";
import {
  BarChart3,
  Globe,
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
  X,
} from "lucide-react";
import { basename, type WorkspaceStore } from "../state/workspaceStore";

export function ThemeSwitch({ store }: { store: WorkspaceStore }) {
  return (
    <button
      title={store.dark ? "浅色模式" : "深色模式"}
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
  const { space } = store;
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
        aria-label="项目空间"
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
                {project.tabs.some((t) => t.isDirty) && <i aria-label="有未保存文件" />}
              </button>
              {active && (
                <>
                  <button
                    title="重命名项目"
                    aria-label="重命名项目"
                    onClick={() => store.run(store.renameSpace())}
                  >
                    <Pencil />
                  </button>
                  <button
                    title={store.spaces.length === 1 ? "保留至少一个项目" : "关闭项目"}
                    aria-label="关闭项目"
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
        title="新建项目"
        onClick={() => {
          store.projectDialog = true;
          store.changed();
        }}
      >
        <Plus />
        新建项目
      </button>
      <button
        className="remote-action"
        title="连接 SSH / Mosh 主机"
        onClick={() => {
          store.remoteDialog = true;
          store.changed();
        }}
      >
        <Network />
        远程主机
      </button>
      <button
        className={"usage-action" + (store.usageOpen ? " is-active" : "")}
        aria-pressed={store.usageOpen}
        title={store.usageOpen ? "返回项目工作区" : "打开 AI Agent 用量与行为审计看板"}
        onClick={() => store.run(store.toggleUsageDashboard())}
      >
        <BarChart3 />
        <span>用量看板</span>
      </button>
      {space.tabs.length > 0 && space.inspectorCollapsed && (
        <button className="restore-dock" title="展开编辑与预览" onClick={() => store.toggleInspector()}>
          <PanelRightOpen />
          <span>{space.tabs.length}</span>
          {space.tabs.some((tab) => tab.isDirty) && <i aria-label="有未保存文件" />}
        </button>
      )}
      {!space.remote && (
        <button
          className="service-action"
          title="预览本地运行中的 Web 服务 (localhost / 127.0.0.1)"
          onClick={() => {
            store.closeUsageDashboard();
            store.openServicePreview();
          }}
        >
          <Globe />
          <span>服务预览</span>
        </button>
      )}
      <button
        className="launch"
        title={"在外部 Windows Terminal 中打开 " + store.targetDir}
        onClick={() => store.run(store.externalTerminal())}
      >
        <SquareTerminal />
        <span>外部终端</span>
      </button>

      <ThemeSwitch store={store} />
      <button
        title="切换项目树 (Ctrl+Shift+B)"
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
    <nav className="bookmarks" aria-label="快捷路径">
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
