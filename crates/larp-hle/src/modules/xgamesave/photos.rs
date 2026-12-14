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

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use super::layout::linked;

const PHOTOS_META_FILE: &str = "photos-meta.json";

static CURRENT_PHOTO_DISTRICT: Mutex<String> = Mutex::new(String::new());
static PHOTOS_META_LOCK: Mutex<()> = Mutex::new(());

/// Sets the active in-game district name used to tag newly exported photos in
/// `<photos_dir>/photos-meta.json`. Pass `""` when outside the world.
pub fn set_current_photo_district(district: &str) {
    let trimmed = district.trim();
    let mut cur = CURRENT_PHOTO_DISTRICT
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if cur.as_str() != trimmed {
        cur.clear();
        cur.push_str(trimmed);
    }
}

fn current_photo_district() -> Option<String> {
    let cur = CURRENT_PHOTO_DISTRICT
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    (!cur.is_empty()).then(|| cur.clone())
}

/// Best-effort sidecar tagging for a saved photo or screenshot filename in
/// `<photos_dir>/photos-meta.json` using the currently active in-game district.
/// Returns `true` when `photos-meta.json` was updated, `false` otherwise.
pub fn record_photo_district(photos_dir: &Path, filename: &str) -> bool {
    let Some(district) = current_photo_district() else {
        return false;
    };
    match upsert_photo_district_meta(photos_dir, filename, &district) {
        Ok(changed) => changed,
        Err(e) => {
            tracing::warn!(
                error = %e,
                file = %filename,
                "photo export: could not update photos-meta.json"
            );
            false
        }
    }
}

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
    try_export_blob_inner(photos_dir, container_name, blob, false)
}

/// Best-effort live export of a newly saved photo container blob. When a new
/// `.jpg` is written and an active district is known, atomically upserts its
/// `"district"` tag into `<photos_dir>/photos-meta.json`.
pub(super) fn try_export_blob_live(
    photos_dir: &Path,
    container_name: &str,
    blob: &[u8],
) -> Option<ExportOutcome> {
    try_export_blob_inner(photos_dir, container_name, blob, true)
}

