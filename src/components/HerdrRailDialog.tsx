import { useLayoutEffect, useRef, useState } from "react";
import { CheckCircle2, CircleDashed, Languages, RefreshCw, X } from "lucide-react";
import type { HerdrRailStatus } from "../types/domain";
import type { WorkspaceStore } from "../state/workspaceStore";

export function HerdrRailDialog({ store }: { store: WorkspaceStore }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [status, setStatus] = useState<HerdrRailStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [installing, setInstalling] = useState(false);
  const [installHerdr, setInstallHerdr] = useState(true);
  const [configureKeys, setConfigureKeys] = useState(true);
  const [baseUrl, setBaseUrl] = useState("https://api.finecat.life");
  const [apiKey, setApiKey] = useState("");
  const [model, setModel] = useState("");
  const [fallbacks, setFallbacks] = useState("");
  const [error, setError] = useState("");
  const [success, setSuccess] = useState(false);
  const { t, space } = store;
  const targetLabel = space.remote ? `${space.remote.host} (SSH)` : store.ready!.distro;

  function applyStatus(next: HerdrRailStatus) {
    setStatus(next);
    setBaseUrl((prev) =>
      prev && prev !== "https://api.finecat.life" ? prev : next.base_url || "https://api.finecat.life",
    );
    setModel((prev) => prev || next.model);
    setFallbacks((prev) => prev || next.fallbacks);
  }

  async function refresh() {
    if (!store.online) {
      setLoading(false);
      setError(t.herdrRailRemoteOffline);
      return;
    }
    setLoading(true);
    setError("");
    try {
      const next = await store.getHerdrRailStatus();
      applyStatus(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }

  useLayoutEffect(() => {
    dialog.current!.showModal();
    void refresh();
  }, [store]);

  function close() {
    if (installing) return;
    store.herdrRailDialog = false;
    store.changed();
  }

  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (!store.online) {
      setError(t.herdrRailRemoteOffline);
      return;
    }
    setInstalling(true);
    setError("");
    setSuccess(false);
    try {
      const hasCustomEnvInput = Boolean(
        apiKey.trim() ||
          model.trim() ||
          fallbacks.trim() ||
          status?.env_configured ||
          baseUrl.trim() !== "https://api.finecat.life",
      );
      const out = await store.installHerdrRail({
        installHerdr,
        configureKeybindings: configureKeys,
        baseUrl: hasCustomEnvInput ? baseUrl : undefined,
        apiKey,
        model,
        fallbacks: fallbacks.trim() || status?.fallbacks ? fallbacks : undefined,
      });
      setStatus(out.status);
      setBaseUrl(out.status.base_url);
      setModel(out.status.model);
      setFallbacks(out.status.fallbacks);
      setApiKey("");
      setSuccess(true);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setInstalling(false);
    }
  }

  const missingDeps = status?.missing_deps ?? [];
  const alreadyInstalled = Boolean(status?.herdr_installed && status?.plugin_installed);

  return (
    <dialog
      ref={dialog}
      className="remote-dialog rail-dialog"
      aria-labelledby="rail-title"
      onCancel={(e) => {
        e.preventDefault();
        close();
      }}
    >
      <header>
        <strong id="rail-title">
          <Languages />
          {t.herdrRailTitle}
        </strong>
        <button aria-label={t.closeDialog} disabled={installing} onClick={close}>
          <X />
        </button>
      </header>
      <form onSubmit={onSubmit}>
        <div className="remote-source">
          <span>{targetLabel}</span>
          <button type="button" disabled={loading || installing} onClick={() => void refresh()} title={t.retry}>
            <RefreshCw />
          </button>
        </div>
        <p className="rail-subtitle">{t.herdrRailSubtitle}</p>

        <div className="rail-status-list">
          <div className="rail-status-row">
            {status?.herdr_installed ? <CheckCircle2 className="is-ok" /> : <CircleDashed />}
            <span>{t.herdrRailStatusHerdr}</span>
            <small>
              {loading
                ? t.loading
                : status?.herdr_installed
                  ? status.herdr_version || t.herdrRailInstalled
                  : t.herdrRailNotInstalled}
            </small>
          </div>
          <div className="rail-status-row">
            {status?.plugin_installed ? <CheckCircle2 className="is-ok" /> : <CircleDashed />}
            <span>{t.herdrRailStatusPlugin}</span>
            <small title={status?.plugin_source ?? status?.install_dir ?? ""}>
              {loading
                ? t.loading
                : status?.plugin_installed
                  ? status.plugin_source || t.herdrRailInstalled
                  : t.herdrRailNotInstalled}
            </small>
          </div>
          <div className="rail-status-row">
            {status?.keybindings_configured ? <CheckCircle2 className="is-ok" /> : <CircleDashed />}
            <span>{t.herdrRailStatusKeys}</span>
            <small>
              {loading
                ? t.loading
                : status?.keybindings_configured
                  ? t.herdrRailConfigured
                  : t.herdrRailNotInstalled}
            </small>
          </div>
          <div className="rail-status-row">
            {status?.env_configured ? <CheckCircle2 className="is-ok" /> : <CircleDashed />}
            <span>{t.herdrRailStatusEnv}</span>
            <small title={status?.env_path ?? ""}>
              {loading
                ? t.loading
                : status?.env_configured
                  ? t.herdrRailConfigured
                  : t.herdrRailNeedsConfig}
            </small>
          </div>
        </div>

        {missingDeps.length > 0 && (
          <div role="alert">{t.herdrRailMissingDeps(missingDeps.join(", "))}</div>
        )}

        <label className="rail-check">
          <input
            type="checkbox"
            checked={installHerdr}
            disabled={installing}
            onChange={(e) => setInstallHerdr(e.target.checked)}
          />
          <span>{t.herdrRailAutoInstallHerdr}</span>
        </label>
        <label className="rail-check">
          <input
            type="checkbox"
            checked={configureKeys}
            disabled={installing}
            onChange={(e) => setConfigureKeys(e.target.checked)}
          />
          <span>{t.herdrRailConfigureKeys}</span>
        </label>

        <label>
          {t.herdrRailBaseUrl}
          <input
            value={baseUrl}
            disabled={installing}
            onChange={(e) => setBaseUrl(e.target.value)}
            spellCheck={false}
            placeholder="https://api.finecat.life"
          />
        </label>
        <label>
          {t.herdrRailApiKey}
          <input
            type="password"
            value={apiKey}
            disabled={installing}
            onChange={(e) => setApiKey(e.target.value)}
            spellCheck={false}
            autoComplete="off"
            placeholder={status?.has_api_key ? t.herdrRailApiKeySavedPlaceholder : t.herdrRailApiKeyPlaceholder}
          />
        </label>
        <label>
          {t.herdrRailModel}
          <input
            value={model}
            disabled={installing}
            onChange={(e) => setModel(e.target.value)}
            spellCheck={false}
            placeholder={t.herdrRailModelPlaceholder}
          />
        </label>
        <label>
          {t.herdrRailFallbacks}
          <input
            value={fallbacks}
            disabled={installing}
            onChange={(e) => setFallbacks(e.target.value)}
            spellCheck={false}
            placeholder={t.herdrRailFallbacksPlaceholder}
          />
        </label>

        <small className="rail-hint">{t.herdrRailPersonaHint}</small>
        {error && <div role="alert">{error}</div>}
        {success && <div className="rail-success">{t.herdrRailSuccess}</div>}

        <footer>
          <button type="button" disabled={installing} onClick={close}>
            {t.close}
          </button>
          <button className="primary" disabled={loading || installing || !store.online || missingDeps.length > 0}>
            {installing
              ? t.herdrRailInstalling
              : alreadyInstalled
                ? t.herdrRailUpdateBtn
                : t.herdrRailInstallBtn}
          </button>
        </footer>
      </form>
    </dialog>
  );
}
