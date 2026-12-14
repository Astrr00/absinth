use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Map, Value};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use crate::{config, save_import, save_profiles, settings};

const MAX_HEADER_BYTES: u64 = 1024 * 1024;
pub const META_FILE_NAME: &str = "photos-meta.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotoItem {
    pub file_name: String,
    pub size_bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub modified_at: u64,
    pub created_at: Option<u64>,
    pub district: Option<String>,
    pub favorite: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotosPayload {
    pub folder: PathBuf,
    pub photos: Vec<PhotoItem>,
}

pub fn is_photo_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("webp")
                || ext.eq_ignore_ascii_case("bmp")
        })
}

fn ensure_not_linked_if_exists(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                !save_import::linked(&meta),
                "Refusing to access symlink or reparse point: {}",
                path.display()
            );
            Ok(Some(meta))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("Checking {}", path.display())),
    }
}

pub fn resolve_photos_folder(data_dir: &Path, fallback_base: &Path) -> Result<PathBuf> {
    let title = save_profiles::resolve_title_dir(data_dir, fallback_base)?;
    if let Some(meta) = ensure_not_linked_if_exists(&title)? {
        ensure!(meta.is_dir(), "{} is not a directory", title.display());
    }
    let photos = title.join("Photos");
    if let Some(meta) = ensure_not_linked_if_exists(&photos)? {
        ensure!(meta.is_dir(), "{} is not a directory", photos.display());
    }
    Ok(photos)
}

pub fn validate_photo_file_name(file_name: &str) -> Result<&str> {
    ensure!(
        !file_name.is_empty() && !file_name.contains('\0'),
        "Invalid photo file name"
    );
    ensure!(
        !file_name.contains('/') && !file_name.contains('\\'),
        "Invalid photo file name"
    );
    let mut components = Path::new(file_name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => {}
        _ => bail!("Invalid photo file name"),
    }
    ensure!(
        is_photo_extension(Path::new(file_name)),
        "Unsupported photo file type"
    );
    Ok(file_name)
}

fn resolve_photo_file(data_dir: &Path, fallback_base: &Path, file_name: &str) -> Result<PathBuf> {
    let file_name = validate_photo_file_name(file_name)?;
    let folder = resolve_photos_folder(data_dir, fallback_base)?;
    let path = folder.join(file_name);
    let meta = fs::symlink_metadata(&path)
        .with_context(|| format!("Photo not found: {file_name}"))?;
    ensure!(
        meta.is_file() && !save_import::linked(&meta),
        "Refusing to access non-regular or linked photo file: {file_name}"
    );
    Ok(path)
}

fn unix_secs(time: std::io::Result<SystemTime>) -> Option<u64> {
    time.ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

pub fn parse_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        return parse_jpeg_dimensions(bytes);
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return parse_png_dimensions(bytes);
    }
    if bytes.starts_with(b"BM") {
        return parse_bmp_dimensions(bytes);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return parse_webp_dimensions(bytes);
    }
    None
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;

        // Byte-stuffing or standalone markers with no length field.
        if marker == 0x00 || marker == 0x01 || marker == 0xD8 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        // EOI or SOS (entropy-coded scan follows; SOF precedes SOS).
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if i + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 {
            return None;
        }
        let payload_start = i + 2;
        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) {
            if seg_len < 7 || payload_start + 5 > bytes.len() {
                return None;
            }
            let height = u32::from(u16::from_be_bytes([
                bytes[payload_start + 1],
                bytes[payload_start + 2],
            ]));
            let width = u32::from(u16::from_be_bytes([
                bytes[payload_start + 3],
                bytes[payload_start + 4],
            ]));
            return (width > 0 && height > 0).then_some((width, height));
        }
        let next = i.checked_add(seg_len)?;
        if next <= i || next > bytes.len() {
            return None;
        }
        i = next;
    }
    None
}

fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

