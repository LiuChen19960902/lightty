import { useLayoutEffect, useRef } from "react";
import {
  AlertTriangle,
  Columns2,
  Eye,
  GitCompareArrows,
  Globe,
  SquarePen,
  Save,
  Workflow,
  X,
  PanelRightClose,
} from "lucide-react";
import { basename, parent, servicePreviewLabel, writable, type WorkspaceStore } from "../state/workspaceStore";
import { FileIcon } from "./FileIcons";

export function TabBar({ store }: { store: WorkspaceStore }) {
  const active = store.active;
  const { t } = store;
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
        aria-label={t.fileTabs}
        ref={list}
        onWheel={(e) => {
          e.currentTarget.scrollLeft += e.deltaY;
        }}
      >
        {store.space.tabs.map((tab) => {
          const label = tab.canvas
            ? t.canvasTabLabel(basename(parent(parent(tab.canvas.canvasPath))))
            : tab.service
              ? servicePreviewLabel(tab.service.url, store.lang)
              : basename(tab.path);
          const tooltip = tab.canvas
            ? t.canvasTabTooltip(tab.canvas.canvasPath)
            : tab.service
              ? tab.service.url || t.localServicePreview
              : (tab.diff ? (tab.diff.staged ? t.stagedDiffPrefix : t.diffPrefix) : "") + tab.path;
          return (
            <div
              key={tab.id}
              className={"tab" + (active === tab ? " current" : "")}
              title={tooltip}
            >
              <button role="tab" aria-selected={active === tab} onClick={() => store.activate(tab)}>
                {tab.canvas ? (
                  <Workflow className="service-tab-icon" />
                ) : tab.service ? (
                  <Globe className="service-tab-icon" />
                ) : tab.diff ? (
                  <GitCompareArrows className="diff-tab-icon" />
                ) : (
                  <FileIcon path={tab.path} />
                )}
                <span>{label}</span>
                {tab.diff && <small>{tab.diff.staged ? t.staged : t.diffBadge}</small>}
                {tab.hasDiskConflict && <AlertTriangle className="warning" aria-label={t.diskConflict} />}
                {tab.isDirty && <i aria-label={t.unsaved} />}
              </button>
              <button
                aria-label={t.closeTabLabel(label)}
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
          {!active.diff && !active.service && !active.canvas && (
            <>
              <button
                title={t.viewGitDiffCurrent}
                onClick={() => store.run(store.openDiffForFile(active.path))}
              >
                <GitCompareArrows />
              </button>
              <button
                title={t.saveShortcut}
                disabled={!writable(active) || active.saving}
                onClick={() => store.run(store.save(active))}
              >
                <Save />
              </button>
            </>
          )}
          {!active.diff && !active.service && !active.canvas && active.preview && (
            <div className="mode-group" role="group" aria-label={t.viewMode}>
              {(
                [
                  ["edit", t.editOnly, SquarePen],
                  ...(active.preview === "markdown" ? ([["split", t.splitView, Columns2]] as const) : []),
                  ["preview", t.previewOnly, Eye],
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
          <button title={t.collapseEditorAndPreview} onClick={() => store.toggleInspector()}>
            <PanelRightClose />
          </button>
        </div>
      )}
    </div>
  );
}
