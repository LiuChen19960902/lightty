import { useLayoutEffect, useRef } from "react";
import { AlertTriangle, X } from "lucide-react";
import type { WorkspaceStore } from "../state/workspaceStore";

export function ConflictDialog({ store }: { store: WorkspaceStore }) {
  const ref = useRef<HTMLDialogElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const tab = store.conflict,
    q = store.question,
    { t } = store;
  useLayoutEffect(() => {
    const dialog = ref.current!;
    if (tab || q) {
      if (!dialog.open) dialog.showModal();
      input.current?.select();
    } else dialog.close();
  }, [tab, q]);
  function cancel() {
    store.conflict = undefined;
    q?.answer();
    store.changed();
  }
  function resolve(action: "reload" | "force" | "copy") {
    if (!tab) return;
    store.conflict = undefined;
    store.changed();
    store.run(action === "reload" ? store.inspect(tab, true) : store.save(tab, action));
  }
  return (
    <dialog ref={ref} aria-labelledby="dialog-title" onCancel={cancel}>
      <header>
        <strong id="dialog-title">{tab ? t.fileChangedOnDisk : q?.title}</strong>
        <button aria-label={t.closeDialog} onClick={cancel}>
          <X />
        </button>
      </header>
      {tab ? (
        <>
          <p className="file-path">{tab.path}</p>
          <p>{t.conflictDescription}</p>
          <footer>
            <button onClick={() => resolve("reload")}>{t.reloadFromDisk}</button>
            <button className="danger" onClick={() => resolve("force")}>
              {t.overwriteDisk}
            </button>
            <button className="primary" onClick={() => resolve("copy")}>
              {t.saveAsNewFile}
            </button>
          </footer>
        </>
      ) : (
        q && (
          <form
            onSubmit={(e) => {
              e.preventDefault();
              q.answer(input.current?.value ?? "yes");
            }}
          >
            <p>
              {q.danger && <AlertTriangle />}
              {q.detail}
            </p>
            {q.value !== undefined && (
              <input required aria-label={q.title} ref={input} defaultValue={q.value} />
            )}
            <footer>
              <button type="button" onClick={cancel}>
                {t.cancel}
              </button>
              <button className={q.danger ? "danger" : "primary"} type="submit">
                {q.action}
              </button>
            </footer>
          </form>
        )
      )}
    </dialog>
  );
}
