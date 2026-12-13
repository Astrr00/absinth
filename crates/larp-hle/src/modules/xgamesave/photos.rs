//! Automatic local `.jpg` export for in-game Phone Camera and Photo Studio
//! photos stored inside `XGameSave` containers (`GA<flags_hex>_<uid>`).
//!
//! Full-resolution photos (`(flags & 0x800) == 0`) contain an unencrypted,
//! uncompressed RAGE `CPhotoBuffer` inside the `"Save Game Data"` blob:
//! - `0x000..0x170`: RAGE save header
//! - `0x170..0x180`: `total_size`, `json_offset`, `titl_offset`, `desc_offset` (LE `u32`)
//! - `0x180..0x184`: `b"JPEG"`
//! - `0x184..0x188`: `max_jpeg_size` (LE `u32`)
//! - `0x188..0x18C`: `actual_jpeg_size` (LE `u32`)
//! - `0x18C..`: verbatim raw JFIF/JPEG (`FF D8 FF ...`)
//! - `json_offset`: `b"JSON"` + `max_json_size` + UTF-8 metadata (`creat`, `uid`, `time`)
//! - last 4 bytes: `b"JEND"`
//!
//! Enabled by default; set `LARP_PHOTO_EXPORT=0` (`false`/`off`) to opt out.
//! All export I/O is strictly best-effort and atomic — errors are logged and
//! never fail or mutate any `XGameSave` operation or existing `.jpg` file.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use super::layout::linked;

/// Blob name inside a photo `XGameSave` container that holds the `CPhotoBuffer`.
pub(super) const PHOTO_BLOB_NAME: &str = "Save Game Data";

const OFF_JSON_OFFSET: usize = 0x174;
const OFF_JPEG_MAGIC: usize = 0x180;
const OFF_MAX_JPEG_SIZE: usize = 0x184;
const OFF_ACTUAL_JPEG_SIZE: usize = 0x188;
const OFF_JPEG_DATA: usize = 0x18C;
const TAIL_LEN: usize = 4;
const THUMBNAIL_FLAG: u32 = 0x800;

/// Parsed full-resolution in-game photo ready for atomic export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExtractedPhoto<'a> {
    pub(super) filename: String,
    pub(super) jpeg: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExportOutcome {
    Exported,
    AlreadyExists,
}

/// Whether automatic local photo export is enabled (`LARP_PHOTO_EXPORT`).
/// Enabled by default; disabled when trimmed value is `0`, `false`, or `off`.
pub(super) fn enabled() -> bool {
    enabled_from(std::env::var("LARP_PHOTO_EXPORT").ok().as_deref())
}

fn enabled_from(raw: Option<&str>) -> bool {
    !matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "false" | "off")
    )
}

/// Parses a `GA<flags_hex>_<uid>` container name, returning `(flags, uid_str)`
/// ONLY for full-resolution photos (`(flags & 0x800) == 0`). Thumbnails
/// (`(flags & 0x800) != 0`) and non-photo save containers return `None`.
fn parse_full_photo_container(container_name: &str) -> Option<(u32, &str)> {
    let rest = container_name.strip_prefix("GA")?;
    let (flags_hex, uid) = rest.split_once('_')?;
    if flags_hex.is_empty() || flags_hex.len() > 8 || uid.is_empty() {
        return None;
    }
    let flags = u32::from_str_radix(flags_hex, 16).ok()?;
    if (flags & THUMBNAIL_FLAG) != 0 {
        return None;
    }
    let uid_digits = uid.strip_prefix('-').unwrap_or(uid);
    if uid_digits.is_empty() || !uid_digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((flags, uid))
}

/// Fast filter for container names belonging to full-resolution photo saves.
pub(super) fn is_full_photo_container(container_name: &str) -> bool {
    parse_full_photo_container(container_name).is_some()
}

