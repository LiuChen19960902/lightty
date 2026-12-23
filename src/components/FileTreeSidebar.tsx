import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  ArrowUp,
  Eye,
  EyeOff,
  RefreshCw,
  ChevronRight,
  ChevronsDownUp,
  Copy,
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
import { basename, parent, isDir, type WorkspaceStore } from "../state/workspaceStore";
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
      {item(Terminal, "以此目录新建项目空间", () =>
        store.createSpace(store.targetDir, basename(store.targetDir), store.space.remote),
      )}
      {entry && !directory && item(GitCompareArrows, "查看 Git Diff", () => store.openDiffForFile(entry.path))}
      <hr />
      {item(FilePlus2, "新建文件", () => store.create(false))}
      {item(FolderPlus, "新建文件夹", () => store.create(true))}
      {directory && item(Star, store.stars.includes(path) ? "取消收藏" : "收藏目录", () => store.star(path))}
      <hr />
      {item(Copy, "复制 POSIX 路径", () => navigator.clipboard.writeText(path))}
      {!store.space.remote && item(Copy, "复制 Windows UNC 路径", () => navigator.clipboard.writeText(unc))}
      {item(SquareTerminal, "在外部 Windows Terminal 中打开", () => store.externalTerminal())}
      {!store.space.remote && item(FolderOpen, "在资源管理器中显示", () => store.reveal(path, directory))}
      {entry && (
        <>
          <hr />
          {item(Pencil, "重命名", () => store.rename(entry))}
          {item(Trash2, "删除", () => store.remove(entry))}
        </>
      )}
    </div>
  );
}

const ROW = 28;
export function FileTreeSidebar({ store }: { store: WorkspaceStore }) {
  if (store.online) return <ConnectedTree store={store} />;
  const status = store.connection;
  return (
    <>
      <div className="project-heading">
        <strong>{store.space.name}</strong>
      </div>
      <div className="remote-state" role="status">
        <b>{store.space.remote?.host}</b>
        {status?.kind === "connecting" ? (
          <p>正在连接远程目录…</p>
        ) : (
          <>
            <p>远程目录未连接{status?.kind === "offline" && " · " + status.reason}</p>
            <button onClick={() => store.switchSpace(store.space)}>
              <RefreshCw />
              重连目录树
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
  const space = store.space;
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
          {st?.is_repo ? (st.branch ?? "HEAD") : "Git 变更"}
        </span>
        {st?.is_repo && <small className="git-count">{staged.length + unstaged.length}</small>}
        <button
          title="刷新 Git 状态"
          disabled={space.gitLoading}
          onClick={() => store.run(store.loadGitStatus(space))}
        >
          <RefreshCw />
        </button>
      </div>
      {space.gitLoading && !st ? (
        <div className="git-empty">正在读取 Git 变更…</div>
      ) : space.gitError ? (
        <div className="git-empty">{space.gitError}</div>
      ) : !st?.is_repo ? (
        <div className="git-empty">当前目录不在 Git 仓库内。</div>
      ) : staged.length === 0 && unstaged.length === 0 ? (
        <div className="git-empty">工作区干净，没有未提交的更改。</div>
      ) : (
        <div className="git-list">
          {staged.length > 0 && (
            <div className="git-section">
              <div className="git-section-head">
                <span>已暂存</span>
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
                <span>工作区更改</span>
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
          {st.truncated && <div className="git-empty">变更过多，仅展示前 2000 项。</div>}
        </div>
      )}
    </div>
  );
}

function ConnectedTree({ store }: { store: WorkspaceStore }) {
  const [path, setPath] = useState(store.root);
  const space = store.space;
  const scroller = useRef<HTMLDivElement>(null);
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
          title={space.sidebarView === "git" ? "返回文件目录树" : "查看 Git 变更与 Diff"}
          onClick={() => store.setSidebarView(space.sidebarView === "git" ? "files" : "git")}
        >
          <GitCompareArrows />
        </button>
        <button
          aria-pressed={space.followFocus}
          title={space.followFocus ? "跟随焦点目录（点击锁定）" : "已锁定目录（点击开启跟随）"}
          onClick={() => store.toggleFollowFocus()}
        >
          <LocateFixed />
        </button>
        {space.sidebarView === "files" && (
          <>
            <button title="新建文件" onClick={() => store.run(store.create(false))}>
              <FilePlus2 />
            </button>
            <button title="新建文件夹" onClick={() => store.run(store.create(true))}>
              <FolderPlus />
            </button>
            <button title="刷新文件树" onClick={() => store.run(store.refresh())}>
              <RefreshCw />
            </button>
            <button
              aria-pressed={space.showHidden}
              title="显示隐藏文件"
              onClick={() => {
                space.showHidden = !space.showHidden;
                store.run(store.refresh());
              }}
            >
              {space.showHidden ? <Eye /> : <EyeOff />}
            </button>
            <button
              title="全部折叠"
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
          title="上一级"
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
            aria-label="Linux 路径"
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
            title={store.stars.includes(store.root) ? "取消收藏" : "收藏当前目录"}
            onClick={() => store.star(store.root)}
          >
            <Star fill={store.stars.includes(store.root) ? "currentColor" : "none"} />
          </button>
        </form>
      </div>
      <Bookmarks store={store} onlyStars />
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
                onClick={(e) => {
                  e.stopPropagation();
                  store.run(store.select(entry));
                }}
                onContextMenu={(e) => context(e, entry)}
                onKeyDown={(e) => {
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
