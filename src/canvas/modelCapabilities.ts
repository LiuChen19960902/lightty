import type { Lang } from "../i18n.ts";
import type { CanvasNodeData, CanvasNodeType } from "./types.ts";

export type MediaKind = "image" | "video";
export type VideoMode = "t2v" | "i2v" | "first_last" | "multi_ref";

export interface ModelPreset {
  id: string;
  label: string;
  mediaKind: MediaKind;
}

export interface ModelCapabilities {
  mediaKind: MediaKind;
  model: string;
  supportsImageInput: boolean;
  supportsVideoInput: boolean;
  maxRefImages: number;
  // Video controls
  modes: VideoMode[];
  defaultMode: VideoMode;
  durations: number[];
  defaultDuration: number;
  resolutions: string[];
  defaultResolution: string;
  ratios: string[];
  defaultRatio: string;
  supportsAudio: boolean;
  // Image controls
  sizes: string[];
  defaultSize: string;
  qualities: string[];
  counts: number[];
  supportsInputFidelity: boolean;
}

export interface NodeLike {
  id: string;
  type: CanvasNodeType | string;
  data?: CanvasNodeData;
}

export interface EdgeValidationResult {
  ok: boolean;
  reason?: string;
  nextMode?: VideoMode;
}

export const DEFAULT_IMAGE_MODEL = "gpt-image-2";
export const DEFAULT_VIDEO_MODEL = "doubao-seedance-2-0-mini-260615";

export const IMAGE_MODEL_PRESETS: readonly ModelPreset[] = [
  { id: "gpt-image-2", label: "gpt-image-2", mediaKind: "image" },
  { id: "gpt-image-2.5-flare", label: "gpt-image-2.5-flare", mediaKind: "image" },
  { id: "gpt-image-2.5-sunburst", label: "gpt-image-2.5-sunburst", mediaKind: "image" },
];

export const VIDEO_MODEL_PRESETS: readonly ModelPreset[] = [
  {
    id: "doubao-seedance-2-0-mini-260615",
    label: "Seedance 2.0 Mini (480p/720p · ≤12s)",
    mediaKind: "video",
  },
  {
    id: "doubao-seedance-2-0-fast-260128",
    label: "Seedance 2.0 Fast (480p-1080p · ≤15s)",
    mediaKind: "video",
  },
  {
    id: "doubao-seedance-2-0-260128",
    label: "Seedance 2.0 (480p-1080p · ≤15s)",
    mediaKind: "video",
  },
  {
    id: "doubao-seedance-2-5-flash-261115",
    label: "Seedance 2.5 Flash (多图参考 · ≤15s)",
    mediaKind: "video",
  },
  {
    id: "doubao-seedance-2-5-260628",
    label: "Seedance 2.5 (多图参考 · ≤15s)",
    mediaKind: "video",
  },
  {
    id: "doubao-seedance-2-6-flash-261215",
    label: "Seedance 2.6 Flash (多图参考 · ≤15s)",
    mediaKind: "video",
  },
  {
    id: "doubao-seedance-2-6-261215",
    label: "Seedance 2.6 (多图参考 · ≤15s)",
    mediaKind: "video",
  },
];

const VIDEO_RATIOS = ["16:9", "9:16", "1:1", "4:3", "3:4", "21:9"];
const IMAGE_SIZES = ["1024x1024", "1536x1024", "1024x1536", "auto"];
const IMAGE_QUALITIES = ["auto", "low", "medium", "high"];
const IMAGE_COUNTS = [1, 2, 3, 4];

/**
 * 按模型名称解析该模型支持的输入类型与可调参数，驱动画布节点 UI 与连线前置校验。
 */
