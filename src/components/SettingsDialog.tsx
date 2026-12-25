import { useLayoutEffect, useRef, useState } from "react";
import {
  CheckCircle2,
  CircleDashed,
  Languages,
  RefreshCw,
  Settings,
  SlidersHorizontal,
  Sparkles,
  X,
} from "lucide-react";
import type { HerdrRailStatus, LighttySettings } from "../types/domain";
import type { SettingsTab, WorkspaceStore } from "../state/workspaceStore";
import {
  DEFAULT_IMAGE_MODEL,
  DEFAULT_VIDEO_MODEL,
  IMAGE_MODEL_PRESETS,
  VIDEO_MODEL_PRESETS,
} from "../canvas/modelCapabilities";

const DEFAULT_FINECAT_BASE = "https://api.finecat.life";

export function SettingsDialog({ store }: { store: WorkspaceStore }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [activeTab, setActiveTab] = useState<SettingsTab>(store.settingsTab);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [success, setSuccess] = useState("");

  // Tab 1: Herdr & translation sidebar (.env)
  const [railStatus, setRailStatus] = useState<HerdrRailStatus | null>(null);
  const [installHerdr, setInstallHerdr] = useState(true);
  const [configureKeys, setConfigureKeys] = useState(true);
  const [railBaseUrl, setRailBaseUrl] = useState(DEFAULT_FINECAT_BASE);
  const [railApiKey, setRailApiKey] = useState("");
  const [railModel, setRailModel] = useState("");
  const [railFallbacks, setRailFallbacks] = useState("");

  // Tab 2 & 3: Canvas Image/Video API + Workbench config
  const [settings, setSettings] = useState<LighttySettings | null>(null);
  const [shareApiKey, setShareApiKey] = useState(true);
  const [imageBaseUrl, setImageBaseUrl] = useState(DEFAULT_FINECAT_BASE);
  const [imageApiKey, setImageApiKey] = useState("");
  const [imageModel, setImageModel] = useState(DEFAULT_IMAGE_MODEL);
  const [videoBaseUrl, setVideoBaseUrl] = useState(DEFAULT_FINECAT_BASE);
  const [videoApiKey, setVideoApiKey] = useState("");
  const [videoModel, setVideoModel] = useState(DEFAULT_VIDEO_MODEL);
  const [canvasMcpAgents, setCanvasMcpAgents] = useState<string[]>([]);

  // Tab 3: Workbench & Claude audit optional overrides
  const [defaultRoot, setDefaultRoot] = useState("");
  const [claudeDir, setClaudeDir] = useState("");
  const [monthlyCost, setMonthlyCost] = useState("");
  const [singboxLog, setSingboxLog] = useState("");
  const [singboxTag, setSingboxTag] = useState("");
  const [browserWrapper, setBrowserWrapper] = useState("");

  const { t, space } = store;
  const targetLabel = space.remote ? `${space.remote.host} (SSH)` : store.ready!.distro;

  function applyRailStatus(next: HerdrRailStatus) {
    setRailStatus(next);
    setRailBaseUrl(next.base_url || DEFAULT_FINECAT_BASE);
    setRailModel(next.model);
    setRailFallbacks(next.fallbacks);
  }

  function applyLighttySettings(next: LighttySettings) {
    setSettings(next);
    setImageBaseUrl(next.image_base_url || DEFAULT_FINECAT_BASE);
    setImageModel(next.image_model || DEFAULT_IMAGE_MODEL);
    setVideoBaseUrl(next.video_base_url || DEFAULT_FINECAT_BASE);
    setVideoModel(next.video_model || DEFAULT_VIDEO_MODEL);
    if (!next.has_image_api_key && next.has_video_api_key) {
      setShareApiKey(false);
    }
    setCanvasMcpAgents(next.canvas_mcp_agents.filter((a) => a.enabled).map((a) => a.id));
    setDefaultRoot(next.default_root);
    setClaudeDir(next.claude_dir);
    setMonthlyCost(next.monthly_fixed_cost_usd);
    setSingboxLog(next.singbox_log);
    setSingboxTag(next.singbox_expected_tag);
    setBrowserWrapper(next.browser_wrapper);
  }

  async function refresh() {
    if (!store.online) {
      setLoading(false);
      setError(t.settingsRemoteOffline);
      return;
    }
    setLoading(true);
    setError("");
    const [railRes, cfgRes] = await Promise.allSettled([
      store.getHerdrRailStatus(),
      store.getLighttySettings(),
    ]);
    const errs: string[] = [];
    if (railRes.status === "fulfilled") applyRailStatus(railRes.value);
    else errs.push(railRes.reason instanceof Error ? railRes.reason.message : String(railRes.reason));
    if (cfgRes.status === "fulfilled") applyLighttySettings(cfgRes.value);
    else errs.push(cfgRes.reason instanceof Error ? cfgRes.reason.message : String(cfgRes.reason));
    if (errs.length) setError(errs.join(" · "));
    setLoading(false);
  }

  useLayoutEffect(() => {
    dialog.current!.showModal();
    setActiveTab(store.settingsTab);
    void refresh();
  }, [store]);

  function close() {
    if (busy) return;
    store.settingsDialog = false;
    store.changed();
  }

  function switchTab(tab: SettingsTab) {
    if (busy) return;
    setActiveTab(tab);
    store.settingsTab = tab;
    setError("");
    setSuccess("");
  }

  async function onSubmitRail(e: React.FormEvent) {
    e.preventDefault();
    if (!store.online) {
      setError(t.herdrRailRemoteOffline);
      return;
    }
    setBusy(true);
    setError("");
    setSuccess("");
    try {
      const hasCustomEnvInput = Boolean(
        railApiKey.trim() ||
          railModel.trim() ||
          railFallbacks.trim() ||
          railStatus?.env_configured ||
          railBaseUrl.trim() !== DEFAULT_FINECAT_BASE,
      );
      const out = await store.installHerdrRail({
        installHerdr,
        configureKeybindings: configureKeys,
        baseUrl: hasCustomEnvInput ? railBaseUrl : undefined,
        apiKey: railApiKey,
        model: railModel,
        fallbacks: railFallbacks.trim() || railStatus?.fallbacks ? railFallbacks : undefined,
      });
      applyRailStatus(out.status);
      setRailApiKey("");
      setSuccess(t.herdrRailSuccess);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  async function onSubmitMedia(e: React.FormEvent) {
    e.preventDefault();
    if (!store.online) {
      setError(t.settingsRemoteOffline);
      return;
    }
    setBusy(true);
    setError("");
    setSuccess("");
    try {
      const trimmedImageKey = imageApiKey.trim();
      const effectiveVideoKey = shareApiKey ? trimmedImageKey : videoApiKey.trim();
      const saved = await store.saveLighttySettings({
        imageBaseUrl,
        imageApiKey: trimmedImageKey,
        imageModel,
        videoBaseUrl,
        videoApiKey: effectiveVideoKey,
        videoModel,
        canvasMcpAgents,
      });
      applyLighttySettings(saved);
      setImageApiKey("");
      setVideoApiKey("");
      setSuccess(t.settingsSaved);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  async function onSubmitWorkbench(e: React.FormEvent) {
    e.preventDefault();
    if (!store.online) {
      setError(t.settingsRemoteOffline);
      return;
    }
    setBusy(true);
    setError("");
    setSuccess("");
    try {
      const saved = await store.saveLighttySettings({
        defaultRoot,
        claudeDir,
        monthlyFixedCostUsd: monthlyCost,
        singboxLog,
        singboxExpectedTag: singboxTag,
        browserWrapper,
      });
      applyLighttySettings(saved);
      setSuccess(t.settingsSaved);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  function toggleAgentMcp(agentId: string, checked: boolean) {
    setCanvasMcpAgents((prev) =>
      checked ? (prev.includes(agentId) ? prev : [...prev, agentId]) : prev.filter((id) => id !== agentId),
    );
  }

  const missingDeps = railStatus?.missing_deps ?? [];
  const railInstalled = Boolean(railStatus?.herdr_installed && railStatus?.plugin_installed);

  return (
    <dialog
      ref={dialog}
      className="remote-dialog rail-dialog settings-dialog"
      aria-labelledby="settings-title"
      onCancel={(e) => {
        e.preventDefault();
        close();
      }}
    >
      <header>
        <strong id="settings-title">
          <Settings />
          {t.settingsTitle}
        </strong>
        <div className="settings-head-actions">
          <span className="settings-target">{targetLabel}</span>
          <button
            type="button"
            disabled={loading || busy}
            onClick={() => void refresh()}
            title={t.retry}
            aria-label={t.retry}
          >
            <RefreshCw />
          </button>
          <button type="button" aria-label={t.closeDialog} disabled={busy} onClick={close}>
            <X />
          </button>
        </div>
      </header>

      <div className="settings-tabs" role="tablist" aria-label={t.settingsTitle}>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "rail"}
          onClick={() => switchTab("rail")}
        >
          <Languages />
          <span>{t.settingsTabRail}</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "media"}
          onClick={() => switchTab("media")}
        >
          <Sparkles />
          <span>{t.settingsTabMedia}</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "workbench"}
          onClick={() => switchTab("workbench")}
        >
          <SlidersHorizontal />
          <span>{t.settingsTabWorkbench}</span>
        </button>
      </div>

      {activeTab === "rail" && (
        <form onSubmit={onSubmitRail}>
          <p className="rail-subtitle">{t.herdrRailSubtitle}</p>

          <div className="rail-status-list">
            <div className="rail-status-row">
              {railStatus?.herdr_installed ? <CheckCircle2 className="is-ok" /> : <CircleDashed />}
              <span>{t.herdrRailStatusHerdr}</span>
              <small>
                {loading
                  ? t.loading
                  : railStatus?.herdr_installed
                    ? railStatus.herdr_version || t.herdrRailInstalled
                    : t.herdrRailNotInstalled}
              </small>
            </div>
            <div className="rail-status-row">
              {railStatus?.plugin_installed ? <CheckCircle2 className="is-ok" /> : <CircleDashed />}
              <span>{t.herdrRailStatusPlugin}</span>
              <small title={railStatus?.plugin_source ?? railStatus?.install_dir ?? ""}>
                {loading
                  ? t.loading
                  : railStatus?.plugin_installed
                    ? railStatus.plugin_source || t.herdrRailInstalled
                    : t.herdrRailNotInstalled}
              </small>
            </div>
            <div className="rail-status-row">
              {railStatus?.keybindings_configured ? (
                <CheckCircle2 className="is-ok" />
              ) : (
                <CircleDashed />
              )}
              <span>{t.herdrRailStatusKeys}</span>
              <small>
                {loading
                  ? t.loading
                  : railStatus?.keybindings_configured
                    ? t.herdrRailConfigured
                    : t.herdrRailNotInstalled}
              </small>
            </div>
            <div className="rail-status-row">
              {railStatus?.env_configured ? <CheckCircle2 className="is-ok" /> : <CircleDashed />}
              <span>{t.herdrRailStatusEnv}</span>
              <small title={railStatus?.env_path ?? ""}>
                {loading
                  ? t.loading
                  : railStatus?.env_configured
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
              disabled={busy}
              onChange={(e) => setInstallHerdr(e.target.checked)}
            />
            <span>{t.herdrRailAutoInstallHerdr}</span>
          </label>
          <label className="rail-check">
            <input
              type="checkbox"
              checked={configureKeys}
              disabled={busy}
              onChange={(e) => setConfigureKeys(e.target.checked)}
            />
            <span>{t.herdrRailConfigureKeys}</span>
          </label>

          <label>
            {t.herdrRailBaseUrl}
            <input
              value={railBaseUrl}
              disabled={busy}
              onChange={(e) => setRailBaseUrl(e.target.value)}
              spellCheck={false}
              placeholder={DEFAULT_FINECAT_BASE}
            />
          </label>
          <label>
            {t.herdrRailApiKey}
            <input
              type="password"
              value={railApiKey}
              disabled={busy}
              onChange={(e) => setRailApiKey(e.target.value)}
              spellCheck={false}
              autoComplete="off"
              placeholder={
                railStatus?.has_api_key ? t.herdrRailApiKeySavedPlaceholder : t.herdrRailApiKeyPlaceholder
              }
            />
          </label>
          <label>
            {t.herdrRailModel}
            <input
              value={railModel}
              disabled={busy}
              onChange={(e) => setRailModel(e.target.value)}
              spellCheck={false}
              placeholder={t.herdrRailModelPlaceholder}
            />
          </label>
          <label>
            {t.herdrRailFallbacks}
            <input
              value={railFallbacks}
              disabled={busy}
              onChange={(e) => setRailFallbacks(e.target.value)}
              spellCheck={false}
              placeholder={t.herdrRailFallbacksPlaceholder}
            />
          </label>

          <small className="rail-hint">{t.herdrRailPersonaHint}</small>
          {error && <div role="alert">{error}</div>}
          {success && <div className="rail-success">{success}</div>}

          <footer>
            <button type="button" disabled={busy} onClick={close}>
              {t.close}
            </button>
            <button
              className="primary"
              disabled={loading || busy || !store.online || missingDeps.length > 0}
            >
              {busy
                ? t.herdrRailInstalling
                : railInstalled
                  ? t.herdrRailUpdateBtn
                  : t.herdrRailInstallBtn}
            </button>
          </footer>
        </form>
      )}

      {activeTab === "media" && (
        <form onSubmit={onSubmitMedia}>
          <p className="rail-subtitle">{t.settingsMediaSubtitle}</p>

          <div className="settings-section-head">
            <span>{t.settingsMediaImageSection}</span>
            <small className={settings?.has_image_api_key ? "is-ok" : undefined}>
              {loading
                ? t.loading
                : settings?.has_image_api_key
                  ? t.herdrRailConfigured
                  : t.herdrRailNeedsConfig}
            </small>
          </div>

          <label>
            {t.herdrRailBaseUrl}
            <input
              value={imageBaseUrl}
              disabled={busy}
              onChange={(e) => setImageBaseUrl(e.target.value)}
              spellCheck={false}
              placeholder={DEFAULT_FINECAT_BASE}
            />
          </label>
          <label>
            {t.herdrRailApiKey}
            <input
              type="password"
              value={imageApiKey}
              disabled={busy}
              onChange={(e) => setImageApiKey(e.target.value)}
              spellCheck={false}
              autoComplete="off"
              placeholder={
                settings?.has_image_api_key
                  ? t.herdrRailApiKeySavedPlaceholder
                  : t.herdrRailApiKeyPlaceholder
              }
            />
          </label>
          <label>
            {t.settingsDefaultModel}
            <input
              list="lightty-image-models"
              value={imageModel}
              disabled={busy}
              onChange={(e) => setImageModel(e.target.value)}
              spellCheck={false}
              placeholder={DEFAULT_IMAGE_MODEL}
            />
            <datalist id="lightty-image-models">
              {IMAGE_MODEL_PRESETS.map((m) => (
                <option key={m.id} value={m.id} />
              ))}
            </datalist>
          </label>

          <label className="rail-check">
            <input
              type="checkbox"
              checked={shareApiKey}
              disabled={busy}
              onChange={(e) => setShareApiKey(e.target.checked)}
            />
            <span>{t.settingsShareApiKey}</span>
          </label>

          <div className="settings-section-head">
            <span>{t.settingsMediaVideoSection}</span>
            <small className={settings?.has_video_api_key ? "is-ok" : undefined}>
              {loading
                ? t.loading
                : settings?.has_video_api_key
                  ? t.herdrRailConfigured
                  : t.herdrRailNeedsConfig}
            </small>
          </div>

          <label>
            {t.herdrRailBaseUrl}
            <input
              value={videoBaseUrl}
              disabled={busy}
              onChange={(e) => setVideoBaseUrl(e.target.value)}
              spellCheck={false}
              placeholder={DEFAULT_FINECAT_BASE}
            />
          </label>
          {shareApiKey ? (
            <small className="rail-hint">{t.settingsShareApiKeyHint}</small>
          ) : (
            <label>
              {t.herdrRailApiKey}
              <input
                type="password"
                value={videoApiKey}
                disabled={busy}
                onChange={(e) => setVideoApiKey(e.target.value)}
                spellCheck={false}
                autoComplete="off"
                placeholder={
                  settings?.has_video_api_key
                    ? t.herdrRailApiKeySavedPlaceholder
                    : t.herdrRailApiKeyPlaceholder
                }
              />
            </label>
          )}
          <label>
            {t.settingsDefaultModel}
            <input
              list="lightty-video-models"
              value={videoModel}
              disabled={busy}
              onChange={(e) => setVideoModel(e.target.value)}
              spellCheck={false}
              placeholder={DEFAULT_VIDEO_MODEL}
            />
            <datalist id="lightty-video-models">
              {VIDEO_MODEL_PRESETS.map((m) => (
                <option key={m.id} value={m.id} label={m.label} />
              ))}
            </datalist>
          </label>

          <div className="settings-section-head">
            <span>{t.settingsCanvasMcpSection}</span>
            {settings?.canvas_mcp_bin && (
              <small className="is-ok" title={settings.canvas_mcp_bin}>
                lightty-canvas-mcp
              </small>
            )}
          </div>
          <small className="rail-hint">{t.settingsCanvasMcpHint}</small>
          {!loading && settings && !settings.canvas_mcp_bin && (
            <small className="rail-hint settings-warn-text">{t.settingsCanvasMcpMissingBin}</small>
          )}
          <div className="settings-agent-list">
            {(settings?.canvas_mcp_agents ?? []).map((agent) => {
              const checked = canvasMcpAgents.includes(agent.id);
              return (
                <label key={agent.id} className="rail-check settings-agent-row" title={agent.config_path}>
                  <input
                    type="checkbox"
                    checked={checked}
                    disabled={busy || loading}
                    onChange={(e) => toggleAgentMcp(agent.id, e.target.checked)}
                  />
                  <span className="settings-agent-name">{agent.name}</span>
                  <small className={agent.detected ? "is-detected" : undefined}>
                    {agent.detected ? t.settingsCanvasMcpDetected : t.settingsCanvasMcpNotDetected}
                  </small>
                </label>
              );
            })}
          </div>

          {error && <div role="alert">{error}</div>}
          {success && <div className="rail-success">{success}</div>}

          <footer>
            <button type="button" disabled={busy} onClick={close}>
              {t.close}
            </button>
            <button className="primary" disabled={loading || busy || !store.online}>
              {busy ? t.settingsSaving : t.settingsSaveBtn}
            </button>
          </footer>
        </form>
      )}

      {activeTab === "workbench" && (
        <form onSubmit={onSubmitWorkbench}>
          <p className="rail-subtitle">{t.settingsWorkbenchSubtitle}</p>

          <label>
            {t.settingsDefaultRoot}
            <input
              value={defaultRoot}
              disabled={busy}
              onChange={(e) => setDefaultRoot(e.target.value)}
              spellCheck={false}
              placeholder={t.settingsDefaultRootPlaceholder}
            />
          </label>
          <label>
            {t.settingsClaudeDir}
            <input
              value={claudeDir}
              disabled={busy}
              onChange={(e) => setClaudeDir(e.target.value)}
              spellCheck={false}
              placeholder={t.settingsClaudeDirPlaceholder}
            />
          </label>
          <label>
            {t.settingsMonthlyCost}
            <input
              value={monthlyCost}
              disabled={busy}
              onChange={(e) => setMonthlyCost(e.target.value)}
              spellCheck={false}
              placeholder={t.settingsMonthlyCostPlaceholder}
            />
          </label>
          <label>
            {t.settingsSingboxLog}
            <input
              value={singboxLog}
              disabled={busy}
              onChange={(e) => setSingboxLog(e.target.value)}
              spellCheck={false}
              placeholder="/path/to/sing-box.log"
            />
          </label>
          <label>
            {t.settingsSingboxTag}
            <input
              value={singboxTag}
              disabled={busy}
              onChange={(e) => setSingboxTag(e.target.value)}
              spellCheck={false}
              placeholder="hysteria2[...]"
            />
          </label>
          <label>
            {t.settingsBrowserWrapper}
            <input
              value={browserWrapper}
              disabled={busy}
              onChange={(e) => setBrowserWrapper(e.target.value)}
              spellCheck={false}
              placeholder="browser-wrapper"
            />
          </label>

          <small className="rail-hint">
            {t.settingsWorkbenchHint}
            {settings?.config_path ? ` (${settings.config_path})` : ""}
          </small>
          {error && <div role="alert">{error}</div>}
          {success && <div className="rail-success">{success}</div>}

          <footer>
            <button type="button" disabled={busy} onClick={close}>
              {t.close}
            </button>
            <button className="primary" disabled={loading || busy || !store.online}>
              {busy ? t.settingsSaving : t.settingsSaveBtn}
            </button>
          </footer>
        </form>
      )}
    </dialog>
  );
}