fn read_u32_le(buf: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

/// Extracts a verified full-resolution JPEG and deterministic sanitized
/// filename from an `XGameSave` `"Save Game Data"` blob.
pub(super) fn extract_full_photo<'a>(
    container_name: &str,
    blob: &'a [u8],
) -> Option<ExtractedPhoto<'a>> {
    let (_, container_uid) = parse_full_photo_container(container_name)?;
    if blob.len() < OFF_JPEG_DATA + 4 + TAIL_LEN {
        return None;
    }
    if blob.get(OFF_JPEG_MAGIC..OFF_JPEG_MAGIC + 4) != Some(b"JPEG") {
        return None;
    }
    if !blob.ends_with(b"JEND") {
        return None;
    }

    let max_jpeg_size = read_u32_le(blob, OFF_MAX_JPEG_SIZE)? as usize;
    let actual_jpeg_size = read_u32_le(blob, OFF_ACTUAL_JPEG_SIZE)? as usize;
    if actual_jpeg_size < 4 || actual_jpeg_size > max_jpeg_size {
        return None;
    }
    let jpeg_end = OFF_JPEG_DATA.checked_add(actual_jpeg_size)?;
    if jpeg_end > blob.len() - TAIL_LEN {
        return None;
    }

    let jpeg = &blob[OFF_JPEG_DATA..jpeg_end];
    if !jpeg.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return None;
    }

    let meta = parse_json_metadata(blob, jpeg_end);
    let filename = build_filename(container_name, container_uid, &meta);
    Some(ExtractedPhoto { filename, jpeg })
}

#[derive(Default)]
struct PhotoMeta {
    creat: Option<u64>,
    time: Option<CivilTime>,
    uid: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CivilTime {
    year: u32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

impl CivilTime {
    fn valid(self) -> bool {
        (1970..=9999).contains(&self.year)
            && (1..=12).contains(&self.month)
            && (1..=31).contains(&self.day)
            && self.hour <= 23
            && self.minute <= 59
            && self.second <= 59
    }

    /// Converts a Unix timestamp (seconds since 1970-01-01T00:00:00Z) to UTC
    /// calendar components using Howard Hinnant's civil-from-days algorithm.
    fn from_unix_secs(secs: u64) -> Option<Self> {
        if secs == 0 {
            return None;
        }
        let days = (secs / 86_400) as i64;
        let rem = (secs % 86_400) as u32;
        let z = days.checked_add(719_468)?;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u64; // [0, 146096]
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // [0, 399]
        let y = (yoe as i64) + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
        let mp = (5 * doy + 2) / 153; // [0, 11]
        let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
        let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
        let year = y + i64::from(m <= 2);
        let ct = CivilTime {
            year: u32::try_from(year).ok()?,
            month: m as u32,
            day: d as u32,
            hour: rem / 3600,
            minute: (rem % 3600) / 60,
            second: rem % 60,
        };
        ct.valid().then_some(ct)
    }
}

fn parse_json_metadata(blob: &[u8], jpeg_end: usize) -> PhotoMeta {
    let Some(json_off) = read_u32_le(blob, OFF_JSON_OFFSET).map(|v| v as usize) else {
        return PhotoMeta::default();
    };
    let body_end = blob.len().saturating_sub(TAIL_LEN);
    if json_off < jpeg_end || json_off.saturating_add(8) > body_end {
        return PhotoMeta::default();
    }
    if blob.get(json_off..json_off + 4) != Some(b"JSON") {
        return PhotoMeta::default();
    }
    let Some(max_json_size) = read_u32_le(blob, json_off + 4).map(|v| v as usize) else {
        return PhotoMeta::default();
    };
    let start = json_off + 8;
    let end = start.saturating_add(max_json_size).min(body_end);
    let raw = &blob[start..end];
    let nul = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let Ok(json) = std::str::from_utf8(&raw[..nul]) else {
        return PhotoMeta::default();
    };

    let creat = find_json_u64(json, "creat").filter(|&v| v > 0);
    let uid = find_json_token(json, "uid");
    let time = find_json_object(json, "time").and_then(|obj| {
        let ct = CivilTime {
            year: u32::try_from(find_json_u64(obj, "year")?).ok()?,
            month: u32::try_from(find_json_u64(obj, "month")?).ok()?,
            day: u32::try_from(find_json_u64(obj, "day")?).ok()?,
            hour: u32::try_from(find_json_u64(obj, "hour")?).ok()?,
            minute: u32::try_from(find_json_u64(obj, "minute")?).ok()?,
            second: u32::try_from(find_json_u64(obj, "second")?).ok()?,
        };
        ct.valid().then_some(ct)
    });

    PhotoMeta { creat, time, uid }
}

/// Finds the value slice immediately following a top-level `"<key>"\s*:` in a
/// JSON object, skipping string contents and nested objects/arrays.
fn find_json_value<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let bytes = json.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'"' => {
                let str_start = i + 1;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        break;
                    }
                    i += 1;
                }
                if i >= bytes.len() {
                    break;
                }
                let quoted = &json[str_start..i];
                i += 1; // past closing quote
                if depth == 1 {
                    let mut j = i;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b':' {
                        j += 1;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if quoted == key {
                            return Some(&json[j..]);
                        }
                        i = j;
                    }
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}

fn find_json_u64(json: &str, key: &str) -> Option<u64> {
    let rest = find_json_value(json, key)?;
    let end = rest
        .bytes()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if end == 0 {
        return None;
    }
    rest[..end].parse::<u64>().ok()
}

fn find_json_token(json: &str, key: &str) -> Option<String> {
    let rest = find_json_value(json, key)?;
    if let Some(after_quote) = rest.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = after_quote.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(esc) = chars.next() {
                    out.push(esc);
                }
            } else if c == '"' {
                break;
            } else {
                out.push(c);
            }
        }
        return (!out.is_empty()).then_some(out);
    }
    let end = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
        .count();
    (end > 0).then(|| rest[..end].to_owned())
}

