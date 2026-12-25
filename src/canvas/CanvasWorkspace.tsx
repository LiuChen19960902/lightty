import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type InputHTMLAttributes,
  type TextareaHTMLAttributes,
} from "react";
import {
  Background,
  Controls,
  Handle,
  MiniMap,
  Position,
  ReactFlow,
  ReactFlowProvider,
  addEdge,
  useReactFlow,
  type Connection,
  type Edge,
  type EdgeChangeset,
  type Node,
  type NodeChangeset,
  type NodeProps,
  type OnSelectionChangeParams,
} from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import { invoke } from "@tauri-apps/api/core";
import {
  AlertTriangle,
  Check,
  Copy,
  Film,
  FolderOpen,
  Image as ImageIcon,
  LayoutGrid,
  Loader2,
  LocateFixed,
  Maximize2,
  Play,
  Plug,
  RefreshCw,
  Settings,
  Sparkles,
  Trash2,
  Type,
  X,
} from "lucide-react";
import { basename, parent, type WorkspaceStore } from "../state/workspaceStore";
import type { PreviewSession, Stamp, Tab } from "../types/domain";
import {
  autoPositionNode,
  defaultNodeData,
  emptyCanvasDocument,
  isImagePath,
  isVideoPath,
  layoutCanvasGraph,
  mergeCanvasDocuments,
  newNodeId,
  normalizeCanvasDocument,
  nowIso,
  type CanvasDocument,
  type CanvasEdgeDoc,
  type CanvasNodeData,
  type CanvasNodeDoc,
  type CanvasNodeStatus,
  type CanvasNodeType,
} from "./types";
import {
  DEFAULT_IMAGE_MODEL,
  DEFAULT_VIDEO_MODEL,
  IMAGE_MODEL_PRESETS,
  VIDEO_MODEL_PRESETS,
  getModelCapabilities,
  normalizeGeneratorDataForModel,
  validateGeneratorEdge,
  validateGeneratorState,
  type MediaKind,
  type VideoMode,
} from "./modelCapabilities";
import { imeTransition, shouldIsolateCanvasKeyEvent, type ImeState } from "./imeGuard";
import "./canvas.css";

interface FlowNodeData extends Record<string, unknown> {
  nodeType: CanvasNodeType;
  title: string;
  data: CanvasNodeData;
  status: CanvasNodeStatus;
  error?: string | null;
  updated_at?: string;
}

type FlowNode = Node<FlowNodeData, CanvasNodeType>;

interface CanvasActions {
  store: WorkspaceStore;
  lang: WorkspaceStore["lang"];
  isRemote: boolean;
  runningIds: Set<string>;
  upstreamByNode: Map<string, { images: number; videos: number }>;
  resolveMediaUrl: (path: string, rev?: string) => string | undefined;
  updateNode: (
    id: string,
    patch: { title?: string; data?: Partial<CanvasNodeData>; status?: CanvasNodeStatus; error?: string | null },
  ) => void;
  setComposing: (delta: number) => void;
  deleteNode: (id: string) => void;
  runNode: (id: string) => void;
  locateFile: (path: string) => void;
  revealFile: (path: string) => void;
  openLightbox: (path: string, url: string) => void;
}

const CanvasCtx = createContext<CanvasActions | null>(null);

function useCanvasActions(): CanvasActions {
  const ctx = useContext(CanvasCtx);
  if (!ctx) throw new Error("CanvasCtx missing");
  return ctx;
}