fn try_export_blob_inner(
    photos_dir: &Path,
    container_name: &str,
    blob: &[u8],
    tag_district: bool,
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
                if tag_district
                    && let Some(district) = current_photo_district()
                    && let Err(e) =
                        upsert_photo_district_meta(photos_dir, &extracted.filename, &district)
                {
                    tracing::warn!(
                        error = %e,
                        file = %extracted.filename,
                        "photo export: could not update photos-meta.json (photo JPEG unaffected)"
                    );
                }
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PhotoSidecarEntry {
    district: Option<String>,
    favorite: bool,
    extra: BTreeMap<String, String>,
}

struct JsonCursor<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonCursor<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n') {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn expect(&mut self, byte: u8) -> Option<()> {
        if self.peek() == Some(byte) {
            self.pos += 1;
            Some(())
        } else {
            None
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        self.expect(b'"')?;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Some(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self.bytes.get(self.pos)?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return None;
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return None;
                            }
                            let cp = 0x10000
                                + ((u32::from(code) - 0xD800) << 10)
                                + (u32::from(low) - 0xDC00);
                            out.push(char::from_u32(cp)?);
                        } else {
                            out.push(char::from_u32(u32::from(code))?);
                        }
                    }
                    _ => return None,
                }
            } else {
                let ch = self.src[self.pos..].chars().next()?;
                if (ch as u32) < 0x20 {
                    return None;
                }
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        None
    }

    fn parse_hex4(&mut self) -> Option<u16> {
        let slice = self.src.get(self.pos..self.pos + 4)?;
        let val = u16::from_str_radix(slice, 16).ok()?;
        self.pos += 4;
        Some(val)
    }

    fn skip_value(&mut self) -> Option<&'a str> {
        self.skip_ws();
        let start = self.pos;
        match *self.bytes.get(self.pos)? {
            b'"' => {
                let _ = self.parse_string()?;
            }
            b'{' => {
                self.pos += 1;
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                } else {
                    loop {
                        let _ = self.parse_string()?;
                        self.expect(b':')?;
                        let _ = self.skip_value()?;
                        match self.peek()? {
                            b',' => self.pos += 1,
                            b'}' => {
                                self.pos += 1;
                                break;
                            }
                            _ => return None,
                        }
                    }
                }
            }
            b'[' => {
                self.pos += 1;
                if self.peek() == Some(b']') {
                    self.pos += 1;
                } else {
                    loop {
                        let _ = self.skip_value()?;
                        match self.peek()? {
                            b',' => self.pos += 1,
                            b']' => {
                                self.pos += 1;
                                break;
                            }
                            _ => return None,
                        }
                    }
                }
            }
            b't' => {
                if self.bytes.get(self.pos..self.pos + 4) != Some(b"true") {
                    return None;
                }
                self.pos += 4;
            }
            b'f' => {
                if self.bytes.get(self.pos..self.pos + 5) != Some(b"false") {
                    return None;
                }
                self.pos += 5;
            }
            b'n' => {
                if self.bytes.get(self.pos..self.pos + 4) != Some(b"null") {
                    return None;
                }
                self.pos += 4;
            }
            b'-' | b'0'..=b'9' => {
                if self.bytes[self.pos] == b'-' {
                    self.pos += 1;
                }
                let digits_start = self.pos;
                while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
                if self.pos == digits_start {
                    return None;
                }
                if self.bytes.get(self.pos) == Some(&b'.') {
                    self.pos += 1;
                    let frac_start = self.pos;
                    while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                        self.pos += 1;
                    }
                    if self.pos == frac_start {
                        return None;
                    }
                }
                if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
                    self.pos += 1;
                    if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                        self.pos += 1;
                    }
                    let exp_start = self.pos;
                    while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                        self.pos += 1;
                    }
                    if self.pos == exp_start {
                        return None;
                    }
                }
            }
            _ => return None,
        }
        Some(&self.src[start..self.pos])
    }

    fn parse_entry(&mut self) -> Option<PhotoSidecarEntry> {
        self.expect(b'{')?;
        let mut entry = PhotoSidecarEntry::default();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Some(entry);
        }
        loop {
            let key = self.parse_string()?;
            self.expect(b':')?;
            match key.as_str() {
                "district" => {
                    if self.peek() == Some(b'n') {
                        let raw = self.skip_value()?;
                        if raw != "null" {
                            return None;
                        }
                        entry.district = None;
                    } else {
                        let s = self.parse_string()?;
                        let trimmed = s.trim();
                        entry.district = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                    }
                }
                "favorite" => {
                    let raw = self.skip_value()?;
                    entry.favorite = match raw {
                        "true" => true,
                        "false" => false,
                        _ => return None,
                    };
                }
                _ => {
                    let raw = self.skip_value()?;
                    entry.extra.insert(key, raw.trim().to_owned());
                }
            }
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Some(entry);
                }
                _ => return None,
            }
        }
    }

    fn parse_root(&mut self) -> Option<BTreeMap<String, PhotoSidecarEntry>> {
        self.expect(b'{')?;
        let mut map = BTreeMap::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.skip_ws();
            return (self.pos == self.bytes.len()).then_some(map);
        }
        loop {
            let filename = self.parse_string()?;
            self.expect(b':')?;
            let entry = self.parse_entry()?;
            map.insert(filename, entry);
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    self.skip_ws();
                    return (self.pos == self.bytes.len()).then_some(map);
                }
                _ => return None,
            }
        }
    }
}

fn parse_photos_meta_json(raw: &str) -> Option<BTreeMap<String, PhotoSidecarEntry>> {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    JsonCursor::new(trimmed).parse_root()
}

