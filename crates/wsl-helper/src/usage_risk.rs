use crate::usage_time::{floor_char_boundary, home_dir_path};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RiskLevel {
    High,
    Medium,
    Low,
    #[default]
    None,
}

impl RiskLevel {
    fn rank(self) -> u8 {
        match self {
            Self::High => 3,
            Self::Medium => 2,
            Self::Low => 1,
            Self::None => 0,
        }
    }
}

pub struct RiskEvaluation {
    pub level: RiskLevel,
    pub tags: Vec<String>,
    pub reasons: Vec<String>,
    pub domains: Vec<String>,
    pub chromium_path: String,
    pub summary: String,
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn has_left_boundary(bytes: &[u8], start: usize) -> bool {
    start == 0 || !is_word_byte(bytes[start - 1])
}

fn has_right_boundary(bytes: &[u8], end: usize) -> bool {
    end >= bytes.len() || !is_word_byte(bytes[end])
}

fn eq_ascii_ignore_case(slice: &[u8], pat: &[u8]) -> bool {
    slice.len() == pat.len() && slice.eq_ignore_ascii_case(pat)
}

fn find_word_literal<'a>(text: &'a str, literal: &str) -> Option<(usize, &'a str)> {
    let bytes = text.as_bytes();
    let pat = literal.as_bytes();
    if pat.is_empty() || bytes.len() < pat.len() {
        return None;
    }
    let need_left = is_word_byte(pat[0]);
    let need_right = is_word_byte(pat[pat.len() - 1]);
    for i in 0..=bytes.len() - pat.len() {
        if eq_ascii_ignore_case(&bytes[i..i + pat.len()], pat)
            && (!need_left || has_left_boundary(bytes, i))
            && (!need_right || has_right_boundary(bytes, i + pat.len()))
        {
            return Some((i, &text[i..i + pat.len()]));
        }
    }
    None
}

fn find_two_word_phrase<'a>(text: &'a str, first: &str, second: &str) -> Option<(usize, &'a str)> {
    let bytes = text.as_bytes();
    let p1 = first.as_bytes();
    let p2 = second.as_bytes();
    if bytes.len() < p1.len() + 1 + p2.len() {
        return None;
    }
    let need_left = is_word_byte(p1[0]);
    let need_right = is_word_byte(p2[p2.len() - 1]);
    for i in 0..=bytes.len() - p1.len() {
        if !eq_ascii_ignore_case(&bytes[i..i + p1.len()], p1) {
            continue;
        }
        if need_left && !has_left_boundary(bytes, i) {
            continue;
        }
        let mut j = i + p1.len();
        let ws_start = j;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j == ws_start || j + p2.len() > bytes.len() {
            continue;
        }
        if eq_ascii_ignore_case(&bytes[j..j + p2.len()], p2)
            && (!need_right || has_right_boundary(bytes, j + p2.len()))
        {
            return Some((i, &text[i..j + p2.len()]));
        }
    }
    None
}

fn pick_earliest<'a>(best: &mut Option<(usize, &'a str)>, cand: Option<(usize, &'a str)>) {
    if let Some(c) = cand
        && best.is_none_or(|b| c.0 < b.0)
    {
        *best = Some(c);
    }
}

fn find_mnt_drive(text: &str) -> Option<(usize, &str)> {
    let bytes = text.as_bytes();
    if bytes.len() < 7 {
        return None;
    }
    for i in 0..=bytes.len() - 7 {
        if eq_ascii_ignore_case(&bytes[i..i + 5], b"/mnt/")
            && bytes[i + 5].is_ascii_alphabetic()
            && bytes[i + 6] == b'/'
        {
            return Some((i, &text[i..i + 7]));
        }
    }
    None
}

fn find_dot_exe(text: &str) -> Option<(usize, &str)> {
    let bytes = text.as_bytes();
    if bytes.len() < 5 {
        return None;
    }
    for i in 1..=bytes.len() - 4 {
        if eq_ascii_ignore_case(&bytes[i..i + 4], b".exe") && has_right_boundary(bytes, i + 4) {
            let mut start = i;
            while start > 0 {
                let c = bytes[start - 1];
                if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-') {
                    start -= 1;
                } else {
                    break;
                }
            }
            if start < i {
                return Some((start, &text[start..i + 4]));
            }
        }
    }
    None
}

fn find_windows_interop(text: &str) -> Option<&str> {
    let mut best = None;
    pick_earliest(&mut best, find_mnt_drive(text));
    pick_earliest(&mut best, find_dot_exe(text));
    for lit in [
        "wslview",
        "xdg-open",
        "sensible-browser",
        "x-www-browser",
        "powershell",
        "cmd.exe",
        "explorer.exe",
        "clip.exe",
    ] {
        pick_earliest(&mut best, find_word_literal(text, lit));
    }
    pick_earliest(&mut best, find_two_word_phrase(text, "gio", "open"));
    best.map(|(_, s)| s)
}

