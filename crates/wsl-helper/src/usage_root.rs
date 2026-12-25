use crate::usage_time::{
    default_usage_dir, file_mtime_unix, home_dir_path, load_json, now_unix, null_as_default,
    parse_rfc3339_unix, save_json_atomic,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

const MIN_CACHE_READ_FOR_SURVIVAL: i64 = 4096;
const STORE_VERSION: i32 = 2;

/// Preserves each agent's native token accounting; cached tokens may be a subset of input tokens, so TotalTokens cannot be back-computed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    #[serde(default)]
    pub input_tokens: i64,
    #[serde(default)]
    pub cache_read_tokens: i64,
    #[serde(default)]
    pub cache_write_tokens: i64,
    #[serde(default)]
    pub output_tokens: i64,
    #[serde(default)]
    pub thinking_tokens: i64,
    #[serde(default)]
    pub total_tokens: i64,
}

impl Usage {
    pub fn add(&mut self, v: Usage) {
        self.input_tokens += v.input_tokens;
        self.cache_read_tokens += v.cache_read_tokens;
        self.cache_write_tokens += v.cache_write_tokens;
        self.output_tokens += v.output_tokens;
        self.thinking_tokens += v.thinking_tokens;
        self.total_tokens += v.total_tokens;
    }
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Event {
    #[serde(default)]
    pub ts: i64,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub usage: Usage,
    #[serde(default, skip_serializing_if = "is_false")]
    pub compacted: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub skip_survival: bool,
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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub pending_compact: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_line_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileArchive {
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub cursor: FileCursor,
    #[serde(
        default,
        deserialize_with = "null_as_default",
        skip_serializing_if = "HashMap::is_empty"
    )]
    pub seen: HashMap<String, bool>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Store {
    #[serde(default)]
    pub version: i32,
    #[serde(default)]
    pub updated_at_unix: i64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub files: HashMap<String, FileArchive>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelUsage {
    pub model: String,
    pub calls: usize,
    pub usage: Usage,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSummary {
    pub agent: String,
    pub files: usize,
    pub sessions: usize,
    pub calls: usize,
    pub first_ts: i64,
    pub last_ts: i64,
    pub usage: Usage,
    pub models: Vec<ModelUsage>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HourUsage {
    pub ts: i64,
    pub agent: String,
    pub model: String,
    pub calls: usize,
    pub usage: Usage,
}

/// Same-session cache survival samples per Agent x Model across 7 idle-gap buckets:
/// <1m, 1-3m, 3-5m, 5-10m, 10-30m, 30-60m, >1h.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurvivalHour {
    pub ts: i64,
    pub agent: String,
    pub model: String,
    pub hits: [usize; 7],
    pub misses: [usize; 7],
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub switch_misses: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub comp_misses: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub generated_at_unix: i64,
    pub scan_duration_ms: i64,
    pub data_source_info: String,
    pub total_calls: usize,
    pub totals: Usage,
    pub agents: Vec<AgentSummary>,
    pub timeline: Vec<HourUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub survival: Vec<SurvivalHour>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
pub enum AcceptRule {
    SuffixJsonl,
    AgyTranscript,
    KimiWire,
}

impl AcceptRule {
    fn matches(self, path: &Path) -> bool {
        let p = path.to_string_lossy().replace('\\', "/");
        match self {
            Self::SuffixJsonl => p.ends_with(".jsonl"),
            Self::AgyTranscript => p.ends_with("/.system_generated/logs/transcript_full.jsonl"),
            Self::KimiWire => p.ends_with("/wire.jsonl") && p.contains("/agents/"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SourceConfig {
    pub agent: &'static str,
    pub root: PathBuf,
    pub accept: AcceptRule,
}

#[derive(Debug, Clone)]
pub struct RootTokenConfig {
    pub store_path: PathBuf,
    pub sources: Vec<SourceConfig>,
}

impl RootTokenConfig {
    pub fn default_config() -> Self {
        let home = home_dir_path();
        let dir = default_usage_dir();
        Self {
            store_path: dir.join("root-token-store.json"),
            sources: vec![
                SourceConfig {
                    agent: "pi",
                    root: home.join(".pi/agent/sessions"),
                    accept: AcceptRule::SuffixJsonl,
                },
                SourceConfig {
                    agent: "codex",
                    root: home.join(".codex/sessions"),
                    accept: AcceptRule::SuffixJsonl,
                },
                SourceConfig {
                    agent: "qoder",
                    root: home.join(".qoder/projects"),
                    accept: AcceptRule::SuffixJsonl,
                },
                SourceConfig {
                    agent: "agy",
                    root: home.join(".gemini/antigravity-cli/brain"),
                    accept: AcceptRule::AgyTranscript,
                },
                SourceConfig {
                    agent: "kimi",
                    root: home.join(".kimi-code/sessions"),
                    accept: AcceptRule::KimiWire,
                },
            ],
        }
    }
}

struct ParsedLine {
    event: Option<Event>,
    dedup_key: String,
    next_model: String,
    compacted: bool,
    line_id: String,
    parent_id: String,
}

fn number(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().map(|u| u as i64))
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

fn object(v: Option<&Value>) -> Option<&Map<String, Value>> {
    v.and_then(Value::as_object)
}

fn text<'a>(v: Option<&'a Value>) -> &'a str {
    v.and_then(Value::as_str).unwrap_or("")
}

fn unix_time(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::String(s)) => parse_rfc3339_unix(s).unwrap_or(0),
        Some(Value::Number(n)) => {
            if let Some(f) = n.as_f64() {
                if f > 1e12 {
                    (f as i64) / 1000
                } else {
                    f as i64
                }
            } else {
                0
            }
        }
        _ => 0,
    }
}

fn usage_of(
    input: i64,
    cache_read: i64,
    cache_write: i64,
    output: i64,
    thinking: i64,
    total: i64,
) -> Usage {
    Usage {
        input_tokens: input,
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        output_tokens: output,
        thinking_tokens: thinking,
        total_tokens: total,
    }
}

fn parse_line(agent: &str, raw: &[u8], current_model: &str, fallback_ts: i64) -> ParsedLine {
    let mut result = ParsedLine {
        event: None,
        dedup_key: String::new(),
        next_model: current_model.to_owned(),
        compacted: false,
        line_id: String::new(),
        parent_id: String::new(),
    };
    let Ok(Value::Object(row)) = serde_json::from_slice::<Value>(raw) else {
        return result;
    };

    let mut event: Option<Event> = None;

    match agent {
        "pi" => {
            result.line_id = text(row.get("id")).to_owned();
            result.parent_id = text(row.get("parentId")).to_owned();
            let row_type = text(row.get("type"));
            if row_type == "compaction" || row_type == "branch_summary" {
                result.compacted = true;
            }
            if row_type == "model_change" {
                let changed_model = text(row.get("modelId"));
                if !changed_model.is_empty() {
                    result.next_model = changed_model.to_owned();
                }
            }
            if let Some(message) = object(row.get("message"))
                && let Some(usage) = object(message.get("usage"))
                && !usage.is_empty()
            {
                let input = number(usage.get("input"));
                let output = number(usage.get("output"));
                let cache_read = number(usage.get("cacheRead"));
                let cache_write = number(usage.get("cacheWrite"));
                let mut total = number(usage.get("totalTokens"));
                if total == 0 {
                    total = input + output + cache_read + cache_write;
                }
                let raw_model = text(message.get("model"));
                if !raw_model.is_empty() {
                    result.next_model = raw_model.to_owned();
                }
                let model = if !raw_model.is_empty() {
                    raw_model.to_owned()
                } else if !result.next_model.is_empty() {
                    result.next_model.clone()
                } else {
                    "unknown".to_owned()
                };
                event = Some(Event {
                    ts: unix_time(row.get("timestamp")),
                    model,
                    usage: usage_of(
                        input,
                        cache_read,
                        cache_write,
                        output,
                        number(usage.get("reasoning")),
                        total,
                    ),
                    compacted: false,
                    skip_survival: text(message.get("role")) == "toolResult",
                });
                let resp_id = text(message.get("responseId"));
                result.dedup_key = if !resp_id.is_empty() {
                    resp_id.to_owned()
                } else {
                    text(row.get("id")).to_owned()
                };
            }
        }
        "codex" => {
            let row_type = text(row.get("type"));
            let payload = object(row.get("payload"));
            let payload_type = payload.map(|p| text(p.get("type"))).unwrap_or("");
            if row_type == "compacted"
                || (row_type == "response_item" && payload_type == "compaction")
                || payload_type == "context_compacted"
            {
                result.compacted = true;
            }
            if let Some(p) = payload {
                let direct_model = text(p.get("model"));
                let settings_model = object(p.get("thread_settings"))
                    .map(|s| text(s.get("model")))
                    .unwrap_or("");
                let model = if !direct_model.is_empty() {
                    direct_model
                } else {
                    settings_model
                };
                if !model.is_empty() {
                    result.next_model = model.to_owned();
                }
            }
            if let Some(info) = payload.and_then(|p| object(p.get("info")))
                && let Some(usage) = object(info.get("last_token_usage"))
                && !usage.is_empty()
            {
                let input = number(usage.get("input_tokens"));
                let output = number(usage.get("output_tokens"));
                let mut total = number(usage.get("total_tokens"));
                if total == 0 {
                    total = input + output;
                }
                let model = if result.next_model.is_empty() {
                    "unknown".to_owned()
                } else {
                    result.next_model.clone()
                };
                event = Some(Event {
                    ts: unix_time(row.get("timestamp")),
                    model,
                    usage: usage_of(
                        input,
                        number(usage.get("cached_input_tokens")),
                        number(usage.get("cache_write_input_tokens")),
                        output,
                        number(usage.get("reasoning_output_tokens")),
                        total,
                    ),
                    compacted: false,
                    skip_survival: false,
                });
                if let Some(total_usage) = object(info.get("total_token_usage"))
                    && !total_usage.is_empty()
                {
                    result.dedup_key = format!(
                        "tot:{}:{}:{}:{}",
                        number(total_usage.get("input_tokens")),
                        number(total_usage.get("cached_input_tokens")),
                        number(total_usage.get("output_tokens")),
                        number(total_usage.get("total_tokens")),
                    );
                }
            }
        }
        "qoder" => {
            if text(row.get("type")) == "compaction" {
                result.compacted = true;
            }
            if let Some(message) = object(row.get("message"))
                && let Some(usage) = object(message.get("usage"))
                && !usage.is_empty()
            {
                // Qoder's input_tokens already includes cache_read/cache_creation.
                let input = number(usage.get("input_tokens"));
                let output = number(usage.get("output_tokens"));
                let model = text(message.get("model"));
                let model = if model.is_empty() { "unknown" } else { model };
                event = Some(Event {
                    ts: unix_time(row.get("timestamp")),
                    model: model.to_owned(),
                    usage: usage_of(
                        input,
                        number(usage.get("cache_read_input_tokens")),
                        number(usage.get("cache_creation_input_tokens")),
                        output,
                        0,
                        input + output,
                    ),
                    compacted: false,
                    skip_survival: false,
                });
                let req_id = text(usage.get("request_id"));
                result.dedup_key = if !req_id.is_empty() {
                    req_id.to_owned()
                } else {
                    text(row.get("uuid")).to_owned()
                };
            }
        }
        "agy" => {
            let raw_model = text(row.get("model"));
            if !raw_model.is_empty() {
                result.next_model = raw_model.to_owned();
            }
            if row.contains_key("input_tokens") {
                let input = number(row.get("input_tokens"));
                let cache_read = number(row.get("cache_read_tokens"));
                let output = number(row.get("output_tokens"));
                let model = if !raw_model.is_empty() {
                    raw_model.to_owned()
                } else if !result.next_model.is_empty() {
                    result.next_model.clone()
                } else {
                    "unknown".to_owned()
                };
                event = Some(Event {
                    ts: unix_time(row.get("created_at")),
                    model,
                    usage: usage_of(input, cache_read, 0, output, 0, input + cache_read + output),
                    compacted: false,
                    skip_survival: false,
                });
                result.dedup_key = number(row.get("step_index")).to_string();
            }
        }
        "kimi" => {
            let row_type = text(row.get("type"));
            if row_type == "context.apply_compaction" {
                result.compacted = true;
            }
            // Only read usage.record; usage inside step.end duplicates the same turn.
            if row_type == "usage.record"
                && let Some(usage) = object(row.get("usage"))
                && !usage.is_empty()
            {
                let input = number(usage.get("inputOther"));
                let cache_read = number(usage.get("inputCacheRead"));
                let cache_write = number(usage.get("inputCacheCreation"));
                let output = number(usage.get("output"));
                let raw_model = text(row.get("model"));
                let model = if !raw_model.is_empty() {
                    raw_model
                } else if !current_model.is_empty() {
                    current_model
                } else {
                    "unknown"
                };
                event = Some(Event {
                    ts: unix_time(row.get("time")),
                    model: model.to_owned(),
                    usage: usage_of(
                        input,
                        cache_read,
                        cache_write,
                        output,
                        0,
                        input + cache_read + cache_write + output,
                    ),
                    compacted: false,
                    skip_survival: false,
                });
            }
        }
        _ => {}
    }

    if let Some(mut ev) = event {
        if ev.ts == 0 {
            ev.ts = fallback_ts;
        }
        result.event = Some(ev);
    }
    result
}

fn session_for_file(agent: &str, path: &Path) -> String {
    let p = path.to_string_lossy().replace('\\', "/");
    match agent {
        "qoder" => {
            let base = path.file_name().and_then(|s| s.to_str()).unwrap_or(&p);
            return base.strip_suffix(".jsonl").unwrap_or(base).to_owned();
        }
        "agy" => {
            if let Some((_, tail)) = p.split_once("/brain/") {
                return tail.split('/').next().unwrap_or("").to_owned();
            }
        }
        "kimi" => {
            if let Some(idx) = p.rfind("/agents/") {
                let prefix = &p[..idx];
                if let Some(name) = Path::new(prefix).file_name().and_then(|s| s.to_str()) {
                    return name.to_owned();
                }
            }
        }
        _ => {}
    }
    let base = path.file_name().and_then(|s| s.to_str()).unwrap_or(&p);
    base.strip_suffix(".jsonl").unwrap_or(base).to_owned()
}

fn push_warning(warnings: &mut Vec<String>, msg: String) {
    if warnings.len() < 20 {
        warnings.push(msg);
    }
}

fn walk_source(dir: &Path, accept: AcceptRule, out: &mut Vec<PathBuf>, warnings: &mut Vec<String>) {
    let entries = match fs::read_dir(dir) {
        Ok(it) => it,
        Err(err) => {
            if err.kind() != std::io::ErrorKind::NotFound {
                push_warning(warnings, format!("{}: {err}", dir.display()));
            }
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                push_warning(warnings, format!("{}: {err}", dir.display()));
                continue;
            }
        };
        let path = entry.path();
        let ft = match entry.file_type() {
            Ok(t) => t,
            Err(err) => {
                push_warning(warnings, format!("{}: {err}", path.display()));
                continue;
            }
        };
        if ft.is_dir() {
            walk_source(&path, accept, out, warnings);
        } else if ft.is_file() && accept.matches(&path) {
            out.push(path);
        }
    }
}

fn scan_file(source: &SourceConfig, path: &Path, archive: &mut FileArchive) -> Result<bool, String> {
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    let size = meta.len() as i64;
    let mod_unix = file_mtime_unix(&meta);

    let mut changed = false;
    if archive.cursor.size > 0 && (size < archive.cursor.offset || size < archive.cursor.size) {
        // Discard prior contributions if the same path was truncated or recreated to prevent double counting.
        archive.events.clear();
        archive.seen.clear();
        archive.cursor = FileCursor::default();
        changed = true;
    }
    if size == archive.cursor.offset {
        archive.cursor.size = size;
        archive.cursor.mod_time_unix = mod_unix;
        return Ok(changed);
    }

    let mut file = File::open(path).map_err(|e| e.to_string())?;
    if archive.cursor.offset > 0 {
        file.seek(SeekFrom::Start(archive.cursor.offset as u64))
            .map_err(|e| e.to_string())?;
    }

    let mut reader = BufReader::with_capacity(128 * 1024, file);
    let mut offset = archive.cursor.offset;
    let mut model = archive.cursor.model.clone();
    let mut pending_compact = archive.cursor.pending_compact;
    let mut last_line_id = archive.cursor.last_line_id.clone();
    let mut line = Vec::new();

    loop {
        line.clear();
        let start = offset;
        let n = reader.read_until(b'\n', &mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if line.last() != Some(&b'\n') {
            offset = start;
            break;
        }
        offset += n as i64;
        let parsed = parse_line(source.agent, &line, &model, mod_unix);
        model = parsed.next_model;
        if source.agent == "pi"
            && !parsed.parent_id.is_empty()
            && !last_line_id.is_empty()
            && parsed.parent_id != last_line_id
        {
            // Pi /tree branch jump breaks the parent chain; treat as context switch/rewind rather than cooldown expiry.
            pending_compact = true;
        }
        if !parsed.line_id.is_empty() {
            last_line_id = parsed.line_id;
        }
        if parsed.compacted {
            pending_compact = true;
        }
        if let Some(mut ev) = parsed.event {
            let duplicate = !parsed.dedup_key.is_empty() && archive.seen.contains_key(&parsed.dedup_key);
            if !duplicate {
                if !parsed.dedup_key.is_empty() {
                    archive.seen.insert(parsed.dedup_key, true);
                }
                if pending_compact && ev.usage.total_tokens > 0 {
                    ev.compacted = true;
                    pending_compact = false;
                }
                archive.events.push(ev);
                changed = true;
            }
        }
    }

    if offset != archive.cursor.offset {
        changed = true;
    }
    archive.cursor = FileCursor {
        size,
        mod_time_unix: mod_unix,
        offset,
        model,
        pending_compact,
        last_line_id,
    };
    Ok(changed)
}

fn load_store(cfg: &RootTokenConfig) -> (Store, bool) {
    match load_json::<Store>(&cfg.store_path) {
        Some(store) if store.version == STORE_VERSION => (store, false),
        Some(_) => (
            Store {
                version: STORE_VERSION,
                updated_at_unix: 0,
                files: HashMap::new(),
            },
            true,
        ),
        None => (
            Store {
                version: STORE_VERSION,
                updated_at_unix: 0,
                files: HashMap::new(),
            },
            false,
        ),
    }
}

pub fn collect(cfg: &RootTokenConfig) -> Result<Snapshot, String> {
    let started = Instant::now();
    let (mut store, from_legacy) = load_store(cfg);
    let mut warnings = Vec::new();
    let mut changed = from_legacy || !cfg.store_path.exists();

    for source in &cfg.sources {
        let mut paths = Vec::new();
        walk_source(&source.root, source.accept, &mut paths, &mut warnings);
        paths.sort();
        for path in paths {
            let key = path.to_string_lossy().into_owned();
            let archive = store.files.entry(key).or_insert_with(|| FileArchive {
                agent: source.agent.to_owned(),
                session: session_for_file(source.agent, &path),
                cursor: FileCursor::default(),
                seen: HashMap::new(),
                events: Vec::new(),
            });
            match scan_file(source, &path, archive) {
                Ok(file_changed) => {
                    if file_changed {
                        changed = true;
                    }
                }
                Err(err) => push_warning(&mut warnings, format!("{}: {err}", path.display())),
            }
        }
    }

    store.updated_at_unix = now_unix();
    if changed && !cfg.store_path.as_os_str().is_empty() {
        save_json_atomic(&cfg.store_path, &store).map_err(|e| e.to_string())?;
    }

    let mut snapshot = build_snapshot(&store);
    snapshot.scan_duration_ms = started.elapsed().as_millis() as i64;
    snapshot.warnings = warnings;
    Ok(snapshot)
}

pub fn prompt_input_tokens(agent: &str, u: Usage) -> i64 {
    match agent {
        "codex" | "qoder" => u.input_tokens,
        _ => u.input_tokens + u.cache_read_tokens + u.cache_write_tokens,
    }
}

fn is_known_model_switch(prev_model: &str, curr_model: &str) -> bool {
    if prev_model.is_empty()
        || curr_model.is_empty()
        || prev_model == "unknown"
        || curr_model == "unknown"
    {
        return false;
    }
    prev_model != curr_model
}

fn survival_bucket_index(dt: i64) -> usize {
    match dt {
        ..60 => 0,
        60..180 => 1,
        180..300 => 2,
        300..600 => 3,
        600..1800 => 4,
        1800..3600 => 5,
        _ => 6,
    }
}

fn get_survival_bucket<'a>(
    out: &'a mut HashMap<(String, String, i64), SurvivalHour>,
    agent: &str,
    model: &str,
    ts: i64,
) -> &'a mut SurvivalHour {
    let hour = ts - (ts % 3600);
    out.entry((agent.to_owned(), model.to_owned(), hour))
        .or_insert_with(|| SurvivalHour {
            ts: hour,
            agent: agent.to_owned(),
            model: model.to_owned(),
            ..SurvivalHour::default()
        })
}

fn record_session_survival(
    agent: &str,
    raw_events: &[Event],
    out: &mut HashMap<(String, String, i64), SurvivalHour>,
) {
    if raw_events.len() < 2 {
        return;
    }
    let mut prev: Option<&Event> = None;
    for ev in raw_events {
        if ev.skip_survival || ev.usage.total_tokens <= 0 {
            continue;
        }
        let curr_prompt = prompt_input_tokens(agent, ev.usage);
        if curr_prompt <= 0 {
            continue;
        }
        if agent == "codex"
            && let Some(p) = prev
            && ev.usage == p.usage
        {
            continue;
        }
        let Some(p) = prev else {
            prev = Some(ev);
            continue;
        };

        let dt = ev.ts - p.ts;
        let prev_prompt = prompt_input_tokens(agent, p.usage);
        let prev_cr = p.usage.cache_read_tokens;
        let curr_cr = ev.usage.cache_read_tokens;
        let model = if ev.model.is_empty() {
            "unknown"
        } else {
            ev.model.as_str()
        };

        if dt >= 0 && prev_cr >= MIN_CACHE_READ_FOR_SURVIVAL {
            let is_miss = curr_cr == 0 || curr_cr * 2 < prev_cr;
            if is_known_model_switch(&p.model, &ev.model) {
                if is_miss {
                    get_survival_bucket(out, agent, model, ev.ts).switch_misses += 1;
                }
            } else if ev.compacted || (prev_prompt > 0 && curr_prompt * 100 < prev_prompt * 78) {
                if is_miss {
                    get_survival_bucket(out, agent, model, ev.ts).comp_misses += 1;
                }
            } else {
                let idx = survival_bucket_index(dt);
                if is_miss {
                    get_survival_bucket(out, agent, model, ev.ts).misses[idx] += 1;
                } else if curr_cr > 0 {
                    get_survival_bucket(out, agent, model, ev.ts).hits[idx] += 1;
                }
            }
        }
        prev = Some(ev);
    }
}

pub fn build_snapshot(store: &Store) -> Snapshot {
    let mut snapshot = Snapshot {
        generated_at_unix: now_unix(),
        data_source_info: "Local AI agent JSONL only · isolated from behavior audit · no network"
            .into(),
        ..Snapshot::default()
    };

    let mut agents: HashMap<String, AgentSummary> = HashMap::new();
    let mut models: HashMap<String, HashMap<String, ModelUsage>> = HashMap::new();
    let mut sessions: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut hours: HashMap<(String, String, i64), HourUsage> = HashMap::new();
    let mut survival_hours: HashMap<(String, String, i64), SurvivalHour> = HashMap::new();

    for file in store.files.values() {
        if file.events.is_empty() {
            continue;
        }
        let agent_entry = agents
            .entry(file.agent.clone())
            .or_insert_with(|| AgentSummary {
                agent: file.agent.clone(),
                ..AgentSummary::default()
            });
        agent_entry.files += 1;
        sessions
            .entry(file.agent.clone())
            .or_default()
            .insert(file.session.clone());
        let agent_models = models.entry(file.agent.clone()).or_default();

        for event in &file.events {
            agent_entry.calls += 1;
            agent_entry.usage.add(event.usage);
            snapshot.total_calls += 1;
            snapshot.totals.add(event.usage);
            if agent_entry.first_ts == 0 || event.ts < agent_entry.first_ts {
                agent_entry.first_ts = event.ts;
            }
            if event.ts > agent_entry.last_ts {
                agent_entry.last_ts = event.ts;
            }
            let model_name = if event.model.is_empty() {
                "unknown"
            } else {
                event.model.as_str()
            };
            let mu = agent_models
                .entry(model_name.to_owned())
                .or_insert_with(|| ModelUsage {
                    model: model_name.to_owned(),
                    calls: 0,
                    usage: Usage::default(),
                });
            mu.calls += 1;
            mu.usage.add(event.usage);

            let hour = event.ts - (event.ts % 3600);
            let hu = hours
                .entry((file.agent.clone(), model_name.to_owned(), hour))
                .or_insert_with(|| HourUsage {
                    ts: hour,
                    agent: file.agent.clone(),
                    model: model_name.to_owned(),
                    calls: 0,
                    usage: Usage::default(),
                });
            hu.calls += 1;
            hu.usage.add(event.usage);
        }
        record_session_survival(&file.agent, &file.events, &mut survival_hours);
    }

    for name in ["pi", "codex", "qoder", "agy", "kimi"] {
        let mut agent = agents.remove(name).unwrap_or_else(|| AgentSummary {
            agent: name.to_owned(),
            ..AgentSummary::default()
        });
        agent.sessions = sessions.get(name).map_or(0, BTreeSet::len);
        if let Some(m_map) = models.remove(name) {
            let mut list: Vec<ModelUsage> = m_map.into_values().collect();
            list.sort_by(|a, b| {
                b.usage
                    .total_tokens
                    .cmp(&a.usage.total_tokens)
                    .then_with(|| a.model.cmp(&b.model))
            });
            agent.models = list;
        }
        snapshot.agents.push(agent);
    }

    let mut timeline: Vec<HourUsage> = hours.into_values().collect();
    timeline.sort_by(|a, b| {
        a.ts.cmp(&b.ts)
            .then_with(|| a.agent.cmp(&b.agent))
            .then_with(|| a.model.cmp(&b.model))
    });
    snapshot.timeline = timeline;

    let mut survival: Vec<SurvivalHour> = survival_hours.into_values().collect();
    survival.sort_by(|a, b| {
        a.ts.cmp(&b.ts)
            .then_with(|| a.agent.cmp(&b.agent))
            .then_with(|| a.model.cmp(&b.model))
    });
    snapshot.survival = survival;
    snapshot
}

pub struct RootTokenService {
    cfg: RootTokenConfig,
    cached_json: Option<String>,
}

impl RootTokenService {
    pub fn new(cfg: RootTokenConfig) -> Self {
        Self {
            cfg,
            cached_json: None,
        }
    }

    pub fn summary_json(&mut self, force_refresh: bool) -> Result<String, String> {
        if !force_refresh && let Some(cached) = &self.cached_json {
            return Ok(cached.clone());
        }
        let snap = collect(&self.cfg)?;
        let json = serde_json::to_string(&snap).map_err(|e| e.to_string())?;
        self.cached_json = Some(json.clone());
        Ok(json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::Write;
    use tempfile::tempdir;

    const PI_USAGE: &str = r#"{"type":"message","id":"pi-1","timestamp":"2026-12-01T00:00:00Z","message":{"role":"assistant","model":"pi-model","responseId":"resp-pi-1","usage":{"input":100,"output":30,"cacheRead":20,"cacheWrite":5,"reasoning":10,"totalTokens":155}}}"#;

    #[test]
    fn source_token_semantics() {
        let pi = parse_line("pi", PI_USAGE.as_bytes(), "", 0);
        let ev = pi.event.unwrap();
        assert_eq!(ev.usage.total_tokens, 155);
        assert_eq!(ev.usage.thinking_tokens, 10);

        let codex_model = parse_line(
            "codex",
            br#"{"payload":{"thread_settings":{"model":"codex-model"}}}"#,
            "",
            0,
        );
        let codex = parse_line(
            "codex",
            br#"{"timestamp":"2026-12-01T00:00:00Z","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":200,"cached_input_tokens":120,"cache_write_input_tokens":0,"output_tokens":40,"reasoning_output_tokens":15,"total_tokens":240}}}}"#,
            &codex_model.next_model,
            0,
        );
        let ev = codex.event.unwrap();
        assert_eq!(ev.model, "codex-model");
        assert_eq!(ev.usage.total_tokens, 240);
        assert_eq!(ev.usage.cache_read_tokens, 120);

        let qoder = parse_line(
            "qoder",
            br#"{"timestamp":"2026-12-01T00:00:00Z","message":{"model":"qoder-model","usage":{"input_tokens":300,"cache_read_input_tokens":180,"cache_creation_input_tokens":20,"output_tokens":50,"request_id":"q-1"}}}"#,
            "",
            0,
        );
        assert_eq!(qoder.event.unwrap().usage.total_tokens, 350);

        let agy = parse_line(
            "agy",
            br#"{"step_index":7,"created_at":"2026-12-01T00:00:00Z","model":"agy-model","input_tokens":60,"cache_read_tokens":25,"output_tokens":15}"#,
            "",
            0,
        );
        assert_eq!(agy.event.unwrap().usage.total_tokens, 100);
        assert_eq!(agy.dedup_key, "7");
    }

    #[test]
    fn incremental_collection_and_truncation() {
        let root = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        let path = root.path().join("nested/session.jsonl");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let cfg = RootTokenConfig {
            store_path: store_dir.path().join("root-token-store.json"),
            sources: vec![SourceConfig {
                agent: "pi",
                root: root.path().to_path_buf(),
                accept: AcceptRule::SuffixJsonl,
            }],
        };

        fs::write(&path, format!("{PI_USAGE}\n{{\"type\":\"message\"")).unwrap();
        let first = collect(&cfg).unwrap();
        assert_eq!(first.total_calls, 1);
        assert_eq!(first.totals.total_tokens, 155);

        let second = r#"{"type":"message","id":"pi-2","timestamp":"2026-12-01T00:01:00Z","message":{"role":"assistant","model":"pi-model","responseId":"resp-pi-2","usage":{"input":10,"output":5,"totalTokens":15}}}"#;
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, "}}\n{second}").unwrap();
        drop(f);

        let second_snap = collect(&cfg).unwrap();
        assert_eq!(second_snap.total_calls, 2);
        assert_eq!(second_snap.totals.total_tokens, 170);

        let unchanged = collect(&cfg).unwrap();
        assert_eq!(unchanged.total_calls, 2);

        fs::write(&path, format!("{PI_USAGE}\n")).unwrap();
        let truncated = collect(&cfg).unwrap();
        assert_eq!(truncated.total_calls, 1);
        assert_eq!(truncated.totals.total_tokens, 155);
        assert_eq!(truncated.agents[0].sessions, 1);
        assert_eq!(truncated.timeline.len(), 1);
    }

    #[test]
    fn qoder_request_deduplication() {
        let line = "{\"timestamp\":\"2026-12-01T00:00:00Z\",\"message\":{\"model\":\"q\",\"usage\":{\"input_tokens\":10,\"output_tokens\":2,\"request_id\":\"same-request\"}}}\n";
        let root = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        fs::write(root.path().join("session.jsonl"), format!("{line}{line}")).unwrap();
        let snap = collect(&RootTokenConfig {
            store_path: store_dir.path().join("store.json"),
            sources: vec![SourceConfig {
                agent: "qoder",
                root: root.path().to_path_buf(),
                accept: AcceptRule::SuffixJsonl,
            }],
        })
        .unwrap();
        assert_eq!(snap.total_calls, 1);
        assert_eq!(snap.totals.total_tokens, 12);
    }

    #[test]
    fn kimi_usage_parsing_and_session_grouping() {
        let root = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        let dir = root.path().join("wd_demo_123/session_abc/agents/main");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wire.jsonl");
        let lines = concat!(
            r#"{"type":"context.apply_compaction","time":1785212703000}"#,
            "\n",
            r#"{"type":"usage.record","model":"kimi-code/k3","usage":{"inputOther":100,"output":20,"inputCacheRead":300,"inputCacheCreation":10},"usageScope":"turn","time":1785212703631}"#,
            "\n",
            r#"{"type":"context.append_loop_event","event":{"type":"step.end","usage":{"inputOther":100,"output":20,"inputCacheRead":300,"inputCacheCreation":10}},"time":1785212703654}"#,
            "\n"
        );
        fs::write(&path, lines).unwrap();
        let store_path = store_dir.path().join("store.json");
        let cfg = RootTokenConfig {
            store_path: store_path.clone(),
            sources: vec![SourceConfig {
                agent: "kimi",
                root: root.path().to_path_buf(),
                accept: AcceptRule::KimiWire,
            }],
        };
        let snap = collect(&cfg).unwrap();
        assert_eq!(snap.total_calls, 1);
        assert_eq!(snap.totals.total_tokens, 430);
        assert_eq!(snap.totals.cache_read_tokens, 300);
        assert_eq!(snap.timeline.len(), 1);
        assert_eq!(snap.timeline[0].ts, 1_785_212_700 - (1_785_212_700 % 3600));

        let (loaded, _) = load_store(&cfg);
        let archived = loaded.files.get(&path.to_string_lossy().into_owned()).unwrap();
        assert_eq!(archived.events.len(), 1);
        assert!(archived.events[0].compacted);

        assert_eq!(session_for_file("kimi", &path), "session_abc");
        assert_eq!(
            session_for_file(
                "kimi",
                &root.path().join("wd_demo_123/session_abc/agents/agent-0/wire.jsonl")
            ),
            "session_abc"
        );
        assert_eq!(
            prompt_input_tokens(
                "kimi",
                Usage {
                    input_tokens: 100,
                    cache_read_tokens: 300,
                    cache_write_tokens: 10,
                    ..Usage::default()
                }
            ),
            410
        );
    }

    #[test]
    fn survival_buckets_and_exclusion_rules() {
        let mut files = HashMap::new();
        files.insert(
            "pi-session.jsonl".into(),
            FileArchive {
                agent: "pi".into(),
                session: "s1".into(),
                events: vec![
                    Event {
                        ts: 1000,
                        model: "m-a".into(),
                        usage: usage_of(1000, 20000, 0, 100, 0, 21100),
                        compacted: false,
                        ..Event::default()
                    },
                    Event {
                        ts: 1015,
                        model: "m-a".into(),
                        usage: usage_of(500, 21000, 0, 100, 0, 21600),
                        compacted: false,
                        ..Event::default()
                    },
                    Event {
                        ts: 1018,
                        model: "m-a".into(),
                        usage: Usage::default(),
                        compacted: false,
                        ..Event::default()
                    },
                    Event {
                        ts: 1030,
                        model: "m-b".into(),
                        usage: usage_of(22000, 0, 0, 100, 0, 22100),
                        compacted: false,
                        ..Event::default()
                    },
                    Event {
                        ts: 1045,
                        model: "m-b".into(),
                        usage: usage_of(600, 22000, 0, 100, 0, 22700),
                        compacted: false,
                        ..Event::default()
                    },
                    Event {
                        ts: 1085,
                        model: "m-b".into(),
                        usage: usage_of(12000, 0, 0, 100, 0, 12100),
                        compacted: true,
                        ..Event::default()
                    },
                    Event {
                        ts: 1100,
                        model: "m-b".into(),
                        usage: usage_of(500, 12000, 0, 100, 0, 12600),
                        compacted: false,
                        ..Event::default()
                    },
                    Event {
                        ts: 1520,
                        model: "m-b".into(),
                        usage: usage_of(13000, 0, 0, 100, 0, 13100),
                        compacted: false,
                        ..Event::default()
                    },
                    Event {
                        ts: 1535,
                        model: "m-b".into(),
                        usage: usage_of(400, 13000, 0, 100, 0, 13500),
                        compacted: false,
                        ..Event::default()
                    },
                    Event {
                        ts: 1560,
                        model: "m-b".into(),
                        usage: usage_of(9000, 4000, 0, 100, 0, 13100),
                        compacted: false,
                        ..Event::default()
                    },
                ],
                ..FileArchive::default()
            },
        );
        files.insert(
            "codex-session.jsonl".into(),
            FileArchive {
                agent: "codex".into(),
                session: "s2".into(),
                events: vec![
                    Event {
                        ts: 2000,
                        model: "gpt-5".into(),
                        usage: usage_of(50000, 45000, 0, 100, 0, 50100),
                        compacted: false,
                        ..Event::default()
                    },
                    Event {
                        ts: 2004,
                        model: "gpt-5".into(),
                        usage: usage_of(50000, 45000, 0, 100, 0, 50100),
                        compacted: false,
                        ..Event::default()
                    },
                    Event {
                        ts: 2005,
                        model: "gpt-5".into(),
                        usage: usage_of(0, 0, 0, 50, 0, 50),
                        compacted: false,
                        ..Event::default()
                    },
                    Event {
                        ts: 2050,
                        model: "gpt-5".into(),
                        usage: usage_of(15000, 0, 0, 100, 0, 15100),
                        compacted: false,
                        ..Event::default()
                    },
                ],
                ..FileArchive::default()
            },
        );

        let snap = build_snapshot(&Store {
            version: 1,
            updated_at_unix: 0,
            files,
        });
        let by_key: HashMap<String, SurvivalHour> = snap
            .survival
            .into_iter()
            .map(|s| (format!("{}::{}", s.agent, s.model), s))
            .collect();
        let ma = &by_key["pi::m-a"];
        assert_eq!(ma.hits[0], 1);
        assert_eq!(ma.misses[0], 0);
        let mb = &by_key["pi::m-b"];
        assert_eq!(mb.switch_misses, 1);
        assert_eq!(mb.comp_misses, 1);
        assert_eq!(mb.misses[3], 1);
        assert_eq!(mb.misses[0], 1);
        let cg = &by_key["codex::gpt-5"];
        assert_eq!(cg.comp_misses, 1);
        assert_eq!(cg.misses[0], 0);
    }

    #[test]
    fn compaction_branch_jump_and_codex_dedup_parsing() {
        let root_codex = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        let codex_lines = concat!(
            r#"{"type":"session_meta","payload":{"thread_settings":{"model":"gpt-5"}}}"#,
            "\n",
            r#"{"timestamp":"2026-12-01T00:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":50000,"cached_input_tokens":40000,"output_tokens":100,"total_tokens":50100},"total_token_usage":{"input_tokens":50000,"cached_input_tokens":40000,"output_tokens":100,"total_tokens":50100}}}}"#,
            "\n",
            r#"{"timestamp":"2026-12-01T00:00:04Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":50000,"cached_input_tokens":40000,"output_tokens":100,"total_tokens":50100},"total_token_usage":{"input_tokens":50000,"cached_input_tokens":40000,"output_tokens":100,"total_tokens":50100}}}}"#,
            "\n",
            r#"{"timestamp":"2026-12-01T00:00:20Z","type":"response_item","payload":{"type":"compaction"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-01T00:00:30Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":45000,"cached_input_tokens":0,"output_tokens":100,"total_tokens":45100},"total_token_usage":{"input_tokens":95000,"cached_input_tokens":40000,"output_tokens":200,"total_tokens":95200}}}}"#,
            "\n"
        );
        fs::write(root_codex.path().join("rollout.jsonl"), codex_lines).unwrap();
        let snap = collect(&RootTokenConfig {
            store_path: store_dir.path().join("store-codex.json"),
            sources: vec![SourceConfig {
                agent: "codex",
                root: root_codex.path().to_path_buf(),
                accept: AcceptRule::SuffixJsonl,
            }],
        })
        .unwrap();
        assert_eq!(snap.total_calls, 2);
        assert_eq!(snap.survival.len(), 1);
        assert_eq!(snap.survival[0].comp_misses, 1);

        let root_pi = tempdir().unwrap();
        let pi_lines = concat!(
            r#"{"type":"message","id":"n1","timestamp":"2026-12-01T00:00:00Z","message":{"role":"assistant","model":"k3","usage":{"input":1000,"cacheRead":20000,"output":50,"totalTokens":21050}}}"#,
            "\n",
            r#"{"type":"message","id":"n2","parentId":"n1","timestamp":"2026-12-01T00:00:10Z","message":{"role":"assistant","model":"k3","usage":{"input":500,"cacheRead":21000,"output":50,"totalTokens":21550}}}"#,
            "\n",
            r#"{"type":"message","id":"n3","parentId":"n0","timestamp":"2026-12-01T00:00:25Z","message":{"role":"assistant","model":"k3","usage":{"input":20000,"cacheRead":0,"output":50,"totalTokens":20050}}}"#,
            "\n"
        );
        fs::write(root_pi.path().join("s.jsonl"), pi_lines).unwrap();
        let pi_snap = collect(&RootTokenConfig {
            store_path: store_dir.path().join("store-pi.json"),
            sources: vec![SourceConfig {
                agent: "pi",
                root: root_pi.path().to_path_buf(),
                accept: AcceptRule::SuffixJsonl,
            }],
        })
        .unwrap();
        assert_eq!(pi_snap.survival.len(), 1);
        assert_eq!(pi_snap.survival[0].hits[0], 1);
        assert_eq!(pi_snap.survival[0].comp_misses, 1);
        assert_eq!(pi_snap.survival[0].misses[0], 0);
    }

    #[test]
    fn codex_turn_context_model_persists_across_incremental_appends() {
        let root = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        let rollout = root.path().join("rollout-2026-06-01.jsonl");
        let cfg = RootTokenConfig {
            store_path: store_dir.path().join("store.json"),
            sources: vec![SourceConfig {
                agent: "codex",
                root: root.path().to_path_buf(),
                accept: AcceptRule::SuffixJsonl,
            }],
        };

        // Realistic Codex rollout shape: early unattributed event -> turn_context with payload.model -> token_count
        let initial = concat!(
            r#"{"timestamp":"2026-06-01T15:30:36Z","ordinal":1,"type":"session_meta","payload":{"session_id":"s-1","model_provider":"openai"}}"#,
            "\n",
            r#"{"timestamp":"2026-06-01T15:30:37Z","ordinal":2,"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":100,"cached_input_tokens":0,"output_tokens":10,"total_tokens":110},"total_token_usage":{"input_tokens":100,"cached_input_tokens":0,"output_tokens":10,"total_tokens":110}}}}"#,
            "\n",
            r#"{"timestamp":"2026-06-01T15:30:40Z","ordinal":3,"type":"turn_context","payload":{"turn_id":"t-1","cwd":"/workspace","model":"gpt-5.4"}}"#,
            "\n",
            r#"{"timestamp":"2026-06-01T15:30:45Z","ordinal":4,"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":8000,"cached_input_tokens":6000,"output_tokens":200,"total_tokens":8200},"total_token_usage":{"input_tokens":8100,"cached_input_tokens":6000,"output_tokens":210,"total_tokens":8310}}}}"#,
            "\n"
        );
        fs::write(&rollout, initial).unwrap();
        let first = collect(&cfg).unwrap();
        let codex = first.agents.iter().find(|a| a.agent == "codex").unwrap();
        let by_model: HashMap<&str, &ModelUsage> =
            codex.models.iter().map(|m| (m.model.as_str(), m)).collect();
        assert_eq!(by_model.get("unknown").map(|m| m.calls), Some(1));
        assert_eq!(by_model.get("gpt-5.4").map(|m| m.calls), Some(1));
        assert_eq!(
            by_model.get("gpt-5.4").map(|m| m.usage.total_tokens),
            Some(8200)
        );

        // Incremental append without repeating turn_context must keep "gpt-5.4" from saved cursor
        let appended = r#"{"timestamp":"2026-06-01T15:31:10Z","ordinal":5,"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":9000,"cached_input_tokens":7500,"output_tokens":150,"total_tokens":9150},"total_token_usage":{"input_tokens":17100,"cached_input_tokens":13500,"output_tokens":360,"total_tokens":17460}}}}"#;
        let mut f = OpenOptions::new().append(true).open(&rollout).unwrap();
        writeln!(f, "{appended}").unwrap();
        drop(f);

        let second = collect(&cfg).unwrap();
        let codex2 = second.agents.iter().find(|a| a.agent == "codex").unwrap();
        let by_model2: HashMap<&str, &ModelUsage> =
            codex2.models.iter().map(|m| (m.model.as_str(), m)).collect();
        assert_eq!(by_model2.get("gpt-5.4").map(|m| m.calls), Some(2));
        assert_eq!(
            by_model2.get("gpt-5.4").map(|m| m.usage.total_tokens),
            Some(17350)
        );
        assert!(second.survival.iter().any(|s| s.agent == "codex" && s.model == "gpt-5.4" && s.hits[0] == 1));
    }

    #[test]
    fn agy_checkpoints_and_pi_tool_results_inherit_session_model_without_false_survival_misses() {
        let root_agy = tempdir().unwrap();
        let root_pi = tempdir().unwrap();
        let store_dir = tempdir().unwrap();

        // 1. Modern agy transcript: PLANNER_RESPONSE followed by model-less CHECKPOINT
        let agy_modern = root_agy
            .path()
            .join("conv-modern/.system_generated/logs/transcript_full.jsonl");
        fs::create_dir_all(agy_modern.parent().unwrap()).unwrap();
        fs::write(
            &agy_modern,
            concat!(
                r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-25T01:00:00Z","model":"gemini-4-neon-xhigh","input_tokens":2000,"cache_read_tokens":10000,"output_tokens":300}"#,
                "\n",
                r#"{"step_index":2,"type":"CHECKPOINT","created_at":"2026-12-25T01:00:20Z","input_tokens":1500,"cache_read_tokens":11000,"output_tokens":200}"#,
                "\n"
            ),
        )
        .unwrap();

        // 2. Legacy agy transcript with zero model fields anywhere stays "unknown" for token totals
        let agy_legacy = root_agy
            .path()
            .join("conv-legacy/.system_generated/logs/transcript_full.jsonl");
        fs::create_dir_all(agy_legacy.parent().unwrap()).unwrap();
        fs::write(
            &agy_legacy,
            "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-10-09T03:00:37Z\",\"input_tokens\":1000,\"cache_read_tokens\":0,\"output_tokens\":100}\n",
        )
        .unwrap();

        // 3. Pi session: model_change -> assistant (cacheRead 20000) -> subagent toolResult (no model, cacheRead 0) -> assistant (cacheRead 21000)
        let pi_file = root_pi.path().join("session.jsonl");
        fs::write(
            &pi_file,
            concat!(
                r#"{"type":"model_change","id":"mc-1","timestamp":"2026-10-22T01:48:06Z","provider":"deepseek","modelId":"deepseek-flash"}"#,
                "\n",
                r#"{"type":"message","id":"m-1","parentId":"mc-1","timestamp":"2026-10-22T01:48:10Z","message":{"role":"assistant","model":"deepseek-flash","responseId":"r-1","usage":{"input":1000,"cacheRead":20000,"output":100,"totalTokens":21100}}}"#,
                "\n",
                r#"{"type":"message","id":"m-2","parentId":"m-1","timestamp":"2026-10-22T01:48:25Z","message":{"role":"toolResult","toolName":"get_subagent_result","usage":{"input":50000,"cacheRead":0,"output":2000,"totalTokens":52000}}}"#,
                "\n",
                r#"{"type":"message","id":"m-3","parentId":"m-2","timestamp":"2026-10-22T01:48:40Z","message":{"role":"assistant","model":"deepseek-flash","responseId":"r-3","usage":{"input":1200,"cacheRead":21000,"output":120,"totalTokens":22320}}}"#,
                "\n"
            ),
        )
        .unwrap();

        let snap = collect(&RootTokenConfig {
            store_path: store_dir.path().join("store.json"),
            sources: vec![
                SourceConfig {
                    agent: "agy",
                    root: root_agy.path().to_path_buf(),
                    accept: AcceptRule::AgyTranscript,
                },
                SourceConfig {
                    agent: "pi",
                    root: root_pi.path().to_path_buf(),
                    accept: AcceptRule::SuffixJsonl,
                },
            ],
        })
        .unwrap();

        let agy = snap.agents.iter().find(|a| a.agent == "agy").unwrap();
        let agy_models: HashMap<&str, &ModelUsage> =
            agy.models.iter().map(|m| (m.model.as_str(), m)).collect();
        assert_eq!(agy_models.get("gemini-4-neon-xhigh").map(|m| m.calls), Some(2));
        assert_eq!(
            agy_models
                .get("gemini-4-neon-xhigh")
                .map(|m| m.usage.total_tokens),
            Some(25000)
        );
        assert_eq!(agy_models.get("unknown").map(|m| m.calls), Some(1));

        let pi = snap.agents.iter().find(|a| a.agent == "pi").unwrap();
        assert_eq!(pi.models.len(), 1);
        assert_eq!(pi.models[0].model, "deepseek-flash");
        assert_eq!(pi.models[0].calls, 3);
        assert_eq!(pi.models[0].usage.total_tokens, 95420);

        let pi_surv = snap
            .survival
            .iter()
            .find(|s| s.agent == "pi" && s.model == "deepseek-flash")
            .unwrap();
        assert_eq!(pi_surv.hits[0], 1);
        assert_eq!(pi_surv.misses[0], 0);
    }

    #[test]
    fn outdated_v1_store_invalidates_stale_cursors_and_rescans_real_models() {
        let root = tempdir().unwrap();
        let store_dir = tempdir().unwrap();
        let rollout = root.path().join("rollout.jsonl");
        let content = concat!(
            r#"{"timestamp":"2026-06-01T15:30:40Z","type":"turn_context","payload":{"model":"gpt-5.4"}}"#,
            "\n",
            r#"{"timestamp":"2026-06-01T15:30:45Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":4000,"cached_input_tokens":3000,"output_tokens":100,"total_tokens":4100}}}}"#,
            "\n"
        );
        fs::write(&rollout, content).unwrap();
        let len = content.len() as i64;
        let key = rollout.to_string_lossy().into_owned();
        let store_path = store_dir.path().join("root-token-store.json");

        // Pre-seed a v1 store whose cursor already reached EOF with a stale "unknown" event
        let stale_v1 = serde_json::json!({
            "version": 1,
            "updatedAtUnix": 1766000000,
            "files": {
                (key): {
                    "agent": "codex",
                    "session": "rollout",
                    "cursor": { "size": len, "modTimeUnix": 1766000000, "offset": len },
                    "events": [{
                        "ts": 1748791845,
                        "model": "unknown",
                        "usage": {
                            "inputTokens": 4000,
                            "cacheReadTokens": 3000,
                            "cacheWriteTokens": 0,
                            "outputTokens": 100,
                            "thinkingTokens": 0,
                            "totalTokens": 4100
                        }
                    }]
                }
            }
        });
        fs::write(&store_path, serde_json::to_vec(&stale_v1).unwrap()).unwrap();

        let cfg = RootTokenConfig {
            store_path: store_path.clone(),
            sources: vec![SourceConfig {
                agent: "codex",
                root: root.path().to_path_buf(),
                accept: AcceptRule::SuffixJsonl,
            }],
        };

        let upgraded = collect(&cfg).unwrap();
        let codex = upgraded.agents.iter().find(|a| a.agent == "codex").unwrap();
        assert_eq!(codex.models.len(), 1);
        assert_eq!(codex.models[0].model, "gpt-5.4");
        assert_eq!(codex.models[0].calls, 1);
        assert_eq!(codex.models[0].usage.total_tokens, 4100);

        let persisted: Value =
            serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
        assert_eq!(persisted.get("version").and_then(Value::as_i64), Some(2));

        // Second run must be idempotent without double-counting
        let second = collect(&cfg).unwrap();
        assert_eq!(second.total_calls, 1);
        assert_eq!(second.totals.total_tokens, 4100);
    }
}
