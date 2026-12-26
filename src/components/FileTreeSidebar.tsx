import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  ArrowUp,
  Eye,
  EyeOff,
  RefreshCw,
  ChevronRight,
  ChevronsDownUp,
  Copy,
  Download,
  CircleCheck,
  CircleAlert,
  X,
  FilePlus2,
  FolderOpen,
  FolderPlus,
  GitBranch,
  GitCompareArrows,
  Link2,
  LocateFixed,
  Pencil,
  SquareTerminal,
  Star,
  Terminal,
  Trash2,
  type LucideIcon,
} from "lucide-react";
import { basename, parent, isDir, sizeLabel, type WorkspaceStore } from "../state/workspaceStore";
import { FileIcon, FolderTypeIcon } from "./FileIcons";
import { Bookmarks } from "./TopToolbar";
import type { DirEntryItem, GitChangeItem } from "../types/domain";

function TreeMenu({
  store,
  point,
  close,
}: {
  store: WorkspaceStore;
  point: { x: number; y: number };
  close: () => void;
}) {
  const menu = useRef<HTMLDivElement>(null);
  const entry = store.space.selected;
  const { t } = store;
  const path = entry?.path ?? store.root;
  const directory = !entry || isDir(entry);
  useLayoutEffect(() => {
    const el = menu.current!;
    el.style.left = Math.max(4, Math.min(point.x, innerWidth - el.offsetWidth - 6)) + "px";
    el.style.top = Math.max(4, Math.min(point.y, innerHeight - el.offsetHeight - 6)) + "px";
    el.focus();
  }, [point]);
  function item(Icon: LucideIcon, label: string, action: () => void | Promise<unknown>) {
    return (
      <button
        role="menuitem"
        onClick={() => {
          close();
          store.run(Promise.resolve().then(action));
        }}
      >
        <Icon />
        {label}
      </button>
    );
  }
  const mntMatch = /^\/mnt\/([a-zA-Z])(?:\/(.*))?$/.exec(path);
  const unc = mntMatch
    ? `${mntMatch[1].toUpperCase()}:\\${(mntMatch[2] ?? "").replaceAll("/", "\\")}`
    : "\\\\wsl.localhost\\" + store.ready!.distro + path.replaceAll("/", "\\");
  return (
    <div
      className="menu"
      role="menu"
      tabIndex={-1}
      ref={menu}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) close();
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") close();
      }}
    >
      {item(Terminal, t.newProjectSpaceHere, () =>
        store.createSpace(store.targetDir, basename(store.targetDir), store.space.remote),
      )}
      {entry && !directory && item(GitCompareArrows, t.viewGitDiff, () => store.openDiffForFile(entry.path))}
      <hr />
      {item(FilePlus2, t.newFile, () => store.create(false))}
      {item(FolderPlus, t.newFolder, () => store.create(true))}
      {directory && item(Star, store.stars.includes(path) ? t.removeBookmark : t.bookmarkFolder, () => store.star(path))}
      <hr />
      {item(Copy, t.copyPosixPath, () => navigator.clipboard.writeText(path))}
      {store.canDownload(entry) && item(Download, directory ? t.downloadFolder : t.downloadFile, () =>
        store.startDownload(entry),
      )}
      {!store.space.remote && item(Copy, t.copyWindowsUncPath, () => navigator.clipboard.writeText(unc))}
      {item(SquareTerminal, t.openInWindowsTerminal, () => store.externalTerminal())}
      {!store.space.remote && item(FolderOpen, t.showInExplorer, () => store.reveal(path, directory))}
      {entry && (
        <>
          <hr />
          {item(Pencil, t.rename, () => store.rename(entry))}
          {item(Trash2, t.deleteAction, () => store.remove(entry))}
        </>
      )}
    </div>
  );
}

const ROW = 28;
export function FileTreeSidebar({ store }: { store: WorkspaceStore }) {
  return (
    <>
      {store.online ? <ConnectedTree store={store} /> : <DisconnectedTree store={store} />}
      <DownloadBar store={store} />
    </>
  );
}