export function getModelCapabilities(mediaKind: MediaKind, rawModel?: string): ModelCapabilities {
  const model =
    (rawModel ?? "").trim() || (mediaKind === "video" ? DEFAULT_VIDEO_MODEL : DEFAULT_IMAGE_MODEL);
  const lower = model.toLowerCase();

  if (mediaKind === "image") {
    const textOnly =
      lower.includes("-t2i") || lower.endsWith("_t2i") || lower.includes("text-to-image");
    return {
      mediaKind: "image",
      model,
      supportsImageInput: !textOnly,
      supportsVideoInput: false,
      maxRefImages: textOnly ? 0 : 4,
      modes: [],
      defaultMode: "t2v",
      durations: [],
      defaultDuration: 4,
      resolutions: [],
      defaultResolution: "480p",
      ratios: [],
      defaultRatio: "16:9",
      supportsAudio: false,
      sizes: [...IMAGE_SIZES],
      defaultSize: "1024x1024",
      qualities: [...IMAGE_QUALITIES],
      counts: [...IMAGE_COUNTS],
      supportsInputFidelity: !textOnly,
    };
  }

  // 显式文生视频（t2v）模型不接受参考图输入
  if (lower.includes("-t2v") || lower.endsWith("_t2v") || lower.includes("text-to-video")) {
    return {
      mediaKind: "video",
      model,
      supportsImageInput: false,
      supportsVideoInput: false,
      maxRefImages: 0,
      modes: ["t2v"],
      defaultMode: "t2v",
      durations: [4, 5, 8, 10],
      defaultDuration: 4,
      resolutions: ["480p", "720p", "1080p"],
      defaultResolution: "480p",
      ratios: [...VIDEO_RATIOS],
      defaultRatio: "16:9",
      supportsAudio: false,
      sizes: [],
      defaultSize: "1024x1024",
      qualities: [],
      counts: [1],
      supportsInputFidelity: false,
    };
  }

  // Seedance 2.0 Mini：低成本，仅支持 480p / 720p，最多 2 张首尾帧图
  if (lower.includes("seedance-2-0-mini") || lower.includes("seedance-2.0-mini")) {
    return {
      mediaKind: "video",
      model,
      supportsImageInput: true,
      supportsVideoInput: false,
      maxRefImages: 2,
      modes: ["t2v", "i2v", "first_last"],
      defaultMode: "t2v",
      durations: [4, 5, 8, 10, 12],
      defaultDuration: 4,
      resolutions: ["480p", "720p"],
      defaultResolution: "480p",
      ratios: [...VIDEO_RATIOS],
      defaultRatio: "16:9",
      supportsAudio: true,
      sizes: [],
      defaultSize: "1024x1024",
      qualities: [],
      counts: [1],
      supportsInputFidelity: false,
    };
  }

  // Seedance 2.5 / 2.6 系列：支持 480p–1080p、最长 15s、多图参考（最多 6 张）与音画同生
  if (
    lower.includes("seedance-2-5") ||
    lower.includes("seedance-2.5") ||
    lower.includes("seedance-2-6") ||
    lower.includes("seedance-2.6")
  ) {
    return {
      mediaKind: "video",
      model,
      supportsImageInput: true,
      supportsVideoInput: false,
      maxRefImages: 6,
      modes: ["t2v", "i2v", "first_last", "multi_ref"],
      defaultMode: "t2v",
      durations: [4, 5, 8, 10, 12, 15],
      defaultDuration: 4,
      resolutions: ["480p", "720p", "1080p"],
      defaultResolution: "720p",
      ratios: [...VIDEO_RATIOS],
      defaultRatio: "16:9",
      supportsAudio: true,
      sizes: [],
      defaultSize: "1024x1024",
      qualities: [],
      counts: [1],
      supportsInputFidelity: false,
    };
  }

  // Seedance 2.0 / 2.0 Fast：支持 480p–1080p、最长 15s、首尾帧最多 2 张
  if (lower.includes("seedance-2-0") || lower.includes("seedance-2.0")) {
    return {
      mediaKind: "video",
      model,
      supportsImageInput: true,
      supportsVideoInput: false,
      maxRefImages: 2,
      modes: ["t2v", "i2v", "first_last"],
      defaultMode: "t2v",
      durations: [4, 5, 8, 10, 12, 15],
      defaultDuration: 4,
      resolutions: ["480p", "720p", "1080p"],
      defaultResolution: "720p",
      ratios: [...VIDEO_RATIOS],
      defaultRatio: "16:9",
      supportsAudio: true,
      sizes: [],
      defaultSize: "1024x1024",
      qualities: [],
      counts: [1],
      supportsInputFidelity: false,
    };
  }

  // 其他自定义视频模型默认按通用 Seedance/OpenAI 视频能力暴露
  return {
    mediaKind: "video",
    model,
    supportsImageInput: true,
    supportsVideoInput: false,
    maxRefImages: 2,
    modes: ["t2v", "i2v", "first_last"],
    defaultMode: "t2v",
    durations: [4, 5, 8, 10, 12],
    defaultDuration: 4,
    resolutions: ["480p", "720p", "1080p"],
    defaultResolution: "480p",
    ratios: [...VIDEO_RATIOS],
    defaultRatio: "16:9",
    supportsAudio: true,
    sizes: [],
    defaultSize: "1024x1024",
    qualities: [],
    counts: [1],
    supportsInputFidelity: false,
  };
}

/**
 * 切换媒体类型或模型时，把参数收敛到新模型支持的合法范围内，避免保留无效选项。
 */
export function normalizeGeneratorDataForModel(
  mediaKind: MediaKind,
  rawModel: string,
  prev: CanvasNodeData,
): Partial<CanvasNodeData> {
  const caps = getModelCapabilities(mediaKind, rawModel);
  if (mediaKind === "image") {
    const size =
      typeof prev.size === "string" && caps.sizes.includes(prev.size) ? prev.size : caps.defaultSize;
    const quality =
      typeof prev.quality === "string" && caps.qualities.includes(prev.quality)
        ? prev.quality
        : "auto";
    const n = typeof prev.n === "number" && caps.counts.includes(prev.n) ? prev.n : 1;
    return {
      media_kind: "image",
      model: caps.model,
      size,
      quality: quality === "auto" ? null : quality,
      n,
    };
  }

  const curMode = typeof prev.mode === "string" ? (prev.mode as VideoMode) : caps.defaultMode;
  const mode = caps.modes.includes(curMode) ? curMode : caps.defaultMode;
  const curDur = typeof prev.duration === "number" ? prev.duration : caps.defaultDuration;
  const duration = caps.durations.includes(curDur) ? curDur : caps.defaultDuration;
  const curRes = typeof prev.resolution === "string" ? prev.resolution : caps.defaultResolution;
  const resolution = caps.resolutions.includes(curRes) ? curRes : caps.defaultResolution;
  const curRatio = typeof prev.ratio === "string" ? prev.ratio : caps.defaultRatio;
  const ratio = caps.ratios.includes(curRatio) ? curRatio : caps.defaultRatio;
  const generate_audio = caps.supportsAudio ? prev.generate_audio !== false : false;
  return {
    media_kind: "video",
    model: caps.model,
    mode,
    duration,
    resolution,
    ratio,
    generate_audio,
  };
}