function useImeBufferedField(
  externalValue: string,
  onCommit: (next: string) => void,
  setComposing: (delta: number) => void,
) {
  const stateRef = useRef<ImeState>({ draft: externalValue, composing: false });
  const [draft, setDraft] = useState(externalValue);
  const countedRef = useRef(false);

  const syncCount = useCallback(
    (active: boolean) => {
      if (active === countedRef.current) return;
      countedRef.current = active;
      setComposing(active ? 1 : -1);
    },
    [setComposing],
  );

  useEffect(() => {
    return () => {
      if (countedRef.current) {
        countedRef.current = false;
        setComposing(-1);
      }
    };
  }, [setComposing]);

  useEffect(() => {
    const res = imeTransition(stateRef.current, { type: "externalSync", value: externalValue });
    stateRef.current = res.state;
    if (!res.state.composing) setDraft(res.state.draft);
  }, [externalValue]);

  return {
    value: draft,
    onCompositionStart: () => {
      const res = imeTransition(stateRef.current, { type: "compositionStart" });
      stateRef.current = res.state;
      syncCount(true);
    },
    onCompositionEnd: (e: React.CompositionEvent<HTMLInputElement | HTMLTextAreaElement>) => {
      const next = e.currentTarget.value;
      const res = imeTransition(stateRef.current, { type: "compositionEnd", value: next });
      stateRef.current = res.state;
      syncCount(false);
      setDraft(res.state.draft);
      if (res.commit !== undefined) onCommit(res.commit);
    },
    onChange: (e: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => {
      const next = e.target.value;
      const nativeComposing = (e.nativeEvent as InputEvent | undefined)?.isComposing;
      const res = imeTransition(stateRef.current, {
        type: "change",
        value: next,
        isComposing: nativeComposing,
      });
      stateRef.current = res.state;
      syncCount(res.state.composing);
      setDraft(res.state.draft);
      if (res.commit !== undefined) onCommit(res.commit);
    },
    onBlur: (e: React.FocusEvent<HTMLInputElement | HTMLTextAreaElement>) => {
      if (stateRef.current.composing) {
        const next = e.currentTarget.value;
        const res = imeTransition(stateRef.current, { type: "compositionEnd", value: next });
        stateRef.current = res.state;
        syncCount(false);
        setDraft(res.state.draft);
        if (res.commit !== undefined && res.commit !== externalValue) onCommit(res.commit);
      }
    },
    onKeyDown: (e: React.KeyboardEvent) => {
      e.stopPropagation();
      e.nativeEvent.stopPropagation();
    },
    onKeyUp: (e: React.KeyboardEvent) => {
      e.stopPropagation();
      e.nativeEvent.stopPropagation();
    },
  };
}

function ImeInput({
  value,
  onCommit,
  ...rest
}: Omit<InputHTMLAttributes<HTMLInputElement>, "value" | "onChange"> & {
  value: string;
  onCommit: (next: string) => void;
}) {
  const { setComposing } = useCanvasActions();
  const bind = useImeBufferedField(value, onCommit, setComposing);
  return <input {...rest} {...bind} />;
}

function ImeTextarea({
  value,
  onCommit,
  ...rest
}: Omit<TextareaHTMLAttributes<HTMLTextAreaElement>, "value" | "onChange"> & {
  value: string;
  onCommit: (next: string) => void;
}) {
  const { setComposing } = useCanvasActions();
  const bind = useImeBufferedField(value, onCommit, setComposing);
  return <textarea {...rest} {...bind} />;
}

function PromptNode({ id, data, selected }: NodeProps<FlowNode>) {
  const ctx = useCanvasActions();
  const { t } = ctx.store;
  const text = typeof data.data.text === "string" ? data.data.text : "";
  return (
    <div className={"cv-node" + (selected ? " is-selected" : "")}>
      <div className="cv-node-head">
        <Type />
        <ImeInput
          className="cv-node-title nodrag"
          value={data.title}
          aria-label={t.promptTitleAria}
          onCommit={(title) => ctx.updateNode(id, { title })}
        />
        <button
          className="cv-icon-btn danger nodrag"
          title={t.deleteNode}
          onClick={() => ctx.deleteNode(id)}
        >
          <Trash2 />
        </button>
      </div>
      <div className="cv-node-body">
        <ImeTextarea
          className="cv-textarea nodrag nowheel"
          placeholder={t.promptPlaceholder}
          value={text}
          onCommit={(next) => ctx.updateNode(id, { data: { text: next } })}
        />
      </div>
      <Handle type="source" position={Position.Right} id="text" />
    </div>
  );
}

function MediaFileFooter({ path, onZoom, url }: { path: string; onZoom?: () => void; url?: string }) {
  const ctx = useCanvasActions();
  const { t } = ctx.store;
  const [copied, setCopied] = useState(false);
  if (!path) return null;
  return (
    <div className="cv-file-bar nodrag">
      <button
        className="cv-file-locate"
        title={t.locateInTreeWithPath(path)}
        onClick={(e) => {
          e.stopPropagation();
          ctx.locateFile(path);
        }}
      >
        <LocateFixed />
        <span>{basename(path)}</span>
      </button>
      {onZoom && url && (
        <button
          className="cv-icon-btn"
          title={t.zoomFullImage}
          onClick={(e) => {
            e.stopPropagation();
            onZoom();
          }}
        >
          <Maximize2 />
        </button>
      )}
      {!ctx.isRemote && (
        <button
          className="cv-icon-btn"
          title={t.showInWinExplorer}
          onClick={(e) => {
            e.stopPropagation();
            ctx.revealFile(path);
          }}
        >
          <FolderOpen />
        </button>
      )}
      <button
        className="cv-icon-btn"
        title={t.copyLinuxPath}
        onClick={(e) => {
          e.stopPropagation();
          void navigator.clipboard.writeText(path).catch(() => {});
          setCopied(true);
          setTimeout(() => setCopied(false), 1200);
        }}
      >
        {copied ? <Check /> : <Copy />}
      </button>
    </div>
  );
}

function ImageNode({ id, data, selected }: NodeProps<FlowNode>) {
  const ctx = useCanvasActions();
  const { t } = ctx.store;
  const path = typeof data.data.path === "string" ? data.data.path : "";
  const url = path ? ctx.resolveMediaUrl(path, data.updated_at) : undefined;
  const [imgFailed, setImgFailed] = useState(false);
  useEffect(() => {
    setImgFailed(false);
  }, [url]);
  return (
    <div className={"cv-node" + (selected ? " is-selected" : "")}>
      <Handle type="target" position={Position.Left} id="media" />
      <div className="cv-node-head">
        <ImageIcon />
        <ImeInput
          className="cv-node-title nodrag"
          value={data.title}
          aria-label={t.imageNodeTitleAria}
          onCommit={(title) => ctx.updateNode(id, { title })}
        />
        <button
          className="cv-icon-btn danger nodrag"
          title={t.deleteNode}
          onClick={() => ctx.deleteNode(id)}
        >
          <Trash2 />
        </button>
      </div>
      <div className="cv-node-body">
        <div className="cv-media-frame">
          {url && !imgFailed ? (
            <img
              src={url}
              alt={data.title}
              className="nodrag"
              title={t.imageNodeClickTitle(path)}
              onClick={() => ctx.locateFile(path)}
              onDoubleClick={() => ctx.openLightbox(path, url)}
              onError={() => setImgFailed(true)}
            />
          ) : (
            <div className="cv-media-empty">
              <ImageIcon />
              <span>
                {imgFailed ? t.imageLoadFailed : path ? t.loadingImage : t.waitingImage}
              </span>
            </div>
          )}
        </div>
        <MediaFileFooter
          path={path}
          url={url}
          onZoom={url ? () => ctx.openLightbox(path, url) : undefined}
        />
        <ImeInput
          className="cv-input nodrag"
          placeholder="/path/to/image.png"
          value={path}
          onCommit={(next) =>
            ctx.updateNode(id, {
              data: { path: next },
              status: next.trim() ? "done" : "idle",
            })
          }
        />
      </div>
      <Handle type="source" position={Position.Right} id="image" />
    </div>
  );
}

function VideoNode({ id, data, selected }: NodeProps<FlowNode>) {
  const ctx = useCanvasActions();
  const { t } = ctx.store;
  const path = typeof data.data.path === "string" ? data.data.path : "";
  const url = path ? ctx.resolveMediaUrl(path, data.updated_at) : undefined;
  const [vidFailed, setVidFailed] = useState(false);
  useEffect(() => {
    setVidFailed(false);
  }, [url]);
  return (
    <div className={"cv-node is-video" + (selected ? " is-selected" : "")}>
      <Handle type="target" position={Position.Left} id="media" />
      <div className="cv-node-head">
        <Film />
        <ImeInput
          className="cv-node-title nodrag"
          value={data.title}
          aria-label={t.videoNodeTitleAria}
          onCommit={(title) => ctx.updateNode(id, { title })}
        />
        {path && (
          <button
            className="cv-icon-btn nodrag"
            title={t.locateVideoWithPath(path)}
            onClick={() => ctx.locateFile(path)}
          >
            <LocateFixed />
          </button>
        )}
        <button
          className="cv-icon-btn danger nodrag"
          title={t.deleteNode}
          onClick={() => ctx.deleteNode(id)}
        >
          <Trash2 />
        </button>
      </div>
      <div className="cv-node-body">
        <div className="cv-media-frame">
          {url && !vidFailed ? (
            <video src={url} controls preload="metadata" className="nodrag" onError={() => setVidFailed(true)} />
          ) : (
            <div className="cv-media-empty">
              <Film />
              <span>
                {vidFailed ? t.videoLoadFailed : path ? t.loadingVideo : t.waitingVideo}
              </span>
            </div>
          )}
        </div>
        <MediaFileFooter path={path} />
        <ImeInput
          className="cv-input nodrag"
          placeholder="/path/to/video.mp4"
          value={path}
          onCommit={(next) =>
            ctx.updateNode(id, {
              data: { path: next },
              status: next.trim() ? "done" : "idle",
            })
          }
        />
      </div>
      <Handle type="source" position={Position.Right} id="video" />
    </div>
  );
}

/** Treat on-disk `running` older than runner timeout (300s) + Tauri safety margin (30s) + buffer as interrupted. */
const RUN_STALE_MS = 6 * 60 * 1000;

function GeneratorNode({ id, data, selected }: NodeProps<FlowNode>) {
  const ctx = useCanvasActions();
  const { t } = ctx.store;
  const localRunning = ctx.runningIds.has(id);
  const diskRunning = data.status === "running";
  const updatedMs = data.updated_at ? Date.parse(data.updated_at) : Number.NaN;
  const stale =
    diskRunning && !localRunning && (!Number.isFinite(updatedMs) || Date.now() - updatedMs > RUN_STALE_MS);
  const running = localRunning || (diskRunning && !stale);
  const [, forceTick] = useState(0);
  // Force a rerender once the stale deadline expires so a stuck Running button can be re-run.
  useEffect(() => {
    if (!diskRunning || localRunning || stale || !Number.isFinite(updatedMs)) return;
    const timer = setTimeout(() => forceTick((x) => x + 1), RUN_STALE_MS - (Date.now() - updatedMs) + 500);
    return () => clearTimeout(timer);
  }, [diskRunning, localRunning, stale, updatedMs]);
  const mediaKind: MediaKind = data.data.media_kind === "video" ? "video" : "image";
  const provider = typeof data.data.provider === "string" ? data.data.provider : "";
  const storedModel =
    typeof data.data.model === "string"
      ? data.data.model
      : mediaKind === "video"
        ? DEFAULT_VIDEO_MODEL
        : DEFAULT_IMAGE_MODEL;
  const effectiveModel =
    storedModel.trim() || (mediaKind === "video" ? DEFAULT_VIDEO_MODEL : DEFAULT_IMAGE_MODEL);
  const presets = mediaKind === "video" ? VIDEO_MODEL_PRESETS : IMAGE_MODEL_PRESETS;
  const isPresetModel = presets.some((p) => p.id === storedModel);
  const [customModelMode, setCustomModelMode] = useState(!isPresetModel);
  useEffect(() => {
    if (!isPresetModel) setCustomModelMode(true);
  }, [isPresetModel]);

  const caps = getModelCapabilities(mediaKind, effectiveModel);
  const upstream = ctx.upstreamByNode.get(id) ?? { images: 0, videos: 0 };
  const compatError = validateGeneratorState(
    { id, type: "generator", data: data.data },
    upstream.images,
    upstream.videos,
    ctx.lang,
  );

  const size = typeof data.data.size === "string" ? data.data.size : caps.defaultSize;
  const quality =
    typeof data.data.quality === "string" && data.data.quality ? data.data.quality : "auto";
  const count = typeof data.data.n === "number" ? data.data.n : 1;
  const inputFidelity =
    typeof data.data.input_fidelity === "string" && data.data.input_fidelity
      ? data.data.input_fidelity
      : "low";

  const videoMode: VideoMode =
    typeof data.data.mode === "string" && caps.modes.includes(data.data.mode as VideoMode)
      ? (data.data.mode as VideoMode)
      : caps.defaultMode;
  const duration =
    typeof data.data.duration === "number" && caps.durations.includes(data.data.duration)
      ? data.data.duration
      : caps.defaultDuration;
  const resolution =
    typeof data.data.resolution === "string" && caps.resolutions.includes(data.data.resolution)
      ? data.data.resolution
      : caps.defaultResolution;
  const ratio =
    typeof data.data.ratio === "string" && caps.ratios.includes(data.data.ratio)
      ? data.data.ratio
      : caps.defaultRatio;
  const generateAudio = caps.supportsAudio ? data.data.generate_audio !== false : false;

  const suggestedImageMode: VideoMode =
    upstream.images >= 3 && caps.modes.includes("multi_ref")
      ? "multi_ref"
      : upstream.images === 2 && caps.modes.includes("first_last")
        ? "first_last"
        : "i2v";

  return (
    <div
      className={
        "cv-node" +
        (mediaKind === "video" ? " is-video-gen" : "") +
        (selected ? " is-selected" : "")
      }
    >
      <Handle type="target" position={Position.Left} id="prompt" style={{ top: "30%" }} />
      <Handle
        type="target"
        position={Position.Left}
        id="ref_image"
        className={caps.supportsImageInput ? undefined : "is-unsupported"}
        title={
          caps.supportsImageInput
            ? t.refsConnected(upstream.images, caps.maxRefImages)
            : t.refsUnsupportedBadge
        }
        style={{ top: "68%" }}
      />
      <div className="cv-node-head">
        <Sparkles />
        <ImeInput
          className="cv-node-title nodrag"
          value={data.title}
          aria-label={t.generatorNodeTitleAria}
          onCommit={(title) => ctx.updateNode(id, { title })}
        />
        <span
          className={"cv-badge " + (running ? "running" : stale ? "error" : data.status)}
          title={stale ? t.staleTooltip : undefined}
        >
          {running ? t.canvasStatus.running : stale ? t.canvasStatus.stale : t.canvasStatus[data.status]}
        </span>
        <button
          className="cv-icon-btn danger nodrag"
          title={t.deleteNode}
          onClick={() => ctx.deleteNode(id)}
        >
          <Trash2 />
        </button>
      </div>
      <div className="cv-node-body">
        <div className="cv-field-row">
          <label>{t.fieldType}</label>
          <select
            className="cv-select nodrag"
            value={mediaKind}
            onChange={(e) => {
              const nextKind = e.target.value as MediaKind;
              const nextModel = nextKind === "video" ? DEFAULT_VIDEO_MODEL : DEFAULT_IMAGE_MODEL;
              const patch = normalizeGeneratorDataForModel(nextKind, nextModel, data.data);
              if (
                (nextKind === "video" && provider === "api:finecat-image") ||
                (nextKind === "image" && provider === "api:finecat-video")
              ) {
                patch.provider = "";
              }
              setCustomModelMode(false);
              ctx.updateNode(id, { data: patch });
            }}
          >
            <option value="image">{t.mediaImage}</option>
            <option value="video">{t.mediaVideo}</option>
          </select>
        </div>

        <div className="cv-field-row">
          <label>{t.fieldModel}</label>
          <select
            className="cv-select nodrag"
            value={customModelMode || !isPresetModel ? "__custom__" : storedModel}
            onChange={(e) => {
              const val = e.target.value;
              if (val === "__custom__") {
                setCustomModelMode(true);
                return;
              }
              setCustomModelMode(false);
              ctx.updateNode(id, { data: normalizeGeneratorDataForModel(mediaKind, val, data.data) });
            }}
          >
            {presets.map((p) => (
              <option key={p.id} value={p.id}>
                {p.label}
              </option>
            ))}
            <option value="__custom__">{t.customModelOption}</option>
          </select>
        </div>

        {(customModelMode || !isPresetModel) && (
          <div className="cv-field-row">
            <label />
            <ImeInput
              className="cv-input nodrag"
              value={storedModel}
              placeholder={t.customModelPlaceholder}
              onCommit={(typed) => {
                const normalized = normalizeGeneratorDataForModel(mediaKind, typed, data.data);
                ctx.updateNode(id, { data: { ...normalized, model: typed } });
              }}
            />
          </div>
        )}

        {mediaKind === "video" ? (
          <>
            {caps.modes.length > 0 && (
              <div className="cv-field-row">
                <label>{t.fieldMode}</label>
                <div className="cv-mode-group nodrag" role="group" aria-label={t.fieldMode}>
                  {caps.modes.map((m) => (
                    <button
                      key={m}
                      type="button"
                      className={videoMode === m ? "is-active" : undefined}
                      onClick={() => ctx.updateNode(id, { data: { mode: m } })}
                    >
                      {t.videoModeLabels[m]}
                    </button>
                  ))}
                </div>
              </div>
            )}

            <div className="cv-two-col">
              <div className="cv-mini-field">
                <label>{t.fieldDuration}</label>
                <select
                  className="cv-select nodrag"
                  value={duration}
                  onChange={(e) => ctx.updateNode(id, { data: { duration: Number(e.target.value) } })}
                >
                  {caps.durations.map((sec) => (
                    <option key={sec} value={sec}>
                      {sec}s
                    </option>
                  ))}
                </select>
              </div>
              <div className="cv-mini-field">
                <label>{t.fieldResolution}</label>
                <select
                  className="cv-select nodrag"
                  value={resolution}
                  onChange={(e) => ctx.updateNode(id, { data: { resolution: e.target.value } })}
                >
                  {caps.resolutions.map((res) => (
                    <option key={res} value={res}>
                      {res}
                    </option>
                  ))}
                </select>
              </div>
            </div>

            <div className="cv-two-col">
              <div className="cv-mini-field">
                <label>{t.fieldRatio}</label>
                <select
                  className="cv-select nodrag"
                  value={ratio}
                  onChange={(e) => ctx.updateNode(id, { data: { ratio: e.target.value } })}
                >
                  {caps.ratios.map((r) => (
                    <option key={r} value={r}>
                      {r}
                    </option>
                  ))}
                </select>
              </div>
              {caps.supportsAudio && (
                <label className="cv-check-field nodrag">
                  <input
                    type="checkbox"
                    checked={generateAudio}
                    onChange={(e) => ctx.updateNode(id, { data: { generate_audio: e.target.checked } })}
                  />
                  <span>{t.audioGenerate}</span>
                </label>
              )}
            </div>

            <div className={"cv-cap-meta" + (!caps.supportsImageInput ? " is-warn" : "")}>
              <span>
                {caps.supportsImageInput
                  ? t.refsConnected(upstream.images, caps.maxRefImages)
                  : t.refsUnsupportedBadge}
              </span>
            </div>

            {videoMode === "t2v" && upstream.images > 0 && caps.supportsImageInput && !compatError && (
              <div className="cv-inline-tip">
                <span>{t.t2vRefsIgnoredHint(upstream.images)}</span>
                <button
                  type="button"
                  className="nodrag"
                  onClick={() => ctx.updateNode(id, { data: { mode: suggestedImageMode } })}
                >
                  {t.switchToI2v}
                </button>
              </div>
            )}
          </>
        ) : (
          <>
            <div className="cv-field-row">
              <label>{t.fieldSize}</label>
              <select
                className="cv-select nodrag"
                value={size}
                onChange={(e) => ctx.updateNode(id, { data: { size: e.target.value } })}
              >
                {caps.sizes.map((s) => (
                  <option key={s} value={s}>
                    {s}
                  </option>
                ))}
              </select>
            </div>
            <div className="cv-two-col">
              <div className="cv-mini-field">
                <label>{t.fieldQuality}</label>
                <select
                  className="cv-select nodrag"
                  value={quality}
                  onChange={(e) =>
                    ctx.updateNode(id, {
                      data: { quality: e.target.value === "auto" ? null : e.target.value },
                    })
                  }
                >
                  {caps.qualities.map((q) => (
                    <option key={q} value={q}>
                      {q}
                    </option>
                  ))}
                </select>
              </div>
              <div className="cv-mini-field">
                <label>{t.fieldCount}</label>
                <select
                  className="cv-select nodrag"
                  value={count}
                  onChange={(e) => ctx.updateNode(id, { data: { n: Number(e.target.value) } })}
                >
                  {caps.counts.map((c) => (
                    <option key={c} value={c}>
                      {c}
                    </option>
                  ))}
                </select>
              </div>
            </div>
            {upstream.images > 0 && caps.supportsInputFidelity && (
              <div className="cv-field-row">
                <label>{t.fieldFidelity}</label>
                <select
                  className="cv-select nodrag"
                  value={inputFidelity}
                  onChange={(e) => ctx.updateNode(id, { data: { input_fidelity: e.target.value } })}
                >
                  <option value="low">
                    {t.fidelityLow} ({t.refsConnected(upstream.images, caps.maxRefImages)})
                  </option>
                  <option value="high">
                    {t.fidelityHigh} ({t.refsConnected(upstream.images, caps.maxRefImages)})
                  </option>
                </select>
              </div>
            )}
          </>
        )}

        <div className="cv-field-row">
          <label>{t.fieldProvider}</label>
          <ImeInput
            className="cv-input nodrag"
            value={provider}
            placeholder={t.providerAutoPlaceholder}
            title={t.providerTitle}
            onCommit={(next) => ctx.updateNode(id, { data: { provider: next } })}
          />
        </div>

        {compatError && (
          <div className="cv-compat-warn" role="alert">
            <AlertTriangle />
            <span>{compatError}</span>
          </div>
        )}
        {data.error && <div className="cv-error-box">{data.error}</div>}
        <button
          className="cv-run-btn nodrag"
          disabled={running || ctx.isRemote || !!compatError}
          title={compatError || (ctx.isRemote ? t.remoteRunTooltip : t.localRunTooltip)}
          onClick={() => ctx.runNode(id)}
        >
          {running ? <Loader2 className="cv-spin" /> : <Play />}
          {running ? t.generating : ctx.isRemote ? t.runViaAgentMcp : stale ? t.rerun : t.runNode}
        </button>
      </div>
      <Handle type="source" position={Position.Right} id="output" />
    </div>
  );
}

const NODE_TYPES_MAP = {
  prompt: PromptNode,
  image: ImageNode,
  video: VideoNode,
  generator: GeneratorNode,
};

/** Parse `{"error": "..."}` written to stderr by `lightty-canvas-mcp`, or return raw text as-is. */
function runnerErrorMessage(e: unknown, fallback: string): string {
  const raw = (e instanceof Error ? e.message : String(e)).trim();
  const lastLine = raw.split("\n").at(-1)?.trim() ?? "";
  for (const candidate of [raw, lastLine]) {
    try {
      const parsed = JSON.parse(candidate) as { error?: unknown };
      if (typeof parsed?.error === "string" && parsed.error) return parsed.error;
    } catch {
      // Non-JSON output
    }
  }
  return raw || fallback;
}

function docToFlowNodes(doc: CanvasDocument): FlowNode[] {
  const selectedSet = new Set(doc.ui?.selected_node_ids ?? []);
  return doc.nodes.map((n) => ({
    id: n.id,
    type: n.type,
    position: { x: n.position.x, y: n.position.y },
    selected: selectedSet.has(n.id),
    data: {
      nodeType: n.type,
      title: n.title,
      data: n.data,
      status: n.status,
      error: n.error,
      updated_at: n.updated_at,
    },
  }));
}

function docToFlowEdges(doc: CanvasDocument): Edge[] {
  return doc.edges.map((e) => ({
    id: e.id,
    source: e.source,
    sourceHandle: e.source_handle ?? undefined,
    target: e.target,
    targetHandle: e.target_handle ?? undefined,
    animated: false,
  }));
}

function flowToDoc(
  prev: CanvasDocument,
  nodes: FlowNode[],
  edges: Edge[],
  selectedIds: string[],
): CanvasDocument {
  const prevById = new Map(prev.nodes.map((n) => [n.id, n]));
  const docNodes: CanvasNodeDoc[] = nodes.map((n) => {
    const old = prevById.get(n.id);
    return {
      id: n.id,
      type: (n.type ?? n.data.nodeType) as CanvasNodeType,
      title: n.data.title,
      position: { x: Math.round(n.position.x * 10) / 10, y: Math.round(n.position.y * 10) / 10 },
      ...(old?.size ? { size: old.size } : {}),
      data: n.data.data,
      status: n.data.status,
      error: n.data.error ?? null,
      updated_at: n.data.updated_at ?? nowIso(),
      ...(old?.last_run_at ? { last_run_at: old.last_run_at } : {}),
      ...(old?.output_paths ? { output_paths: old.output_paths } : {}),
    };
  });
  const docEdges: CanvasEdgeDoc[] = edges.map((e) => ({
    id: e.id,
    source: e.source,
    source_handle: e.sourceHandle ?? null,
    target: e.target,
    target_handle: e.targetHandle ?? null,
  }));
  return {
    version: 1,
    revision: prev.revision + 1,
    updated_at: nowIso(),
    viewport: prev.viewport,
    ui: { selected_node_ids: selectedIds },
    nodes: docNodes,
    edges: docEdges,
  };
}

function CanvasInner({ store, tab }: { store: WorkspaceStore; tab: Tab }) {
  const canvas = tab.canvas!;
  const canvasPath = canvas.canvasPath;
  const projectRoot = parent(parent(canvasPath));
  const rf = useReactFlow<FlowNode, Edge>();

  const [nodes, setNodes] = useState<FlowNode[]>([]);
  const [edges, setEdges] = useState<Edge[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [showMcpHelp, setShowMcpHelp] = useState(false);
  const [copiedMcp, setCopiedMcp] = useState(false);
  const [lightbox, setLightbox] = useState<{ path: string; url: string } | null>(null);
  const [runningIds, setRunningIds] = useState<Set<string>>(() => new Set());
  const [mediaSessions, setMediaSessions] = useState<Record<string, PreviewSession>>({});

  const docRef = useRef<CanvasDocument>(emptyCanvasDocument());
  const baseDocRef = useRef<CanvasDocument>(emptyCanvasDocument());
  const diskStampRef = useRef<Stamp | null>(null);
  const nodesRef = useRef<FlowNode[]>(nodes);
  const edgesRef = useRef<Edge[]>(edges);
  const selectedRef = useRef<string[]>([]);
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const saveChainRef = useRef<Promise<void>>(Promise.resolve());
  const sessionGenRef = useRef(0);
  const mediaGenRef = useRef(0);
  const editVersionRef = useRef(0);
  const loadSeqRef = useRef(0);
  const savingRef = useRef(false);
  const dirtyRef = useRef(false);
  const composingCountRef = useRef(0);
  const stageRef = useRef<HTMLDivElement>(null);
  const mediaSessionsRef = useRef<Record<string, PreviewSession>>({});
  const inflightMediaRef = useRef<Set<string>>(new Set());

  nodesRef.current = nodes;
  edgesRef.current = edges;

  const setComposing = useCallback((delta: number) => {
    composingCountRef.current = Math.max(0, composingCountRef.current + delta);
  }, []);

  // 在原生冒泡阶段截断画布输入控件内及 IME 组合态的键盘事件，
  // 防止冒泡到 document 被 @xyflow/react 的 useKeyPress（Shift/Space/Backspace）拦截冲突。
  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const guard = (e: KeyboardEvent) => {
      if (shouldIsolateCanvasKeyEvent(e)) {
        e.stopPropagation();
      }
    };
    el.addEventListener("keydown", guard);
    el.addEventListener("keyup", guard);
    return () => {
      el.removeEventListener("keydown", guard);
      el.removeEventListener("keyup", guard);
    };
  }, []);

  // Revoke unneeded media preview tokens; incrementing mediaGenRef automatically revokes in-flight create_preview_session responses.
  const revokeAllMedia = useCallback(() => {
    mediaGenRef.current++;
    const entries = Object.values(mediaSessionsRef.current);
    mediaSessionsRef.current = {};
    inflightMediaRef.current.clear();
    setMediaSessions({});
    for (const s of entries) {
      void invoke("revoke_preview_session", { token: s.token }).catch(() => {});
    }
  }, []);

  // Request tokenized local preview URLs on demand for each image/video node on the canvas
  useEffect(() => {
    const gen = mediaGenRef.current;
    const needed = new Set<string>();
    for (const n of nodes) {
      if ((n.type === "image" || n.type === "video") && typeof n.data.data.path === "string") {
        const p = n.data.data.path.trim();
        if (p.startsWith("/")) needed.add(p);
      }
    }
    for (const filePath of needed) {
      const key = `${tab.target}::${filePath}`;
      if (mediaSessionsRef.current[key] || inflightMediaRef.current.has(key)) continue;
      inflightMediaRef.current.add(key);
      invoke<PreviewSession>("create_preview_session", {
        distro: tab.target,
        workspace_root: projectRoot,
        file: filePath,
        root_override: parent(filePath),
      })
        .then((session) => {
          inflightMediaRef.current.delete(key);
          // Immediately revoke sessions that finish after switching projects or unmounting so tokens never leak and setState never fires post-unmount.
          if (gen !== mediaGenRef.current) {
            void invoke("revoke_preview_session", { token: session.token }).catch(() => {});
            return;
          }
          mediaSessionsRef.current = { ...mediaSessionsRef.current, [key]: session };
          setMediaSessions({ ...mediaSessionsRef.current });
        })
        .catch(() => {
          inflightMediaRef.current.delete(key);
        });
    }
  }, [nodes, tab.target, projectRoot]);

  const resolveMediaUrl = useCallback(
    (path: string, rev?: string) => {
      const key = `${tab.target}::${path.trim()}`;
      const session = mediaSessions[key];
      if (!session) return undefined;
      return rev ? `${session.url}?v=${encodeURIComponent(rev)}` : session.url;
    },
    [mediaSessions, tab.target],
  );

  const applyDocumentToView = useCallback(
    (doc: CanvasDocument) => {
      const prevCount = nodesRef.current.length;
      docRef.current = doc;
      selectedRef.current = doc.ui.selected_node_ids;
      setNodes(docToFlowNodes(doc));
      setEdges(docToFlowEdges(doc));
      if (prevCount === 0 && doc.nodes.length > 0) {
        requestAnimationFrame(() => {
          void rf.fitView({ padding: 0.18, duration: 220 });
        });
      }
    },
    [rf],
  );

  const loadFromDisk = useCallback(
    async (force = false) => {
      if (!store.online) return;
      if ((dirtyRef.current || savingRef.current || composingCountRef.current > 0) && !force) return;
      const gen = sessionGenRef.current;
      const seq = ++loadSeqRef.current;
      try {
        const loaded = await store.readCanvasFile(canvasPath, tab.target);
        // Re-check after async read returns so project switches, concurrent edits, or stale responses never overwrite current state.
        if (gen !== sessionGenRef.current || seq !== loadSeqRef.current) return;
        if ((dirtyRef.current || savingRef.current || composingCountRef.current > 0) && !force) return;
        if (loaded === null) {
          const empty = emptyCanvasDocument();
          baseDocRef.current = empty;
          diskStampRef.current = null;
          applyDocumentToView(empty);
          setError("");
          return;
        }
        const { content, stamp } = loaded;
        const curStamp = diskStampRef.current;
        if (
          !force &&
          curStamp &&
          curStamp.size === stamp.size &&
          curStamp.mtime_ns === stamp.mtime_ns
        ) {
          setLoading(false);
          return;
        }
        const trimmed = content.trim();
        const parsed = trimmed ? normalizeCanvasDocument(JSON.parse(trimmed)) : emptyCanvasDocument();
        baseDocRef.current = parsed;
        diskStampRef.current = stamp;
        applyDocumentToView(parsed);
        setError("");
      } catch (e) {
        if (gen === sessionGenRef.current && seq === loadSeqRef.current) {
          setError(e instanceof Error ? e.message : String(e));
        }
      } finally {
        if (gen === sessionGenRef.current && seq === loadSeqRef.current) {
          setLoading(false);
        }
      }
    },
    [store, canvasPath, tab.target, applyDocumentToView],
  );

  // Persist a snapshot bound to a specific (path, target, expectedGen); if the project switched, finish writing the old snapshot cleanly without polluting the new project's state.
  const enqueueSnapshotSave = useCallback(
    (snapshot: {
      path: string;
      target: string;
      expectedGen: number;
      capturedEditVersion: number;
      baseDoc: CanvasDocument;
      localDoc: CanvasDocument;
      stamp: Stamp | null;
    }) => {
      const run = async () => {
        const isCurrent = () => sessionGenRef.current === snapshot.expectedGen;
        if (isCurrent()) savingRef.current = true;
        let baseDoc = snapshot.baseDoc;
        let localDoc = snapshot.localDoc;
        let stamp = snapshot.stamp;
        try {
          for (let attempt = 0; attempt < 4; attempt++) {
            const serialized = JSON.stringify(localDoc, null, 2) + "\n";
            const res = await store.writeCanvasFile(snapshot.path, serialized, stamp, snapshot.target);
            if (res.ok) {
              if (isCurrent()) {
                baseDocRef.current = localDoc;
                docRef.current = localDoc;
                diskStampRef.current = res.stamp;
                // Clear dirtyRef only after confirmed write with no newer local edits so switching projects after failure never silently drops data.
                if (editVersionRef.current === snapshot.capturedEditVersion) {
                  dirtyRef.current = false;
                }
                setError("");
              }
              return;
            }
            // Concurrent external write detected: read latest graph at the same target path and perform a 3-way merge.
            const remoteLoaded = await store.readCanvasFile(snapshot.path, snapshot.target);
            const remoteDoc = remoteLoaded?.content.trim()
              ? normalizeCanvasDocument(JSON.parse(remoteLoaded.content))
              : emptyCanvasDocument();
            const currentLocal = isCurrent()
              ? flowToDoc(baseDoc, nodesRef.current, edgesRef.current, selectedRef.current)
              : localDoc;
            const merged = mergeCanvasDocuments(baseDoc, currentLocal, remoteDoc);
            baseDoc = remoteDoc;
            stamp = remoteLoaded?.stamp ?? null;
            localDoc = merged;
            if (isCurrent()) {
              baseDocRef.current = remoteDoc;
              diskStampRef.current = stamp;
              applyDocumentToView(merged);
            }
          }
          if (isCurrent()) {
            dirtyRef.current = true;
            setError(store.t.canvasSaveConflicts);
          }
        } catch (e) {
          if (isCurrent()) {
            dirtyRef.current = true;
            setError(store.t.canvasSaveFailed(e instanceof Error ? e.message : String(e)));
          }
        } finally {
          if (isCurrent()) savingRef.current = false;
        }
      };
      saveChainRef.current = saveChainRef.current.then(run, run);
      return saveChainRef.current;
    },
    [store, applyDocumentToView],
  );

  // On canvas path switch or unmount: cancel debounce timer, flush any pending snapshot bound to the old path, then advance generation and revoke preview tokens.
  useEffect(() => {
    const gen = ++sessionGenRef.current;
    const boundPath = canvasPath;
    const boundTarget = tab.target;
    baseDocRef.current = emptyCanvasDocument();
    docRef.current = emptyCanvasDocument();
    diskStampRef.current = null;
    dirtyRef.current = false;
    setNodes([]);
    setEdges([]);
    setLoading(true);
    void loadFromDisk(true);

    return () => {
      if (saveTimerRef.current) {
        clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      if (dirtyRef.current && store.online) {
        const departingLocal = flowToDoc(
          baseDocRef.current,
          nodesRef.current,
          edgesRef.current,
          selectedRef.current,
        );
        const departingBase = baseDocRef.current;
        const departingStamp = diskStampRef.current;
        const capturedEditVersion = editVersionRef.current;
        dirtyRef.current = false;
        void enqueueSnapshotSave({
          path: boundPath,
          target: boundTarget,
          expectedGen: gen,
          capturedEditVersion,
          baseDoc: departingBase,
          localDoc: departingLocal,
          stamp: departingStamp,
        });
      }
      sessionGenRef.current++;
      loadSeqRef.current++;
      revokeAllMedia();
    };
  }, [canvasPath, tab.target, store, loadFromDisk, enqueueSnapshotSave, revokeAllMedia]);

  // React to FsChanged or external refresh
  useEffect(() => {
    if (canvas.nonce > 1) {
      void loadFromDisk(false);
    }
  }, [canvas.nonce, loadFromDisk]);

  // WSL2 /mnt/* (9p/drvfs) does not reliably trigger Linux inotify on external MCP renames;
  // when the canvas is visible and in the foreground, run a lightweight stat_path probe every 1.5s and hot-reload on mtime/size change.
  useEffect(() => {
    const gen = sessionGenRef.current;
    const timer = setInterval(() => {
      if (
        !store.online ||
        document.hidden ||
        dirtyRef.current ||
        savingRef.current ||
        composingCountRef.current > 0
      )
        return;
      if (store.active !== tab || !store.inspectorOpen) return;
      void store
        .statCanvasFile(canvasPath, tab.target)
        .then((stamp) => {
          if (
            gen !== sessionGenRef.current ||
            dirtyRef.current ||
            savingRef.current ||
            composingCountRef.current > 0
          )
            return;
          const prev = diskStampRef.current;
          const changed =
            (prev === null && stamp !== null) ||
            (prev !== null && stamp === null) ||
            (prev !== null &&
              stamp !== null &&
              (prev.size !== stamp.size || prev.mtime_ns !== stamp.mtime_ns));
          if (changed) void loadFromDisk(false);
        })
        .catch(() => {});
    }, 1500);
    return () => clearInterval(timer);
  }, [store, tab, canvasPath, loadFromDisk]);

  const flushSave = useCallback(async () => {
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    if (!store.online) return;
    const expectedGen = sessionGenRef.current;
    const capturedEditVersion = editVersionRef.current;
    const localDoc = flowToDoc(
      baseDocRef.current,
      nodesRef.current,
      edgesRef.current,
      selectedRef.current,
    );
    await enqueueSnapshotSave({
      path: canvasPath,
      target: tab.target,
      expectedGen,
      capturedEditVersion,
      baseDoc: baseDocRef.current,
      localDoc,
      stamp: diskStampRef.current,
    });
  }, [store, canvasPath, tab.target, enqueueSnapshotSave]);

  const scheduleSave = useCallback(() => {
    editVersionRef.current++;
    dirtyRef.current = true;
    if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
    saveTimerRef.current = setTimeout(() => {
      void flushSave();
    }, 360);
  }, [flushSave]);

  const onNodesChange = useCallback(
    (changes: NodeChangeset<FlowNode>) => {
      setNodes((nds) => changes.applyTo(nds));
      // Skip measurement events and intermediate drag frames to avoid excessive disk writes on /mnt/*.
      const meaningful = changes
        .toArray()
        .some((c) => c.type !== "dimensions" && !(c.type === "position" && c.dragging));
      if (meaningful) scheduleSave();
    },
    [scheduleSave],
  );

  const onEdgesChange = useCallback(
    (changes: EdgeChangeset<Edge>) => {
      setEdges((eds) => changes.applyTo(eds));
      scheduleSave();
    },
    [scheduleSave],
  );

  const onConnect = useCallback(
    (connection: Connection) => {
      if (!connection.source || !connection.target) return;
      const sourceNode = nodesRef.current.find((n) => n.id === connection.source);
      const targetNode = nodesRef.current.find((n) => n.id === connection.target);
      const alreadyConnected = edgesRef.current.some(
        (e) => e.source === connection.source && e.target === connection.target,
      );
      if (alreadyConnected) return;

      const nodeTypeById = new Map(nodesRef.current.map((n) => [n.id, n.type ?? n.data.nodeType]));
      const existingImageSources = new Set<string>();
      for (const e of edgesRef.current) {
        if (e.target === connection.target && nodeTypeById.get(e.source) === "image") {
          existingImageSources.add(e.source);
        }
      }

      const verdict = validateGeneratorEdge(
        sourceNode
          ? { id: sourceNode.id, type: sourceNode.type ?? sourceNode.data.nodeType, data: sourceNode.data.data }
          : undefined,
        targetNode
          ? { id: targetNode.id, type: targetNode.type ?? targetNode.data.nodeType, data: targetNode.data.data }
          : undefined,
        existingImageSources.size,
        store.lang,
      );

      if (!verdict.ok) {
        const reason = verdict.reason ?? store.t.nodeExecutionFailed;
        setError(reason);
        store.error = reason;
        store.changed();
        return;
      }

      setError("");
      setEdges((eds) =>
        addEdge(
          {
            ...connection,
            id: `e-${connection.source}-${connection.sourceHandle ?? "out"}-${connection.target}-${connection.targetHandle ?? "in"}`,
          },
          eds,
        ),
      );
      if (verdict.nextMode && targetNode) {
        setNodes((nds) =>
          nds.map((n) =>
            n.id !== targetNode.id
              ? n
              : {
                  ...n,
                  data: {
                    ...n.data,
                    data: { ...n.data.data, mode: verdict.nextMode },
                    updated_at: nowIso(),
                  },
                },
          ),
        );
      }
      scheduleSave();
    },
    [scheduleSave, store],
  );

  const onSelectionChange = useCallback(
    (params: OnSelectionChangeParams) => {
      const ids = params.nodes.map((n) => n.id);
      const prev = selectedRef.current;
      if (ids.length === prev.length && ids.every((x, i) => x === prev[i])) return;
      selectedRef.current = ids;
      scheduleSave();
    },
    [scheduleSave],
  );

  const updateNode = useCallback(
    (
      id: string,
      patch: { title?: string; data?: Partial<CanvasNodeData>; status?: CanvasNodeStatus; error?: string | null },
    ) => {
      setNodes((nds) =>
        nds.map((n) =>
          n.id !== id
            ? n
            : {
                ...n,
                data: {
                  ...n.data,
                  ...(patch.title !== undefined ? { title: patch.title } : {}),
                  ...(patch.status !== undefined ? { status: patch.status } : {}),
                  ...(patch.error !== undefined ? { error: patch.error } : {}),
                  ...(patch.data ? { data: { ...n.data.data, ...patch.data } } : {}),
                  updated_at: nowIso(),
                },
              },
        ),
      );
      scheduleSave();
    },
    [scheduleSave],
  );

  const deleteNode = useCallback(
    (id: string) => {
      setNodes((nds) => nds.filter((n) => n.id !== id));
      setEdges((eds) => eds.filter((e) => e.source !== id && e.target !== id));
      selectedRef.current = selectedRef.current.filter((x) => x !== id);
      scheduleSave();
    },
    [scheduleSave],
  );

  const addNode = useCallback(
    (type: CanvasNodeType, initialData?: Partial<CanvasNodeData>, pos?: { x: number; y: number }, title?: string) => {
      const curDoc = flowToDoc(docRef.current, nodesRef.current, edgesRef.current, selectedRef.current);
      const position = pos ?? autoPositionNode(curDoc.nodes, type);
      const data = { ...defaultNodeData(type), ...(initialData ?? {}) };
      const id = newNodeId(type);
      const node: FlowNode = {
        id,
        type,
        position,
        data: {
          nodeType: type,
          title: title ?? store.t.canvasNodeTitles[type],
          data,
          status: (type === "image" || type === "video") && data.path ? "done" : "idle",
          error: null,
          updated_at: nowIso(),
        },
      };
      setNodes((nds) => [...nds, node]);
      scheduleSave();
    },
    [scheduleSave, store],
  );

  const runLayout = useCallback(() => {
    const cur = flowToDoc(docRef.current, nodesRef.current, edgesRef.current, selectedRef.current);
    const laid = layoutCanvasGraph(cur);
    docRef.current = laid;
    setNodes(docToFlowNodes(laid));
    setEdges(docToFlowEdges(laid));
    scheduleSave();
    requestAnimationFrame(() => {
      void rf.fitView({ padding: 0.18, duration: 220 });
    });
  }, [rf, scheduleSave]);

  const runNode = useCallback(
    async (nodeId: string) => {
      const targetNode = nodesRef.current.find((n) => n.id === nodeId);
      if (targetNode) {
        const nodeTypeById = new Map(nodesRef.current.map((n) => [n.id, n.type ?? n.data.nodeType]));
        const imgSources = new Set<string>();
        const vidSources = new Set<string>();
        for (const e of edgesRef.current) {
          if (e.target !== nodeId) continue;
          const srcType = nodeTypeById.get(e.source);
          if (srcType === "image") imgSources.add(e.source);
          if (srcType === "video") vidSources.add(e.source);
        }
        const compatErr = validateGeneratorState(
          { id: targetNode.id, type: targetNode.type ?? targetNode.data.nodeType, data: targetNode.data.data },
          imgSources.size,
          vidSources.size,
          store.lang,
        );
        if (compatErr) {
          setError(compatErr);
          store.error = compatErr;
          store.changed();
          return;
        }
      }
      if (dirtyRef.current) await flushSave();
      else await saveChainRef.current;
      const gen = sessionGenRef.current;
      setRunningIds((prev) => new Set(prev).add(nodeId));
      // Update only local running state without scheduling a disk write to avoid racing the backend runner on canvas.json.
      setNodes((nds) =>
        nds.map((n) =>
          n.id !== nodeId ? n : { ...n, data: { ...n.data, status: "running", error: null } },
        ),
      );
      let runError: string | null = null;
      try {
        await store.runCanvasNode(nodeId, projectRoot);
      } catch (e) {
        runError = runnerErrorMessage(e, store.t.nodeExecutionFailed);
      } finally {
        setRunningIds((prev) => {
          const next = new Set(prev);
          next.delete(nodeId);
          return next;
        });
      }
      if (gen !== sessionGenRef.current) return;
      // Incrementally sync after execution: CAS 3-way merge if dirty, otherwise hot-reload if disk changed, never clobbering local edits.
      if (dirtyRef.current) await flushSave();
      else await loadFromDisk(false);
      if (gen !== sessionGenRef.current || !runError) return;
      // When the runner fails before writing to disk (missing prompt, binary not found, etc.), backfill the error after sync so the user sees it.
      const msg = runError;
      setNodes((nds) =>
        nds.map((n) =>
          n.id !== nodeId ? n : { ...n, data: { ...n.data, status: "error", error: msg } },
        ),
      );
    },
    [flushSave, store, projectRoot, loadFromDisk],
  );

  const locateFile = useCallback(
    (filePath: string) => {
      store.run(store.locateFileInTree(filePath));
    },
    [store],
  );

  const revealFile = useCallback(
    (filePath: string) => {
      store.run(store.reveal(filePath));
    },
    [store],
  );

  const onDragOver = useCallback((e: DragEvent) => {
    if (e.dataTransfer.types.includes("application/x-lightty-path")) {
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
    }
  }, []);

  const onDrop = useCallback(
    (e: DragEvent) => {
      const droppedPath = e.dataTransfer.getData("application/x-lightty-path");
      if (!droppedPath) return;
      e.preventDefault();
      const pos = rf.screenToFlowPosition({ x: e.clientX, y: e.clientY });
      if (isVideoPath(droppedPath)) {
        addNode("video", { path: droppedPath }, pos, basename(droppedPath));
      } else if (isImagePath(droppedPath)) {
        addNode("image", { path: droppedPath }, pos, basename(droppedPath));
      } else {
        addNode("prompt", { text: droppedPath }, pos, basename(droppedPath));
      }
    },
    [rf, addNode],
  );

  const mcpSnippet = useMemo(
    () =>
      JSON.stringify(
        {
          mcpServers: {
            "lightty-canvas": {
              command: "lightty-canvas-mcp",
              args: [],
            },
          },
        },
        null,
        2,
      ),
    [],
  );

  const upstreamByNode = useMemo(() => {
    const nodeTypeById = new Map(nodes.map((n) => [n.id, n.type ?? n.data.nodeType]));
    const counts = new Map<string, { images: number; videos: number }>();
    const seenPairs = new Set<string>();
    for (const e of edges) {
      const pairKey = `${e.source}->${e.target}`;
      if (seenPairs.has(pairKey)) continue;
      seenPairs.add(pairKey);
      const srcType = nodeTypeById.get(e.source);
      if (srcType !== "image" && srcType !== "video") continue;
      const entry = counts.get(e.target) ?? { images: 0, videos: 0 };
      if (srcType === "image") entry.images += 1;
      if (srcType === "video") entry.videos += 1;
      counts.set(e.target, entry);
    }
    return counts;
  }, [nodes, edges]);

  const actions = useMemo<CanvasActions>(
    () => ({
      store,
      lang: store.lang,
      isRemote: !!store.space.remote,
      runningIds,
      upstreamByNode,
      resolveMediaUrl,
      updateNode,
      setComposing,
      deleteNode,
      runNode,
      locateFile,
      revealFile,
      openLightbox: (path, url) => setLightbox({ path, url }),
    }),
    [
      store,
      store.lang,
      runningIds,
      upstreamByNode,
      resolveMediaUrl,
      updateNode,
      setComposing,
      deleteNode,
      runNode,
      locateFile,
      revealFile,
    ],
  );
  const { t } = store;

  return (
    <CanvasCtx.Provider value={actions}>
      <section className="canvas-pane" aria-label={t.projectInfiniteCanvas}>
        <div className="canvas-bar">
          <div className="canvas-bar-group">
            <button title={t.addPromptNode} onClick={() => addNode("prompt")}>
              <Type />
              {t.canvasNodeTitles.prompt}
            </button>
            <button title={t.addImageNode} onClick={() => addNode("image")}>
              <ImageIcon />
              {t.canvasNodeTitles.image}
            </button>
            <button title={t.addVideoNode} onClick={() => addNode("video")}>
              <Film />
              {t.canvasNodeTitles.video}
            </button>
            <button title={t.addGeneratorNode} onClick={() => addNode("generator")}>
              <Sparkles />
              {t.canvasNodeTitles.generator}
            </button>
          </div>
          <span className="canvas-bar-sep" />
          <button title={t.autoLayoutTitle} onClick={runLayout} disabled={!nodes.length}>
            <LayoutGrid />
            {t.layout}
          </button>
          <button
            title={t.locateCanvasFileTitle(canvasPath)}
            onClick={() => locateFile(canvasPath)}
          >
            <LocateFixed />
            {t.locateFile}
          </button>
          <button title={t.reloadCanvasTitle} onClick={() => void loadFromDisk(true)}>
            <RefreshCw />
          </button>
          <span className="canvas-bar-spacer" />
          <span className="canvas-meta" title={canvasPath}>
            {basename(projectRoot)}/.lightty/canvas.json
          </span>
          <button
            title={t.openMediaSettingsTitle}
            onClick={() => store.openSettings("media")}
          >
            <Settings />
            {t.openMediaSettings}
          </button>
          <button
            title={t.mcpSetupTooltip}
            onClick={() => setShowMcpHelp((v) => !v)}
          >
            <Plug />
            MCP
          </button>
        </div>

        {error && <div className="notice">{error}</div>}

        {showMcpHelp && (
          <div className="cv-popover">
            <div className="cv-popover-head">
              <strong>{t.mcpConnectTitle}</strong>
              <button className="cv-icon-btn" onClick={() => setShowMcpHelp(false)}>
                <X />
              </button>
            </div>
            <p>
              {t.mcpDescBefore}
              <code>~/.local/bin/lightty-canvas-mcp</code>
              {t.mcpDescAfter}
            </p>
            <pre>{mcpSnippet}</pre>
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 6 }}>
              <button
                className="cv-run-btn"
                style={{ width: "auto", padding: "0 12px" }}
                onClick={() => {
                  void navigator.clipboard.writeText(mcpSnippet).catch(() => {});
                  setCopiedMcp(true);
                  setTimeout(() => setCopiedMcp(false), 1500);
                }}
              >
                {copiedMcp ? <Check /> : <Copy />}
                {copiedMcp ? t.configCopied : t.copyMcpConfig}
              </button>
            </div>
          </div>
        )}

        <div ref={stageRef} className="canvas-stage" onDragOver={onDragOver} onDrop={onDrop}>
          <ReactFlow
            nodes={nodes}
            edges={edges}
            nodeTypes={NODE_TYPES_MAP}
            onNodesChange={onNodesChange}
            onEdgesChange={onEdgesChange}
            onConnect={onConnect}
            onSelectionChange={onSelectionChange}
            className={store.dark ? "dark" : "light"}
            fitView
            deleteKeyCode={["Delete", "Backspace"]}
            proOptions={{ hideAttribution: true }}
          >
            <Background gap={20} size={1} />
            <Controls showInteractive={false} />
            <MiniMap pannable zoomable />
          </ReactFlow>

          {!loading && nodes.length === 0 && (
            <div className="cv-empty-hint">
              <div className="cv-empty-card">
                <strong>{t.canvasEmptyTitle}</strong>
                <p>
                  {t.canvasEmptyBefore}
                  <code>lightty-canvas</code>
                  {t.canvasEmptyAfter}
                </p>
                <div className="cv-empty-actions">
                  <button onClick={() => addNode("prompt")}>
                    <Type />
                    {t.newPrompt}
                  </button>
                  <button onClick={() => addNode("generator")}>
                    <Sparkles />
                    {t.newGenerator}
                  </button>
                  <button onClick={() => setShowMcpHelp(true)}>
                    <Plug />
                    {t.mcpSetup}
                  </button>
                </div>
              </div>
            </div>
          )}
        </div>

        {lightbox && (
          <div className="cv-lightbox" onClick={() => setLightbox(null)}>
            <img src={lightbox.url} alt={basename(lightbox.path)} onClick={(e) => e.stopPropagation()} />
            <div className="cv-lightbox-bar" onClick={(e) => e.stopPropagation()}>
              <span className="canvas-meta" style={{ maxWidth: 360 }} title={lightbox.path}>
                {lightbox.path}
              </span>
              <button
                onClick={() => {
                  locateFile(lightbox.path);
                  setLightbox(null);
                }}
              >
                <LocateFixed />
                {t.locateInTree}
              </button>
              {!store.space.remote && (
                <button onClick={() => revealFile(lightbox.path)}>
                  <FolderOpen />
                  {t.showInExplorer}
                </button>
              )}
              <button onClick={() => setLightbox(null)}>
                <X />
                {t.close}
              </button>
            </div>
          </div>
        )}
      </section>
    </CanvasCtx.Provider>
  );
}

export default function CanvasWorkspace({ store, tab }: { store: WorkspaceStore; tab: Tab }) {
  return (
    <ReactFlowProvider>
      <CanvasInner store={store} tab={tab} />
    </ReactFlowProvider>
  );
}
