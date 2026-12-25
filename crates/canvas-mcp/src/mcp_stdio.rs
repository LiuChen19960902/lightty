//! Standard MCP JSON-RPC 2.0 (stdio) server for agents running inside herdr.

use crate::providers::{execute_generator_node, list_available_providers};
use crate::schema::{
    CanvasEdge, CanvasNode, NODE_STATUSES, NODE_TYPES, Position, auto_position,
    default_data_for_type, default_title, layout_graph, new_id, now_iso,
};
use crate::store::{canvas_file, load_canvas, mutate_canvas, resolve_project_root};
use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};

const SERVER_INSTRUCTIONS: &str = "Unified MCP server driving Lightty's project infinite canvas. \
The canvas is bound to the current project directory (<project>/.lightty/canvas.json) and supports prompt, image, video, and generator nodes plus edges. \
When project_root is omitted, the Git repository root of the caller's herdr pane (or process working directory) is used. \
Call canvas_get_graph to read the nodes currently selected by the user (ui.selected_node_ids).";

pub fn tools_list() -> Value {
    json!({
        "tools": [
            {
                "name": "canvas_get_graph",
                "description": "Read the full state of the current project's infinite canvas (nodes, edges, execution status, and currently selected node IDs).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_root": { "type": ["string", "null"], "description": "Optional project root directory (Linux absolute path); defaults to the Git repo root of the caller's herdr pane or working directory" }
                    }
                }
            },
            {
                "name": "canvas_upsert_node",
                "description": "Create or update a canvas node (prompt / image / video / generator); automatically assigns non-overlapping column positions when coordinates are omitted.",
                "inputSchema": {
                    "type": "object",
                    "required": ["node_type"],
                    "properties": {
                        "node_type": { "type": "string", "enum": ["prompt", "image", "video", "generator"] },
                        "node_id": { "type": ["string", "null"] },
                        "title": { "type": ["string", "null"] },
                        "data": { "type": ["object", "null"] },
                        "position": {
                            "type": ["object", "null"],
                            "properties": { "x": { "type": "number" }, "y": { "type": "number" } }
                        },
                        "status": { "type": ["string", "null"], "enum": ["idle", "running", "done", "error", null] },
                        "error": { "type": ["string", "null"] },
                        "project_root": { "type": ["string", "null"] }
                    }
                }
            },
            {
                "name": "canvas_delete_node",
                "description": "Delete the specified node and all edges connected to it.",
                "inputSchema": {
                    "type": "object",
                    "required": ["node_id"],
                    "properties": {
                        "node_id": { "type": "string" },
                        "project_root": { "type": ["string", "null"] }
                    }
                }
            },
            {
                "name": "canvas_connect",
                "description": "Connect two nodes on the canvas (infers default handles automatically and deduplicates).",
                "inputSchema": {
                    "type": "object",
                    "required": ["source_id", "target_id"],
                    "properties": {
                        "source_id": { "type": "string" },
                        "target_id": { "type": "string" },
                        "source_handle": { "type": ["string", "null"] },
                        "target_handle": { "type": ["string", "null"] },
                        "project_root": { "type": ["string", "null"] }
                    }
                }
            },
            {
                "name": "canvas_disconnect",
                "description": "Remove a canvas edge by edge_id or by (source_id, target_id).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "edge_id": { "type": ["string", "null"] },
                        "source_id": { "type": ["string", "null"] },
                        "target_id": { "type": ["string", "null"] },
                        "project_root": { "type": ["string", "null"] }
                    }
                }
            },
            {
                "name": "canvas_run_node",
                "description": "Execute a generator node: collect upstream prompts and reference images, invoke the configured provider, and save outputs into .lightty/assets/ and downstream media nodes.",
                "inputSchema": {
                    "type": "object",
                    "required": ["node_id"],
                    "properties": {
                        "node_id": { "type": "string" },
                        "project_root": { "type": ["string", "null"] }
                    }
                }
            },
            {
                "name": "canvas_layout",
                "description": "Automatically arrange canvas nodes from left to right by directed graph topological depth.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "project_root": { "type": ["string", "null"] }
                    }
                }
            },
            {
                "name": "canvas_list_providers",
                "description": "List available image/video generation providers configured in ~/.config/lightty/canvas-providers.json (without leaking secrets).",
                "inputSchema": {
                    "type": "object",
                    "properties": {}
                }
            }
        ]
    })
}

fn opt_str<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn req_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    opt_str(args, key).ok_or_else(|| format!("missing required parameter: {key}"))
}

