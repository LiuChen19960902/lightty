import { lazy, Suspense, useEffect, useState } from "react";
import { ExternalLink, FolderOpen, RefreshCw } from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import type { PreviewSession, Tab } from "../types/domain";
import { basename, parent, type WorkspaceStore } from "../state/workspaceStore";
import { HtmlPreview } from "./HtmlPreview";
import { ImagePreview } from "./ImagePreview";
import { SvgSplitPreview } from "./SvgSplitPreview";

const MarkdownPreview = lazy(() => import("./MarkdownPreview"));

export function PreviewPane({ store, tab }: { store: WorkspaceStore; tab: Tab }) {
  const [root, setRoot] = useState("auto");
  const [session, setSession] = useState<PreviewSession>();
  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(0);
  const distro = tab.target,
    workspace = store.root,
    file = tab.path;
  useEffect(() => {
    let revoked = false,
      token: string | undefined;
    function release(value: string) {
      store.run(invoke("revoke_preview_session", { token: value }));
    }
    setSession(undefined);
    setError("");
    const root_override = root === "auto" ? null : root === "parent" ? parent(file) : workspace;
    invoke<PreviewSession>("create_preview_session", {
      distro,
      workspace_root: workspace,
      file,
      root_override,
    })
      .then((result) => {
        if (revoked) release(result.token);
        else {
          token = result.token;
          setSession(result);
        }
      })
      .catch((e) => {
        if (!revoked) setError(String(e));
      });
    return () => {
      revoked = true;
      if (token) release(token);
    };
  }, [distro, workspace, file, root, attempt, store]);
  const external = (url: string) => store.run(invoke("open_external_url", { url }));
  const src = session?.url + "?v=" + tab.rev;
  const image = { src, size: tab.meta.size, name: basename(file) };
  return (
    <section className="preview">
      <div className="preview-bar">
        <FolderOpen />
        <span title={session?.preview_root}>{session?.preview_root ?? "预览根目录"}</span>
        <select
          title="切换预览根目录"
          aria-label="切换预览根目录"
          value={root}
          onChange={(e) => setRoot(e.target.value)}
        >
          <option value="auto">自动</option>
          <option value="workspace">工作区</option>
          <option value="parent">文件目录</option>
        </select>
        <button
          title="刷新预览"
          onClick={() => {
            if (error) setAttempt((x) => x + 1);
            else {
              tab.rev++;
              store.changed();
            }
          }}
        >
          <RefreshCw />
        </button>
        <button title="在系统默认浏览器中打开" disabled={!session} onClick={() => external(src)}>
          <ExternalLink />
        </button>
      </div>
      {error ? (
        <p className="notice">{error}</p>
      ) : !session ? (
        <p className="notice">正在加载预览…</p>
      ) : (
        <>
          {tab.preview === "html" && <HtmlPreview src={src} />}
          {tab.preview === "svg" && <SvgSplitPreview {...image} />}
          {tab.preview === "image" && <ImagePreview {...image} />}
          {tab.preview === "markdown" && (
            <Suspense fallback={null}>
              <MarkdownPreview key={tab.rev} url={session.url} text={tab.text} external={external} />
            </Suspense>
          )}
        </>
      )}
    </section>
  );
}
