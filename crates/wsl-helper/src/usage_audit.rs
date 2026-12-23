use crate::usage_risk::{RiskLevel, evaluate_tool_risk};
use crate::usage_time::{
    default_usage_dir, file_mtime_unix, floor_char_boundary, home_dir_path, load_json, now_unix,
    null_as_default, parse_rfc3339_unix, save_json_atomic,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

const STORE_VERSION: i32 = 3;
const CURRENT_RISK_VERSION: i32 = 3;
const MAX_PARAM_CHARS: usize = 24_000;
const MAX_ERROR_SNIPPETS: usize = 280;

#[derive(Debug, Clone)]
pub struct AuditConfig {
    pub claude_dir: PathBuf,
    pub store_path: PathBuf,
}

impl AuditConfig {
    pub fn default_config() -> Self {
        let dir = default_usage_dir();
        let claude_dir = std::env::var_os("LIGHTTY_CLAUDE_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir_path().join(".claude"));
        Self {
            claude_dir,
            store_path: dir.join("audit-store.json"),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileCursor {
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub mod_time_unix: i64,
    #[serde(default)]
    pub offset: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRecord {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub first_ts: i64,
    #[serde(default)]
    pub last_ts: i64,
    #[serde(default)]
    pub model_calls: usize,
    #[serde(default)]
    pub tool_calls: usize,
    #[serde(default)]
    pub high_risks: usize,
    #[serde(default)]
    pub medium_risks: usize,
    #[serde(default)]
    pub output_tokens: i64,
    #[serde(default)]
    pub thinking_tokens: i64,
    #[serde(default)]
    pub cache_read_tokens: i64,
    #[serde(default)]
    pub cache_create_tokens: i64,
    #[serde(default)]
    pub input_tokens: i64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub cost_usd: f64,
    #[serde(
        default,
        deserialize_with = "null_as_default",
        skip_serializing_if = "HashMap::is_empty"
    )]
    pub model_counter: HashMap<String, usize>,
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelCallRecord {
    #[serde(default)]
    pub key: String,
    #[serde(default, rename = "sessionId")]
    pub session_id: String,
    #[serde(default, rename = "isSubagent")]
    pub is_subagent: bool,
    #[serde(default, rename = "agentId", skip_serializing_if = "String::is_empty")]
    pub agent_id: String,
    #[serde(default)]
    pub model: String,
    #[serde(default, rename = "ts")]
    pub timestamp: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    #[serde(default, rename = "inTok", skip_serializing_if = "is_zero_i64")]
    pub input_tokens: i64,
    #[serde(default, rename = "outTok", skip_serializing_if = "is_zero_i64")]
    pub output_tokens: i64,
    #[serde(default, rename = "thinkTok", skip_serializing_if = "is_zero_i64")]
    pub thinking_tokens: i64,
    #[serde(default, rename = "cacheReadTok", skip_serializing_if = "is_zero_i64")]
    pub cache_read_tokens: i64,
    #[serde(default, rename = "cacheCreateTok", skip_serializing_if = "is_zero_i64")]
    pub cache_create_tokens: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolCallRecord {
    #[serde(default)]
    pub id: String,
    #[serde(default, rename = "sessionId")]
    pub session_id: String,
    #[serde(default)]
    pub project: String,
    #[serde(default, rename = "isSubagent")]
    pub is_subagent: bool,
    #[serde(default, rename = "agentId", skip_serializing_if = "String::is_empty")]
    pub agent_id: String,
    #[serde(default)]
    pub model: String,
    #[serde(default, rename = "ts")]
    pub timestamp: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    #[serde(default, rename = "toolName")]
    pub tool_name: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, rename = "paramsPretty")]
    pub params_pretty: String,
    #[serde(default, rename = "isError", skip_serializing_if = "is_false")]
    pub is_error: bool,
    #[serde(
        default,
        rename = "errorSnippet",
        skip_serializing_if = "String::is_empty"
    )]
    pub error_snippet: String,
    #[serde(default, rename = "riskLevel")]
    pub risk_level: RiskLevel,
    #[serde(
        default,
        rename = "riskTags",
        deserialize_with = "null_as_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub risk_tags: Vec<String>,
    #[serde(
        default,
        rename = "riskReasons",
        deserialize_with = "null_as_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub risk_reasons: Vec<String>,
    #[serde(
        default,
        rename = "domains",
        deserialize_with = "null_as_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub extracted_domains: Vec<String>,
    #[serde(
        default,
        rename = "chromiumPath",
        skip_serializing_if = "String::is_empty"
    )]
    pub chromium_path: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Store {
    #[serde(default)]
    pub version: i32,
    #[serde(default)]
    pub risk_version: i32,
    #[serde(default)]
    pub updated_at_unix: i64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub files: HashMap<String, FileCursor>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub sessions: HashMap<String, SessionRecord>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub model_calls: HashMap<String, ModelCallRecord>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub tool_calls: HashMap<String, ToolCallRecord>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub tool_order: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewStats {
    pub total_sessions: usize,
    pub active_sessions: usize,
    pub subagent_sessions: usize,
    pub total_model_calls: usize,
    pub total_tool_calls: usize,
    pub total_tokens: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub thinking_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_tokens: i64,
    pub cache_hit_pct: f64,
    pub thinking_pct: f64,
    pub total_cost_usd: f64,
    pub high_risk_count: usize,
    pub medium_risk_count: usize,
    pub low_risk_count: usize,
    pub browser_calls_count: usize,
    pub browser_bypass_count: usize,
    pub first_event_unix: i64,
    pub last_event_unix: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStat {
    pub model: String,
    pub display_name: String,
    pub total_calls: usize,
    pub main_calls: usize,
    pub subagent_calls: usize,
    pub share_pct: f64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub thinking_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_tokens: i64,
    pub total_tokens: i64,
    pub cache_hit_pct: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TimelinePoint {
    #[serde(default)]
    pub ts: i64,
    #[serde(default, rename = "m")]
    pub model: String,
    #[serde(default, rename = "s", skip_serializing_if = "is_false")]
    pub sub: bool,
    #[serde(default, rename = "o", skip_serializing_if = "is_zero_i64")]
    pub out_tok: i64,
    #[serde(default, rename = "t", skip_serializing_if = "is_zero_i64")]
    pub tot_tok: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardPayload {
    pub generated_at_unix: i64,
    pub scan_duration_ms: i64,
    pub data_source_info: String,
    pub overview: OverviewStats,
    pub models: Vec<ModelStat>,
    pub timeline: Vec<TimelinePoint>,
    pub sessions: Vec<SessionRecord>,
    pub tool_calls: Vec<ToolCallRecord>,
}

fn new_empty_store() -> Store {
    Store {
        version: STORE_VERSION,
        risk_version: CURRENT_RISK_VERSION,
        ..Store::default()
    }
}

fn load_store(cfg: &AuditConfig) -> Store {
    let Some(mut st) = load_json::<Store>(&cfg.store_path) else {
        return new_empty_store();
    };
    if st.version != STORE_VERSION {
        return new_empty_store();
    }
    if st.risk_version != CURRENT_RISK_VERSION {
        let projects_dir = cfg.claude_dir.join("projects");
        let all_exist = st
            .files
            .keys()
            .all(|rel| projects_dir.join(rel).exists());
        if all_exist {
            st.files.clear();
            st.tool_calls.clear();
            st.tool_order.clear();
        }
        st.risk_version = CURRENT_RISK_VERSION;
    }
    st
}

fn walk_jsonl_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            walk_jsonl_files(&path, out);
        } else if ft.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".jsonl"))
        {
            out.push(path);
        }
    }
}

