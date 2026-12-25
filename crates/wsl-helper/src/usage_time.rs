use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Tolerates JSON `null` arrays or maps from legacy stores by restoring default values.
pub fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn file_mtime_unix(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn home_dir_path() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/root"))
}

/// Returns the local usage archive directory; defaults to `$HOME/.local/state/lightty/usage`
/// and can be overridden with `LIGHTTY_USAGE_DIR`.
pub fn default_usage_dir() -> PathBuf {
    if let Some(custom) = std::env::var_os("LIGHTTY_USAGE_DIR")
        && !custom.is_empty()
    {
        return PathBuf::from(custom);
    }
    home_dir_path().join(".local/state/lightty/usage")
}

/// Reads a local JSON archive file.
pub fn load_json<T: DeserializeOwned>(primary: &Path) -> Option<T> {
    let raw = fs::read(primary).ok()?;
    serde_json::from_slice::<T>(&raw).ok()
}

/// Atomically writes a JSON archive file with `0600` permissions.
pub fn save_json_atomic<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_vec(value).map_err(io::Error::other)?;
    let tmp = PathBuf::from(format!("{}.{}.tmp", path.display(), std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(&data)?;
    file.flush()?;
    drop(file);
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Converts a proleptic Gregorian civil date to UTC days since 1970-01-01 (Howard Hinnant algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let max_day = match month {
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if day > max_day {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month as i64;
    let d = day as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn parse_u32_digits(bytes: &[u8]) -> Option<u32> {
    let mut val = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val * 10 + u32::from(b - b'0');
    }
    Some(val)
}

fn parse_ymd_hms(date: &[u8], time: &[u8]) -> Option<i64> {
    if date.len() != 10 || time.len() != 8 {
        return None;
    }
    if date[4] != b'-' || date[7] != b'-' || time[2] != b':' || time[5] != b':' {
        return None;
    }
    let year = i64::from(parse_u32_digits(&date[0..4])?);
    let month = parse_u32_digits(&date[5..7])?;
    let day = parse_u32_digits(&date[8..10])?;
    let hour = parse_u32_digits(&time[0..2])?;
    let min = parse_u32_digits(&time[3..5])?;
    let sec = parse_u32_digits(&time[6..8])?;
    if hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    Some(days * 86_400 + i64::from(hour) * 3_600 + i64::from(min) * 60 + i64::from(sec))
}

/// Parses an RFC3339 / RFC3339Nano timestamp into UTC Unix seconds.
pub fn parse_rfc3339_unix(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    let base = parse_ymd_hms(&b[0..10], &b[11..19])?;
    let mut idx = 19;
    if idx < b.len() && b[idx] == b'.' {
        idx += 1;
        let frac_start = idx;
        while idx < b.len() && b[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx == frac_start {
            return None;
        }
    }
    if idx >= b.len() {
        return None;
    }
    let tz_offset_secs = match b[idx] {
        b'Z' | b'z' if idx + 1 == b.len() => 0i64,
        sign @ (b'+' | b'-') if idx + 6 == b.len() && b[idx + 3] == b':' => {
            let hh = i64::from(parse_u32_digits(&b[idx + 1..idx + 3])?);
            let mm = i64::from(parse_u32_digits(&b[idx + 4..idx + 6])?);
            if hh > 23 || mm > 59 {
                return None;
            }
            let secs = hh * 3_600 + mm * 60;
            if sign == b'+' { secs } else { -secs }
        }
        _ => return None,
    };
    Some(base - tz_offset_secs)
}

/// Parses a sing-box log timestamp prefix (`-0700 2026-01-02 15:04:05`) into UTC Unix seconds.
pub fn parse_singbox_ts_unix(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 25 || !matches!(b[0], b'+' | b'-') || b[5] != b' ' || b[16] != b' ' {
        return None;
    }
    let hh = i64::from(parse_u32_digits(&b[1..3])?);
    let mm = i64::from(parse_u32_digits(&b[3..5])?);
    if hh > 23 || mm > 59 {
        return None;
    }
    let tz_offset_secs = (hh * 3_600 + mm * 60) * if b[0] == b'+' { 1 } else { -1 };
    let base = parse_ymd_hms(&b[6..16], &b[17..25])?;
    Some(base - tz_offset_secs)
}

/// Finds the largest valid UTF-8 character boundary at or below `max_bytes`.
pub fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut i = max_bytes;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_and_singbox_timestamps_match_utc_epoch() {
        assert_eq!(parse_rfc3339_unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339_unix("2026-12-01T00:00:00Z"),
            Some(1_796_083_200)
        );
        assert_eq!(
            parse_rfc3339_unix("2026-12-01T08:00:00.987654321+08:00"),
            Some(1_796_083_200)
        );
        assert_eq!(
            parse_rfc3339_unix("2024-02-29T12:30:45-07:00"),
            Some(1_709_235_045)
        );
        assert_eq!(parse_rfc3339_unix("2025-02-29T00:00:00Z"), None);
        assert_eq!(
            parse_singbox_ts_unix("-0700 2026-12-01 00:00:00"),
            Some(1_796_083_200 + 7 * 3600)
        );
        assert_eq!(
            parse_singbox_ts_unix("+0800 2026-12-01 08:00:00"),
            Some(1_796_083_200)
        );
    }

    #[test]
    fn char_boundary_truncation_never_splits_utf8() {
        let text = "\u{20AC}\u{20AC}abc";
        assert_eq!(floor_char_boundary(text, 4), 3);
        assert_eq!(floor_char_boundary(text, 6), 6);
        assert_eq!(floor_char_boundary(text, 100), text.len());
    }
}
