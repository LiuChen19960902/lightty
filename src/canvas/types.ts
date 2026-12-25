export type CanvasNodeType = "prompt" | "image" | "video" | "generator";
export type CanvasNodeStatus = "idle" | "running" | "done" | "error";

export interface CanvasNodeData {
  // prompt
  text?: string;
  // image / video
  path?: string;
  caption?: string;
  // generator (image & video)
  media_kind?: "image" | "video";
  provider?: string;
  model?: string;
  size?: string;
  quality?: string | null;
  n?: number;
  input_fidelity?: "low" | "high" | string;
  mode?: "t2v" | "i2v" | "first_last" | "multi_ref" | string;
  duration?: number;
  resolution?: string;
  ratio?: string;
  generate_audio?: boolean;
  prompt?: string;
  [key: string]: unknown;
}

export interface CanvasNodeDoc {
  id: string;
  type: CanvasNodeType;
  title: string;
  position: { x: number; y: number };
  size?: { width: number; height: number };
  data: CanvasNodeData;
  status: CanvasNodeStatus;
  error?: string | null;
  updated_at?: string;
  last_run_at?: string;
  output_paths?: string[];
}

export interface CanvasEdgeDoc {
  id: string;
  source: string;
  source_handle?: string | null;
  target: string;
  target_handle?: string | null;
}

export interface CanvasDocument {
  version: number;
  revision: number;
  updated_at: string;
  viewport: { x: number; y: number; zoom: number };
  ui: { selected_node_ids: string[] };
  nodes: CanvasNodeDoc[];
  edges: CanvasEdgeDoc[];
}

export const DEFAULT_NODE_TITLES: Record<CanvasNodeType, string> = {
  prompt: "Prompt",
  image: "Image",
  video: "Video",
  generator: "Generator",
};

const DEFAULT_NODE_HEIGHTS: Record<CanvasNodeType, number> = {
  prompt: 190,
  image: 280,
  video: 270,
  generator: 250,
};

export function nowIso(): string {
  return new Date().toISOString().replace(/\.\d{3}Z$/, "Z");
}

export function newNodeId(prefix: CanvasNodeType): string {
  const rand = Math.random().toString(16).slice(2, 10);
  return `${prefix}-${rand}`;
}

export function emptyCanvasDocument(): CanvasDocument {
  return {
    version: 1,
    revision: 0,
    updated_at: nowIso(),
    viewport: { x: 0, y: 0, zoom: 1 },
    ui: { selected_node_ids: [] },
    nodes: [],
    edges: [],
  };
}

