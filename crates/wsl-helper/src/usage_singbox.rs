use crate::usage_audit::FileCursor;
use crate::usage_risk::{classify_domain, compact_line};
use crate::usage_time::{file_mtime_unix, null_as_default, parse_singbox_ts_unix};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SingBoxWindow {
    #[serde(default)]
    pub minute_ts: i64,
    #[serde(default)]
    pub first_ts: i64,
    #[serde(default)]
    pub last_ts: i64,
    #[serde(default)]
    pub outbound: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub count: usize,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_non_compliant: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SingBoxErrorEvent {
    #[serde(default, rename = "ts")]
    pub timestamp: i64,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SingBoxDomainStat {
    pub host: String,
    pub outbound: String,
    pub category: String,
    pub count: usize,
    pub last_ts: i64,
    pub is_non_compliant: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SingBoxStore {
    #[serde(default)]
    pub cursor: FileCursor,
    #[serde(default, deserialize_with = "null_as_default")]
    pub windows: HashMap<String, SingBoxWindow>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub errors: Vec<SingBoxErrorEvent>,
    #[serde(default)]
    pub last_iface: String,
}

#[derive(Debug, Clone, Default)]
pub struct SingBoxSummary {
    pub enabled: bool,
    pub total_conns: usize,
    pub non_compliant_count: usize,
    pub anthropic_conns: usize,
    pub browser_conns: usize,
    pub error_count: usize,
    pub last_iface: String,
    pub domains: Vec<SingBoxDomainStat>,
    pub windows: Vec<SingBoxWindow>,
    pub alerts: Vec<SingBoxErrorEvent>,
}

fn strip_ansi(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            i += 2;
            while i < bytes.len() && !(bytes[i] >= 0x40 && bytes[i] <= 0x7e) {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_singbox_line(clean: &str) -> Option<(i64, &str, &str)> {
    if clean.len() < 27 || clean.as_bytes()[25] != b' ' {
        return None;
    }
    let ts_unix = parse_singbox_ts_unix(&clean[..25])?;
    let after_ts = &clean[26..];
    let (lvl, mut rest) = after_ts.split_once(' ')?;
    if !matches!(lvl, "INFO" | "WARN" | "ERROR" | "DEBUG" | "FATAL") {
        return None;
    }
    if let Some(after_open) = rest.strip_prefix('[')
        && let Some((inside, tail)) = after_open.split_once("] ")
        && let Some((digits, _)) = inside.split_once(' ')
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        rest = tail;
    }
    Some((ts_unix, lvl, rest))
}

fn parse_sb_outbound(rest: &str) -> Option<(&str, &str, &str, &str)> {
    let after_prefix = rest.strip_prefix("outbound/")?;
    let (proto, after_proto) = after_prefix.split_once('[')?;
    if proto.is_empty() {
        return None;
    }
    let (tag, after_tag) = after_proto.split_once("]: outbound connection to ")?;
    if tag.is_empty() || tag.contains(']') {
        return None;
    }
    let (host, after_host) = after_tag.split_once(':')?;
    if host.is_empty() || host.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let port_end = after_host
        .bytes()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if port_end == 0 {
        return None;
    }
    Some((proto, tag, host, &after_host[..port_end]))
}

fn parse_sb_iface(rest: &str) -> Option<&str> {
    let after = rest.strip_prefix("network: updated default interface ")?;
    let end = after
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        .count();
    if end == 0 {
        None
    } else {
        Some(&after[..end])
    }
}

/// Scans an optional sing-box log file incrementally.
/// Returns `(enabled, changed)`.
pub fn scan_singbox_log(
    log_path: Option<&Path>,
    expected_tag: Option<&str>,
    store: &mut SingBoxStore,
) -> (bool, bool) {
    let Some(log_path) = log_path else {
        return (false, false);
    };
    let Ok(meta) = fs::metadata(log_path) else {
        return (false, false);
    };
    if meta.is_dir() {
        return (false, false);
    }

    let cur = store.cursor.clone();
    let size = meta.len() as i64;
    let mod_unix = file_mtime_unix(&meta);
    if cur.size == size && cur.mod_time_unix == mod_unix && cur.offset == size {
        return (true, false);
    }
    let offset = if size < cur.offset { 0 } else { cur.offset };
    let Ok(mut file) = File::open(log_path) else {
        return (false, false);
    };
    if offset > 0 && file.seek(SeekFrom::Start(offset as u64)).is_err() {
        return (true, false);
    }

    let mut reader = BufReader::with_capacity(128 * 1024, file);
    let mut cur_offset = offset;
    let mut changed = false;
    let mut raw_line = Vec::new();

    loop {
        raw_line.clear();
        let Ok(n) = reader.read_until(b'\n', &mut raw_line) else {
            break;
        };
        if n == 0 || raw_line.last() != Some(&b'\n') {
            break;
        }
        cur_offset += n as i64;
        let text = String::from_utf8_lossy(&raw_line);
        let stripped = strip_ansi(&text);
        let clean = stripped.trim();
        let Some((ts_unix, lvl, rest)) = parse_singbox_line(clean) else {
            continue;
        };

        if let Some((proto, tag, host_raw, port)) = parse_sb_outbound(rest) {
            let host = host_raw.to_ascii_lowercase();
            let outbound = format!("{proto}[{tag}]");
            let is_non_compliant = expected_tag.is_some_and(|expected| tag != expected);
            let min_ts = (ts_unix / 60) * 60;
            let w_key = format!("{min_ts}|{outbound}|{host}|{port}");
            let win = store
                .windows
                .entry(w_key)
                .or_insert_with(|| SingBoxWindow {
                    minute_ts: min_ts,
                    first_ts: ts_unix,
                    last_ts: ts_unix,
                    outbound: outbound.clone(),
                    host: host.clone(),
                    port: port.to_owned(),
                    category: classify_domain(&host).to_owned(),
                    count: 0,
                    is_non_compliant,
                });
            win.count += 1;
            if ts_unix < win.first_ts {
                win.first_ts = ts_unix;
            }
            if ts_unix > win.last_ts {
                win.last_ts = ts_unix;
            }
            if is_non_compliant {
                let expected = expected_tag.unwrap_or_default();
                store.errors.push(SingBoxErrorEvent {
                    timestamp: ts_unix,
                    level: "CRITICAL".into(),
                    kind: "non_compliant_outbound".into(),
                    message: format!(
                        "Non-compliant outbound ({outbound}, expected [{expected}]) -> {host}:{port}"
                    ),
                });
            }
            changed = true;
        } else if let Some(iface) = parse_sb_iface(rest) {
            store.last_iface = iface.to_owned();
            changed = true;
        } else if matches!(lvl, "ERROR" | "WARN" | "FATAL") {
            let kind = if rest.starts_with("network:") {
                "network"
            } else {
                "connection"
            };
            store.errors.push(SingBoxErrorEvent {
                timestamp: ts_unix,
                level: lvl.to_owned(),
                kind: kind.to_owned(),
                message: compact_line(rest),
            });
            if store.errors.len() > 400 {
                let drop_count = store.errors.len() - 400;
                store.errors.drain(..drop_count);
            }
            changed = true;
        }
    }

    store.cursor = FileCursor {
        size,
        mod_time_unix: mod_unix,
        offset: cur_offset,
    };
    (true, changed || cur_offset != cur.offset)
}

pub fn summarize(enabled: bool, store: &SingBoxStore) -> SingBoxSummary {
    if !enabled {
        return SingBoxSummary::default();
    }
    let mut dom_map: HashMap<String, SingBoxDomainStat> = HashMap::new();
    let mut windows = Vec::with_capacity(store.windows.len());
    let mut total_conns = 0usize;
    let mut non_compliant_count = 0usize;
    let mut anthropic_conns = 0usize;
    let mut browser_conns = 0usize;

    for w in store.windows.values() {
        windows.push(w.clone());
        total_conns += w.count;
        if w.is_non_compliant {
            non_compliant_count += w.count;
        }
        if w.category == "anthropic" {
            anthropic_conns += w.count;
        } else if w.category == "browser_cdn" {
            browser_conns += w.count;
        }
        let dk = format!("{}|{}", w.host, w.outbound);
        let entry = dom_map.entry(dk).or_insert_with(|| SingBoxDomainStat {
            host: w.host.clone(),
            outbound: w.outbound.clone(),
            category: w.category.clone(),
            count: 0,
            last_ts: 0,
            is_non_compliant: w.is_non_compliant,
        });
        entry.count += w.count;
        if w.last_ts > entry.last_ts {
            entry.last_ts = w.last_ts;
        }
    }
    windows.sort_by(|a, b| b.last_ts.cmp(&a.last_ts));

    let mut domains: Vec<SingBoxDomainStat> = dom_map.into_values().collect();
    domains.sort_by(|a, b| {
        b.is_non_compliant
            .cmp(&a.is_non_compliant)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.host.cmp(&b.host))
    });

    let mut alerts = store.errors.clone();
    alerts.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));

    SingBoxSummary {
        enabled: true,
        total_conns,
        non_compliant_count,
        anthropic_conns,
        browser_conns,
        error_count: store.errors.len(),
        last_iface: store.last_iface.clone(),
        domains,
        windows,
        alerts,
    }
}
