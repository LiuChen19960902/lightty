import { useMemo, useState } from "react";
import { AlertCircle, Columns2, FileCode2, GitCompareArrows, RefreshCw, Rows3 } from "lucide-react";
import type { Tab } from "../types/domain";
import type { WorkspaceStore } from "../state/workspaceStore";
import { parseUnifiedDiff } from "./parseDiff";

const INITIAL_RENDER_LIMIT = 2500;

export function DiffView({ store, tab }: { store: WorkspaceStore; tab: Tab }) {
  const diff = tab.diff!;
  const { t } = store;
  const [showAll, setShowAll] = useState(false);
  const parsed = useMemo(() => parseUnifiedDiff(diff.diff), [diff.diff]);
  const unifiedRows = showAll ? parsed.lines : parsed.lines.slice(0, INITIAL_RENDER_LIMIT);
  const splitRows = showAll ? parsed.split : parsed.split.slice(0, INITIAL_RENDER_LIMIT);
  const clipped = !showAll && (diff.layout === "unified" ? parsed.lines.length : parsed.split.length) > INITIAL_RENDER_LIMIT;
  const statusLabel = diff.untracked
    ? t.untracked
    : diff.staged
      ? t.staged
      : diff.status === "D"
        ? t.deleted
        : t.workingTree;

  return (
    <section className="diff-pane" aria-label={t.gitDiffView}>
      <div className="diff-bar">
        <GitCompareArrows />
        <span className="file-path" title={diff.relPath}>
          {diff.relPath}
        </span>
        <small className="diff-scope">{statusLabel}</small>
        {!diff.loading && !diff.error && !diff.isBinary && (parsed.added > 0 || parsed.removed > 0) && (
          <span className="diff-stats">
            <em className="add">+{parsed.added}</em>
            <em className="del">-{parsed.removed}</em>
          </span>
        )}
        <div className="mode-group" role="group" aria-label={t.diffLayout}>
          <button
            aria-pressed={diff.layout === "unified"}
            title={t.unifiedView}
            onClick={() => {
              diff.layout = "unified";
              store.changed();
            }}
          >
            <Rows3 />
          </button>
          <button
            aria-pressed={diff.layout === "split"}
            title={t.splitDiffView}
            onClick={() => {
              diff.layout = "split";
              store.changed();
            }}
          >
            <Columns2 />
          </button>
        </div>
        <button title={t.refreshDiff} onClick={() => store.run(store.refreshDiff(tab))}>
          <RefreshCw />
        </button>
        {diff.status !== "D" && (
          <button title={t.openSourceInEditor} onClick={() => store.run(store.openFile(tab.path))}>
            <FileCode2 />
          </button>
        )}
      </div>

      {diff.truncated && (
        <div className="notice">
          <AlertCircle />
          {t.diffTruncatedNotice}
        </div>
      )}
      {clipped && (
        <div className="notice">
          <AlertCircle />
          {t.largeDiffNotice(INITIAL_RENDER_LIMIT)}
          <button onClick={() => setShowAll(true)}>{t.showAll}</button>
        </div>
      )}

      {diff.loading ? (
        <div className="empty">{t.loadingDiff}</div>
      ) : diff.error ? (
        <div className="empty">
          <AlertCircle />
          <strong>{t.failedLoadDiff}</strong>
          <span>{diff.error}</span>
        </div>
      ) : diff.isBinary ? (
        <div className="empty">
          <FileCode2 />
          <strong>{t.binaryFileDiff}</strong>
          <span>{t.binaryDiffDesc}</span>
        </div>
      ) : !parsed.lines.length ? (
        <div className="empty">
          <GitCompareArrows />
          <strong>{t.noTextDifferences}</strong>
          <span>{t.fileMatchesBaseline}</span>
        </div>
      ) : diff.layout === "unified" ? (
        <div className="diff-scroll">
          <table className="diff-table unified">
            <tbody>
              {unifiedRows.map((line, idx) =>
                line.kind === "hunk" ? (
                  <tr key={idx} className="diff-hunk">
                    <td className="ln" colSpan={2} />
                    <td className="code">{line.text}</td>
                  </tr>
                ) : (
                  <tr key={idx} className={"diff-" + line.kind}>
                    <td className="ln">{line.kind !== "add" ? line.oldLine : ""}</td>
                    <td className="ln">{line.kind !== "del" ? line.newLine : ""}</td>
                    <td className="code">
                      <span className="sigil">
                        {line.kind === "add" ? "+" : line.kind === "del" ? "-" : " "}
                      </span>
                      {line.text}
                    </td>
                  </tr>
                ),
              )}
            </tbody>
          </table>
        </div>
      ) : (
        <div className="diff-scroll">
          <table className="diff-table split">
            <colgroup>
              <col className="ln-col" />
              <col />
              <col className="ln-col" />
              <col />
            </colgroup>
            <tbody>
              {splitRows.map((row, idx) =>
                row.kind === "hunk" ? (
                  <tr key={idx} className="diff-hunk">
                    <td className="code" colSpan={4}>
                      {row.header}
                    </td>
                  </tr>
                ) : (
                  <tr key={idx}>
                    <td className={"ln " + (row.left ? "diff-" + row.left.kind : "diff-empty")}>
                      {row.left?.line ?? ""}
                    </td>
                    <td className={"code side " + (row.left ? "diff-" + row.left.kind : "diff-empty")}>
                      {row.left && (
                        <>
                          <span className="sigil">{row.left.kind === "del" ? "-" : " "}</span>
                          {row.left.text}
                        </>
                      )}
                    </td>
                    <td className={"ln " + (row.right ? "diff-" + row.right.kind : "diff-empty")}>
                      {row.right?.line ?? ""}
                    </td>
                    <td className={"code side " + (row.right ? "diff-" + row.right.kind : "diff-empty")}>
                      {row.right && (
                        <>
                          <span className="sigil">{row.right.kind === "add" ? "+" : " "}</span>
                          {row.right.text}
                        </>
                      )}
                    </td>
                  </tr>
                ),
              )}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