export function normalizeCanvasDocument(raw: unknown): CanvasDocument {
  if (!raw || typeof raw !== "object") return emptyCanvasDocument();
  const obj = raw as Record<string, unknown>;
  const doc = emptyCanvasDocument();
  doc.version = typeof obj.version === "number" ? obj.version : 1;
  doc.revision = typeof obj.revision === "number" ? obj.revision : 0;
  doc.updated_at = typeof obj.updated_at === "string" ? obj.updated_at : nowIso();

  if (obj.viewport && typeof obj.viewport === "object") {
    const vp = obj.viewport as Record<string, unknown>;
    doc.viewport = {
      x: typeof vp.x === "number" ? vp.x : 0,
      y: typeof vp.y === "number" ? vp.y : 0,
      zoom: typeof vp.zoom === "number" ? vp.zoom : 1,
    };
  }

  if (obj.ui && typeof obj.ui === "object") {
    const ui = obj.ui as Record<string, unknown>;
    if (Array.isArray(ui.selected_node_ids)) {
      doc.ui = {
        selected_node_ids: ui.selected_node_ids.filter((x): x is string => typeof x === "string"),
      };
    }
  }

  const seen = new Set<string>();
  const validTypes = new Set<CanvasNodeType>(["prompt", "image", "video", "generator"]);
  const validStatus = new Set<CanvasNodeStatus>(["idle", "running", "done", "error"]);
  if (Array.isArray(obj.nodes)) {
    for (const item of obj.nodes) {
      if (!item || typeof item !== "object") continue;
      const n = item as Record<string, unknown>;
      const id = typeof n.id === "string" ? n.id.trim() : "";
      const type = typeof n.type === "string" ? (n.type as CanvasNodeType) : undefined;
      if (!id || seen.has(id) || !type || !validTypes.has(type)) continue;
      seen.add(id);
      const pos = (n.position && typeof n.position === "object" ? n.position : {}) as Record<string, unknown>;
      const status =
        typeof n.status === "string" && validStatus.has(n.status as CanvasNodeStatus)
          ? (n.status as CanvasNodeStatus)
          : "idle";
      doc.nodes.push({
        id,
        type,
        title: typeof n.title === "string" && n.title ? n.title : DEFAULT_NODE_TITLES[type],
        position: {
          x: typeof pos.x === "number" ? pos.x : 80,
          y: typeof pos.y === "number" ? pos.y : 80,
        },
        data: n.data && typeof n.data === "object" ? { ...(n.data as CanvasNodeData) } : {},
        status,
        error: typeof n.error === "string" ? n.error : null,
        updated_at: typeof n.updated_at === "string" ? n.updated_at : doc.updated_at,
        last_run_at: typeof n.last_run_at === "string" ? n.last_run_at : undefined,
        output_paths: Array.isArray(n.output_paths)
          ? n.output_paths.filter((p): p is string => typeof p === "string")
          : undefined,
      });
    }
  }

  const seenEdges = new Set<string>();
  if (Array.isArray(obj.edges)) {
    for (const item of obj.edges) {
      if (!item || typeof item !== "object") continue;
      const e = item as Record<string, unknown>;
      const source = typeof e.source === "string" ? e.source.trim() : "";
      const target = typeof e.target === "string" ? e.target.trim() : "";
      if (!source || !target || !seen.has(source) || !seen.has(target)) continue;
      const id = typeof e.id === "string" && e.id ? e.id : `e-${source}-${target}`;
      if (seenEdges.has(id)) continue;
      seenEdges.add(id);
      doc.edges.push({
        id,
        source,
        source_handle: typeof e.source_handle === "string" ? e.source_handle : null,
        target,
        target_handle: typeof e.target_handle === "string" ? e.target_handle : null,
      });
    }
  }

  return doc;
}

export function defaultNodeData(type: CanvasNodeType): CanvasNodeData {
  switch (type) {
    case "prompt":
      return { text: "" };
    case "image":
      return { path: "", caption: "" };
    case "video":
      return { path: "", caption: "" };
    case "generator":
      return {
        media_kind: "image",
        provider: "",
        model: "gpt-image-2",
        size: "1024x1024",
        quality: null,
        n: 1,
        prompt: "",
      };
  }
}

export function autoPositionNode(nodes: CanvasNodeDoc[], type: CanvasNodeType): { x: number; y: number } {
  const col = type === "prompt" ? 0 : type === "generator" ? 1 : 2;
  const x = 80 + col * 380;
  const sameCol = nodes.filter((n) => Math.abs(n.position.x - x) < 180);
  if (!sameCol.length) return { x, y: 80 };
  const maxY = Math.max(
    ...sameCol.map((n) => n.position.y + (n.size?.height ?? DEFAULT_NODE_HEIGHTS[n.type] ?? 220)),
  );
  return { x, y: maxY + 56 };
}