function DownloadBar({ store }: { store: WorkspaceStore }) {
  const { download: job, downloading, t } = store;
  if (!job) return null;
  const done = job.status === "done";
  const failed = job.status === "failed";
  const Icon = done ? CircleCheck : failed ? CircleAlert : Download;
  const action = downloading ? t.cancel : t.close;
  const percent = job.total ? Math.floor(job.written * 100 / job.total) : 0;
  return (
    <section className={"download-bar " + job.status} aria-label={job.name}>
      <div className="download-heading">
        <Icon />
        <strong title={job.name}>{job.name}</strong>
        {job.status === "running" && job.total > 0 && <span>{percent}%</span>}
        <button
          disabled={job.status === "cancelling"}
          title={action}
          aria-label={action}
          onClick={() => downloading ? store.run(store.cancelDownload()) : store.dismissDownload()}
        >
          <X />
        </button>
      </div>
      {job.status === "running" && (
        <>
          <progress aria-label={job.name} value={job.written} max={job.total || 1} />
          <div className="download-stats">
            <span>{sizeLabel(job.written)} / {sizeLabel(job.total)}</span>
            {job.speed > 0 && <span>{sizeLabel(job.speed)}/s</span>}
          </div>
        </>
      )}
      <div role="status">
        {job.status === "preparing" && t.downloadPreparing}
        {job.status === "cancelling" && t.downloadCancelling}
        {failed && <span className="download-error">{t.downloadFailed} · {job.error}</span>}
        {done && (
          <>
            <div className="download-stats">
              <span>{t.downloadSaved}</span>
              <button onClick={() => store.run(store.showDownload())}>{t.showDownload}</button>
            </div>
            {job.skipped > 0 && <div>{t.downloadSkipped(job.skipped)}</div>}
          </>
        )}
      </div>
    </section>
  );
}

function DisconnectedTree({ store }: { store: WorkspaceStore }) {
  const status = store.connection;
  const { t } = store;
  return (
    <>
      <div className="project-heading">
        <strong>{store.space.name}</strong>
      </div>
      <div className="remote-state" role="status">
        <b>{store.space.remote?.host}</b>
        {status?.kind === "connecting" ? (
          <p>{t.connectingRemoteDir}</p>
        ) : (
          <>
            <p>{t.remoteDirDisconnected}{status?.kind === "offline" && " · " + status.reason}</p>
            <button onClick={() => store.switchSpace(store.space)}>
              <RefreshCw />
              {t.reconnectFileTree}
            </button>
          </>
        )}
      </div>
    </>
  );
}

function statusClass(code: string) {
  if (code === "M") return "mod";
  if (code === "A" || code === "?") return "add";
  if (code === "D") return "del";
  if (code === "R" || code === "C") return "ren";
  return "mod";
}

