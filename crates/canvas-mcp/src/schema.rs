//! Canvas document schema v1, validation, default coordinate placement, topological auto-layout, and upstream input resolution.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CANVAS_VERSION: u32 = 1;
pub const NODE_TYPES: &[&str] = &["prompt", "image", "video", "generator"];
pub const NODE_STATUSES: &[&str] = &["idle", "running", "done", "error"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Viewport {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UiState {
    #[serde(default)]
    pub selected_node_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanvasNode {
    pub id: String,
    #[serde(rename = "type")]
    pub node_type: String,
    pub title: String,
    pub position: Position,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    #[serde(default)]
    pub data: Map<String, Value>,
    #[serde(default = "default_idle")]
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_paths: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanvasEdge {
    pub id: String,
    pub source: String,
    #[serde(default)]
    pub source_handle: Option<String>,
    pub target: String,
    #[serde(default)]
    pub target_handle: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanvasDocument {
    pub version: u32,
    pub revision: u64,
    pub updated_at: String,
    pub viewport: Viewport,
    pub ui: UiState,
    pub nodes: Vec<CanvasNode>,
    pub edges: Vec<CanvasEdge>,
}

#[derive(Debug, Clone)]
pub struct UpstreamInputs {
    pub prompt: String,
    pub image_paths: Vec<String>,
    pub video_paths: Vec<String>,
}

fn default_idle() -> String {
    "idle".into()
}

pub fn default_title(node_type: &str) -> &'static str {
    match node_type {
        "prompt" => "Prompt",
        "image" => "Image",
        "video" => "Video",
        "generator" => "Generator",
        _ => "Node",
    }
}

pub fn default_height(node_type: &str) -> f64 {
    match node_type {
        "prompt" => 180.0,
        "image" => 270.0,
        "video" => 260.0,
        "generator" => 220.0,
        _ => 220.0,
    }
}

pub fn default_data_for_type(node_type: &str) -> Result<Map<String, Value>, String> {
    let val = match node_type {
        "prompt" => json!({ "text": "" }),
        "image" | "video" => json!({ "path": "", "caption": "" }),
        "generator" => json!({
            "media_kind": "image",
            "provider": "",
            "model": "gpt-image-2",
            "size": "1024x1024",
            "quality": null,
            "n": 1,
            "prompt": ""
        }),
        _ => return Err(format!("unsupported node type: {node_type}")),
    };
    Ok(val.as_object().cloned().unwrap_or_default())
}

/// Generate a UTC ISO-8601 timestamp with zero external time dependencies.
pub fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    format_unix_iso(secs)
}

fn format_unix_iso(unix_secs: i64) -> String {
    // Civil date from days since 1970-01-01 (Howard Hinnant algorithm)
    let days = unix_secs.div_euclid(86_400);
    let rem = unix_secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

pub fn new_id(prefix: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id() as u64;
    let mixed = nanos ^ (pid.wrapping_mul(0x9E37_79B9_7F4A_7C15)) ^ seq.rotate_left(17);
    format!("{prefix}-{:08x}", (mixed ^ (mixed >> 32)) as u32)
}

pub fn empty_document() -> CanvasDocument {
    CanvasDocument {
        version: CANVAS_VERSION,
        revision: 0,
        updated_at: now_iso(),
        viewport: Viewport {
            x: 0.0,
            y: 0.0,
            zoom: 1.0,
        },
        ui: UiState::default(),
        nodes: Vec::new(),
        edges: Vec::new(),
    }
}

pub fn normalize_document(raw: Value) -> CanvasDocument {
    let Some(obj) = raw.as_object() else {
        return empty_document();
    };
    let mut doc = empty_document();
    if let Some(v) = obj.get("version").and_then(Value::as_u64)
        && v > 0
    {
        doc.version = v as u32;
    }
    if let Some(r) = obj.get("revision").and_then(Value::as_u64) {
        doc.revision = r;
    }
    if let Some(ts) = obj.get("updated_at").and_then(Value::as_str)
        && !ts.is_empty()
    {
        doc.updated_at = ts.to_owned();
    }
    if let Some(vp) = obj.get("viewport").and_then(Value::as_object) {
        doc.viewport = Viewport {
            x: vp.get("x").and_then(Value::as_f64).unwrap_or(0.0),
            y: vp.get("y").and_then(Value::as_f64).unwrap_or(0.0),
            zoom: vp.get("zoom").and_then(Value::as_f64).unwrap_or(1.0),
        };
    }
    if let Some(ui) = obj.get("ui").and_then(Value::as_object)
        && let Some(sel) = ui.get("selected_node_ids").and_then(Value::as_array)
    {
        doc.ui.selected_node_ids = sel
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }

    let mut seen_ids = HashSet::new();
    if let Some(nodes) = obj.get("nodes").and_then(Value::as_array) {
        for item in nodes {
            let Some(n) = item.as_object() else {
                continue;
            };
            let id = n
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let ntype = n
                .get("type")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if id.is_empty() || seen_ids.contains(id) || !NODE_TYPES.contains(&ntype) {
                continue;
            }
            seen_ids.insert(id.to_owned());
            let pos_obj = n.get("position").and_then(Value::as_object);
            let pos = Position {
                x: pos_obj
                    .and_then(|p| p.get("x"))
                    .and_then(Value::as_f64)
                    .unwrap_or(80.0),
                y: pos_obj
                    .and_then(|p| p.get("y"))
                    .and_then(Value::as_f64)
                    .unwrap_or(80.0),
            };
            let size = n.get("size").and_then(Value::as_object).map(|s| Size {
                width: s.get("width").and_then(Value::as_f64).unwrap_or(290.0),
                height: s
                    .get("height")
                    .and_then(Value::as_f64)
                    .unwrap_or_else(|| default_height(ntype)),
            });
            let data = n
                .get("data")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let raw_status = n.get("status").and_then(Value::as_str).unwrap_or("idle");
            let status = if NODE_STATUSES.contains(&raw_status) {
                raw_status.to_owned()
            } else {
                "idle".to_owned()
            };
            let title = n
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| default_title(ntype))
                .to_owned();
            let error = n.get("error").and_then(Value::as_str).map(str::to_owned);
            let updated_at = n
                .get("updated_at")
                .and_then(Value::as_str)
                .unwrap_or(&doc.updated_at)
                .to_owned();
            let last_run_at = n
                .get("last_run_at")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let output_paths = n.get("output_paths").and_then(Value::as_array).map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            });
            doc.nodes.push(CanvasNode {
                id: id.to_owned(),
                node_type: ntype.to_owned(),
                title,
                position: pos,
                size,
                data,
                status,
                error,
                updated_at,
                last_run_at,
                output_paths,
            });
        }
    }

    let mut seen_edges = HashSet::new();
    if let Some(edges) = obj.get("edges").and_then(Value::as_array) {
        for item in edges {
            let Some(e) = item.as_object() else {
                continue;
            };
            let src = e
                .get("source")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let tgt = e
                .get("target")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if src.is_empty()
                || tgt.is_empty()
                || !seen_ids.contains(src)
                || !seen_ids.contains(tgt)
            {
                continue;
            }
            let id = e
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("e-{src}-{tgt}"));
            if !seen_edges.insert(id.clone()) {
                continue;
            }
            doc.edges.push(CanvasEdge {
                id,
                source: src.to_owned(),
                source_handle: e
                    .get("source_handle")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                target: tgt.to_owned(),
                target_handle: e
                    .get("target_handle")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            });
        }
    }

    doc
}