fn find_json_object<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let rest = find_json_value(json, key)?;
    if !rest.starts_with('{') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
        } else {
            match b {
                b'"' => in_str = true,
                b'{' => depth += 1,
                b'}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(&rest[..=i]);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn sanitize_token(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(48)
        .collect()
}

fn build_filename(container_name: &str, container_uid: &str, meta: &PhotoMeta) -> String {
    let timestamp = meta
        .creat
        .and_then(CivilTime::from_unix_secs)
        .or(meta.time);
    let uid = meta
        .uid
        .as_deref()
        .map(sanitize_token)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| sanitize_token(container_uid));

    if let Some(ts) = timestamp
        && !uid.is_empty()
    {
        return format!(
            "GTA6_{:04}{:02}{:02}_{:02}{:02}{:02}_{uid}.jpg",
            ts.year, ts.month, ts.day, ts.hour, ts.minute, ts.second
        );
    }

    let safe_container = sanitize_token(container_name);
    if safe_container.is_empty() {
        "GTA6_photo.jpg".to_owned()
    } else {
        format!("GTA6_{safe_container}.jpg")
    }
}

/// Atomically writes `jpeg` to `photos_dir/<filename>` without ever overwriting
/// an existing file.
pub(super) fn write_photo_atomic(
    photos_dir: &Path,
    filename: &str,
    jpeg: &[u8],
) -> io::Result<ExportOutcome> {
    if photos_dir.as_os_str().is_empty()
        || filename.is_empty()
        || filename.contains(['/', '\\', ':'])
        || filename.contains("..")
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid photo export path",
        ));
    }
    if let Ok(meta) = fs::symlink_metadata(photos_dir)
        && linked(&meta)
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "photos directory is a reparse point",
        ));
    }
    fs::create_dir_all(photos_dir)?;
    let dir_meta = fs::symlink_metadata(photos_dir)?;
    if !dir_meta.is_dir() || linked(&dir_meta) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "photos directory is not a regular directory",
        ));
    }

    let dest = photos_dir.join(filename);
    match fs::symlink_metadata(&dest) {
        Ok(_) => return Ok(ExportOutcome::AlreadyExists),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let tmp = photos_dir.join(format!(".{filename}.{}.{seq}.tmp", std::process::id()));

    let write_res = (|| -> io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(jpeg)?;
        file.sync_all()
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }

    // Prefer hard_link + remove_file so publishing fails atomically with
    // AlreadyExists rather than clobbering an existing file on Windows.
    match fs::hard_link(&tmp, &dest) {
        Ok(()) => {
            let _ = fs::remove_file(&tmp);
            Ok(ExportOutcome::Exported)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let _ = fs::remove_file(&tmp);
            Ok(ExportOutcome::AlreadyExists)
        }
        Err(_) => {
            // Fallback for volumes without hard links (e.g., exFAT/FAT32).
            if fs::symlink_metadata(&dest).is_ok() {
                let _ = fs::remove_file(&tmp);
                Ok(ExportOutcome::AlreadyExists)
            } else {
                match fs::rename(&tmp, &dest) {
                    Ok(()) => Ok(ExportOutcome::Exported),
                    Err(e) => {
                        let _ = fs::remove_file(&tmp);
                        if fs::symlink_metadata(&dest).is_ok() {
                            Ok(ExportOutcome::AlreadyExists)
                        } else {
                            Err(e)
                        }
                    }
                }
            }
        }
    }
}