function GitChangesPanel({ store }: { store: WorkspaceStore }) {
  const { space, t } = store;
  const st = space.gitStatus;
  const staged: Array<{ item: GitChangeItem; code: string }> = [];
  const unstaged: Array<{ item: GitChangeItem; code: string; untracked: boolean }> = [];
  if (st?.is_repo) {
    for (const item of st.entries) {
      if (item.index_status === "?" && item.worktree_status === "?") {
        unstaged.push({ item, code: "U", untracked: true });
        continue;
      }
      if (item.index_status !== " " && item.index_status !== "?") {
        staged.push({ item, code: item.index_status });
      }
      if (item.worktree_status !== " " && item.worktree_status !== "?") {
        unstaged.push({ item, code: item.worktree_status, untracked: false });
      }
    }
  }
  const activeDiff = store.active?.diff;
  function dirPart(rel: string) {
    const i = rel.lastIndexOf("/");
    return i > 0 ? rel.slice(0, i) : "";
  }
  return (
    <div className="git-panel">
      <div className="git-bar">
        <GitBranch />
        <span className="file-path" title={st?.repo_root ?? store.root}>
          {st?.is_repo ? (st.branch ?? "HEAD") : t.gitChanges}
        </span>
        {st?.is_repo && <small className="git-count">{staged.length + unstaged.length}</small>}
        <button
          title={t.refreshGitStatus}
          disabled={space.gitLoading}
          onClick={() => store.run(store.loadGitStatus(space))}
        >
          <RefreshCw />
        </button>
      </div>
      {space.gitLoading && !st ? (
        <div className="git-empty">{t.loadingGitChanges}</div>
      ) : space.gitError ? (
        <div className="git-empty">{space.gitError}</div>
      ) : !st?.is_repo ? (
        <div className="git-empty">{t.notGitRepo}</div>
      ) : staged.length === 0 && unstaged.length === 0 ? (
        <div className="git-empty">{t.workingTreeClean}</div>
      ) : (
        <div className="git-list">
          {staged.length > 0 && (
            <div className="git-section">
              <div className="git-section-head">
                <span>{t.staged}</span>
                <small>{staged.length}</small>
              </div>
              {staged.map(({ item, code }) => {
                const current =
                  activeDiff &&
                  activeDiff.repoRoot === st.repo_root &&
                  activeDiff.relPath === item.rel_path &&
                  activeDiff.staged;
                return (
                  <button
                    key={"s:" + item.rel_path}
                    className="git-row"
                    aria-current={current ? "true" : undefined}
                    title={item.rel_path}
                    onClick={() =>
                      store.run(
                        store.openDiff(st.repo_root!, item.rel_path, item.path, {
                          staged: true,
                          untracked: false,
                          status: code,
                        }),
                      )
                    }
                  >
                    <FileIcon path={item.path} />
                    <span className="git-name">{basename(item.rel_path)}</span>
                    {dirPart(item.rel_path) && <small className="git-dir">{dirPart(item.rel_path)}</small>}
                    <em className={"git-badge " + statusClass(code)}>{code}</em>
                  </button>
                );
              })}
            </div>
          )}
          {unstaged.length > 0 && (
            <div className="git-section">
              <div className="git-section-head">
                <span>{t.changes}</span>
                <small>{unstaged.length}</small>
              </div>
              {unstaged.map(({ item, code, untracked }) => {
                const current =
                  activeDiff &&
                  activeDiff.repoRoot === st.repo_root &&
                  activeDiff.relPath === item.rel_path &&
                  !activeDiff.staged;
                return (
                  <button
                    key={"w:" + item.rel_path}
                    className="git-row"
                    aria-current={current ? "true" : undefined}
                    title={item.rel_path}
                    onClick={() => {
                      if (untracked && item.rel_path.endsWith("/")) {
                        store.setSidebarView("files");
                        store.run(store.navigate(item.path.replace(/\/+$/, "")));
                        return;
                      }
                      store.run(
                        store.openDiff(st.repo_root!, item.rel_path, item.path, {
                          staged: false,
                          untracked,
                          status: code,
                        }),
                      );
                    }}
                  >
                    <FileIcon path={item.path} />
                    <span className="git-name">{basename(item.rel_path)}</span>
                    {dirPart(item.rel_path) && <small className="git-dir">{dirPart(item.rel_path)}</small>}
                    <em className={"git-badge " + statusClass(untracked ? "?" : code)}>{code}</em>
                  </button>
                );
              })}
            </div>
          )}
          {st.truncated && <div className="git-empty">{t.tooManyChanges}</div>}
        </div>
      )}
    </div>
  );
}