fn parse_bmp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 22 {
        return None;
    }
    let dib_size = u32::from_le_bytes(bytes[14..18].try_into().ok()?);
    if dib_size == 12 {
        let width = u32::from(u16::from_le_bytes(bytes[18..20].try_into().ok()?));
        let height = u32::from(u16::from_le_bytes(bytes[20..22].try_into().ok()?));
        return (width > 0 && height > 0).then_some((width, height));
    }
    if bytes.len() < 26 {
        return None;
    }
    let width = u32::from_le_bytes(bytes[18..22].try_into().ok()?);
    let height = i32::from_le_bytes(bytes[22..26].try_into().ok()?).unsigned_abs();
    (width > 0 && height > 0).then_some((width, height))
}

fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 21 {
        return None;
    }
    match &bytes[12..16] {
        b"VP8 " => {
            if bytes.len() < 30 || bytes[23..26] != [0x9D, 0x01, 0x2A] {
                return None;
            }
            let width = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF);
            let height = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF);
            (width > 0 && height > 0).then_some((width, height))
        }
        b"VP8L" => {
            if bytes.len() < 25 || bytes[20] != 0x2F {
                return None;
            }
            let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            let width = (bits & 0x3FFF) + 1;
            let height = ((bits >> 14) & 0x3FFF) + 1;
            Some((width, height))
        }
        b"VP8X" => {
            if bytes.len() < 30 {
                return None;
            }
            let width = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]) + 1;
            let height = u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]) + 1;
            Some((width, height))
        }
        _ => None,
    }
}

fn read_photo_dimensions(path: &Path) -> Option<(u32, u32)> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_HEADER_BYTES).read_to_end(&mut buf).ok()?;
    parse_dimensions(&buf)
}

fn meta_file_path(folder: &Path) -> PathBuf {
    folder.join(META_FILE_NAME)
}