pub fn auto_position(doc: &CanvasDocument, node_type: &str) -> Position {
    if doc.nodes.is_empty() {
        return Position { x: 80.0, y: 80.0 };
    }
    let col = match node_type {
        "prompt" => 0.0,
        "generator" => 1.0,
        "image" | "video" => 2.0,
        _ => 1.0,
    };
    let col_x = 80.0 + col * 380.0;
    let mut max_y: Option<f64> = None;
    for n in &doc.nodes {
        if (n.position.x - col_x).abs() < 180.0 {
            let h = n
                .size
                .as_ref()
                .map(|s| s.height)
                .unwrap_or_else(|| default_height(&n.node_type));
            let bottom = n.position.y + h;
            max_y = Some(max_y.map_or(bottom, |cur| cur.max(bottom)));
        }
    }
    match max_y {
        Some(y) => Position {
            x: col_x,
            y: y + 56.0,
        },
        None => Position { x: col_x, y: 80.0 },
    }
}

pub fn layout_graph(doc: &mut CanvasDocument) {
    if doc.nodes.is_empty() {
        return;
    }
    let col_gap = 380.0;
    let row_gap = 64.0;

    let ids: HashSet<&str> = doc.nodes.iter().map(|n| n.id.as_str()).collect();
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut indegree: HashMap<&str, usize> =
        doc.nodes.iter().map(|n| (n.id.as_str(), 0)).collect();

    for e in &doc.edges {
        let src = e.source.as_str();
        let tgt = e.target.as_str();
        if ids.contains(src) && ids.contains(tgt) && src != tgt {
            children.entry(src).or_default().push(tgt);
            *indegree.entry(tgt).or_insert(0) += 1;
        }
    }

    let mut depth: HashMap<String, usize> = HashMap::new();
    let mut q = VecDeque::new();
    for n in &doc.nodes {
        if indegree.get(n.id.as_str()).copied().unwrap_or(0) == 0 {
            q.push_back(n.id.as_str());
            depth.insert(n.id.clone(), 0);
        }
    }

    let mut visited = 0usize;
    while let Some(cur) = q.pop_front() {
        visited += 1;
        let cur_depth = depth.get(cur).copied().unwrap_or(0);
        if let Some(nexts) = children.get(cur) {
            for &nxt in nexts {
                let d = depth.entry(nxt.to_owned()).or_insert(0);
                *d = (*d).max(cur_depth + 1);
                if let Some(deg) = indegree.get_mut(nxt) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        q.push_back(nxt);
                    }
                }
            }
        }
    }

    if visited < doc.nodes.len() {
        let fallback = depth.values().copied().max().map_or(0, |m| m + 1);
        for n in &doc.nodes {
            depth.entry(n.id.clone()).or_insert(fallback);
        }
    }

    let mut columns: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (idx, n) in doc.nodes.iter().enumerate() {
        let c = depth.get(&n.id).copied().unwrap_or(0);
        columns.entry(c).or_default().push(idx);
    }

    for (col_idx, indices) in columns {
        let mut y: f64 = 80.0;
        for idx in indices {
            let n = &mut doc.nodes[idx];
            n.position = Position {
                x: ((80.0 + col_idx as f64 * col_gap) * 10.0).round() / 10.0,
                y: (y * 10.0).round() / 10.0,
            };
            let h = n
                .size
                .as_ref()
                .map(|s| s.height)
                .unwrap_or_else(|| default_height(&n.node_type));
            y += h + row_gap;
        }
    }
}