function ConnectedTree({ store }: { store: WorkspaceStore }) {
  const [path, setPath] = useState(store.root);
  const { space, t } = store;
  const scroller = useRef<HTMLDivElement>(null);
  const drag = useRef<{ pointerId: number; x: number; y: number; moved: boolean } | null>(null);
  const dragLabel = useRef<HTMLSpanElement>(null);
  const lastAppliedScrollSeq = useRef(0);
  const [height, setHeight] = useState(0);
  const [offset, setOffset] = useState(space.treeOffset);
  const [menu, setMenu] = useState<{ x: number; y: number }>();
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const observer = new ResizeObserver(([box]) => setHeight(box.contentRect.height));
    observer.observe(el);
    return () => observer.disconnect();
  }, [space.sidebarView]);
  useLayoutEffect(() => {
    if (scroller.current) scroller.current.scrollTop = space.treeOffset;
    setOffset(space.treeOffset);
    setPath(store.root);
    setMenu(undefined);
  }, [store.root, space.sidebarView]);
  useLayoutEffect(() => {
    if (
      !space.scrollTargetSeq ||
      !space.scrollTargetPath ||
      space.scrollTargetSeq === lastAppliedScrollSeq.current ||
      !scroller.current
    )
      return;
    const idx = space.rows.findIndex((r) => "entry" in r && r.entry.path === space.scrollTargetPath);
    if (idx < 0) return;
    lastAppliedScrollSeq.current = space.scrollTargetSeq;
    space.scrollTargetPath = undefined;
    const viewH = scroller.current.clientHeight || height || 300;
    const targetTop = Math.max(0, idx * ROW - Math.floor(viewH / 2) + Math.floor(ROW / 2));
    scroller.current.scrollTop = targetTop;
    space.treeOffset = targetTop;
    setOffset(targetTop);
  }, [space.scrollTargetSeq, space.scrollTargetPath, space.rows, height, space]);
  const rows = store.space.rows;
  const first = Math.floor(offset / ROW);
  const count = Math.ceil((offset + height) / ROW) - first;
  const start = Math.max(0, first - Math.max(0, Math.min(12, Math.floor((59 - count) / 2))));
  const end = Math.min(rows.length, start + 59, first + count + 12);
  function context(e: React.MouseEvent, entry?: DirEntryItem) {
    e.stopPropagation();
    e.preventDefault();
    store.space.selected = entry;
    store.changed();
    setMenu({ x: e.clientX, y: e.clientY });
  }
  const expanded = store.space.expandedDirs;
  return (
    <>
      <div className="project-heading">
        <strong title={space.name + "\n" + store.root}>{basename(store.root)}</strong>
        <button
          aria-pressed={space.sidebarView === "git"}
          title={space.sidebarView === "git" ? t.backToFileTree : t.viewGitChangesAndDiff}
          onClick={() => store.setSidebarView(space.sidebarView === "git" ? "files" : "git")}
        >
          <GitCompareArrows />
        </button>
        <button
          aria-pressed={space.followFocus}
          title={space.followFocus ? t.followingFocusTitle : t.lockedFocusTitle}
          onClick={() => store.toggleFollowFocus()}
        >
          <LocateFixed />
        </button>
        {space.sidebarView === "files" && (
          <>
            <button title={t.newFile} onClick={() => store.run(store.create(false))}>
              <FilePlus2 />
            </button>
            <button title={t.newFolder} onClick={() => store.run(store.create(true))}>
              <FolderPlus />
            </button>
            <button title={t.refreshFileTree} onClick={() => store.run(store.refresh())}>
              <RefreshCw />
            </button>
            <button
              aria-pressed={space.showHidden}
              title={t.showHiddenFiles}
              onClick={() => {
                space.showHidden = !space.showHidden;
                store.run(store.refresh());
              }}
            >
              {space.showHidden ? <Eye /> : <EyeOff />}
            </button>
            <button
              title={t.collapseAll}
              onClick={() => {
                expanded.clear();
                store.space.selected = undefined;
                store.run(store.refresh());
              }}
            >
              <ChevronsDownUp />
            </button>
          </>
        )}
      </div>
      {space.sidebarView === "git" ? (
        <GitChangesPanel store={store} />
      ) : (
        <>
      <div className="tree-location">
        <button
          title={t.parentDirectory}
          disabled={store.root === "/"}
          onClick={() => store.run(store.navigate(parent(store.root)))}
        >
          <ArrowUp />
        </button>
        <form
          className="address"
          onSubmit={(e) => {
            e.preventDefault();
            store.run(store.navigate(path));
          }}
        >
          <FolderOpen />
          <input
            aria-label={t.linuxPath}
            title={store.root}
            spellCheck={false}
            value={path}
            onFocus={(e) => e.target.select()}
            onChange={(e) => setPath(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") setPath(store.root);
            }}
          />
          <button
            type="button"
            title={store.stars.includes(store.root) ? t.removeBookmark : t.bookmarkCurrentDir}
            onClick={() => store.star(store.root)}
          >
            <Star fill={store.stars.includes(store.root) ? "currentColor" : "none"} />
          </button>
        </form>
      </div>
      <Bookmarks store={store} onlyStars />
      <span className="tree-drag-label" ref={dragLabel} aria-hidden="true" hidden />
      <div
        ref={scroller}
        className="tree"
        data-testid="tree"
        onContextMenu={(e) => context(e)}
        onClick={() => {
          store.space.selected = undefined;
          store.changed();
        }}
        onScroll={(e) => {
          space.treeOffset = e.currentTarget.scrollTop;
          setOffset(space.treeOffset);
          setMenu(undefined);
        }}
      >
        <div style={{ height: rows.length * ROW, position: "relative" }}>
          {rows.slice(start, end).map((row, i) => {
            const style = { top: (start + i) * ROW, paddingLeft: 8 + row.depth * 15 };
            if ("message" in row)
              return (
                <div key={"msg" + row.path} title={row.message} className="tree-row muted" style={style}>
                  {row.message}
                </div>
              );
            const { entry } = row;
            const dir = isDir(entry),
              open = expanded.has(entry.path);
            return (
              <button
                key={entry.path}
                className="tree-row"
                style={style}
                aria-expanded={dir ? open : undefined}
                aria-current={store.space.selected?.path === entry.path ? "true" : undefined}
                title={entry.path + (entry.symlink_target ? " → " + entry.symlink_target : "")}
                onPointerDown={(e) => {
                  if (!e.isPrimary || e.button !== 0) return;
                  drag.current = null;
                  if (dir || !store.inspectorOpen || !store.active?.canvas) return;
                  // 保留终端接收 Windows 文件的原生拖放，树内文件用指针捕获跨栏移动。
                  drag.current = { pointerId: e.pointerId, x: e.clientX, y: e.clientY, moved: false };
                  e.currentTarget.setPointerCapture(e.pointerId);
                }}
                onPointerMove={(e) => {
                  const d = drag.current;
                  if (!d || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
                  if (!d.moved && Math.hypot(e.clientX - d.x, e.clientY - d.y) < 5) return;
                  const label = dragLabel.current!;
                  if (!d.moved) {
                    d.moved = true;
                    label.textContent = entry.name;
                    label.hidden = false;
                  }
                  label.style.transform = `translate(${e.clientX + 12}px, ${e.clientY + 12}px)`;
                }}
                onPointerUp={(e) => {
                  if (!drag.current?.moved || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
                  const { clientX: x, clientY: y } = e;
                  document.elementFromPoint(x, y)?.dispatchEvent(
                    new CustomEvent("lightty:tree-drop", { bubbles: true, detail: { path: entry.path, x, y } }),
                  );
                }}
                onLostPointerCapture={() => {
                  if (dragLabel.current) dragLabel.current.hidden = true;
                }}
                onClick={(e) => {
                  e.stopPropagation();
                  if (e.detail && drag.current?.moved) return;
                  store.run(store.select(entry));
                }}
                onContextMenu={(e) => context(e, entry)}
                onKeyDown={(e) => {
                  const id = drag.current?.pointerId;
                  if (e.key === "Escape" && id !== undefined && e.currentTarget.hasPointerCapture(id)) {
                    e.currentTarget.releasePointerCapture(id);
                  }
                  if (e.key === "F2") store.run(store.rename(entry));
                  if (e.key === "Delete") store.run(store.remove(entry));
                }}
              >
                <span className="twisty">{dir && <ChevronRight className={open ? "open" : undefined} />}</span>
                {dir ? <FolderTypeIcon name={entry.name} open={open} /> : <FileIcon path={entry.path} />}
                <span className={"entry-name" + (entry.is_hidden ? " muted" : "")}>{entry.name}</span>
                {entry.symlink_target && <Link2 className="symlink" />}
              </button>
            );
          })}
        </div>
      </div>
      {menu && <TreeMenu store={store} point={menu} close={() => setMenu(undefined)} />}
        </>
      )}
    </>
  );
}