/// Best-effort export of one committed photo container blob. Never panics or
/// propagates errors to `XGameSave`.
pub(super) fn try_export_blob(
    photos_dir: &Path,
    container_name: &str,
    blob: &[u8],
) -> Option<ExportOutcome> {
    let extracted = extract_full_photo(container_name, blob)?;
    match write_photo_atomic(photos_dir, &extracted.filename, extracted.jpeg) {
        Ok(outcome) => {
            if outcome == ExportOutcome::Exported {
                tracing::info!(
                    file = %extracted.filename,
                    bytes = extracted.jpeg.len(),
                    "photo export: saved in-game photo"
                );
            }
            Some(outcome)
        }
        Err(e) => {
            tracing::warn!(
                error = %e,
                container = %container_name,
                "photo export: could not write exported JPEG (XGameSave unaffected)"
            );
            None
        }
    }
}

#[cfg(test)]
pub(super) fn make_test_photo_blob(jpeg: &[u8], json: Option<&str>) -> Vec<u8> {
    let max_jpeg = jpeg.len().max(0x40);
    let json_bytes = json.unwrap_or("").as_bytes();
    let max_json = json_bytes.len().max(0x20);
    let json_off = OFF_JPEG_DATA + max_jpeg;
    let titl_off = json_off + 8 + max_json;
    let desc_off = titl_off + 8;
    let total_size = desc_off + 8 + TAIL_LEN;

    let mut blob = vec![0u8; total_size];
    // Save type = 5 (Photo) at +0x08
    blob[0x08..0x0C].copy_from_slice(&5u32.to_le_bytes());
    blob[0x170..0x174].copy_from_slice(&(total_size as u32).to_le_bytes());
    blob[0x174..0x178].copy_from_slice(&(json_off as u32).to_le_bytes());
    blob[0x178..0x17C].copy_from_slice(&(titl_off as u32).to_le_bytes());
    blob[0x17C..0x180].copy_from_slice(&(desc_off as u32).to_le_bytes());
    blob[OFF_JPEG_MAGIC..OFF_JPEG_MAGIC + 4].copy_from_slice(b"JPEG");
    blob[OFF_MAX_JPEG_SIZE..OFF_MAX_JPEG_SIZE + 4].copy_from_slice(&(max_jpeg as u32).to_le_bytes());
    blob[OFF_ACTUAL_JPEG_SIZE..OFF_ACTUAL_JPEG_SIZE + 4]
        .copy_from_slice(&(jpeg.len() as u32).to_le_bytes());
    blob[OFF_JPEG_DATA..OFF_JPEG_DATA + jpeg.len()].copy_from_slice(jpeg);

    if json.is_some() {
        blob[json_off..json_off + 4].copy_from_slice(b"JSON");
        blob[json_off + 4..json_off + 8].copy_from_slice(&(max_json as u32).to_le_bytes());
        blob[json_off + 8..json_off + 8 + json_bytes.len()].copy_from_slice(json_bytes);
    }
    blob[titl_off..titl_off + 4].copy_from_slice(b"TITL");
    blob[desc_off..desc_off + 4].copy_from_slice(b"DESC");
    blob[total_size - TAIL_LEN..].copy_from_slice(b"JEND");
    blob
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::xgamesave::legacy_tests::Fixture;

    const SAMPLE_JPEG: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0xFF,
        0xD9,
    ];

    #[test]
    fn env_opt_out_defaults_on_and_honors_disable_words() {
        for on in [None, Some(""), Some("1"), Some("true"), Some("on"), Some("yes")] {
            assert!(enabled_from(on), "{on:?}");
        }
        for off in [Some("0"), Some(" 0 "), Some("false"), Some("FALSE"), Some("off"), Some(" Off ")]
        {
            assert!(!enabled_from(off), "{off:?}");
        }
    }

    #[test]
    fn container_filter_accepts_full_photos_and_rejects_thumbnails_and_saves() {
        for full in ["GA400_1", "GA401_987654", "GA000_0", "GA7ff_42", "GA40a_-12"] {
            assert!(is_full_photo_container(full), "should accept {full}");
        }
        for rejected in [
            "GA800_1",
            "GA801_987654",
            "GAfff_42",
            "SARC0001",
            "PGTA60000",
            "GA_1",
            "GA400_",
            "GA400_abc",
            "ga400_1",
        ] {
            assert!(!is_full_photo_container(rejected), "should reject {rejected}");
        }
    }

    #[test]
    fn extracts_full_photo_with_json_timestamp_and_sanitizes_uid() {
        // 2026-03-15 14:25:36 UTC = 1773584736
        let json = r#"{"uid":"../bad:42","creat":1773584736,"width":960,"height":400}"#;
        let blob = make_test_photo_blob(SAMPLE_JPEG, Some(json));
        let extracted = extract_full_photo("GA401_42", &blob).unwrap();
        assert_eq!(extracted.jpeg, SAMPLE_JPEG);
        assert_eq!(extracted.filename, "GTA6_20260315_142536_bad42.jpg");

        // Fallback to `time` object when `creat` is absent.
        let json_time =
            r#"{"uid":77,"time":{"year":2026,"month":12,"day":13,"hour":9,"minute":8,"second":7}}"#;
        let blob_time = make_test_photo_blob(SAMPLE_JPEG, Some(json_time));
        let extracted_time = extract_full_photo("GA401_77", &blob_time).unwrap();
        assert_eq!(extracted_time.filename, "GTA6_20261213_090807_77.jpg");

        // Nested keys inside sub-objects/arrays must not shadow top-level `creat` or `uid`.
        let json_nested =
            r#"{"mem":[{"uid":999,"creat":1}],"loc":{"uid":888},"creat":1773584736,"uid":55}"#;
        let blob_nested = make_test_photo_blob(SAMPLE_JPEG, Some(json_nested));
        let extracted_nested = extract_full_photo("GA401_55", &blob_nested).unwrap();
        assert_eq!(extracted_nested.filename, "GTA6_20260315_142536_55.jpg");

        // Fallback to container name when JSON section is missing.
        let blob_no_json = make_test_photo_blob(SAMPLE_JPEG, None);
        let extracted_fallback = extract_full_photo("GA401_99", &blob_no_json).unwrap();
        assert_eq!(extracted_fallback.filename, "GTA6_GA401_99.jpg");
    }

    #[test]
    fn rejects_thumbnails_corrupt_magic_truncated_and_oversized_blobs() {
        let valid = make_test_photo_blob(SAMPLE_JPEG, Some(r#"{"uid":1,"creat":1773584736}"#));

        // Thumbnail container flag 0x800 rejected.
        assert!(extract_full_photo("GA801_1", &valid).is_none());

        // Missing JPEG marker at +0x180.
        let mut bad_tag = valid.clone();
        bad_tag[OFF_JPEG_MAGIC..OFF_JPEG_MAGIC + 4].copy_from_slice(b"PNG!");
        assert!(extract_full_photo("GA401_1", &bad_tag).is_none());

        // Missing JEND tail.
        let mut bad_tail = valid.clone();
        let n = bad_tail.len();
        bad_tail[n - 4..].copy_from_slice(b"NOPE");
        assert!(extract_full_photo("GA401_1", &bad_tail).is_none());

        // Wrong JPEG start bytes (not FF D8 FF).
        let mut bad_jpeg = valid.clone();
        bad_jpeg[OFF_JPEG_DATA] = 0x00;
        assert!(extract_full_photo("GA401_1", &bad_jpeg).is_none());

        // actual_jpeg_size > max_jpeg_size.
        let mut over_max = valid.clone();
        over_max[OFF_ACTUAL_JPEG_SIZE..OFF_ACTUAL_JPEG_SIZE + 4]
            .copy_from_slice(&999_999u32.to_le_bytes());
        assert!(extract_full_photo("GA401_1", &over_max).is_none());

        // actual_jpeg_size == 0.
        let mut zero_len = valid.clone();
        zero_len[OFF_ACTUAL_JPEG_SIZE..OFF_ACTUAL_JPEG_SIZE + 4]
            .copy_from_slice(&0u32.to_le_bytes());
        assert!(extract_full_photo("GA401_1", &zero_len).is_none());

        // Truncated blob.
        assert!(extract_full_photo("GA401_1", &valid[..0x180]).is_none());
    }

    #[test]
    fn atomic_export_writes_once_and_never_overwrites_existing_files() {
        let fixture = Fixture::new();
        let photos_dir = fixture.0.join("Photos");
        let name = "GTA6_20260315_142536_42.jpg";

        assert_eq!(
            write_photo_atomic(&photos_dir, name, SAMPLE_JPEG).unwrap(),
            ExportOutcome::Exported
        );
        let dest = photos_dir.join(name);
        assert_eq!(fs::read(&dest).unwrap(), SAMPLE_JPEG);

        // Second export with different bytes must skip without modifying the existing file.
        assert_eq!(
            write_photo_atomic(&photos_dir, name, b"\xFF\xD8\xFF\x00modified").unwrap(),
            ExportOutcome::AlreadyExists
        );
        assert_eq!(fs::read(&dest).unwrap(), SAMPLE_JPEG);
        // No leftover `.tmp` files remain.
        assert_eq!(fs::read_dir(&photos_dir).unwrap().count(), 1);
    }

    #[test]
    fn civil_time_handles_leap_days_and_epoch_boundaries() {
        // 2024-02-29 23:59:59 UTC = 1709251199
        assert_eq!(
            CivilTime::from_unix_secs(1_709_251_199),
            Some(CivilTime {
                year: 2024,
                month: 2,
                day: 29,
                hour: 23,
                minute: 59,
                second: 59
            })
        );
        // 1970-01-01 00:00:01 UTC = 1
        assert_eq!(
            CivilTime::from_unix_secs(1),
            Some(CivilTime {
                year: 1970,
                month: 1,
                day: 1,
                hour: 0,
                minute: 0,
                second: 1
            })
        );
        assert_eq!(CivilTime::from_unix_secs(0), None);
    }
}
