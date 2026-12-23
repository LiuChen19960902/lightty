import { useLayoutEffect, useRef } from "react";
import {
  AlertTriangle,
  Columns2,
  Eye,
  GitCompareArrows,
  Globe,
  SquarePen,
  Save,
  X,
  PanelRightClose,
} from "lucide-react";
import { basename, servicePreviewLabel, writable, type WorkspaceStore } from "../state/workspaceStore";
import { FileIcon } from "./FileIcons";

export function TabBar({ store }: { store: WorkspaceStore }) {
  const active = store.active;
  const list = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const container = list.current!;
    const reveal = () =>
      container.querySelector(".current")?.scrollIntoView({ block: "nearest", inline: "nearest" });
    const observer = new ResizeObserver(reveal);
    observer.observe(container);
    reveal();
    return () => observer.disconnect();
  }, [active?.id]);
  return (
    <div className="tabbar">
      <div
        role="tablist"
        aria-label="文件标签"
        ref={list}
        onWheel={(e) => {
          e.currentTarget.scrollLeft += e.deltaY;
        }}
      >
        {store.space.tabs.map((tab) => {
          const label = tab.service ? servicePreviewLabel(tab.service.url) : basename(tab.path);
          const tooltip = tab.service
            ? tab.service.url || "本地服务预览"
            : (tab.diff ? (tab.diff.staged ? "[暂存 Diff] " : "[Diff] ") : "") + tab.path;
          return (
            <div
              key={tab.id}
              className={"tab" + (active === tab ? " current" : "")}
              title={tooltip}
            >
              <button role="tab" aria-selected={active === tab} onClick={() => store.activate(tab)}>
                {tab.service ? (
                  <Globe className="service-tab-icon" />
                ) : tab.diff ? (
                  <GitCompareArrows className="diff-tab-icon" />
                ) : (
                  <FileIcon path={tab.path} />
                )}
                <span>{label}</span>
                {tab.diff && <small>{tab.diff.staged ? "暂存" : "Diff"}</small>}
                {tab.hasDiskConflict && <AlertTriangle className="warning" aria-label="磁盘冲突" />}
                {tab.isDirty && <i aria-label="未保存" />}
              </button>
              <button
                aria-label={"关闭 " + label}
                className="close"
                disabled={tab.saving}
                onClick={() => store.run(store.close(tab))}
              >
                <X />
              </button>
            </div>
          );
        })}
      </div>
      {active && (
        <div className="tab-actions">
          {!active.diff && !active.service && (
            <>
              <button
                title="查看当前文件 Git Diff"
                onClick={() => store.run(store.openDiffForFile(active.path))}
              >
                <GitCompareArrows />
              </button>
              <button
                title="保存 (Ctrl+S)"
                disabled={!writable(active) || active.saving}
                onClick={() => store.run(store.save(active))}
              >
                <Save />
              </button>
            </>
          )}
          {!active.diff && !active.service && active.preview && (
            <div className="mode-group" role="group" aria-label="视图模式">
              {(
                [
                  ["edit", "仅编辑", SquarePen],
                  ...(active.preview === "markdown" ? ([["split", "左右分栏", Columns2]] as const) : []),
                  ["preview", "仅预览", Eye],
                ] as const
              ).map(([mode, label, Icon]) => (
                <button
                  key={mode}
                  aria-pressed={active.mode === mode}
                  title={label}
                  onClick={() => {
                    active.mode = mode;
                    store.changed();
                  }}
                >
                  <Icon />
                </button>
              ))}
            </div>
          )}
          <button title="收起编辑与预览" onClick={() => store.toggleInspector()}>
            <PanelRightClose />
          </button>
        </div>
      )}
    </div>
  );
}