pub fn call_tool(name: &str, arguments: &Value) -> Result<Value, String> {
    let empty = Map::new();
    let args = arguments.as_object().unwrap_or(&empty);
    match name {
        "canvas_get_graph" => {
            let root = resolve_project_root(opt_str(args, "project_root"))?;
            let doc = load_canvas(&root)?;
            Ok(json!({
                "project_root": root.display().to_string(),
                "canvas_path": canvas_file(&root).display().to_string(),
                "graph": doc
            }))
        }
        "canvas_upsert_node" => {
            let node_type = req_str(args, "node_type")?;
            if !NODE_TYPES.contains(&node_type) {
                return Err(format!(
                    "unsupported node type: {node_type}; allowed values: {}",
                    NODE_TYPES.join(", ")
                ));
            }
            let status = opt_str(args, "status");
            if let Some(st) = status
                && !NODE_STATUSES.contains(&st)
            {
                return Err(format!(
                    "unsupported node status: {st}; allowed values: {}",
                    NODE_STATUSES.join(", ")
                ));
            }
            let root = resolve_project_root(opt_str(args, "project_root"))?;
            let node_id_arg = opt_str(args, "node_id").map(str::to_owned);
            let title_arg = args.get("title").and_then(Value::as_str).map(str::to_owned);
            let data_arg = args.get("data").and_then(Value::as_object).cloned();
            let pos_arg = args.get("position").and_then(Value::as_object).and_then(|p| {
                Some(Position {
                    x: p.get("x")?.as_f64()?,
                    y: p.get("y")?.as_f64()?,
                })
            });
            let error_arg = args.get("error").and_then(Value::as_str).map(str::to_owned);

            let (doc, (saved, created)) = mutate_canvas(&root, |d| {
                let ts = now_iso();
                let target_id = node_id_arg.unwrap_or_else(|| new_id(node_type));
                if let Some(existing) = d.nodes.iter_mut().find(|n| n.id == target_id) {
                    existing.node_type = node_type.to_owned();
                    if let Some(t) = title_arg {
                        existing.title = t;
                    }
                    if let Some(patch) = data_arg {
                        for (k, v) in patch {
                            existing.data.insert(k, v);
                        }
                    }
                    if let Some(pos) = pos_arg {
                        existing.position = pos;
                    }
                    if let Some(st) = status {
                        existing.status = st.to_owned();
                    }
                    if let Some(err) = error_arg {
                        existing.error = if err.is_empty() { None } else { Some(err) };
                    }
                    existing.updated_at = ts;
                    return Ok((existing.clone(), false));
                }

                let mut merged = default_data_for_type(node_type)?;
                if let Some(patch) = data_arg {
                    for (k, v) in patch {
                        merged.insert(k, v);
                    }
                }
                let pos = pos_arg.unwrap_or_else(|| auto_position(d, node_type));
                let has_media_path = matches!(node_type, "image" | "video")
                    && merged
                        .get("path")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty());
                let node = CanvasNode {
                    id: target_id,
                    node_type: node_type.to_owned(),
                    title: title_arg
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| default_title(node_type).to_owned()),
                    position: pos,
                    size: None,
                    data: merged,
                    status: status
                        .map(str::to_owned)
                        .unwrap_or_else(|| if has_media_path { "done" } else { "idle" }.into()),
                    error: error_arg.filter(|s| !s.is_empty()),
                    updated_at: ts,
                    last_run_at: None,
                    output_paths: None,
                };
                d.nodes.push(node.clone());
                Ok((node, true))
            })?;

            Ok(json!({
                "project_root": root.display().to_string(),
                "created": created,
                "revision": doc.revision,
                "node": saved
            }))
        }
        "canvas_delete_node" => {
            let node_id = req_str(args, "node_id")?;
            let root = resolve_project_root(opt_str(args, "project_root"))?;
            let (doc, deleted) = mutate_canvas(&root, |d| {
                let before = d.nodes.len();
                d.nodes.retain(|n| n.id != node_id);
                d.edges
                    .retain(|e| e.source != node_id && e.target != node_id);
                d.ui.selected_node_ids.retain(|id| id != node_id);
                Ok(d.nodes.len() < before)
            })?;
            Ok(json!({
                "project_root": root.display().to_string(),
                "deleted": deleted,
                "node_id": node_id,
                "revision": doc.revision
            }))
        }
        "canvas_connect" => {
            let source_id = req_str(args, "source_id")?;
            let target_id = req_str(args, "target_id")?;
            if source_id == target_id {
                return Err("self-connections are not supported".into());
            }
            let root = resolve_project_root(opt_str(args, "project_root"))?;
            let sh_arg = opt_str(args, "source_handle").map(str::to_owned);
            let th_arg = opt_str(args, "target_handle").map(str::to_owned);

            let (doc, edge) = mutate_canvas(&root, |d| {
                let s_type = d
                    .nodes
                    .iter()
                    .find(|n| n.id == source_id)
                    .map(|n| n.node_type.clone())
                    .ok_or_else(|| format!("source node not found: {source_id}"))?;
                let t_type = d
                    .nodes
                    .iter()
                    .find(|n| n.id == target_id)
                    .map(|n| n.node_type.clone())
                    .ok_or_else(|| format!("target node not found: {target_id}"))?;

                let sh = sh_arg.or_else(|| {
                    match s_type.as_str() {
                        "prompt" => Some("text"),
                        "image" => Some("image"),
                        "video" => Some("video"),
                        "generator" => Some("output"),
                        _ => None,
                    }
                    .map(str::to_owned)
                });
                let th = th_arg.or_else(|| {
                    match t_type.as_str() {
                        "generator" => Some(if s_type == "prompt" {
                            "prompt"
                        } else {
                            "ref_image"
                        }),
                        "image" | "video" => Some("media"),
                        _ => None,
                    }
                    .map(str::to_owned)
                });

                if let Some(existing) = d.edges.iter().find(|e| {
                    e.source == source_id
                        && e.target == target_id
                        && e.source_handle == sh
                        && e.target_handle == th
                }) {
                    return Ok(existing.clone());
                }

                let edge = CanvasEdge {
                    id: format!(
                        "e-{source_id}-{}-{target_id}-{}",
                        sh.as_deref().unwrap_or("out"),
                        th.as_deref().unwrap_or("in")
                    ),
                    source: source_id.to_owned(),
                    source_handle: sh,
                    target: target_id.to_owned(),
                    target_handle: th,
                };
                d.edges.push(edge.clone());
                Ok(edge)
            })?;

            Ok(json!({
                "project_root": root.display().to_string(),
                "revision": doc.revision,
                "edge": edge
            }))
        }
        "canvas_disconnect" => {
            let edge_id = opt_str(args, "edge_id");
            let source_id = opt_str(args, "source_id");
            let target_id = opt_str(args, "target_id");
            if edge_id.is_none() && (source_id.is_none() || target_id.is_none()) {
                return Err("provide edge_id, or both source_id and target_id".into());
            }
            let root = resolve_project_root(opt_str(args, "project_root"))?;
            let (doc, removed) = mutate_canvas(&root, |d| {
                let before = d.edges.len();
                if let Some(eid) = edge_id {
                    d.edges.retain(|e| e.id != eid);
                } else if let (Some(src), Some(tgt)) = (source_id, target_id) {
                    d.edges.retain(|e| !(e.source == src && e.target == tgt));
                }
                Ok(before - d.edges.len())
            })?;
            Ok(json!({
                "project_root": root.display().to_string(),
                "removed": removed,
                "revision": doc.revision
            }))
        }
        "canvas_run_node" => {
            let node_id = req_str(args, "node_id")?;
            let root = resolve_project_root(opt_str(args, "project_root"))?;
            execute_generator_node(&root, node_id)
        }
        "canvas_layout" => {
            let root = resolve_project_root(opt_str(args, "project_root"))?;
            let (doc, count) = mutate_canvas(&root, |d| {
                layout_graph(d);
                Ok(d.nodes.len())
            })?;
            Ok(json!({
                "project_root": root.display().to_string(),
                "layout_nodes": count,
                "revision": doc.revision
            }))
        }
        "canvas_list_providers" => Ok(json!({ "providers": list_available_providers() })),
        _ => Err(format!("unknown tool: {name}")),
    }
}

