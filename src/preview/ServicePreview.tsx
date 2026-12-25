import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AlertCircle, ArrowRight, ExternalLink, Globe, RefreshCw } from "lucide-react";
import { servicePreviewLabel, type WorkspaceStore } from "../state/workspaceStore";
import type { Tab } from "../types/domain";

export function ServicePreview({ store, tab }: { store: WorkspaceStore; tab: Tab }) {
  const service = tab.service!;
  const { t } = store;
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
          aria-label={t.serviceUrlAria}
          placeholder={t.serviceUrlPlaceholder}
          value={draft}
          onChange={(e) => {
            setDraft(e.target.value);
            if (error) setError("");
          }}
        />
        <button type="submit" title={t.openLocalService} aria-label={t.openLocalService}>
          <ArrowRight />
        </button>
        <button
          type="button"
          title={t.reloadServicePage}
          aria-label={t.reloadServicePage}
          disabled={!service.url}
          onClick={() => store.reloadServicePreview(tab)}
        >
          <RefreshCw />
        </button>
        <button
          type="button"
          title={t.openInDefaultBrowser}
          aria-label={t.openInDefaultBrowser}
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
          title={t.serviceIframeTitle(servicePreviewLabel(service.url, store.lang))}
          sandbox="allow-scripts allow-same-origin allow-forms allow-modals allow-popups allow-downloads"
          src={service.url}
        />
      ) : (
        <div className="empty service-empty">
          <Globe />
          <strong>{t.localServicePreview}</strong>
          <span>
            {t.serviceEmptyPrefix}
            <code>5173</code>
            {t.serviceEmptyOr1}
            <code>3000/docs</code>
            {t.serviceEmptyOr2}
            <code>http://localhost:8000</code>
            {t.serviceEmptyOr3}
            <code>Ctrl+click</code>
            {t.serviceEmptySuffix}
          </span>
          {store.recentServiceUrls.length > 0 && (
            <div className="service-recent">
              <small>{t.recent}</small>
              <div>
                {store.recentServiceUrls.map((url) => (
                  <button key={url} type="button" title={url} onClick={() => open(url)}>
                    {servicePreviewLabel(url, store.lang)}
                  </button>
                ))}
              </div>
            </div>
          )}
          <small className="service-hint">
            {t.serviceFrameHintPrefix}
            <code>X-Frame-Options</code>
            {t.serviceFrameHintSuffix}
          </small>
        </div>
      )}
    </section>
  );
}