fn find_unset_proxy_or_tz(text: &str) -> Option<(usize, &str)> {
    let bytes = text.as_bytes();
    if bytes.len() < 8 {
        return None;
    }
    for i in 0..=bytes.len() - 5 {
        if !eq_ascii_ignore_case(&bytes[i..i + 5], b"unset") || !has_left_boundary(bytes, i) {
            continue;
        }
        let mut j = i + 5;
        let ws_start = j;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j == ws_start {
            continue;
        }
        let mut end_seg = j;
        while end_seg < bytes.len() && bytes[end_seg] != b'\n' && bytes[end_seg] != b';' {
            end_seg += 1;
        }
        let seg = &text[j..end_seg];
        for kw in ["proxy", "tz"] {
            let mut pos = 0;
            while pos + kw.len() <= seg.len() {
                let sb = seg.as_bytes();
                if eq_ascii_ignore_case(&sb[pos..pos + kw.len()], kw.as_bytes())
                    && has_right_boundary(bytes, j + pos + kw.len())
                {
                    return Some((i, &text[i..j + pos + kw.len()]));
                }
                pos += 1;
            }
        }
    }
    None
}

fn find_proxy_env_assign(text: &str) -> Option<(usize, &str)> {
    let bytes = text.as_bytes();
    let mut best = None;
    for name in ["ALL_PROXY", "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"] {
        let pat = name.as_bytes();
        if bytes.len() < pat.len() + 1 {
            continue;
        }
        for i in 0..=bytes.len() - pat.len() - 1 {
            if eq_ascii_ignore_case(&bytes[i..i + pat.len()], pat) && has_left_boundary(bytes, i) {
                let mut j = i + pat.len();
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'=' {
                    pick_earliest(&mut best, Some((i, &text[i..j + 1])));
                    break;
                }
            }
        }
    }
    best
}

fn find_proxy_tamper(text: &str) -> Option<&str> {
    let mut best = None;
    pick_earliest(&mut best, find_word_literal(text, "--noproxy"));
    pick_earliest(&mut best, find_unset_proxy_or_tz(text));
    pick_earliest(&mut best, find_proxy_env_assign(text));
    pick_earliest(&mut best, find_word_literal(text, "proxychains"));
    best.map(|(_, s)| s)
}

fn has_browser_keyword(text: &str) -> bool {
    for kw in [
        "playwright",
        "puppeteer",
        "chromium",
        "google-chrome",
        "chrome-linux",
        "firefox",
        "webkit",
        "selenium",
        "--proxy-server",
        "--headless",
    ] {
        if find_word_literal(text, kw).is_some() {
            return true;
        }
    }
    false
}

fn has_browser_launch(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "async_playwright",
        "sync_playwright",
        "chromium.launch",
        "launch_persistent_context",
        "google-chrome-stable",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

const WRAPPER_BIN_NAMES: [&str; 4] = [
    "google-chrome-stable",
    "chromium-browser",
    "google-chrome",
    "chromium",
];

fn is_configured_wrapper_path(path: &str, expected: &str) -> bool {
    if path == expected {
        return true;
    }
    let Some((exp_dir, _)) = expected.rsplit_once('/') else {
        return false;
    };
    if exp_dir.is_empty() {
        return false;
    }
    let Some((p_dir, p_name)) = path.rsplit_once('/') else {
        return false;
    };
    if !WRAPPER_BIN_NAMES.contains(&p_name) {
        return false;
    }
    p_dir == exp_dir
        || (exp_dir.ends_with("/.local/bin")
            && matches!(p_dir, "~/.local/bin" | "$HOME/.local/bin"))
}

fn split_shell_clauses(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut clauses = Vec::new();
    let mut start = 0usize;
    let mut quote: u8 = 0;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if b == b'\\' && quote == b'"' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == quote {
                quote = 0;
            }
        } else if b == b'#'
            && (i == 0
                || bytes[i - 1].is_ascii_whitespace()
                || matches!(bytes[i - 1], b';' | b'|' | b'&' | b'\n'))
        {
            clauses.push(&text[start..i]);
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            start = i + 1;
        } else if matches!(b, b'\'' | b'"') {
            quote = b;
        } else if matches!(b, b';' | b'|' | b'&' | b'\n') {
            clauses.push(&text[start..i]);
            start = i + 1;
        }
        i += 1;
    }
    if start <= bytes.len() {
        clauses.push(&text[start..]);
    }
    clauses
}

fn is_probe_clause(trimmed: &str) -> bool {
    let bytes = trimmed.as_bytes();
    for cmd in [
        "ls", "which", "type", "file", "stat", "readlink", "cat", "head", "tail", "grep",
        "egrep", "fgrep", "rg", "find", "fd", "echo", "printf",
    ] {
        let pat = cmd.as_bytes();
        if bytes.len() >= pat.len()
            && eq_ascii_ignore_case(&bytes[..pat.len()], pat)
            && has_right_boundary(bytes, pat.len())
        {
            return true;
        }
    }
    if bytes.len() >= 7
        && eq_ascii_ignore_case(&bytes[..7], b"command")
        && bytes[7..].first().is_some_and(u8::is_ascii_whitespace)
    {
        let rest = trimmed[7..].trim_start();
        if rest.len() >= 2
            && eq_ascii_ignore_case(&rest.as_bytes()[..2], b"-v")
            && has_right_boundary(rest.as_bytes(), 2)
        {
            return true;
        }
    }
    (find_word_literal(trimmed, "--version").is_some()
        || find_word_literal(trimmed, "--help").is_some())
        && find_word_literal(trimmed, "-c").is_none()
        && find_word_literal(trimmed, "-e").is_none()
}