pub fn resolve_upstream_inputs(
    doc: &CanvasDocument,
    generator_id: &str,
) -> Result<UpstreamInputs, String> {
    let node_map: HashMap<&str, &CanvasNode> =
        doc.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let Some(gen_node) = node_map.get(generator_id) else {
        return Err(format!("node not found: {generator_id}"));
    };

    let mut incoming: Vec<&CanvasEdge> = doc
        .edges
        .iter()
        .filter(|e| e.target == generator_id)
        .collect();
    incoming.sort_by(|a, b| {
        let ay = node_map
            .get(a.source.as_str())
            .map(|n| n.position.y)
            .unwrap_or(0.0);
        let by = node_map
            .get(b.source.as_str())
            .map(|n| n.position.y)
            .unwrap_or(0.0);
        ay.total_cmp(&by).then_with(|| a.id.cmp(&b.id))
    });

    let mut prompts = Vec::new();
    let mut image_paths = Vec::new();
    let mut video_paths = Vec::new();

    for edge in incoming {
        let Some(src) = node_map.get(edge.source.as_str()) else {
            continue;
        };
        match src.node_type.as_str() {
            "prompt" => {
                if let Some(t) = src.data.get("text").and_then(Value::as_str) {
                    let t = t.trim();
                    if !t.is_empty() {
                        prompts.push(t.to_owned());
                    }
                }
            }
            "image" => {
                if let Some(p) = src.data.get("path").and_then(Value::as_str) {
                    let p = p.trim();
                    if !p.is_empty() {
                        image_paths.push(p.to_owned());
                    }
                }
            }
            "video" => {
                if let Some(p) = src.data.get("path").and_then(Value::as_str) {
                    let p = p.trim();
                    if !p.is_empty() {
                        video_paths.push(p.to_owned());
                    }
                }
            }
            "generator" => {
                if let Some(paths) = &src.output_paths {
                    for out in paths {
                        let out = out.trim();
                        if out.is_empty() {
                            continue;
                        }
                        let lower = out.to_ascii_lowercase();
                        if lower.ends_with(".mp4")
                            || lower.ends_with(".webm")
                            || lower.ends_with(".mov")
                            || lower.ends_with(".mkv")
                        {
                            video_paths.push(out.to_owned());
                        } else {
                            image_paths.push(out.to_owned());
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if let Some(inline) = gen_node.data.get("prompt").and_then(Value::as_str) {
        let inline = inline.trim();
        if !inline.is_empty() {
            prompts.push(inline.to_owned());
        }
    }

    Ok(UpstreamInputs {
        prompt: prompts.join("\n\n").trim().to_owned(),
        image_paths,
        video_paths,
    })
}