/// Reads `<photos_dir>/photos-meta.json`, gracefully returning an empty map if missing,
/// unreadable, symlinked, or corrupt JSON.
fn load_meta_map(folder: &Path) -> Map<String, Value> {
    let path = meta_file_path(folder);
    let Ok(Some(meta)) = ensure_not_linked_if_exists(&path) else {
        return Map::new();
    };
    if !meta.is_file() {
        return Map::new();
    }
    let Ok(bytes) = fs::read(&path) else {
        return Map::new();
    };
    let stripped = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    match serde_json::from_slice::<Value>(stripped) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn save_meta_map(folder: &Path, map: &Map<String, Value>) -> Result<()> {
    let path = meta_file_path(folder);
    if let Some(meta) = ensure_not_linked_if_exists(&path)? {
        ensure!(meta.is_file(), "{} is not a regular file", path.display());
    }
    let mut bytes = serde_json::to_vec_pretty(&Value::Object(map.clone()))?;
    bytes.push(b'\n');
    settings::atomic_write(&path, &bytes)
}

fn extract_meta_fields(map: &Map<String, Value>, file_name: &str) -> (Option<String>, bool) {
    let Some(entry) = map.get(file_name).and_then(Value::as_object) else {
        return (None, false);
    };
    let district = entry
        .get("district")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let favorite = entry
        .get("favorite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    (district, favorite)
}

fn cleanup_meta_entries(folder: &Path, removed_files: &[String]) -> Result<()> {
    let path = meta_file_path(folder);
    let Some(meta) = ensure_not_linked_if_exists(&path)? else {
        return Ok(());
    };
    if !meta.is_file() {
        return Ok(());
    }
    let Ok(bytes) = fs::read(&path) else {
        return Ok(());
    };
    let stripped = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let Ok(Value::Object(mut map)) = serde_json::from_slice::<Value>(stripped) else {
        return Ok(());
    };
    let mut changed = false;
    for name in removed_files {
        if map.remove(name).is_some() {
            changed = true;
        }
    }
    if changed {
        save_meta_map(folder, &map)?;
    }
    Ok(())
}

pub fn list(data_dir: &Path, fallback_base: &Path) -> Result<PhotosPayload> {
    let folder = resolve_photos_folder(data_dir, fallback_base)?;
    if let Some(parent) = folder.parent()
        && (parent.is_dir() || parent.parent().is_some_and(Path::is_dir))
    {
        fs::create_dir_all(&folder).context("Creating the Photos folder")?;
    } else if !folder.exists() {
        return Ok(PhotosPayload {
            folder,
            photos: Vec::new(),
        });
    }

    let meta_map = load_meta_map(&folder);
    let mut photos = Vec::new();
    for entry in fs::read_dir(&folder).with_context(|| format!("Reading {}", folder.display()))? {
        let entry = entry?;
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || save_import::linked(&meta) || !is_photo_extension(&path) {
            continue;
        }
        let Some(file_name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let (width, height) = match read_photo_dimensions(&path) {
            Some((w, h)) => (Some(w), Some(h)),
            None => (None, None),
        };
        let modified_at = unix_secs(meta.modified()).unwrap_or(0);
        let created_at = unix_secs(meta.created());
        let (district, favorite) = extract_meta_fields(&meta_map, &file_name);
        photos.push(PhotoItem {
            file_name,
            size_bytes: meta.len(),
            width,
            height,
            modified_at,
            created_at,
            district,
            favorite,
        });
    }
    photos.sort_by(|a, b| {
        b.modified_at
            .cmp(&a.modified_at)
            .then_with(|| b.file_name.cmp(&a.file_name))
    });
    Ok(PhotosPayload { folder, photos })
}

pub fn read(data_dir: &Path, fallback_base: &Path, file_name: &str) -> Result<Vec<u8>> {
    let path = resolve_photo_file(data_dir, fallback_base, file_name)?;
    fs::read(&path).with_context(|| format!("Reading {}", path.display()))
}

pub fn toggle_favorite(
    data_dir: &Path,
    fallback_base: &Path,
    file_name: &str,
) -> Result<PhotosPayload> {
    let _ = resolve_photo_file(data_dir, fallback_base, file_name)?;
    let folder = resolve_photos_folder(data_dir, fallback_base)?;
    let mut map = load_meta_map(&folder);
    let entry_val = map
        .entry(file_name.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry_val.is_object() {
        *entry_val = Value::Object(Map::new());
    }
    if let Some(obj) = entry_val.as_object_mut() {
        let current = obj
            .get("favorite")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        obj.insert("favorite".into(), Value::Bool(!current));
    }
    save_meta_map(&folder, &map)?;
    list(data_dir, fallback_base)
}

pub fn delete(data_dir: &Path, fallback_base: &Path, file_name: &str) -> Result<PhotosPayload> {
    delete_photos(data_dir, fallback_base, &[file_name.to_owned()])
}

pub fn delete_photos(
    data_dir: &Path,
    fallback_base: &Path,
    file_names: &[String],
) -> Result<PhotosPayload> {
    ensure!(!file_names.is_empty(), "No photos selected");
    let folder = resolve_photos_folder(data_dir, fallback_base)?;
    let mut seen = HashSet::new();
    let mut targets = Vec::with_capacity(file_names.len());
    for name in file_names {
        let valid = validate_photo_file_name(name)?;
        if seen.insert(valid.to_owned()) {
            let path = resolve_photo_file(data_dir, fallback_base, valid)?;
            targets.push((valid.to_owned(), path));
        }
    }
    let mut removed = Vec::with_capacity(targets.len());
    for (name, path) in targets {
        fs::remove_file(&path).with_context(|| format!("Deleting {}", path.display()))?;
        removed.push(name);
    }
    let _ = cleanup_meta_entries(&folder, &removed);
    list(data_dir, fallback_base)
}

pub fn export_zip(
    data_dir: &Path,
    fallback_base: &Path,
    file_names: &[String],
    destination: &Path,
) -> Result<usize> {
    ensure!(!file_names.is_empty(), "Select at least one photo to export");
    config::absolute(destination)?;
    ensure!(
        destination
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip")),
        "Export destination must be a .zip file"
    );
    ensure!(
        !config::is_in_source_tree(destination),
        "Choose a destination outside the LARP source tree"
    );
    let parent = destination
        .parent()
        .context("Export destination must have a parent folder")?;
    config::writable_dir(parent)?;
    if let Ok(meta) = fs::symlink_metadata(parent) {
        ensure!(
            !save_import::linked(&meta),
            "Refusing to write into a symlink or reparse point folder"
        );
    }
    match fs::symlink_metadata(destination) {
        Ok(meta) => {
            ensure!(
                !save_import::linked(&meta),
                "Refusing to overwrite a symlink or reparse point"
            );
            ensure!(
                !meta.is_dir(),
                "Export destination {} is a directory",
                destination.display()
            );
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err).with_context(|| format!("Checking {}", destination.display())),
    }

    let mut seen = HashSet::new();
    let mut sources = Vec::with_capacity(file_names.len());
    for name in file_names {
        let valid = validate_photo_file_name(name)?;
        if seen.insert(valid.to_owned()) {
            let path = resolve_photo_file(data_dir, fallback_base, valid)?;
            sources.push((valid.to_owned(), path));
        }
    }

    fs::create_dir_all(parent).with_context(|| format!("Creating {}", parent.display()))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut writer = ZipWriter::new(temp.as_file_mut());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, path) in &sources {
            writer
                .start_file(name, options)
                .with_context(|| format!("Adding {name} to ZIP"))?;
            let mut src =
                File::open(path).with_context(|| format!("Reading {}", path.display()))?;
            io::copy(&mut src, &mut writer)
                .with_context(|| format!("Writing {name} to ZIP"))?;
        }
        writer.finish().context("Finalizing ZIP archive")?;
    }
    temp.as_file().sync_all()?;
    temp.persist(destination)
        .with_context(|| format!("Saving {}", destination.display()))?;
    Ok(sources.len())
}

pub fn copy_to_clipboard(data_dir: &Path, fallback_base: &Path, file_name: &str) -> Result<()> {
    let path = resolve_photo_file(data_dir, fallback_base, file_name)?;
    copy_file_to_clipboard(&path)
}

#[cfg(windows)]
fn copy_file_to_clipboard(path: &Path) -> Result<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::thread;
    use std::time::Duration;

    const CF_HDROP: u32 = 15;
    const GMEM_MOVEABLE: u32 = 0x0002;
    const GMEM_ZEROINIT: u32 = 0x0040;

    #[repr(C)]
    struct DropFiles {
        p_files: u32,
        pt_x: i32,
        pt_y: i32,
        f_nc: i32,
        f_wide: i32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *const c_void;
    }

    type FnOpenClipboard = unsafe extern "system" fn(isize) -> i32;
    type FnEmptyClipboard = unsafe extern "system" fn() -> i32;
    type FnSetClipboardData = unsafe extern "system" fn(u32, *mut c_void) -> *mut c_void;
    type FnCloseClipboard = unsafe extern "system" fn() -> i32;
    type FnGlobalAlloc = unsafe extern "system" fn(u32, usize) -> *mut c_void;
    type FnGlobalLock = unsafe extern "system" fn(*mut c_void) -> *mut c_void;
    type FnGlobalUnlock = unsafe extern "system" fn(*mut c_void) -> i32;
    type FnGlobalFree = unsafe extern "system" fn(*mut c_void) -> *mut c_void;

    unsafe fn proc<T>(module: *mut c_void, name: &'static [u8]) -> Result<T> {
        let ptr = unsafe { GetProcAddress(module, name.as_ptr()) };
        ensure!(!ptr.is_null(), "Missing Win32 symbol");
        Ok(unsafe { std::mem::transmute_copy(&ptr) })
    }

    let user32_name: Vec<u16> = "user32.dll\0".encode_utf16().collect();
    let kernel32_name: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
    let user32 = unsafe { LoadLibraryW(user32_name.as_ptr()) };
    ensure!(!user32.is_null(), "Failed to load user32.dll");
    let kernel32 = unsafe { LoadLibraryW(kernel32_name.as_ptr()) };
    ensure!(!kernel32.is_null(), "Failed to load kernel32.dll");

    let open_clipboard: FnOpenClipboard = unsafe { proc(user32, b"OpenClipboard\0")? };
    let empty_clipboard: FnEmptyClipboard = unsafe { proc(user32, b"EmptyClipboard\0")? };
    let set_clipboard_data: FnSetClipboardData = unsafe { proc(user32, b"SetClipboardData\0")? };
    let close_clipboard: FnCloseClipboard = unsafe { proc(user32, b"CloseClipboard\0")? };
    let global_alloc: FnGlobalAlloc = unsafe { proc(kernel32, b"GlobalAlloc\0")? };
    let global_lock: FnGlobalLock = unsafe { proc(kernel32, b"GlobalLock\0")? };
    let global_unlock: FnGlobalUnlock = unsafe { proc(kernel32, b"GlobalUnlock\0")? };
    let global_free: FnGlobalFree = unsafe { proc(kernel32, b"GlobalFree\0")? };

    let mut wide_path: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide_path.push(0);
    wide_path.push(0);

    let header_size = std::mem::size_of::<DropFiles>();
    let total_bytes = header_size + wide_path.len() * std::mem::size_of::<u16>();

    let hmem = unsafe { global_alloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes) };
    ensure!(!hmem.is_null(), "GlobalAlloc failed");

    let locked = unsafe { global_lock(hmem) };
    if locked.is_null() {
        unsafe {
            global_free(hmem);
        }
        bail!("GlobalLock failed");
    }

    unsafe {
        let header = DropFiles {
            p_files: header_size as u32,
            pt_x: 0,
            pt_y: 0,
            f_nc: 0,
            f_wide: 1,
        };
        std::ptr::copy_nonoverlapping(
            (&raw const header).cast::<u8>(),
            locked.cast::<u8>(),
            header_size,
        );
        std::ptr::copy_nonoverlapping(
            wide_path.as_ptr().cast::<u8>(),
            locked.cast::<u8>().add(header_size),
            wide_path.len() * std::mem::size_of::<u16>(),
        );
        global_unlock(hmem);
    }

    struct ClipboardGuard(FnCloseClipboard);
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                (self.0)();
            }
        }
    }

    let mut opened = false;
    for _ in 0..5 {
        if unsafe { open_clipboard(0) } != 0 {
            opened = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    if !opened {
        unsafe {
            global_free(hmem);
        }
        bail!("Could not open Windows clipboard");
    }
    let _guard = ClipboardGuard(close_clipboard);

    if unsafe { empty_clipboard() } == 0 {
        unsafe {
            global_free(hmem);
        }
        bail!("Could not empty Windows clipboard");
    }

    let set_res = unsafe { set_clipboard_data(CF_HDROP, hmem) };
    if set_res.is_null() {
        unsafe {
            global_free(hmem);
        }
        bail!("Could not write photo to Windows clipboard");
    }
    Ok(())
}

#[cfg(not(windows))]
fn copy_file_to_clipboard(_path: &Path) -> Result<()> {
    bail!("Clipboard copy is only supported on Windows")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_jpeg(width: u16, height: u16, sof_marker: u8) -> Vec<u8> {
        let mut out = vec![
            0xFF, 0xD8, // SOI
            0xFF, 0xE0, 0x00, 0x06, b'J', b'F', b'I', b'F', // APP0
            0xFF, sof_marker, 0x00, 0x0B, 0x08,
        ];
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0xFF, 0xD9]);
        out
    }

    fn minimal_png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::from(b"\x89PNG\r\n\x1a\n".as_slice());
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 2, 0, 0, 0]);
        out
    }

    fn minimal_bmp(width: u32, height: i32) -> Vec<u8> {
        let mut out = vec![0u8; 26];
        out[0..2].copy_from_slice(b"BM");
        out[14..18].copy_from_slice(&40u32.to_le_bytes());
        out[18..22].copy_from_slice(&width.to_le_bytes());
        out[22..26].copy_from_slice(&height.to_le_bytes());
        out
    }

    fn minimal_webp_vp8x(width: u32, height: u32) -> Vec<u8> {
        let mut out = vec![0u8; 30];
        out[0..4].copy_from_slice(b"RIFF");
        out[8..12].copy_from_slice(b"WEBP");
        out[12..16].copy_from_slice(b"VP8X");
        let w = (width - 1).to_le_bytes();
        let h = (height - 1).to_le_bytes();
        out[24..27].copy_from_slice(&w[0..3]);
        out[27..30].copy_from_slice(&h[0..3]);
        out
    }

    #[test]
    fn parses_jpeg_png_bmp_and_webp_dimensions() {
        assert_eq!(
            parse_dimensions(&minimal_jpeg(3440, 1440, 0xC0)),
            Some((3440, 1440))
        );
        assert_eq!(
            parse_dimensions(&minimal_jpeg(1920, 1080, 0xC2)),
            Some((1920, 1080))
        );
        assert_eq!(parse_dimensions(&minimal_png(2560, 1440)), Some((2560, 1440)));
        assert_eq!(parse_dimensions(&minimal_bmp(1280, -720)), Some((1280, 720)));
        assert_eq!(
            parse_dimensions(&minimal_webp_vp8x(3840, 2160)),
            Some((3840, 2160))
        );
    }

    #[test]
    fn malformed_jpeg_with_zero_or_one_seg_len_or_truncation_terminates_cleanly() {
        // seg_len = 0 must return None immediately instead of looping.
        let zero_len = [0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x00, 0xFF, 0xD9];
        assert_eq!(parse_dimensions(&zero_len), None);

        // seg_len = 1 must also return None immediately.
        let one_len = [0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x01, 0xFF, 0xD9];
        assert_eq!(parse_dimensions(&one_len), None);

        // Truncated SOF0 segment.
        let truncated_sof = [0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x05];
        assert_eq!(parse_dimensions(&truncated_sof), None);

        // Truncated PNG.
        assert_eq!(parse_dimensions(b"\x89PNG\r\n\x1a\n"), None);
    }

    #[test]
    fn rejects_path_traversal_and_non_photo_extensions() {
        for bad in [
            "",
            ".",
            "..",
            "../secret.jpg",
            "..\\secret.jpg",
            "sub/photo.jpg",
            "sub\\photo.jpg",
            "C:\\photo.jpg",
            "photo.txt",
            "photo.exe",
            "bad\0.jpg",
        ] {
            assert!(validate_photo_file_name(bad).is_err(), "{bad:?}");
        }
        for good in ["shot.jpg", "shot.JPEG", "shot.png", "shot.webp", "shot.bmp"] {
            assert!(validate_photo_file_name(good).is_ok(), "{good:?}");
        }
    }

    #[test]
    fn list_read_and_delete_photos_isolated_tempdir() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();

        let initial = list(&data_dir, temp.path()).unwrap();
        let photos_dir = data_dir.join(save_import::TITLE).join("Photos");
        assert_eq!(initial.folder, photos_dir);
        assert!(photos_dir.is_dir());
        assert!(initial.photos.is_empty());

        let jpg_bytes = minimal_jpeg(3440, 1440, 0xC0);
        let png_bytes = minimal_png(1920, 1080);
        fs::write(photos_dir.join("a_shot.jpg"), &jpg_bytes).unwrap();
        fs::write(photos_dir.join("b_shot.png"), &png_bytes).unwrap();
        fs::write(photos_dir.join("ignore.txt"), b"ignored").unwrap();
        fs::create_dir(photos_dir.join("nested.jpg")).unwrap();

        let listed = list(&data_dir, temp.path()).unwrap();
        assert_eq!(listed.photos.len(), 2);
        let a = listed.photos.iter().find(|p| p.file_name == "a_shot.jpg").unwrap();
        assert_eq!((a.width, a.height), (Some(3440), Some(1440)));
        assert_eq!(a.size_bytes, jpg_bytes.len() as u64);

        let b = listed.photos.iter().find(|p| p.file_name == "b_shot.png").unwrap();
        assert_eq!((b.width, b.height), (Some(1920), Some(1080)));

        assert_eq!(
            read(&data_dir, temp.path(), "a_shot.jpg").unwrap(),
            jpg_bytes
        );
        assert!(read(&data_dir, temp.path(), "../a_shot.jpg").is_err());

        let after_delete = delete(&data_dir, temp.path(), "a_shot.jpg").unwrap();
        assert_eq!(after_delete.photos.len(), 1);
        assert_eq!(after_delete.photos[0].file_name, "b_shot.png");
        assert!(!photos_dir.join("a_shot.jpg").exists());
    }

    #[cfg(windows)]
    #[test]
    fn skips_symlinked_photo_files() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        let photos_dir = data_dir.join(save_import::TITLE).join("Photos");
        fs::create_dir_all(&photos_dir).unwrap();
        let target = temp.path().join("outside.jpg");
        fs::write(&target, minimal_jpeg(800, 600, 0xC0)).unwrap();
        let link = photos_dir.join("linked.jpg");
        if std::os::windows::fs::symlink_file(&target, &link).is_ok() {
            let listed = list(&data_dir, temp.path()).unwrap();
            assert!(listed.photos.is_empty());
            assert!(read(&data_dir, temp.path(), "linked.jpg").is_err());
            assert!(delete(&data_dir, temp.path(), "linked.jpg").is_err());
        }
    }

    #[test]
    fn sidecar_metadata_reads_toggles_favorite_preserves_district_and_unknown_fields() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        let photos_dir = data_dir.join(save_import::TITLE).join("Photos");
        fs::create_dir_all(&photos_dir).unwrap();

        fs::write(photos_dir.join("photo_001.jpg"), minimal_jpeg(1920, 1080, 0xC0)).unwrap();
        fs::write(photos_dir.join("photo_002.jpg"), minimal_jpeg(2560, 1440, 0xC0)).unwrap();

        // Corrupt sidecar is gracefully ignored on list().
        fs::write(photos_dir.join(META_FILE_NAME), b"{not valid json").unwrap();
        let listed_corrupt = list(&data_dir, temp.path()).unwrap();
        assert_eq!(listed_corrupt.photos.len(), 2);
        assert!(listed_corrupt.photos.iter().all(|p| p.district.is_none() && !p.favorite));

        // Valid sidecar with district, favorite, unknown fields, and an extra entry.
        fs::write(
            photos_dir.join(META_FILE_NAME),
            r#"{
                "photo_001.jpg": { "district": "Vice Beach", "favorite": false, "camera": "phone" },
                "photo_002.jpg": { "district": "   ", "favorite": true },
                "other_entry.jpg": { "district": "Downtown", "favorite": true }
            }"#,
        )
        .unwrap();

        let listed = list(&data_dir, temp.path()).unwrap();
        let p1 = listed.photos.iter().find(|p| p.file_name == "photo_001.jpg").unwrap();
        assert_eq!(p1.district.as_deref(), Some("Vice Beach"));
        assert!(!p1.favorite);
        let p2 = listed.photos.iter().find(|p| p.file_name == "photo_002.jpg").unwrap();
        assert_eq!(p2.district, None);
        assert!(p2.favorite);

        // Toggle favorite ON -> preserves district, unknown field "camera", and other entries.
        let toggled = toggle_favorite(&data_dir, temp.path(), "photo_001.jpg").unwrap();
        let p1_fav = toggled.photos.iter().find(|p| p.file_name == "photo_001.jpg").unwrap();
        assert!(p1_fav.favorite);
        assert_eq!(p1_fav.district.as_deref(), Some("Vice Beach"));

        let raw: Value =
            serde_json::from_slice(&fs::read(photos_dir.join(META_FILE_NAME)).unwrap()).unwrap();
        assert_eq!(raw["photo_001.jpg"]["favorite"], Value::Bool(true));
        assert_eq!(raw["photo_001.jpg"]["district"], Value::String("Vice Beach".into()));
        assert_eq!(raw["photo_001.jpg"]["camera"], Value::String("phone".into()));
        assert_eq!(raw["other_entry.jpg"]["district"], Value::String("Downtown".into()));

        // Toggle favorite OFF again.
        let toggled_off = toggle_favorite(&data_dir, temp.path(), "photo_001.jpg").unwrap();
        let p1_unfav = toggled_off
            .photos
            .iter()
            .find(|p| p.file_name == "photo_001.jpg")
            .unwrap();
        assert!(!p1_unfav.favorite);
        assert_eq!(p1_unfav.district.as_deref(), Some("Vice Beach"));

        // Reject path traversal on toggle_favorite.
        assert!(toggle_favorite(&data_dir, temp.path(), "../photo_001.jpg").is_err());
    }

    #[test]
    fn export_zip_round_trips_losslessly_and_rejects_traversal() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        let photos_dir = data_dir.join(save_import::TITLE).join("Photos");
        fs::create_dir_all(&photos_dir).unwrap();

        let jpg1 = minimal_jpeg(3440, 1440, 0xC0);
        let png2 = minimal_png(1920, 1080);
        fs::write(photos_dir.join("beach.jpg"), &jpg1).unwrap();
        fs::write(photos_dir.join("sunset.png"), &png2).unwrap();

        let zip_path = temp.path().join("absinth-photos.zip");
        // Duplicate names in input are deduplicated cleanly.
        let count = export_zip(
            &data_dir,
            temp.path(),
            &[
                "beach.jpg".into(),
                "sunset.png".into(),
                "beach.jpg".into(),
            ],
            &zip_path,
        )
        .unwrap();
        assert_eq!(count, 2);
        assert!(zip_path.is_file());

        // Read back ZIP archive and verify stored compression and byte-for-byte integrity.
        let mut archive = zip::ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        assert_eq!(archive.len(), 2);

        let mut e1 = archive.by_name("beach.jpg").unwrap();
        assert_eq!(e1.compression(), CompressionMethod::Stored);
        let mut out1 = Vec::new();
        e1.read_to_end(&mut out1).unwrap();
        assert_eq!(out1, jpg1);
        drop(e1);

        let mut e2 = archive.by_name("sunset.png").unwrap();
        assert_eq!(e2.compression(), CompressionMethod::Stored);
        let mut out2 = Vec::new();
        e2.read_to_end(&mut out2).unwrap();
        assert_eq!(out2, png2);

        // Reject path traversal, empty list, and non-zip destinations.
        for bad in ["../beach.jpg", "..\\beach.jpg", "sub/beach.jpg", "sub\\beach.jpg"] {
            assert!(
                export_zip(&data_dir, temp.path(), &[bad.into()], &zip_path).is_err(),
                "traversal must fail: {bad}"
            );
        }
        assert!(export_zip(&data_dir, temp.path(), &[], &zip_path).is_err());
        assert!(
            export_zip(
                &data_dir,
                temp.path(),
                &["beach.jpg".into()],
                &temp.path().join("not-a-zip.tar")
            )
            .is_err()
        );
    }

    #[test]
    fn batch_delete_removes_photos_cleans_sidecar_and_rejects_traversal_atomically() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        let photos_dir = data_dir.join(save_import::TITLE).join("Photos");
        fs::create_dir_all(&photos_dir).unwrap();

        fs::write(photos_dir.join("p1.jpg"), minimal_jpeg(800, 600, 0xC0)).unwrap();
        fs::write(photos_dir.join("p2.jpg"), minimal_jpeg(800, 600, 0xC0)).unwrap();
        fs::write(photos_dir.join("p3.jpg"), minimal_jpeg(800, 600, 0xC0)).unwrap();
        fs::write(
            photos_dir.join(META_FILE_NAME),
            r#"{
                "p1.jpg": { "district": "Vice Beach", "favorite": true },
                "p2.jpg": { "district": "Downtown", "favorite": false },
                "p3.jpg": { "district": "Keys", "favorite": true, "extra": 42 }
            }"#,
        )
        .unwrap();

        // A batch containing a traversal path fails BEFORE deleting valid files.
        assert!(
            delete_photos(
                &data_dir,
                temp.path(),
                &["p1.jpg".into(), "../escape.jpg".into()]
            )
            .is_err()
        );
        assert!(photos_dir.join("p1.jpg").is_file());

        // Valid batch deletes p1 & p2 and removes them from photos-meta.json while preserving p3.
        let after = delete_photos(
            &data_dir,
            temp.path(),
            &["p1.jpg".into(), "p2.jpg".into()],
        )
        .unwrap();
        assert_eq!(after.photos.len(), 1);
        assert_eq!(after.photos[0].file_name, "p3.jpg");
        assert_eq!(after.photos[0].district.as_deref(), Some("Keys"));
        assert!(after.photos[0].favorite);
        assert!(!photos_dir.join("p1.jpg").exists());
        assert!(!photos_dir.join("p2.jpg").exists());

        let raw: Value =
            serde_json::from_slice(&fs::read(photos_dir.join(META_FILE_NAME)).unwrap()).unwrap();
        assert!(raw.get("p1.jpg").is_none());
        assert!(raw.get("p2.jpg").is_none());
        assert_eq!(raw["p3.jpg"]["extra"], Value::from(42));
    }
}