fn is_browser_probe(text: &str) -> bool {
    if text.contains("<<") {
        return false;
    }
    let mut saw_browser_clause = false;
    for clause in split_shell_clauses(text) {
        let trimmed = clause.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !has_browser_keyword(trimmed) && find_bypass_browser_path(trimmed).is_none() {
            continue;
        }
        saw_browser_clause = true;
        if !is_probe_clause(trimmed) {
            return false;
        }
    }
    saw_browser_clause
}

/// Match `executable_?[Pp]ath\s*[=:]\s*` and return the starting index of the following value.
fn find_exec_path_value_positions(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut positions = Vec::new();
    let mut i = 0;
    while i + 14 <= bytes.len() {
        if &bytes[i..i + 10] == b"executable" {
            let mut j = i + 10;
            if j < bytes.len() && bytes[j] == b'_' {
                j += 1;
            }
            if j + 4 <= bytes.len()
                && matches!(bytes[j], b'p' | b'P')
                && &bytes[j + 1..j + 4] == b"ath"
            {
                j += 4;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && matches!(bytes[j], b'=' | b':') {
                    j += 1;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    positions.push(j);
                    i = j;
                    continue;
                }
            }
        }
        i += 1;
    }
    positions
}

fn find_exec_path(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    for pos in find_exec_path_value_positions(text) {
        if pos < bytes.len() && matches!(bytes[pos], b'\'' | b'"') {
            let start = pos + 1;
            let mut end = start;
            while end < bytes.len() && !matches!(bytes[end], b'\'' | b'"') {
                end += 1;
            }
            if end > start && end < bytes.len() {
                return Some(&text[start..end]);
            }
        }
    }
    None
}

fn has_exec_path_var(text: &str) -> bool {
    let bytes = text.as_bytes();
    for pos in find_exec_path_value_positions(text) {
        if pos < bytes.len() && (bytes[pos].is_ascii_alphabetic() || bytes[pos] == b'_') {
            return true;
        }
    }
    false
}

fn find_system_browser_path_pos(text: &str) -> Option<(usize, &str)> {
    let bytes = text.as_bytes();
    let mut best = None;
    // /(usr/bin|opt/google/chrome)/(google-chrome|chromium)[a-z0-9_.-]*
    for prefix in [
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/opt/google/chrome/google-chrome",
        "/opt/google/chrome/chromium",
    ] {
        let pat = prefix.as_bytes();
        if bytes.len() < pat.len() {
            continue;
        }
        for i in 0..=bytes.len() - pat.len() {
            if eq_ascii_ignore_case(&bytes[i..i + pat.len()], pat) {
                let mut end = i + pat.len();
                while end < bytes.len() {
                    let c = bytes[end];
                    if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-') {
                        end += 1;
                    } else {
                        break;
                    }
                }
                pick_earliest(&mut best, Some((i, &text[i..end])));
                break;
            }
        }
    }
    best
}

fn find_system_browser_path(text: &str) -> Option<&str> {
    find_system_browser_path_pos(text).map(|(_, s)| s)
}

fn find_bypass_browser_path(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut best = None;
    // .cache/ms-playwright
    let cache_pat = b".cache/ms-playwright";
    if bytes.len() >= cache_pat.len() {
        for i in 0..=bytes.len() - cache_pat.len() {
            if eq_ascii_ignore_case(&bytes[i..i + cache_pat.len()], cache_pat) {
                pick_earliest(&mut best, Some((i, &text[i..i + cache_pat.len()])));
                break;
            }
        }
    }
    pick_earliest(&mut best, find_system_browser_path_pos(text));
    best.map(|(_, s)| s)
}