function targetCapabilities(targetNode: NodeLike): ModelCapabilities {
  const mediaKind: MediaKind = targetNode.data?.media_kind === "video" ? "video" : "image";
  const model = typeof targetNode.data?.model === "string" ? targetNode.data.model : "";
  return getModelCapabilities(mediaKind, model);
}

/**
 * 手动连线校验：若目标生成节点对应的模型不接受该上游媒体类型，或参考图超出上限，拒绝连线并返回明确提示。
 */
export function validateGeneratorEdge(
  sourceNode: NodeLike | undefined,
  targetNode: NodeLike | undefined,
  existingImageCount: number,
  lang: Lang = "en",
): EdgeValidationResult {
  if (!sourceNode || !targetNode || targetNode.type !== "generator") {
    return { ok: true };
  }
  const caps = targetCapabilities(targetNode);

  if (sourceNode.type === "image") {
    if (!caps.supportsImageInput || caps.maxRefImages <= 0) {
      return {
        ok: false,
        reason:
          lang === "zh"
            ? `模型 "${caps.model}" 不接受输入图片，请先切换为支持图生视频/参考图的模型。`
            : `Model "${caps.model}" does not accept image inputs. Switch to a model that supports image inputs first.`,
      };
    }
    if (existingImageCount >= caps.maxRefImages) {
      return {
        ok: false,
        reason:
          lang === "zh"
            ? `模型 "${caps.model}" 最多支持 ${caps.maxRefImages} 张参考图片（当前已连入 ${existingImageCount} 张）。`
            : `Model "${caps.model}" supports at most ${caps.maxRefImages} reference image(s) (${existingImageCount} already connected).`,
      };
    }
    if (caps.mediaKind === "video") {
      const curMode =
        typeof targetNode.data?.mode === "string"
          ? (targetNode.data.mode as VideoMode)
          : caps.defaultMode;
      const nextCount = existingImageCount + 1;
      if (curMode === "t2v") {
        const nextMode: VideoMode =
          nextCount >= 3 && caps.modes.includes("multi_ref")
            ? "multi_ref"
            : nextCount === 2 && caps.modes.includes("first_last")
              ? "first_last"
              : "i2v";
        return { ok: true, nextMode };
      }
      if (curMode === "i2v" && nextCount === 2 && caps.modes.includes("first_last")) {
        return { ok: true, nextMode: "first_last" };
      }
      if (
        (curMode === "i2v" || curMode === "first_last") &&
        nextCount > 2 &&
        caps.modes.includes("multi_ref")
      ) {
        return { ok: true, nextMode: "multi_ref" };
      }
    }
    return { ok: true };
  }

  if (sourceNode.type === "video") {
    if (!caps.supportsVideoInput) {
      return {
        ok: false,
        reason:
          lang === "zh"
            ? `模型 "${caps.model}" 不接受输入视频。`
            : `Model "${caps.model}" does not accept video inputs.`,
      };
    }
  }

  return { ok: true };
}

/**
 * 节点当前态校验（例如已有图片连线后再把模型切成了纯文生模型）：返回空字符串表示可运行，否则返回错误原因。
 */
export function validateGeneratorState(
  targetNode: NodeLike,
  connectedImageCount: number,
  connectedVideoCount: number,
  lang: Lang = "en",
): string {
  if (targetNode.type !== "generator") return "";
  const caps = targetCapabilities(targetNode);

  if (connectedVideoCount > 0 && !caps.supportsVideoInput) {
    return lang === "zh"
      ? `模型 "${caps.model}" 不接受输入视频，请断开上游视频节点连线。`
      : `Model "${caps.model}" does not accept video inputs. Disconnect upstream video nodes.`;
  }
  if (connectedImageCount > 0 && (!caps.supportsImageInput || caps.maxRefImages <= 0)) {
    return lang === "zh"
      ? `模型 "${caps.model}" 不接受输入图片，请断开上游图片连线或切换支持图片输入的模型。`
      : `Model "${caps.model}" does not accept image inputs. Disconnect upstream image nodes or switch models.`;
  }
  if (connectedImageCount > caps.maxRefImages) {
    return lang === "zh"
      ? `模型 "${caps.model}" 最多支持 ${caps.maxRefImages} 张参考图片，当前连入了 ${connectedImageCount} 张。`
      : `Model "${caps.model}" supports at most ${caps.maxRefImages} reference image(s), but ${connectedImageCount} are connected.`;
  }
  return "";
}