export function layoutCanvasGraph(doc: CanvasDocument): CanvasDocument {
  if (!doc.nodes.length) return doc;
  const nodeMap = new Map(doc.nodes.map((n) => [n.id, n]));
  const children = new Map<string, string[]>();
  const indegree = new Map<string, number>();
  for (const n of doc.nodes) {
    children.set(n.id, []);
    indegree.set(n.id, 0);
  }
  for (const e of doc.edges) {
    if (nodeMap.has(e.source) && nodeMap.has(e.target) && e.source !== e.target) {
      children.get(e.source)!.push(e.target);
      indegree.set(e.target, (indegree.get(e.target) ?? 0) + 1);
    }
  }
  const depth = new Map<string, number>();
  const queue: string[] = [];
  for (const [id, deg] of indegree) {
    if (deg === 0) {
      queue.push(id);
      depth.set(id, 0);
    }
  }
  let visited = 0;
  while (queue.length) {
    const cur = queue.shift()!;
    visited++;
    const curDepth = depth.get(cur) ?? 0;
    for (const nxt of children.get(cur) ?? []) {
      depth.set(nxt, Math.max(depth.get(nxt) ?? 0, curDepth + 1));
      const rem = (indegree.get(nxt) ?? 1) - 1;
      indegree.set(nxt, rem);
      if (rem === 0) queue.push(nxt);
    }
  }
  if (visited < doc.nodes.length) {
    const fallback = (Math.max(0, ...depth.values()) || 0) + 1;
    for (const n of doc.nodes) {
      if (!depth.has(n.id)) depth.set(n.id, fallback);
    }
  }
  const cols = new Map<number, CanvasNodeDoc[]>();
  for (const n of doc.nodes) {
    const c = depth.get(n.id) ?? 0;
    if (!cols.has(c)) cols.set(c, []);
    cols.get(c)!.push(n);
  }
  const positions = new Map<string, { x: number; y: number }>();
  for (const c of [...cols.keys()].sort((a, b) => a - b)) {
    let y = 80;
    for (const n of cols.get(c)!) {
      positions.set(n.id, { x: 80 + c * 380, y });
      y += (n.size?.height ?? DEFAULT_NODE_HEIGHTS[n.type] ?? 220) + 64;
    }
  }
  return {
    ...doc,
    nodes: doc.nodes.map((n) => ({ ...n, position: positions.get(n.id) ?? n.position })),
  };
}

export function isImagePath(path: string): boolean {
  return /\.(png|jpe?g|webp|gif|bmp|avif|svg)$/i.test(path);
}

export function isVideoPath(path: string): boolean {
  return /\.(mp4|webm|mov|m4v|mkv|ogv)$/i.test(path);
}

function stableJson(value: unknown): string {
  if (value === null || typeof value !== "object") return JSON.stringify(value);
  if (Array.isArray(value)) return "[" + value.map(stableJson).join(",") + "]";
  const keys = Object.keys(value as Record<string, unknown>).sort();
  return (
    "{" +
    keys
      .map((k) => JSON.stringify(k) + ":" + stableJson((value as Record<string, unknown>)[k]))
      .join(",") +
    "}"
  );
}

function sameNode(a: CanvasNodeDoc | undefined, b: CanvasNodeDoc | undefined): boolean {
  if (!a || !b) return a === b;
  return stableJson(a) === stableJson(b);
}

function mergeNode(base: CanvasNodeDoc | undefined, local: CanvasNodeDoc, remote: CanvasNodeDoc): CanvasNodeDoc {
  if (!base) {
    // Both sides created a node with the same ID: keep remote status and outputs, merge data keys, and prefer local position
    return {
      ...remote,
      title: local.title || remote.title,
      position: local.position,
      data: { ...local.data, ...remote.data },
      updated_at: nowIso(),
    };
  }

  const pick = <T,>(b: T, l: T, r: T, prefer: "local" | "remote"): T => {
    const lChanged = stableJson(l) !== stableJson(b);
    const rChanged = stableJson(r) !== stableJson(b);
    if (lChanged && !rChanged) return l;
    if (rChanged && !lChanged) return r;
    if (!lChanged && !rChanged) return r;
    return prefer === "local" ? l : r;
  };

  // Three-way merge data per key so prompt/parameter edits and MCP path updates never overwrite each other
  const dataKeys = new Set([
    ...Object.keys(base.data ?? {}),
    ...Object.keys(local.data ?? {}),
    ...Object.keys(remote.data ?? {}),
  ]);
  const mergedData: CanvasNodeData = {};
  for (const k of dataKeys) {
    const bv = base.data?.[k];
    const lv = local.data?.[k];
    const rv = remote.data?.[k];
    const val = pick(bv, lv, rv, k === "path" ? "remote" : "local");
    if (val !== undefined) mergedData[k] = val;
  }

  return {
    id: remote.id,
    type: pick(base.type, local.type, remote.type, "remote"),
    title: pick(base.title, local.title, remote.title, "local"),
    position: pick(base.position, local.position, remote.position, "local"),
    size: pick(base.size, local.size, remote.size, "local"),
    data: mergedData,
    status: pick(base.status, local.status, remote.status, "remote"),
    error: pick(base.error ?? null, local.error ?? null, remote.error ?? null, "remote"),
    last_run_at: pick(base.last_run_at, local.last_run_at, remote.last_run_at, "remote"),
    output_paths: pick(base.output_paths, local.output_paths, remote.output_paths, "remote"),
    updated_at: nowIso(),
  };
}