fn scan_claude_projects(claude_dir: &Path, store: &mut Store) -> bool {
    let projects_dir = claude_dir.join("projects");
    let mut files = Vec::new();
    walk_jsonl_files(&projects_dir, &mut files);
    files.sort();

    let mut changed = false;
    for full_path in files {
        let Ok(meta) = fs::metadata(&full_path) else {
            continue;
        };
        if meta.is_dir() {
            continue;
        }
        let rel = full_path
            .strip_prefix(&projects_dir)
            .unwrap_or(&full_path)
            .to_string_lossy()
            .replace('\\', "/");

        let cur = store.files.get(&rel).cloned().unwrap_or_default();
        let mod_unix = file_mtime_unix(&meta);
        let size = meta.len() as i64;
        if cur.size == size && cur.mod_time_unix == mod_unix && cur.offset == size {
            continue;
        }
        let offset = if size < cur.offset { 0 } else { cur.offset };
        let (new_offset, parsed) = parse_claude_jsonl(&full_path, &rel, offset, store);
        store.files.insert(
            rel,
            FileCursor {
                size,
                mod_time_unix: mod_unix,
                offset: new_offset,
            },
        );
        if parsed || new_offset != cur.offset {
            changed = true;
        }
    }
    changed
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[derive(Deserialize)]
struct RawJsonlLine {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    timestamp: String,
    #[serde(default, rename = "sessionId")]
    session_id: String,
    #[serde(default, rename = "agentId")]
    agent_id: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    effort: String,
    #[serde(default, rename = "totalCostUSD")]
    total_cost_usd: f64,
    #[serde(default)]
    message: Option<Value>,
}

#[derive(Deserialize, Default)]
struct RawOutputDetails {
    #[serde(default)]
    thinking_tokens: i64,
    #[serde(default)]
    reasoning_tokens: i64,
}

#[derive(Deserialize, Default)]
struct RawUsage {
    #[serde(default)]
    input_tokens: i64,
    #[serde(default)]
    output_tokens: i64,
    #[serde(default)]
    cache_read_input_tokens: i64,
    #[serde(default)]
    cache_creation_input_tokens: i64,
    #[serde(default)]
    output_tokens_details: RawOutputDetails,
}

#[derive(Deserialize)]
struct RawContentItem {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    input: Option<Map<String, Value>>,
    #[serde(default)]
    tool_use_id: String,
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    content: Option<Value>,
}

#[derive(Deserialize)]
struct RawAssistantMsg {
    #[serde(default)]
    id: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    usage: RawUsage,
    #[serde(default, deserialize_with = "null_as_default")]
    content: Vec<RawContentItem>,
}

fn parse_claude_jsonl(full_path: &Path, rel: &str, offset: i64, store: &mut Store) -> (i64, bool) {
    let Ok(mut file) = File::open(full_path) else {
        return (offset, false);
    };

    let parts: Vec<&str> = rel.split('/').collect();
    let proj_slug = parts
        .first()
        .map(|s| decode_project_slug(s))
        .unwrap_or_default();
    let is_sub = rel.contains("/subagents/");
    let (default_session_id, default_agent_id) = if is_sub && parts.len() >= 4 {
        (
            parts[1].to_owned(),
            parts
                .last()
                .unwrap_or(&"")
                .strip_suffix(".jsonl")
                .unwrap_or("")
                .to_owned(),
        )
    } else {
        let base = Path::new(rel)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(rel);
        let sid = base.strip_suffix(".jsonl").unwrap_or(base).to_owned();
        ensure_session(store, &sid, &proj_slug);
        (sid, String::new())
    };

    if offset > 0 && file.seek(SeekFrom::Start(offset as u64)).is_err() {
        return (offset, false);
    }

    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut cur_offset = offset;
    let mut changed = false;
    let mut line = Vec::new();

    loop {
        line.clear();
        let Ok(n) = reader.read_until(b'\n', &mut line) else {
            break;
        };
        if n == 0 {
            break;
        }
        if line.last() != Some(&b'\n') {
            break;
        }
        cur_offset += n as i64;

        let is_asst = contains_bytes(&line, br#""type":"assistant""#)
            || contains_bytes(&line, br#""type": "assistant""#);
        let is_cost = !is_asst
            && (contains_bytes(&line, br#""type":"cost-state""#)
                || contains_bytes(&line, br#""type": "cost-state""#));
        let is_err_user = !is_asst
            && !is_cost
            && (contains_bytes(&line, br#""type":"user""#)
                || contains_bytes(&line, br#""type": "user""#))
            && contains_bytes(&line, br#""tool_result""#)
            && (contains_bytes(&line, br#""is_error":true"#)
                || contains_bytes(&line, br#""is_error": true"#));

        if !is_asst && !is_cost && !is_err_user {
            continue;
        }

        let Ok(rec) = serde_json::from_slice::<RawJsonlLine>(&line) else {
            continue;
        };

        let sid = if rec.session_id.is_empty() {
            default_session_id.clone()
        } else {
            rec.session_id
        };
        let ts_unix = if rec.timestamp.is_empty() {
            0
        } else {
            parse_rfc3339_unix(&rec.timestamp).unwrap_or(0)
        };
        {
            let sess = ensure_session(store, &sid, &proj_slug);
            if ts_unix != 0 {
                if sess.first_ts == 0 || ts_unix < sess.first_ts {
                    sess.first_ts = ts_unix;
                }
                if ts_unix > sess.last_ts {
                    sess.last_ts = ts_unix;
                }
            }
            if rec.kind == "cost-state" && !is_sub && rec.total_cost_usd > sess.cost_usd {
                sess.cost_usd = rec.total_cost_usd;
                changed = true;
            }
        }

        if rec.kind == "assistant" {
            if let Some(msg_val) = rec.message
                && let Ok(msg) = serde_json::from_value::<RawAssistantMsg>(msg_val)
            {
                let agent_id = first_non_empty(&rec.agent_id, &default_agent_id);
                if !msg.model.is_empty() && msg.model != "<synthetic>" && !msg.id.is_empty() {
                    let m_key = format!("{rel}|{}", msg.id);
                    if !store.model_calls.contains_key(&m_key) {
                        let think_tok = if msg.usage.output_tokens_details.thinking_tokens != 0 {
                            msg.usage.output_tokens_details.thinking_tokens
                        } else {
                            msg.usage.output_tokens_details.reasoning_tokens
                        };
                        store.model_calls.insert(
                            m_key.clone(),
                            ModelCallRecord {
                                key: m_key,
                                session_id: sid.clone(),
                                is_subagent: is_sub,
                                agent_id: agent_id.clone(),
                                model: msg.model.clone(),
                                timestamp: ts_unix,
                                effort: rec.effort.clone(),
                                input_tokens: msg.usage.input_tokens,
                                output_tokens: msg.usage.output_tokens,
                                thinking_tokens: think_tok,
                                cache_read_tokens: msg.usage.cache_read_input_tokens,
                                cache_create_tokens: msg.usage.cache_creation_input_tokens,
                            },
                        );
                        changed = true;
                    }
                }

                for blk in msg.content {
                    if blk.kind != "tool_use" || blk.id.is_empty() {
                        continue;
                    }
                    if store.tool_calls.contains_key(&blk.id) {
                        continue;
                    }
                    let input_map = blk.input.unwrap_or_default();
                    let eval = evaluate_tool_risk(&blk.name, &input_map);
                    let params_pretty = format_tool_params(&blk.name, &input_map);
                    let tc = ToolCallRecord {
                        id: blk.id.clone(),
                        session_id: sid.clone(),
                        project: proj_slug.clone(),
                        is_subagent: is_sub,
                        agent_id: agent_id.clone(),
                        model: msg.model.clone(),
                        timestamp: ts_unix,
                        cwd: rec.cwd.clone(),
                        tool_name: blk.name,
                        summary: eval.summary,
                        params_pretty,
                        is_error: false,
                        error_snippet: String::new(),
                        risk_level: eval.level,
                        risk_tags: eval.tags,
                        risk_reasons: eval.reasons,
                        extracted_domains: eval.domains,
                        chromium_path: eval.chromium_path,
                    };
                    store.tool_calls.insert(blk.id.clone(), tc);
                    store.tool_order.push(blk.id);
                    changed = true;
                }
            }
        } else if rec.kind == "user"
            && let Some(Value::Object(mut obj)) = rec.message
            && let Some(content @ Value::Array(_)) = obj.remove("content")
            && let Ok(items) = serde_json::from_value::<Vec<RawContentItem>>(content)
        {
            for it in items {
                if it.kind == "tool_result" && it.is_error && !it.tool_use_id.is_empty()
                    && let Some(tc) = store.tool_calls.get_mut(&it.tool_use_id)
                {
                    tc.is_error = true;
                    tc.error_snippet = extract_error_text(it.content.as_ref());
                    changed = true;
                }
            }
        }
    }

    (cur_offset, changed)
}

pub fn collect(cfg: &AuditConfig) -> DashboardPayload {
    let started = Instant::now();
    let mut store = load_store(cfg);

    let claude_changed = scan_claude_projects(&cfg.claude_dir, &mut store);

    store.updated_at_unix = now_unix();
    if claude_changed && !cfg.store_path.as_os_str().is_empty() {
        let _ = save_json_atomic(&cfg.store_path, &store);
    }

    build_payload(&mut store, cfg, started.elapsed().as_millis() as i64)
}

fn build_payload(store: &mut Store, cfg: &AuditConfig, scan_ms: i64) -> DashboardPayload {
    for s in store.sessions.values_mut() {
        s.model_calls = 0;
        s.tool_calls = 0;
        s.high_risks = 0;
        s.medium_risks = 0;
        s.input_tokens = 0;
        s.output_tokens = 0;
        s.thinking_tokens = 0;
        s.cache_read_tokens = 0;
        s.cache_create_tokens = 0;
        s.model_counter.clear();
    }

    let mut model_main: HashMap<String, usize> = HashMap::new();
    let mut model_sub: HashMap<String, usize> = HashMap::new();
    let mut model_in: HashMap<String, i64> = HashMap::new();
    let mut model_out: HashMap<String, i64> = HashMap::new();
    let mut model_think: HashMap<String, i64> = HashMap::new();
    let mut model_cache_r: HashMap<String, i64> = HashMap::new();
    let mut model_cache_c: HashMap<String, i64> = HashMap::new();
    let mut subagent_set: BTreeSet<String> = BTreeSet::new();
    let mut timeline = Vec::with_capacity(store.model_calls.len());

    let mut first_unix = 0i64;
    let mut last_unix = 0i64;
    let (mut sum_in, mut sum_out, mut sum_think, mut sum_cache_r, mut sum_cache_c) =
        (0i64, 0i64, 0i64, 0i64, 0i64);

    for mc in store.model_calls.values() {
        if mc.is_subagent {
            *model_sub.entry(mc.model.clone()).or_default() += 1;
            if !mc.agent_id.is_empty() {
                subagent_set.insert(mc.agent_id.clone());
            }
        } else {
            *model_main.entry(mc.model.clone()).or_default() += 1;
        }
        *model_in.entry(mc.model.clone()).or_default() += mc.input_tokens;
        *model_out.entry(mc.model.clone()).or_default() += mc.output_tokens;
        *model_think.entry(mc.model.clone()).or_default() += mc.thinking_tokens;
        *model_cache_r.entry(mc.model.clone()).or_default() += mc.cache_read_tokens;
        *model_cache_c.entry(mc.model.clone()).or_default() += mc.cache_create_tokens;

        sum_in += mc.input_tokens;
        sum_out += mc.output_tokens;
        sum_think += mc.thinking_tokens;
        sum_cache_r += mc.cache_read_tokens;
        sum_cache_c += mc.cache_create_tokens;

        if let Some(s) = store.sessions.get_mut(&mc.session_id) {
            s.model_calls += 1;
            s.input_tokens += mc.input_tokens;
            s.output_tokens += mc.output_tokens;
            s.thinking_tokens += mc.thinking_tokens;
            s.cache_read_tokens += mc.cache_read_tokens;
            s.cache_create_tokens += mc.cache_create_tokens;
            *s.model_counter.entry(mc.model.clone()).or_default() += 1;
        }
        if mc.timestamp > 0 {
            let tot_mc =
                mc.input_tokens + mc.output_tokens + mc.cache_read_tokens + mc.cache_create_tokens;
            timeline.push(TimelinePoint {
                ts: mc.timestamp,
                model: mc.model.clone(),
                sub: mc.is_subagent,
                out_tok: mc.output_tokens,
                tot_tok: tot_mc,
            });
            if first_unix == 0 || mc.timestamp < first_unix {
                first_unix = mc.timestamp;
            }
            if mc.timestamp > last_unix {
                last_unix = mc.timestamp;
            }
        }
    }
    timeline.sort_by_key(|p| p.ts);

    let mut tool_calls = Vec::with_capacity(store.tool_calls.len());
    let (mut high_risks, mut med_risks, mut low_risks, mut browser_calls, mut browser_bypass) =
        (0usize, 0usize, 0usize, 0usize, 0usize);
    for tc in store.tool_calls.values() {
        tool_calls.push(tc.clone());
        if let Some(s) = store.sessions.get_mut(&tc.session_id) {
            s.tool_calls += 1;
            match tc.risk_level {
                RiskLevel::High => s.high_risks += 1,
                RiskLevel::Medium => s.medium_risks += 1,
                _ => {}
            }
        }
        match tc.risk_level {
            RiskLevel::High => high_risks += 1,
            RiskLevel::Medium => med_risks += 1,
            RiskLevel::Low => low_risks += 1,
            RiskLevel::None => {}
        }
        for tag in &tc.risk_tags {
            if matches!(
                tag.as_str(),
                "browser" | "browser_bypass" | "browser_no_wrapper"
            ) {
                browser_calls += 1;
                if matches!(tag.as_str(), "browser_bypass" | "browser_no_wrapper") {
                    browser_bypass += 1;
                }
                break;
            }
        }
    }
    tool_calls.sort_by(|a, b| b.timestamp.cmp(&a.timestamp).then_with(|| b.id.cmp(&a.id)));

    let mut all_models: BTreeSet<String> = BTreeSet::new();
    all_models.extend(model_main.keys().cloned());
    all_models.extend(model_sub.keys().cloned());
    let total_model_calls = store.model_calls.len();
    let mut models = Vec::with_capacity(all_models.len());
    for m in all_models {
        let main_c = model_main.get(&m).copied().unwrap_or(0);
        let sub_c = model_sub.get(&m).copied().unwrap_or(0);
        let tot = main_c + sub_c;
        let pct = if total_model_calls > 0 {
            (tot as f64) * 100.0 / (total_model_calls as f64)
        } else {
            0.0
        };
        let in_t = model_in.get(&m).copied().unwrap_or(0);
        let out_t = model_out.get(&m).copied().unwrap_or(0);
        let think_t = model_think.get(&m).copied().unwrap_or(0);
        let cr_t = model_cache_r.get(&m).copied().unwrap_or(0);
        let cc_t = model_cache_c.get(&m).copied().unwrap_or(0);
        let m_in_all = in_t + cr_t + cc_t;
        let m_hit = if m_in_all > 0 {
            (cr_t as f64) * 100.0 / (m_in_all as f64)
        } else {
            0.0
        };
        models.push(ModelStat {
            display_name: pretty_model_name(&m),
            model: m,
            total_calls: tot,
            main_calls: main_c,
            subagent_calls: sub_c,
            share_pct: pct,
            input_tokens: in_t,
            output_tokens: out_t,
            thinking_tokens: think_t,
            cache_read_tokens: cr_t,
            cache_create_tokens: cc_t,
            total_tokens: m_in_all + out_t,
            cache_hit_pct: m_hit,
        });
    }
    models.sort_by(|a, b| b.total_calls.cmp(&a.total_calls).then_with(|| a.model.cmp(&b.model)));

    let mut sessions = Vec::with_capacity(store.sessions.len());
    let mut active_sessions = 0usize;
    let mut total_equiv_usd = 0.0f64;
    for s in store.sessions.values() {
        if s.model_calls > 0 {
            active_sessions += 1;
        }
        total_equiv_usd += s.cost_usd;
        let mut s_copy = s.clone();
        s_copy.cost_usd = 0.0;
        sessions.push(s_copy);
    }
    sessions.sort_by(|a, b| b.last_ts.cmp(&a.last_ts).then_with(|| a.id.cmp(&b.id)));

    let total_in_all = sum_in + sum_cache_r + sum_cache_c;
    let cache_hit_pct = if total_in_all > 0 {
        (sum_cache_r as f64) * 100.0 / (total_in_all as f64)
    } else {
        0.0
    };
    let thinking_pct = if sum_out > 0 {
        (sum_think as f64) * 100.0 / (sum_out as f64)
    } else {
        0.0
    };

    DashboardPayload {
        generated_at_unix: now_unix(),
        scan_duration_ms: scan_ms,
        data_source_info: format!("只读采集 {}", cfg.claude_dir.display()),
        overview: OverviewStats {
            total_sessions: sessions.len(),
            active_sessions,
            subagent_sessions: subagent_set.len(),
            total_model_calls,
            total_tool_calls: tool_calls.len(),
            total_tokens: total_in_all + sum_out,
            input_tokens: sum_in,
            output_tokens: sum_out,
            thinking_tokens: sum_think,
            cache_read_tokens: sum_cache_r,
            cache_create_tokens: sum_cache_c,
            cache_hit_pct,
            thinking_pct,
            total_cost_usd: total_equiv_usd,
            high_risk_count: high_risks,
            medium_risk_count: med_risks,
            low_risk_count: low_risks,
            browser_calls_count: browser_calls,
            browser_bypass_count: browser_bypass,
            first_event_unix: first_unix,
            last_event_unix: last_unix,
        },
        models,
        timeline,
        sessions,
        tool_calls,
    }
}

fn ensure_session<'a>(store: &'a mut Store, id: &str, proj: &str) -> &'a mut SessionRecord {
    let sess = store
        .sessions
        .entry(id.to_owned())
        .or_insert_with(|| SessionRecord {
            id: id.to_owned(),
            project: proj.to_owned(),
            ..SessionRecord::default()
        });
    if sess.project.is_empty() && !proj.is_empty() {
        sess.project = proj.to_owned();
    }
    sess
}

fn decode_project_slug(slug: &str) -> String {
    let home = home_dir_path();
    let home_slug = home
        .to_string_lossy()
        .trim_end_matches('/')
        .replace('/', "-");
    if !home_slug.is_empty() {
        if slug == home_slug {
            return "~".into();
        }
        let prefix = format!("{home_slug}-");
        if let Some(rest) = slug.strip_prefix(&prefix) {
            return format!("~/{}", rest.replace("--", "/."));
        }
    }
    if let Some(rest) = slug.strip_prefix('-') {
        format!("/{}", rest.replace("--", "/."))
    } else {
        slug.to_owned()
    }
}

fn pretty_model_name(m: &str) -> String {
    if m.contains("opus") {
        format!("Opus ({m})")
    } else if m.contains("sonnet") {
        format!("Sonnet ({m})")
    } else if m.contains("haiku") {
        format!("Haiku ({m})")
    } else if m.contains("fable") {
        format!("Fable ({m})")
    } else {
        m.to_owned()
    }
}

fn format_tool_params(tool_name: &str, input: &Map<String, Value>) -> String {
    if input.is_empty() {
        return "{}".into();
    }
    if tool_name == "Bash" {
        let mut out = String::new();
        if let Some(desc) = input.get("description").and_then(Value::as_str)
            && !desc.is_empty()
        {
            out.push_str("# ");
            out.push_str(desc);
            out.push('\n');
        }
        if let Some(cmd) = input.get("command").and_then(Value::as_str) {
            out.push_str(cmd);
        }
        let sorted: BTreeMap<&String, &Value> = input.iter().collect();
        for (k, v) in sorted {
            if k == "command" || k == "description" {
                continue;
            }
            out.push_str(&format!("\n# {k}: {v}"));
        }
        return truncate_string(&out, MAX_PARAM_CHARS);
    }
    if tool_name == "Write" {
        let fp = input.get("file_path").and_then(Value::as_str).unwrap_or("");
        let body = input.get("content").and_then(Value::as_str).unwrap_or("");
        let out = format!(
            "file_path: {fp}\n--- content ({} chars) ---\n{body}",
            body.len()
        );
        return truncate_string(&out, MAX_PARAM_CHARS);
    }
    if tool_name == "Edit" {
        let fp = input.get("file_path").and_then(Value::as_str).unwrap_or("");
        let old_s = input
            .get("old_string")
            .and_then(Value::as_str)
            .unwrap_or("");
        let new_s = input
            .get("new_string")
            .and_then(Value::as_str)
            .unwrap_or("");
        let out = format!(
            "file_path: {fp}\n--- old_string ---\n{old_s}\n--- new_string ---\n{new_s}"
        );
        return truncate_string(&out, MAX_PARAM_CHARS);
    }
    let pretty = serde_json::to_string_pretty(input).unwrap_or_else(|_| format!("{input:?}"));
    truncate_string(&pretty, MAX_PARAM_CHARS)
}

fn extract_error_text(raw: Option<&Value>) -> String {
    let Some(val) = raw else {
        return String::new();
    };
    if let Some(s) = val.as_str() {
        return truncate_string(s.trim(), MAX_ERROR_SNIPPETS);
    }
    if let Some(arr) = val.as_array()
        && let Some(first_text) = arr.first().and_then(|v| v.get("text")).and_then(Value::as_str)
    {
        return truncate_string(first_text.trim(), MAX_ERROR_SNIPPETS);
    }
    let raw_str = serde_json::to_string(val).unwrap_or_default();
    truncate_string(&raw_str, MAX_ERROR_SNIPPETS)
}

fn truncate_string(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        return s.to_owned();
    }
    let cut = floor_char_boundary(s, max_len);
    format!("{}\n... [已截断，原始共 {} 字节]", &s[..cut], s.len())
}

fn first_non_empty(a: &str, b: &str) -> String {
    if !a.is_empty() {
        a.to_owned()
    } else {
        b.to_owned()
    }
}

fn matches_all_tokens(tc: &ToolCallRecord, tokens: &[&str]) -> bool {
    let domains = tc.extracted_domains.join(" ");
    let tags = tc.risk_tags.join(" ");
    let combined = [
        tc.tool_name.as_str(),
        tc.summary.as_str(),
        tc.params_pretty.as_str(),
        tc.session_id.as_str(),
        tc.project.as_str(),
        tc.cwd.as_str(),
        tc.model.as_str(),
        tc.error_snippet.as_str(),
        tc.chromium_path.as_str(),
        domains.as_str(),
        tags.as_str(),
    ]
    .join("\n")
    .to_lowercase();
    tokens.iter().all(|tok| combined.contains(tok))
}

struct AuditCache {
    summary_json: String,
    tool_calls: Vec<ToolCallRecord>,
    tool_by_id: HashMap<String, usize>,
}

pub struct AuditService {
    cfg: AuditConfig,
    cache: Option<AuditCache>,
}

impl AuditService {
    pub fn new(cfg: AuditConfig) -> Self {
        Self { cfg, cache: None }
    }

    pub fn summary_json(&mut self, force_refresh: bool) -> Result<String, String> {
        if !force_refresh && let Some(cache) = &self.cache {
            return Ok(cache.summary_json.clone());
        }
        self.refresh()
    }

    fn refresh(&mut self) -> Result<String, String> {
        let full = collect(&self.cfg);
        let mut tool_by_id = HashMap::with_capacity(full.tool_calls.len());
        let mut light_tools = Vec::with_capacity(full.tool_calls.len());
        for (idx, tc) in full.tool_calls.iter().enumerate() {
            tool_by_id.insert(tc.id.clone(), idx);
            let mut light = tc.clone();
            light.params_pretty.clear();
            light_tools.push(light);
        }
        let summary_payload = DashboardPayload {
            tool_calls: light_tools,
            ..full.clone()
        };
        let summary_json = serde_json::to_string(&summary_payload).map_err(|e| e.to_string())?;
        self.cache = Some(AuditCache {
            summary_json: summary_json.clone(),
            tool_calls: full.tool_calls,
            tool_by_id,
        });
        Ok(summary_json)
    }

    pub fn tool_detail_json(&mut self, id: &str) -> Result<String, String> {
        if self.cache.is_none() {
            let _ = self.refresh()?;
        }
        let cache = self.cache.as_ref().unwrap();
        let Some(&idx) = cache.tool_by_id.get(id) else {
            return Err("tool call not found".into());
        };
        serde_json::to_string(&cache.tool_calls[idx]).map_err(|e| e.to_string())
    }

    pub fn search_tool_ids_json(&mut self, query: &str) -> Result<String, String> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Ok("[]".into());
        }
        if self.cache.is_none() {
            let _ = self.refresh()?;
        }
        let cache = self.cache.as_ref().unwrap();
        let tokens: Vec<&str> = q.split_whitespace().collect();
        let mut matched = Vec::with_capacity(64);
        for tc in &cache.tool_calls {
            if matches_all_tokens(tc, &tokens) {
                matched.push(tc.id.as_str());
            }
        }
        serde_json::to_string(&matched).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn collects_sessions_and_supports_detail_and_search() {
        let tmp = tempdir().unwrap();
        let claude_dir = tmp.path().join(".claude");
        let proj = claude_dir.join("projects/-home-dev-work");
        fs::create_dir_all(&proj).unwrap();
        let jsonl = proj.join("sess-1.jsonl");
        let lines = concat!(
            r#"{"type":"cost-state","timestamp":"2026-12-01T00:00:00Z","sessionId":"sess-1","totalCostUSD":42.5}"#,
            "\n",
            r#"{"type":"assistant","timestamp":"2026-12-01T00:01:00Z","sessionId":"sess-1","cwd":"/home/dev/work","message":{"id":"msg-1","model":"claude-opus-4-6","usage":{"input_tokens":100,"output_tokens":50,"cache_read_input_tokens":900,"cache_creation_input_tokens":0,"output_tokens_details":{"thinking_tokens":20}},"content":[{"type":"tool_use","id":"tool-1","name":"Bash","input":{"command":"curl https://api.example.com/v1/test","description":"Check API"}}]}}"#,
            "\n",
            r#"{"type":"user","timestamp":"2026-12-01T00:01:02Z","sessionId":"sess-1","message":{"content":[{"type":"tool_result","tool_use_id":"tool-1","is_error":true,"content":"timeout reached"}]}}"#,
            "\n"
        );
        fs::write(&jsonl, lines).unwrap();

        let cfg = AuditConfig {
            claude_dir,
            store_path: tmp.path().join("audit-store.json"),
        };
        let mut svc = AuditService::new(cfg);
        let summary_str = svc.summary_json(true).unwrap();
        let summary: DashboardPayload = serde_json::from_str(&summary_str).unwrap();
        assert_eq!(summary.overview.total_model_calls, 1);
        assert_eq!(summary.overview.total_tool_calls, 1);
        assert_eq!(summary.overview.total_tokens, 1050);
        assert!((summary.overview.total_cost_usd - 42.5).abs() < 0.01);
        assert!(summary.tool_calls[0].params_pretty.is_empty());
        assert!(summary.tool_calls[0].is_error);
        assert_eq!(summary.tool_calls[0].error_snippet, "timeout reached");

        let detail_str = svc.tool_detail_json("tool-1").unwrap();
        let detail: ToolCallRecord = serde_json::from_str(&detail_str).unwrap();
        assert!(detail.params_pretty.contains("https://api.example.com/v1/test"));

        let ids_str = svc.search_tool_ids_json("example timeout").unwrap();
        let ids: Vec<String> = serde_json::from_str(&ids_str).unwrap();
        assert_eq!(ids, vec!["tool-1"]);
    }
}