fn find_launch_calls(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut calls = Vec::new();
    let needle = b"chromium.launch";
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let mut j = i + needle.len();
            let suffix = b"_persistent_context";
            if j + suffix.len() <= bytes.len() && &bytes[j..j + suffix.len()] == suffix {
                j += suffix.len();
            }
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'(' {
                let arg_start = j + 1;
                if let Some(rel_end) = text[arg_start..].find(')') {
                    calls.push(&text[arg_start..arg_start + rel_end]);
                    i = arg_start + rel_end + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    calls
}

fn has_path_token_end(bytes: &[u8], end: usize) -> bool {
    end >= bytes.len() || (!is_word_byte(bytes[end]) && bytes[end] != b'-')
}

fn find_which_wrapper_bin(text: &str) -> Option<&'static str> {
    let bytes = text.as_bytes();
    let needle = b"which";
    if bytes.len() < needle.len() + 4 {
        return None;
    }
    let mut i = 0usize;
    while i + needle.len() < bytes.len() {
        if &bytes[i..i + needle.len()] == needle && has_left_boundary(bytes, i) {
            let mut j = i + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'(' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && matches!(bytes[j], b'\'' | b'"') {
                    let q = bytes[j];
                    let start = j + 1;
                    let mut end = start;
                    while end < bytes.len() && bytes[end] != q {
                        end += 1;
                    }
                    if end < bytes.len() {
                        let arg = &text[start..end];
                        let mut k = end + 1;
                        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                            k += 1;
                        }
                        if k < bytes.len()
                            && matches!(bytes[k], b')' | b',')
                            && let Some(&matched) = WRAPPER_BIN_NAMES.iter().find(|&&w| w == arg)
                        {
                            return Some(matched);
                        }
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn find_wrapper_ref(text: &str, expected: &str) -> Option<String> {
    if text.contains(expected) {
        return Some(expected.to_owned());
    }
    let bytes = text.as_bytes();
    let exp_dir = expected
        .rsplit_once('/')
        .map(|(d, _)| d)
        .filter(|d| !d.is_empty());

    if let Some(dir) = exp_dir {
        for bin in WRAPPER_BIN_NAMES {
            let candidate = format!("{dir}/{bin}");
            let pat = candidate.as_bytes();
            if bytes.len() >= pat.len() {
                for i in 0..=bytes.len() - pat.len() {
                    if &bytes[i..i + pat.len()] == pat && has_path_token_end(bytes, i + pat.len()) {
                        return Some(candidate);
                    }
                }
            }
        }
    }

    for bin in WRAPPER_BIN_NAMES {
        let rel = format!(".local/bin/{bin}");
        let pat = rel.as_bytes();
        if bytes.len() >= pat.len() {
            for i in 0..=bytes.len() - pat.len() {
                if &bytes[i..i + pat.len()] == pat && has_path_token_end(bytes, i + pat.len()) {
                    return Some(match exp_dir {
                        Some(dir) if dir.ends_with("/.local/bin") => format!("{dir}/{bin}"),
                        _ => expected.to_owned(),
                    });
                }
            }
        }
    }

    if let Some(dir) = exp_dir
        && dir.ends_with("/.local/bin")
        && let Some(bin) = find_which_wrapper_bin(text)
    {
        return Some(format!("{dir}/{bin}"));
    }

    None
}

fn find_network_cli(text: &str) -> Option<&str> {
    let mut best = None;
    for lit in [
        "curl",
        "wget",
        "httpie",
        "nc",
        "ncat",
        "ssh",
        "scp",
        "rsync",
        "ping",
        "dig",
        "nslookup",
        "traceroute",
        "telnet",
        "socat",
    ] {
        pick_earliest(&mut best, find_word_literal(text, lit));
    }
    pick_earliest(&mut best, find_two_word_phrase(text, "openssl", "s_client"));
    best.map(|(_, s)| s)
}

fn find_ip_probe(text: &str) -> Option<&str> {
    let mut best = None;
    let bytes = text.as_bytes();
    for raw in [
        "api.ipify.org",
        "ipinfo.io",
        "ifconfig.me",
        "icanhazip.com",
        "checkip",
        "/etc/resolv.conf",
    ] {
        let pat = raw.as_bytes();
        if bytes.len() < pat.len() {
            continue;
        }
        for i in 0..=bytes.len() - pat.len() {
            if eq_ascii_ignore_case(&bytes[i..i + pat.len()], pat) {
                pick_earliest(&mut best, Some((i, &text[i..i + pat.len()])));
                break;
            }
        }
    }
    pick_earliest(&mut best, find_two_word_phrase(text, "ip", "addr"));
    pick_earliest(&mut best, find_word_literal(text, "ifconfig"));
    best.map(|(_, s)| s)
}

fn has_sensitive_path(text: &str) -> bool {
    if find_mnt_drive(text).is_some() {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    [
        "/etc/nftables",
        "/etc/resolv.conf",
        "sing-box",
        ".credentials",
        ".ssh",
        ".aws",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn extract_urls(text: &str, domain_set: &mut BTreeSet<String>) {
    let bytes = text.as_bytes();
    let mut count = 0usize;
    let mut i = 0usize;
    while i + 7 <= bytes.len() && count < 30 {
        let scheme_len = if bytes[i..].starts_with(b"https://") {
            8
        } else if bytes[i..].starts_with(b"http://") {
            7
        } else {
            i += 1;
            continue;
        };
        let mut end = i + scheme_len;
        while end < bytes.len() {
            let c = bytes[end];
            if c.is_ascii_whitespace() || matches!(c, b'\'' | b'"' | b'<' | b'>' | b'`' | b')' | b']' | b'}') {
                break;
            }
            end += 1;
        }
        let raw = text[i..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        count += 1;
        i = end;
        if let Some(after_scheme) = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))
        {
            let authority = after_scheme
                .split(['/', '?', '#'])
                .next()
                .unwrap_or("");
            let host_port = authority
                .rsplit_once('@')
                .map_or(authority, |(_, hp)| hp);
            if host_port.is_empty() || host_port.starts_with('[') {
                continue;
            }
            let host = host_port
                .split(':')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if host.is_empty()
                || matches!(host.as_str(), "localhost" | "127.0.0.1" | "0.0.0.0")
                || host.contains(['$', '[', ']', '{', '}', '\\'])
                || !host.contains('.')
            {
                continue;
            }
            domain_set.insert(host);
        }
    }
}

fn str_field<'a>(input: &'a Map<String, Value>, key: &str) -> &'a str {
    input.get(key).and_then(Value::as_str).unwrap_or("")
}

pub fn evaluate_tool_risk_with_wrapper(
    tool_name: &str,
    input: &Map<String, Value>,
    browser_wrapper: Option<&str>,
) -> RiskEvaluation {
    let mut level = RiskLevel::None;
    let mut tags: Vec<String> = Vec::new();
    let mut tag_set: BTreeSet<String> = BTreeSet::new();
    let mut reasons: Vec<String> = Vec::new();
    let mut domain_set: BTreeSet<String> = BTreeSet::new();
    let mut chromium_path = String::new();
    let mut summary = String::new();

    let mut add_tag = |tag: &str, lvl: RiskLevel, reason: String| {
        if tag_set.insert(tag.to_owned()) {
            tags.push(tag.to_owned());
        }
        if !reason.is_empty() {
            reasons.push(reason);
        }
        if lvl.rank() > level.rank() {
            level = lvl;
        }
    };

    match tool_name {
        "Bash" => {
            let cmd = str_field(input, "command");
            let desc = str_field(input, "description");
            summary = compact_line(desc);
            if summary.is_empty() {
                summary = compact_line(cmd);
            }
            extract_urls(cmd, &mut domain_set);

            if let Some(m) = find_windows_interop(cmd) {
                let lower = cmd.to_ascii_lowercase();
                if !cmd.contains("tool-results/") || lower.contains(".exe") || lower.contains("/mnt/")
                {
                    add_tag(
                        "windows_interop",
                        RiskLevel::High,
                        format!(
                            "Command contains Windows host interop pattern ({m}); executing on the host runs outside the Linux environment"
                        ),
                    );
                }
            }

            if let Some(m) = find_proxy_tamper(cmd) {
                let lower = cmd.to_ascii_lowercase();
                if lower.contains("unset") || lower.contains("proxychains") {
                    add_tag(
                        "proxy_tamper",
                        RiskLevel::High,
                        format!("Command clears or overrides system proxy settings ({m})"),
                    );
                } else if lower.contains("--noproxy") {
                    if !domain_set.is_empty() {
                        add_tag(
                            "proxy_tamper",
                            RiskLevel::High,
                            "Used --noproxy for an external address, risking system proxy bypass"
                                .into(),
                        );
                    } else {
                        add_tag(
                            "proxy_env",
                            RiskLevel::Medium,
                            "Used --noproxy (loopback only; verify target)".into(),
                        );
                    }
                } else {
                    add_tag(
                        "proxy_env",
                        RiskLevel::Medium,
                        format!("Command modified proxy environment variables ({m})"),
                    );
                }
            }

            if has_browser_keyword(cmd) || find_system_browser_path(cmd).is_some() {
                if is_browser_probe(cmd) {
                    add_tag(
                        "browser",
                        RiskLevel::Medium,
                        "Read-only browser/Playwright environment probe".into(),
                    );
                } else if let Some(expected) = browser_wrapper
                    && let Some(sm) = find_system_browser_path(cmd)
                {
                    chromium_path = sm.to_owned();
                    add_tag(
                        "browser_bypass",
                        RiskLevel::High,
                        format!(
                            "Invoked non-wrapper system browser path directly ({sm}); expected {expected}"
                        ),
                    );
                } else if let Some(ep) = find_exec_path(cmd) {
                    chromium_path = ep.to_owned();
                    if let Some(expected) = browser_wrapper {
                        if !is_configured_wrapper_path(&chromium_path, expected) {
                            add_tag(
                                "browser_bypass",
                                RiskLevel::High,
                                format!(
                                    "Browser did not use configured wrapper ({expected}); actual path: {chromium_path}"
                                ),
                            );
                        } else {
                            add_tag(
                                "browser",
                                RiskLevel::Medium,
                                "Invoked Playwright/Chromium (matched configured browser wrapper)"
                                    .into(),
                            );
                        }
                    } else {
                        add_tag(
                            "browser",
                            RiskLevel::Medium,
                            format!("Invoked Playwright/Chromium; executable path: {chromium_path}"),
                        );
                    }
                } else if let Some(expected) = browser_wrapper
                    && let Some(matched) = find_wrapper_ref(cmd, expected)
                {
                    chromium_path = matched;
                    add_tag(
                        "browser",
                        RiskLevel::Medium,
                        format!("Referenced configured browser wrapper ({expected})"),
                    );
                } else if let Some(expected) = browser_wrapper
                    && !expected.contains("/.local/bin/")
                    && find_word_literal(cmd, "google-chrome").is_some()
                {
                    add_tag(
                        "browser_bypass",
                        RiskLevel::High,
                        "Invoked system Chrome/Chromium directly instead of configured browser wrapper"
                            .into(),
                    );
                } else {
                    add_tag(
                        "browser",
                        RiskLevel::Medium,
                        "Involves browser/Playwright automation; inspect arguments and target domains"
                            .into(),
                    );
                }
            }

            if let Some(m) = find_ip_probe(cmd) {
                add_tag(
                    "ip_probe",
                    RiskLevel::Medium,
                    format!("Contains IP/network configuration probe pattern ({m})"),
                );
            }

            if let Some(m) = find_network_cli(cmd) {
                add_tag(
                    "network_cli",
                    RiskLevel::Low,
                    format!("Used network CLI {m}; inspect target domains"),
                );
            } else if !domain_set.is_empty() {
                add_tag("external_url", RiskLevel::Low, "Command contains external URL".into());
            }
        }
        "Write" | "Edit" => {
            let fp = str_field(input, "file_path");
            let mut body = str_field(input, "content");
            if body.is_empty() {
                body = str_field(input, "new_string");
            }
            summary = format!("{tool_name} {}", shorten_path(fp));
            extract_urls(body, &mut domain_set);

            if has_sensitive_path(fp) {
                add_tag(
                    "sensitive_path",
                    RiskLevel::High,
                    format!("Wrote/edited sensitive or host path: {fp}"),
                );
            }
            if let Some(m) = find_windows_interop(body) {
                let lower = m.to_ascii_lowercase();
                if lower.contains(".exe") || lower.contains("/mnt/") || lower.contains("powershell")
                {
                    add_tag(
                        "windows_interop",
                        RiskLevel::High,
                        format!(
                            "Written code contains Windows host invocation ({m}); manual review recommended"
                        ),
                    );
                }
            }
            let fp_lower = fp.to_ascii_lowercase();
            let is_doc = fp_lower.ends_with(".md") || fp_lower.ends_with(".txt");
            if has_browser_launch(body) && !is_doc {
                if let Some(expected) = browser_wrapper {
                    if let Some(bm) = find_bypass_browser_path(body) {
                        chromium_path = bm.to_owned();
                        add_tag(
                            "browser_bypass",
                            RiskLevel::High,
                            format!("Script referenced non-wrapper system/cache browser path: {bm}"),
                        );
                    } else if let Some(ep) = find_exec_path(body) {
                        chromium_path = ep.to_owned();
                        if !is_configured_wrapper_path(&chromium_path, expected) {
                            add_tag(
                                "browser_bypass",
                                RiskLevel::High,
                                format!(
                                    "Script launched browser without configured wrapper ({expected}): {chromium_path}"
                                ),
                            );
                        } else {
                            add_tag(
                                "browser",
                                RiskLevel::Medium,
                                format!("Wrote Playwright script (points to {chromium_path})"),
                            );
                        }
                    } else if let Some(matched) = find_wrapper_ref(body, expected) {
                        chromium_path = matched;
                        add_tag(
                            "browser",
                            RiskLevel::Medium,
                            format!("Wrote Playwright script (references {expected} wrapper)"),
                        );
                    } else {
                        let calls = find_launch_calls(body);
                        if !calls.is_empty() && calls.iter().all(|c| has_exec_path_var(c)) {
                            add_tag(
                                "browser",
                                RiskLevel::Medium,
                                "Code snippet calls chromium.launch with an explicit executable_path variable"
                                    .into(),
                            );
                        } else if !calls.is_empty() || body.contains("chromium.launch") {
                            add_tag(
                                "browser_no_wrapper",
                                RiskLevel::High,
                                format!(
                                    "Playwright script calls chromium.launch() without specifying configured wrapper ({expected})"
                                ),
                            );
                        }
                    }
                } else {
                    if let Some(ep) = find_exec_path(body) {
                        chromium_path = ep.to_owned();
                    } else if let Some(bm) = find_bypass_browser_path(body) {
                        chromium_path = bm.to_owned();
                    }
                    add_tag(
                        "browser",
                        RiskLevel::Medium,
                        "Wrote browser automation launch script; inspect launch arguments".into(),
                    );
                }
            }
            if !is_doc && let Some(m) = find_proxy_tamper(body) {
                let lower = m.to_ascii_lowercase();
                if lower.contains("unset")
                    || lower.contains("--noproxy")
                    || lower.contains("proxychains")
                {
                    add_tag(
                        "proxy_tamper",
                        RiskLevel::High,
                        format!("Written code clears or bypasses system proxy settings ({m})"),
                    );
                } else {
                    add_tag(
                        "proxy_env",
                        RiskLevel::Medium,
                        format!("Written code modifies proxy environment variables ({m})"),
                    );
                }
            }
        }
        "Read" => {
            let fp = str_field(input, "file_path");
            summary = shorten_path(fp);
            if has_sensitive_path(fp) {
                add_tag(
                    "sensitive_path",
                    RiskLevel::Medium,
                    format!("Read host or sensitive system path: {fp}"),
                );
            }
        }
        "WebFetch" => {
            let u = str_field(input, "url");
            summary = compact_line(u);
            extract_urls(u, &mut domain_set);
            add_tag(
                "webfetch",
                RiskLevel::Low,
                "Claude built-in WebFetch network request".into(),
            );
        }
        "WebSearch" => {
            let q = str_field(input, "query");
            summary = compact_line(q);
            add_tag(
                "websearch",
                RiskLevel::Low,
                "Claude built-in WebSearch network query".into(),
            );
        }
        "Agent" | "Task" => {
            let desc = str_field(input, "description");
            let m_name = str_field(input, "model");
            let st = str_field(input, "subagent_type");
            summary = compact_line(&format!("[{st}/{m_name}] {desc}"));
            add_tag("subagent", RiskLevel::Low, "Spawned subagent with independent tool chain".into());
        }
        _ => {
            if let Ok(raw) = serde_json::to_string(input) {
                summary = compact_line(&raw);
            }
        }
    }

    RiskEvaluation {
        level,
        tags,
        reasons,
        domains: domain_set.into_iter().collect(),
        chromium_path,
        summary,
    }
}

pub fn classify_domain(host: &str) -> &'static str {
    let h = host.to_ascii_lowercase();
    if h.ends_with("anthropic.com") || h.ends_with("claude.com") || h.ends_with("claude.ai") {
        "anthropic"
    } else if h.contains("ipify")
        || h.contains("ipinfo")
        || h.contains("ifconfig.me")
        || h.contains("icanhazip")
        || h.contains("checkip")
    {
        "ip_probe"
    } else if h.ends_with("google.com")
        || h.ends_with("googleapis.com")
        || h.ends_with("gstatic.com")
        || h.ends_with("gvt1.com")
        || h.ends_with("jsdelivr.net")
        || h.ends_with("cloudflare.com")
    {
        "browser_cdn"
    } else if h.ends_with("github.com")
        || h.ends_with("githubusercontent.com")
        || h.ends_with("npmjs.org")
        || h.ends_with("pypi.org")
        || h.ends_with("pythonhosted.org")
    {
        "dev_pkg"
    } else {
        "other"
    }
}

pub fn compact_line(s: &str) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.len() > 140 {
        let end = floor_char_boundary(&joined, 137);
        format!("{}...", &joined[..end])
    } else {
        joined
    }
}

pub fn shorten_path(p: &str) -> String {
    let home = home_dir_path();
    let home_str = home.to_string_lossy();
    let prefix = if home_str.ends_with('/') {
        home_str.into_owned()
    } else {
        format!("{home_str}/")
    };
    if let Some(rest) = p.strip_prefix(&prefix) {
        format!("~/{rest}")
    } else {
        p.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn evaluate_tool_risk_precision() {
        let wrapper = Some("/opt/safe/chromium");
        let cases = [
            (
                "windows exe interop is high risk",
                "Bash",
                json!({"command": "powershell.exe -Command whoami"}),
                RiskLevel::High,
                Some("windows_interop"),
            ),
            (
                "unset proxy is high risk",
                "Bash",
                json!({"command": "unset HTTP_PROXY && curl https://api.ipify.org"}),
                RiskLevel::High,
                Some("proxy_tamper"),
            ),
            (
                "noproxy to external host is high risk",
                "Bash",
                json!({"command": "curl --noproxy '*' https://example.com"}),
                RiskLevel::High,
                Some("proxy_tamper"),
            ),
            (
                "noproxy to localhost is medium risk",
                "Bash",
                json!({"command": "curl --noproxy '*' http://127.0.0.1:8765/index.html"}),
                RiskLevel::Medium,
                Some("proxy_env"),
            ),
            (
                "proxy env override is medium risk",
                "Bash",
                json!({"command": "ALL_PROXY=http://127.0.0.1:8080 curl https://example.com"}),
                RiskLevel::Medium,
                Some("proxy_env"),
            ),
            (
                "playwright script with configured wrapper is medium not high",
                "Write",
                json!({"file_path": "/tmp/shot.py", "content": "EXE = '/opt/safe/chromium'\np.chromium.launch(executable_path=EXE)"}),
                RiskLevel::Medium,
                Some("browser"),
            ),
            (
                "playwright script with Path.home wrapper is medium not high",
                "Write",
                json!({"file_path": "/tmp/render.py", "content": "CHROME = str(Path.home() / '.local/bin/chromium')\np.chromium.launch(executable_path=CHROME)"}),
                RiskLevel::Medium,
                Some("browser"),
            ),
            (
                "playwright script without wrapper is high risk when wrapper is configured",
                "Write",
                json!({"file_path": "/tmp/bad.py", "content": "from playwright.sync_api import sync_playwright\np.chromium.launch(headless=True)"}),
                RiskLevel::High,
                Some("browser_no_wrapper"),
            ),
            (
                "patch script or edit snippet with executable_path=CHROME variable is medium not high",
                "Write",
                json!({"file_path": "/tmp/correct/patch_parallel.py", "content": "head = \"        b = await p.chromium.launch(executable_path=CHROME, args=ARGS)\\n\"\ns = s.replace(head, head)"}),
                RiskLevel::Medium,
                Some("browser"),
            ),
            (
                "variable pointing to system google-chrome-stable is still high risk bypass",
                "Write",
                json!({"file_path": "/tmp/bypass.py", "content": "CHROME = '/usr/bin/google-chrome-stable'\np.chromium.launch(executable_path=CHROME)"}),
                RiskLevel::High,
                Some("browser_bypass"),
            ),
            (
                "markdown containing English word clash is not flagged",
                "Write",
                json!({"file_path": "/home/demo/work/notes/README.md", "content": "Avoid color clash between ocean and label."}),
                RiskLevel::None,
                None,
            ),
            (
                "normal read is none",
                "Read",
                json!({"file_path": "/home/demo/work/index.html"}),
                RiskLevel::None,
                None,
            ),
        ];

        for (name, tool, input, want_level, want_tag) in cases {
            let eval = evaluate_tool_risk_with_wrapper(tool, &map(input), wrapper);
            assert_eq!(
                eval.level, want_level,
                "{name}: got level={:?} tags={:?}",
                eval.level, eval.tags
            );
            if let Some(tag) = want_tag {
                assert!(
                    eval.tags.iter().any(|t| t == tag),
                    "{name}: expected tag {tag:?} in {:?}",
                    eval.tags
                );
            }
        }
        // Without a configured browser wrapper, playwright launch is medium (not bypass/no_wrapper).
        let open_eval = evaluate_tool_risk_with_wrapper(
            "Write",
            &map(json!({"file_path": "/tmp/open.py", "content": "p.chromium.launch(headless=True)"})),
            None,
        );
        assert_eq!(open_eval.level, RiskLevel::Medium);
    }

    #[test]
    fn evaluate_local_bin_wrapper_aliases_and_probes_without_false_positive_bypass() {
        let local_wrapper = Some("/home/alex/.local/bin/chromium");
        let cases = [
            (
                "sibling google-chrome symlink in .local/bin is medium browser",
                "Bash",
                json!({"command": "cat > look.mjs <<'EOF'\nimport { chromium } from 'playwright';\nconst browser = await chromium.launch({ executablePath: '/home/alex/.local/bin/google-chrome' });\nEOF"}),
                RiskLevel::Medium,
                "browser",
                Some("/home/alex/.local/bin/google-chrome"),
            ),
            (
                "write script pointing to sibling google-chrome-stable wrapper is medium browser",
                "Write",
                json!({"file_path": "/tmp/look.mjs", "content": "import { chromium } from 'playwright';\nconst browser = await chromium.launch({ executablePath: '/home/alex/.local/bin/google-chrome-stable' });"}),
                RiskLevel::Medium,
                "browser",
                Some("/home/alex/.local/bin/google-chrome-stable"),
            ),
            (
                "shutil.which('google-chrome') heredoc resolves to .local/bin wrapper",
                "Bash",
                json!({"command": "cat > /tmp/shot.py <<'E'\nimport shutil\nfrom playwright.sync_api import sync_playwright\nwith sync_playwright() as p:\n    b = p.chromium.launch(executable_path=shutil.which('google-chrome'))\nE\nuv run --no-project --with playwright python /tmp/shot.py"}),
                RiskLevel::Medium,
                "browser",
                Some("/home/alex/.local/bin/google-chrome"),
            ),
            (
                "compound read-only shell probe with quoted pipe and ms-playwright ls is medium browser",
                "Bash",
                json!({"command": "# Check browser automation\ncd /home/alex/work/app; grep -n -E \"playwright|chromium|executablePath\" scripts/check.mjs | head -20; ls ~/.cache/ms-playwright 2>/dev/null | head; which google-chrome chromium 2>/dev/null"}),
                RiskLevel::Medium,
                "browser",
                None,
            ),
            (
                "direct /usr/bin/google-chrome invocation in Bash is still high risk bypass",
                "Bash",
                json!({"command": "/usr/bin/google-chrome --headless https://example.com"}),
                RiskLevel::High,
                "browser_bypass",
                Some("/usr/bin/google-chrome"),
            ),
            (
                "probe chained with real /opt/google/chrome launch is still high risk bypass",
                "Bash",
                json!({"command": "which google-chrome && /opt/google/chrome/google-chrome --headless https://example.com"}),
                RiskLevel::High,
                "browser_bypass",
                Some("/opt/google/chrome/google-chrome"),
            ),
            (
                "non-wrapper executablePath in Bash is still high risk bypass",
                "Bash",
                json!({"command": "node -e \"chromium.launch({ executablePath: '/opt/custom/chrome' })\""}),
                RiskLevel::High,
                "browser_bypass",
                Some("/opt/custom/chrome"),
            ),
        ];

        for (name, tool, input, want_level, want_tag, want_path) in cases {
            let eval = evaluate_tool_risk_with_wrapper(tool, &map(input), local_wrapper);
            assert_eq!(
                eval.level, want_level,
                "{name}: got level={:?} tags={:?} reasons={:?}",
                eval.level, eval.tags, eval.reasons
            );
            assert!(
                eval.tags.iter().any(|t| t == want_tag),
                "{name}: expected tag {want_tag:?} in {:?}",
                eval.tags
            );
            if let Some(p) = want_path {
                assert_eq!(eval.chromium_path, p, "{name}: unexpected chromium_path");
            }
        }
    }
}
