import { useLayoutEffect, useRef, useState } from "react";
import { ArrowRight, ArrowUp, ChevronRight, Eye, EyeOff, FolderPlus, X } from "lucide-react";
import { absolutePath, basename, parent, type WorkspaceStore } from "../state/workspaceStore";
import type { DirEntryItem } from "../types/domain";
import { FolderTypeIcon } from "./FileIcons";
import { Bookmarks } from "./TopToolbar";

export function ProjectSpaceDialog({ store }: { store: WorkspaceStore }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const sequence = useRef(0);
  const start = store.space.remote ? store.ready!.envInfo.default_root : store.root;
  const [path, setPath] = useState(start);
  const [address, setAddress] = useState(path);
  const [name, setName] = useState<string>();
  const [folder, setFolder] = useState<string>();
  const [entries, setEntries] = useState<DirEntryItem[]>([]);
  const [hidden, setHidden] = useState(store.space.showHidden);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const projectName = name ?? basename(path);
  const { t } = store;

  function cancel() {
    store.projectDialog = false;
    store.changed();
  }
  async function browse(input: string, showHidden = hidden, newFolder?: string) {
    const ticket = ++sequence.current;
    setError("");
    setBusy(true);
    try {
      const dir =
        newFolder === undefined ? absolutePath(input, store.lang) : await store.makeFolder(input, newFolder);
      const items = await store.folders(dir, showHidden);
      if (ticket !== sequence.current) return;
      setPath(dir);
      setAddress(dir);
      setHidden(showHidden);
      setEntries(items);
      setFolder(undefined);
      if (list.current) list.current.scrollTop = 0;
    } catch (e) {
      if (ticket === sequence.current) setError(e instanceof Error ? e.message : String(e));
    } finally {
      if (ticket === sequence.current) setBusy(false);
    }
  }
  useLayoutEffect(() => {
    dialog.current!.showModal();
    void browse(start);
    return () => {
      sequence.current++;
    };
  }, []);
  return (
    <dialog className="project-dialog" ref={dialog} aria-labelledby="project-title" onCancel={cancel}>
      <header>
        <strong id="project-title">
          {t.newProject}
          {store.space.remote && " · " + store.ready!.distro}
        </strong>
        <button aria-label={t.closeDialog} onClick={cancel}>
          <X />
        </button>
      </header>
      <form
        className="picker-path"
        onSubmit={(e) => {
          e.preventDefault();
          void browse(address);
        }}
      >
        <button
          type="button"
          title={t.parentDirectory}
          disabled={path === "/"}
          onClick={() => void browse(parent(path))}
        >
          <ArrowUp />
        </button>
        <input
          aria-label={t.projectDirectory}
          required
          spellCheck={false}
          value={address}
          onFocus={(e) => e.target.select()}
          onChange={(e) => setAddress(e.target.value)}
        />
        <button title={t.goToDirectory}>
          <ArrowRight />
        </button>
        <button
          type="button"
          title={t.showHiddenFiles}
          aria-pressed={hidden}
          onClick={() => void browse(path, !hidden)}
        >
          {hidden ? <Eye /> : <EyeOff />}
        </button>
      </form>
      <Bookmarks store={store} path={path} go={(dir) => void browse(dir)} />
      <div className="picker-list" ref={list} aria-label={t.subdirectories} aria-busy={busy}>
        {entries.map((entry) => (
          <button key={entry.path} title={entry.path} onClick={() => void browse(entry.path)}>
            <FolderTypeIcon name={entry.name} open={false} />
            <span className="entry-name">{entry.name}</span>
            <ChevronRight />
          </button>
        ))}
        {!entries.length && !error && <div className="empty">{busy ? t.loading : t.noSubdirectories}</div>}
      </div>
      {folder === undefined ? (
        <button className="add-folder" disabled={busy || path !== address} onClick={() => setFolder("")}>
          <FolderPlus />
          {t.newFolder}
        </button>
      ) : (
        <form
          className="new-folder"
          onSubmit={(e) => {
            e.preventDefault();
            void browse(path, hidden, folder);
          }}
        >
          <FolderPlus />
          <input
            autoFocus
            aria-label={t.newFolderName}
            placeholder={t.folderNamePlaceholder}
            required
            value={folder}
            onChange={(e) => setFolder(e.target.value)}
          />
          <button
            type="button"
            onClick={() => {
              setFolder(undefined);
              setError("");
            }}
          >
            {t.cancel}
          </button>
          <button className="primary" disabled={busy || path !== address || !folder.trim()}>
            {t.createAndEnter}
          </button>
        </form>
      )}
      {error && (
        <div role="alert" className="notice">
          {error}
        </div>
      )}
      <form
        onSubmit={(e) => {
          e.preventDefault();
          store.createSpace(path, projectName);
        }}
      >
        <label className="project-name">
          {t.projectName}
          <input required value={projectName} onChange={(e) => setName(e.target.value)} />
        </label>
        <footer>
          <span title={path} className="file-path">
            {path}
          </span>
          <button type="button" onClick={cancel}>
            {t.cancel}
          </button>
          <button
            className="primary"
            disabled={busy || !!error || path !== address || !projectName.trim() || folder !== undefined}
          >
            {t.createProject}
          </button>
        </footer>
      </form>
    </dialog>
  );
}
