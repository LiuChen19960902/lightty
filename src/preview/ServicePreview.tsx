import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AlertCircle, ArrowRight, ExternalLink, Globe, RefreshCw } from "lucide-react";
import { servicePreviewLabel, type WorkspaceStore } from "../state/workspaceStore";
import type { Tab } from "../types/domain";

export function ServicePreview({ store, tab }: { store: WorkspaceStore; tab: Tab }) {
  const service = tab.service!;
  const [draft, setDraft] = useState(service.url);
  const [error, setError] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    setDraft(service.url);
    setError("");
    if (!service.url) inputRef.current?.focus();
  }, [service.url, tab.id]);

  function open(raw: string) {
    try {
      store.navigateServicePreview(tab, raw);
      setError("");
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  return (
    <section className="preview service-preview">
      <form
        className="preview-bar service-bar"
        onSubmit={(e) => {
          e.preventDefault();
          open(draft);
        }}
      >
        <Globe />
        <input
          ref={inputRef}
          className="service-url-input"
          type="text"
          spellCheck={false}
          aria-label="本地服务地址或端口"
          placeholder="输入端口或地址，如 5173 或 localhost:3000"
          value={draft}
          onChange={(e) => {
            setDraft(e.target.value);
            if (error) setError("");
          }}
        />
        <button type="submit" title="打开本地服务" aria-label="打开本地服务">
          <ArrowRight />
        </button>
        <button
          type="button"
          title="刷新服务页面"
          aria-label="刷新服务页面"
          disabled={!service.url}
          onClick={() => store.reloadServicePreview(tab)}
        >
          <RefreshCw />
        </button>
        <button
          type="button"
          title="在系统默认浏览器中打开"
          aria-label="在系统默认浏览器中打开"
          disabled={!service.url}
          onClick={() => store.run(invoke("open_external_url", { url: service.url }))}
        >
          <ExternalLink />
        </button>
      </form>
      {error && (
        <div className="notice">
          <AlertCircle />
          {error}
        </div>
      )}
      {service.url ? (
        <iframe
          key={`${tab.id}:${service.url}:${service.nonce}`}
          title={`本地服务预览 · ${servicePreviewLabel(service.url)}`}
          sandbox="allow-scripts allow-same-origin allow-forms allow-modals allow-popups allow-downloads"
          src={service.url}
        />
      ) : (
        <div className="empty service-empty">
          <Globe />
          <strong>本地服务预览</strong>
          <span>
            输入本机端口号（如 <code>5173</code>、<code>3000/docs</code>）或{" "}
            <code>http://localhost:8000</code>，也可以在终端按 <code>Ctrl+左键</code> 点击本地链接直接在此打开。
          </span>
          {store.recentServiceUrls.length > 0 && (
            <div className="service-recent">
              <small>最近访问</small>
              <div>
                {store.recentServiceUrls.map((url) => (
                  <button key={url} type="button" title={url} onClick={() => open(url)}>
                    {servicePreviewLabel(url)}
                  </button>
                ))}
              </div>
            </div>
          )}
          <small className="service-hint">
            若服务返回 <code>X-Frame-Options</code> 禁止内嵌，可点击右上角在系统浏览器打开。
          </small>
        </div>
      )}
    </section>
  );
}