/// Handle a single JSON-RPC 2.0 message; returns None for notifications and a response JSON for requests.
pub fn handle_message(msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);

    // JSON-RPC 2.0 notifications (without id) produce no response
    let id = id?;
    if id.is_null() && method.starts_with("notifications/") {
        return None;
    }

    let response = match method {
        "initialize" => {
            let proto = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2024-11-05");
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": proto,
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": "lightty-canvas",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": SERVER_INSTRUCTIONS
                }
            })
        }
        "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": tools_list()
        }),
        "tools/call" => {
            let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
            match call_tool(tool_name, &arguments) {
                Ok(result) => {
                    let text = serde_json::to_string_pretty(&result)
                        .unwrap_or_else(|_| result.to_string());
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": text }],
                            "structuredContent": result,
                            "isError": false
                        }
                    })
                }
                Err(err) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": err }],
                        "isError": true
                    }
                }),
            }
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: {method}")
            }
        }),
    };
    Some(response)
}

pub fn serve_stdio(mut input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(trimmed) {
            Ok(msg) => handle_message(&msg),
            Err(e) => Some(json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32700, "message": format!("Parse error: {e}") }
            })),
        };
        if let Some(resp) = response {
            let mut raw = serde_json::to_vec(&resp).map_err(std::io::Error::other)?;
            raw.push(b'\n');
            output.write_all(&raw)?;
            output.flush()?;
        }
    }
    Ok(())
}