fn push_json_escaped(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn format_photos_meta_json(map: &BTreeMap<String, PhotoSidecarEntry>) -> String {
    if map.is_empty() {
        return "{}\n".to_owned();
    }
    let mut out = String::from("{\n");
    for (idx, (filename, entry)) in map.iter().enumerate() {
        out.push_str("  ");
        push_json_escaped(&mut out, filename);
        out.push_str(": { ");
        let mut first_field = true;
        if let Some(district) = entry.district.as_deref()
            && !district.is_empty()
        {
            out.push_str("\"district\": ");
            push_json_escaped(&mut out, district);
            first_field = false;
        }
        if !first_field {
            out.push_str(", ");
        }
        out.push_str("\"favorite\": ");
        out.push_str(if entry.favorite { "true" } else { "false" });
        for (k, v) in &entry.extra {
            out.push_str(", ");
            push_json_escaped(&mut out, k);
            out.push_str(": ");
            out.push_str(v);
        }
        out.push_str(" }");
        if idx + 1 < map.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("}\n");
    out
}

/// Atomically upserts `"district"` for `filename` inside `<photos_dir>/photos-meta.json`.
///
/// Preserves all existing entries and `favorite` flags, never overwrites a
/// non-empty `"district"` or `favorite: true`, and refuses symlink targets.
/// Returns `Ok(true)` if the file was updated, `Ok(false)` if no change was needed.
pub(super) fn upsert_photo_district_meta(
    photos_dir: &Path,
    filename: &str,
    district: &str,
) -> io::Result<bool> {
    let district = district.trim();
    if district.is_empty()
        || photos_dir.as_os_str().is_empty()
        || filename.is_empty()
        || filename.contains(['/', '\\', ':'])
        || filename.contains("..")
    {
        return Ok(false);
    }

    let _guard = PHOTOS_META_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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

    let meta_path = photos_dir.join(PHOTOS_META_FILE);
    let mut entries = match fs::symlink_metadata(&meta_path) {
        Ok(m) if linked(&m) || !m.is_file() => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "photos-meta.json is not a regular file",
            ));
        }
        Ok(_) => {
            let raw = fs::read_to_string(&meta_path)?;
            if raw.trim().is_empty() {
                BTreeMap::new()
            } else {
                parse_photos_meta_json(&raw).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "existing photos-meta.json is invalid JSON; refusing to overwrite",
                    )
                })?
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
        Err(e) => return Err(e),
    };

    let changed = match entries.get_mut(filename) {
        Some(existing) => {
            if existing
                .district
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                existing.district = Some(district.to_owned());
                true
            } else {
                false
            }
        }
        None => {
            entries.insert(
                filename.to_owned(),
                PhotoSidecarEntry {
                    district: Some(district.to_owned()),
                    favorite: false,
                    extra: BTreeMap::new(),
                },
            );
            true
        }
    };
    if !changed {
        return Ok(false);
    }

    let json = format_photos_meta_json(&entries);
    static NEXT_META_TMP: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT_META_TMP.fetch_add(1, Ordering::Relaxed);
    let tmp = photos_dir.join(format!(".photos-meta.{}.{seq}.tmp", std::process::id()));
    let write_res = (|| -> io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp, &meta_path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(true)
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

    #[test]
    fn photos_meta_upserts_district_preserves_favorites_and_never_clobbers() {
        let fixture = Fixture::new();
        let photos_dir = fixture.0.join("Photos");
        fs::create_dir_all(&photos_dir).unwrap();
        let meta_path = photos_dir.join(PHOTOS_META_FILE);

        // Pre-populate with a favorite photo that has no district yet and another
        // photo that already has both a district and favorite: true.
        fs::write(
            &meta_path,
            r#"{
  "photo_001.jpg": { "district": "Ocean Beach", "favorite": true, "note": "Sunset \"vibes\"" },
  "photo_002.jpg": { "favorite": true }
}"#,
        )
        .unwrap();

        // 1. Existing non-empty district + favorite: true must NEVER be overwritten.
        assert!(!upsert_photo_district_meta(&photos_dir, "photo_001.jpg", "Vice Beach").unwrap());

        // 2. Existing favorite: true with missing district gets district upserted while keeping favorite: true!
        assert!(upsert_photo_district_meta(&photos_dir, "photo_002.jpg", "Vice Beach").unwrap());

        // 3. Brand new photo gets district + favorite: false.
        assert!(upsert_photo_district_meta(&photos_dir, "photo_003.jpg", "Café Leonida").unwrap());

        // 4. Empty district does nothing.
        assert!(!upsert_photo_district_meta(&photos_dir, "photo_004.jpg", "   ").unwrap());

        let parsed = parse_photos_meta_json(&fs::read_to_string(&meta_path).unwrap()).unwrap();
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed["photo_001.jpg"].district.as_deref(), Some("Ocean Beach"));
        assert!(parsed["photo_001.jpg"].favorite);
        assert_eq!(
            parsed["photo_001.jpg"].extra.get("note").map(String::as_str),
            Some("\"Sunset \\\"vibes\\\"\"")
        );
        assert_eq!(parsed["photo_002.jpg"].district.as_deref(), Some("Vice Beach"));
        assert!(parsed["photo_002.jpg"].favorite);
        assert_eq!(parsed["photo_003.jpg"].district.as_deref(), Some("Café Leonida"));
        assert!(!parsed["photo_003.jpg"].favorite);

        // No leftover `.tmp` files remain.
        let count = fs::read_dir(&photos_dir).unwrap().count();
        assert_eq!(count, 1);
    }

    static DISTRICT_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn live_export_tags_district_while_backfill_and_corrupt_meta_stay_safe() {
        let _guard = DISTRICT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = Fixture::new();
        let photos_dir = fixture.0.join("Photos");
        let blob1 = make_test_photo_blob(SAMPLE_JPEG, Some(r#"{"uid":101,"creat":1773584736}"#));
        let blob2 = make_test_photo_blob(SAMPLE_JPEG, Some(r#"{"uid":102,"creat":1773584737}"#));
        let blob3 = make_test_photo_blob(SAMPLE_JPEG, Some(r#"{"uid":103,"creat":1773584738}"#));

        // Backfill (`try_export_blob`) does NOT stamp active district onto historical photos.
        set_current_photo_district("Vice Beach");
        assert_eq!(
            try_export_blob(&photos_dir, "GA401_101", &blob1),
            Some(ExportOutcome::Exported)
        );
        assert!(!photos_dir.join(PHOTOS_META_FILE).exists());

        // Live export (`try_export_blob_live`) writes photos-meta.json with active district.
        assert_eq!(
            try_export_blob_live(&photos_dir, "GA401_102", &blob2),
            Some(ExportOutcome::Exported)
        );
        let parsed = parse_photos_meta_json(
            &fs::read_to_string(photos_dir.join(PHOTOS_META_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            parsed["GTA6_20260315_142537_102.jpg"].district.as_deref(),
            Some("Vice Beach")
        );
        assert!(!parsed["GTA6_20260315_142537_102.jpg"].favorite);

        // Corrupt photos-meta.json never blocks JPEG export and is never overwritten blindly.
        fs::write(photos_dir.join(PHOTOS_META_FILE), "{corrupt").unwrap();
        assert_eq!(
            try_export_blob_live(&photos_dir, "GA401_103", &blob3),
            Some(ExportOutcome::Exported)
        );
        assert!(photos_dir.join("GTA6_20260315_142538_103.jpg").is_file());
        assert_eq!(
            fs::read_to_string(photos_dir.join(PHOTOS_META_FILE)).unwrap(),
            "{corrupt"
        );
        set_current_photo_district("");
    }

    #[test]
    fn record_photo_district_tags_screenshots_and_skips_when_unset() {
        let _guard = DISTRICT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = Fixture::new();
        let photos_dir = fixture.0.join("Photos");

        set_current_photo_district("");
        assert!(!record_photo_district(
            &photos_dir,
            "absinth-20261214-120000-001.png"
        ));
        assert!(!photos_dir.join(PHOTOS_META_FILE).exists());

        set_current_photo_district("Ocean Beach");
        assert!(record_photo_district(
            &photos_dir,
            "absinth-20261214-120000-001.png"
        ));
        // Second call for the same file is a no-op and preserves existing tag.
        set_current_photo_district("Vice Beach");
        assert!(!record_photo_district(
            &photos_dir,
            "absinth-20261214-120000-001.png"
        ));
        assert!(record_photo_district(
            &photos_dir,
            "absinth-20261214-120005-250.png"
        ));

        let parsed = parse_photos_meta_json(
            &fs::read_to_string(photos_dir.join(PHOTOS_META_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            parsed["absinth-20261214-120000-001.png"].district.as_deref(),
            Some("Ocean Beach")
        );
        assert_eq!(
            parsed["absinth-20261214-120005-250.png"].district.as_deref(),
            Some("Vice Beach")
        );
        assert!(!parsed["absinth-20261214-120000-001.png"].favorite);
        set_current_photo_district("");
    }
}