/**
 * Three-way merge for canvas documents (base = last disk-synced snapshot, local = in-memory UI edits,
 * remote = latest document on disk) so concurrent UI dragging and external MCP edits never clobber each other.
 */
export function mergeCanvasDocuments(
  base: CanvasDocument,
  local: CanvasDocument,
  remote: CanvasDocument,
): CanvasDocument {
  const baseNodes = new Map(base.nodes.map((n) => [n.id, n]));
  const localNodes = new Map(local.nodes.map((n) => [n.id, n]));
  const remoteNodes = new Map(remote.nodes.map((n) => [n.id, n]));

  const orderedIds: string[] = [];
  const pushUnique = (id: string) => {
    if (!orderedIds.includes(id)) orderedIds.push(id);
  };
  for (const n of remote.nodes) pushUnique(n.id);
  for (const n of local.nodes) pushUnique(n.id);

  const mergedNodes: CanvasNodeDoc[] = [];
  for (const id of orderedIds) {
    const b = baseNodes.get(id);
    const l = localNodes.get(id);
    const r = remoteNodes.get(id);
    if (l && r) {
      mergedNodes.push(mergeNode(b, l, r));
    } else if (l && !r) {
      // Local-only: keep if newly created locally; drop if present in base and unchanged locally (deleted remotely)
      if (!b || !sameNode(b, l)) mergedNodes.push(l);
    } else if (!l && r) {
      // Remote-only: keep if newly created by MCP or modified remotely; drop if unchanged from base (deleted locally)
      if (!b || !sameNode(b, r)) mergedNodes.push(r);
    }
  }

  const survivingIds = new Set(mergedNodes.map((n) => n.id));
  const baseEdges = new Map(base.edges.map((e) => [e.id, e]));
  const localEdges = new Map(local.edges.map((e) => [e.id, e]));
  const remoteEdges = new Map(remote.edges.map((e) => [e.id, e]));

  const orderedEdgeIds: string[] = [];
  const pushEdgeUnique = (id: string) => {
    if (!orderedEdgeIds.includes(id)) orderedEdgeIds.push(id);
  };
  for (const e of remote.edges) pushEdgeUnique(e.id);
  for (const e of local.edges) pushEdgeUnique(e.id);

  const mergedEdges: CanvasEdgeDoc[] = [];
  for (const id of orderedEdgeIds) {
    const b = baseEdges.get(id);
    const l = localEdges.get(id);
    const r = remoteEdges.get(id);
    let chosen: CanvasEdgeDoc | undefined;
    if (l && r) {
      chosen = r;
    } else if (l && !r) {
      if (!b) chosen = l;
    } else if (!l && r) {
      if (!b) chosen = r;
    }
    if (chosen && survivingIds.has(chosen.source) && survivingIds.has(chosen.target)) {
      mergedEdges.push(chosen);
    }
  }

  return {
    version: Math.max(local.version || 1, remote.version || 1),
    revision: Math.max(local.revision || 0, remote.revision || 0) + 1,
    updated_at: nowIso(),
    viewport: local.viewport ?? remote.viewport,
    ui: {
      selected_node_ids: (local.ui?.selected_node_ids ?? []).filter((id) => survivingIds.has(id)),
    },
    nodes: mergedNodes,
    edges: mergedEdges,
  };
}
