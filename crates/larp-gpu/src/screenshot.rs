//! Lossless full-resolution swap-chain screenshot capture (`F12` hotkey and
//! `F10 -> World -> Take screenshot (F12)`).
//!
//! Captures the presented swap-chain back buffer strictly **before** Absinth's
//! own overlay pass (`F9`, `F10`, Co-op HUD, toasts) paints onto it — and after
//! the title's UI plane gate so `F11` Clean HUD + `F12` yields a 100% spotless
//! frame.
//!
//! GPU readback waits on the graphics queue fence on a dedicated lightweight
//! background worker thread so the render loop is never stalled. Supported
//! swap-chain formats (`R8G8B8A8_UNORM/_SRGB`, `B8G8B8A8_UNORM/_SRGB`, and
//! `R10G10B10A2_UNORM` SDR / HDR10 PQ) are converted to 8-bit RGB, encoded as a
//! standard lossless PNG using `zlib-rs` (with Sub scanline filtering and IEEE
//! CRC-32), written atomically (`.tmp` + rename) into the configured Photos
//! directory (`<data_dir>\7952987A\Photos\absinth-YYYYMMDD-HHMMSS-mmm.png`),
//! tagged with the active in-game district via the registered callback, and
//! acknowledged with a 1.5-second `"Screenshot saved"` bottom toast.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

/// Default keyboard hotkey label for screenshot capture.
pub const HOTKEY_LABEL: &str = "F12";

/// Callback invoked after a screenshot PNG is atomically persisted on disk:
/// `(photos_dir, filename)`.
pub type OnSavedHook = fn(&Path, &str);

#[derive(Clone)]
struct ScreenshotConfig {
    photos_dir: PathBuf,
    on_saved: Option<OnSavedHook>,
}

static CONFIG: Mutex<Option<ScreenshotConfig>> = Mutex::new(None);
static REQUESTED: AtomicBool = AtomicBool::new(false);

/// Configures the target Photos directory and optional post-save hook
/// (typically `larp_hle::record_photo_district`).
pub fn configure(photos_dir: PathBuf, on_saved: Option<OnSavedHook>) {
    *CONFIG.lock().unwrap_or_else(|e| e.into_inner()) = Some(ScreenshotConfig {
        photos_dir,
        on_saved,
    });
}

/// Returns the currently configured Photos directory, if any.
pub fn photos_dir() -> Option<PathBuf> {
    CONFIG
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|cfg| cfg.photos_dir.clone())
}

/// Requests a lossless full-resolution screenshot on the next present.
pub fn request() {
    REQUESTED.store(true, Ordering::Release);
}

/// Returns whether a screenshot capture is pending for the upcoming present.
pub(crate) fn pending() -> bool {
    REQUESTED.load(Ordering::Acquire)
}

/// Consumes a pending screenshot request (`true` once per trigger).
pub(crate) fn take_request() -> bool {
    REQUESTED.swap(false, Ordering::AcqRel)
}

/// Back-buffer pixel encoding handled by the screenshot converter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Rgba8,
    Bgra8,
    R10G10B10A2Sdr,
    R10G10B10A2Hdr10,
}

impl PixelFormat {
    /// Classifies a swap-chain `DXGI_FORMAT` and HDR10 state into a supported
    /// screenshot conversion path.
    pub fn from_dxgi(format: DXGI_FORMAT, hdr_active: bool) -> Option<Self> {
        match format {
            DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => Some(Self::Rgba8),
            DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => Some(Self::Bgra8),
            DXGI_FORMAT_R10G10B10A2_UNORM => Some(if hdr_active {
                Self::R10G10B10A2Hdr10
            } else {
                Self::R10G10B10A2Sdr
            }),
            _ => None,
        }
    }
}

/// Recorded GPU copy waiting on the graphics queue fence before CPU encode.
pub(crate) struct PendingScreenshot {
    buffer: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    pixel_format: PixelFormat,
    width: u32,
    height: u32,
    hdr_active: bool,
}

// SAFETY: D3D12 `ID3D12Resource` COM objects are free-threaded.
unsafe impl Send for PendingScreenshot {}

struct ScreenshotJob {
    shot: PendingScreenshot,
    fence: ID3D12Fence,
    fence_value: u64,
}

// SAFETY: D3D12 `ID3D12Resource` and `ID3D12Fence` COM objects are free-threaded.
unsafe impl Send for ScreenshotJob {}

/// Records a `CopyTextureRegion` of `back` (which must already be in
/// `D3D12_RESOURCE_STATE_COPY_SOURCE`) into an on-demand `READBACK` buffer.
pub(crate) fn record_copy(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    format: DXGI_FORMAT,
    hdr_active: bool,
) -> Option<PendingScreenshot> {
    let Some(pixel_format) = PixelFormat::from_dxgi(format, hdr_active) else {
        tracing::warn!(format = format.0, "screenshot: unsupported swap-chain format");
        return None;
    };

    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0u64;
    // SAFETY: `back` is a live swap-chain texture; `device` is our live host device.
    let tex_desc = unsafe {
        let desc = back.GetDesc();
        device.GetCopyableFootprints(
            &desc,
            0,
            1,
            0,
            Some(&mut footprint),
            None,
            None,
            Some(&mut total),
        );
        desc
    };
    let width = tex_desc.Width as u32;
    let height = tex_desc.Height;
    if width == 0 || height == 0 || total == 0 {
        tracing::warn!(width, height, total, "screenshot: invalid back-buffer dimensions");
        return None;
    }

    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let buf_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: valid readback buffer description and open graphics command list.
    unsafe {
        if let Err(e) = device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &buf_desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut buffer,
        ) {
            tracing::warn!(error = %e, bytes = total, "screenshot: could not create readback buffer");
            return None;
        }
        let buffer = buffer?;
        crate::hostmem::committed(crate::hostmem::Pool::ReadBack, &heap, &buffer);

        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(back),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);

        Some(PendingScreenshot {
            buffer,
            footprint,
            pixel_format,
            width,
            height,
            hdr_active,
        })
    }
}

/// Hands a recorded screenshot copy off to the background encoder thread so the
/// render loop never waits on the GPU fence or disk I/O.
///
/// Pass `fence_value == 0` when the command list was executed synchronously and
/// has already finished on the GPU.
pub(crate) fn submit(shot: PendingScreenshot, fence: ID3D12Fence, fence_value: u64) {
    let Some(tx) = worker_channel() else {
        tracing::warn!("screenshot: background encoder worker unavailable");
        return;
    };
    let job = ScreenshotJob {
        shot,
        fence,
        fence_value,
    };
    if let Err(e) = tx.try_send(job) {
        tracing::warn!(error = %e, "screenshot: encoder queue full; dropping capture");
    }
}

fn worker_channel() -> Option<&'static mpsc::SyncSender<ScreenshotJob>> {
    static TX: OnceLock<Option<mpsc::SyncSender<ScreenshotJob>>> = OnceLock::new();
    TX.get_or_init(|| {
        // Cap queued full-res readback buffers so rapid F12 mashing cannot spike RAM.
        let (tx, rx) = mpsc::sync_channel::<ScreenshotJob>(4);
        match std::thread::Builder::new()
            .name("absinth-screenshot".into())
            .spawn(move || worker_loop(rx))
        {
            Ok(_) => Some(tx),
            Err(e) => {
                tracing::warn!(error = %e, "screenshot: could not spawn worker thread");
                None
            }
        }
    })
    .as_ref()
}

fn worker_loop(rx: mpsc::Receiver<ScreenshotJob>) {
    // SAFETY: plain auto-reset Win32 event owned by this thread.
    let event = unsafe { CreateEventW(None, false, false, None) }.ok();
    while let Ok(job) = rx.recv() {
        process_job(job, event);
    }
    if let Some(handle) = event {
        // SAFETY: event created above and no longer in use.
        unsafe {
            let _ = CloseHandle(handle);
        }
    }
}

fn wait_for_fence(fence: &ID3D12Fence, value: u64, event: Option<HANDLE>) -> bool {
    if value == 0 {
        return true;
    }
    // SAFETY: `fence` is a live COM object; `event` is our owned Win32 handle.
    unsafe {
        if fence.GetCompletedValue() >= value {
            return true;
        }
        let Some(handle) = event else {
            return false;
        };
        if let Err(e) = fence.SetEventOnCompletion(value, handle) {
            tracing::warn!(error = %e, value, "screenshot: SetEventOnCompletion failed");
            return false;
        }
        let waited = WaitForSingleObject(handle, 10_000);
        if waited != WAIT_OBJECT_0 {
            tracing::warn!(value, result = waited.0, "screenshot: timed out waiting for GPU fence");
            return false;
        }
        true
    }
}

fn process_job(job: ScreenshotJob, event: Option<HANDLE>) {
    let ScreenshotJob {
        shot,
        fence,
        fence_value,
    } = job;

    if !wait_for_fence(&fence, fence_value, event) {
        return;
    }

    let Some(cfg) = CONFIG.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        tracing::warn!("screenshot: Photos directory not configured; skipping save");
        return;
    };

    let width = shot.width;
    let height = shot.height;
    let row_pitch = shot.footprint.Footprint.RowPitch as usize;
    let offset = shot.footprint.Offset as usize;
    let mapped_len = match row_pitch.checked_mul(height as usize) {
        Some(len) if len > 0 => len,
        _ => {
            tracing::warn!(width, height, row_pitch, "screenshot: invalid mapped buffer size");
            return;
        }
    };

    let rgb = {
        let mut ptr = std::ptr::null_mut();
        let read_range = D3D12_RANGE {
            Begin: offset,
            End: offset.saturating_add(mapped_len),
        };
        // SAFETY: GPU fence has reached `fence_value`, so the readback copy is complete.
        let map_res = unsafe { shot.buffer.Map(0, Some(&read_range), Some(&mut ptr)) };
        if let Err(e) = map_res {
            tracing::warn!(error = %e, "screenshot: failed to map readback buffer");
            return;
        }
        // SAFETY: mapped pointer spans `offset + mapped_len` bytes from the GPU copy.
        let pixels = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>().add(offset), mapped_len) };
        let rgb = convert_to_rgb8(shot.pixel_format, width, height, row_pitch, pixels);
        let written_none = D3D12_RANGE { Begin: 0, End: 0 };
        // SAFETY: paired with `Map` above; CPU performed read-only access.
        unsafe {
            shot.buffer.Unmap(0, Some(&written_none));
        }
        rgb
    };
    // Release the GPU readback buffer immediately before CPU PNG compression.
    drop(shot.buffer);

    let Some(rgb) = rgb else {
        tracing::warn!(
            width,
            height,
            row_pitch,
            format = ?shot.pixel_format,
            "screenshot: pixel conversion failed"
        );
        return;
    };

    let Some(png) = encode_png_rgb8(width, height, &rgb) else {
        tracing::warn!(width, height, "screenshot: PNG encoding failed");
        return;
    };

    match save_png_to_photos_dir(&cfg.photos_dir, &png) {
        Ok(saved_name) => {
            if let Some(on_saved) = cfg.on_saved {
                on_saved(&cfg.photos_dir, &saved_name);
            }
            crate::overlay::show_screenshot_toast();
            tracing::info!(
                file = %saved_name,
                dir = %cfg.photos_dir.display(),
                width,
                height,
                bytes = png.len(),
                hdr = shot.hdr_active,
                "screenshot: saved lossless PNG"
            );
        }
        Err(e) => {
            tracing::warn!(
                error = %e,
                dir = %cfg.photos_dir.display(),
                "screenshot: failed to write PNG file"
            );
        }
    }
}

/// Converts a row-pitched swap-chain pixel buffer into tightly packed 8-bit RGB
/// (`width * height * 3` bytes).
pub fn convert_to_rgb8(
    format: PixelFormat,
    width: u32,
    height: u32,
    row_pitch: usize,
    src: &[u8],
) -> Option<Vec<u8>> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return None;
    }
    let row_bytes = w.checked_mul(4)?;
    if row_pitch < row_bytes {
        return None;
    }
    let min_src = row_pitch
        .checked_mul(h.saturating_sub(1))?
        .checked_add(row_bytes)?;
    if src.len() < min_src {
        return None;
    }

    let out_len = w.checked_mul(h)?.checked_mul(3)?;
    let mut out = vec![0u8; out_len];

    match format {
        PixelFormat::Rgba8 => {
            for y in 0..h {
                let src_row = &src[y * row_pitch..y * row_pitch + row_bytes];
                let dst_row = &mut out[y * w * 3..(y + 1) * w * 3];
                for (px, dst) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(3)) {
                    dst[0] = px[0];
                    dst[1] = px[1];
                    dst[2] = px[2];
                }
            }
        }
        PixelFormat::Bgra8 => {
            for y in 0..h {
                let src_row = &src[y * row_pitch..y * row_pitch + row_bytes];
                let dst_row = &mut out[y * w * 3..(y + 1) * w * 3];
                for (px, dst) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(3)) {
                    dst[0] = px[2];
                    dst[1] = px[1];
                    dst[2] = px[0];
                }
            }
        }
        PixelFormat::R10G10B10A2Sdr => {
            for y in 0..h {
                let src_row = &src[y * row_pitch..y * row_pitch + row_bytes];
                let dst_row = &mut out[y * w * 3..(y + 1) * w * 3];
                for (px, dst) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(3)) {
                    let word = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
                    let r10 = word & 0x3FF;
                    let g10 = (word >> 10) & 0x3FF;
                    let b10 = (word >> 20) & 0x3FF;
                    dst[0] = unorm10_to_u8(r10);
                    dst[1] = unorm10_to_u8(g10);
                    dst[2] = unorm10_to_u8(b10);
                }
            }
        }
        PixelFormat::R10G10B10A2Hdr10 => {
            let pq_lut = pq_eotf_lut();
            for y in 0..h {
                let src_row = &src[y * row_pitch..y * row_pitch + row_bytes];
                let dst_row = &mut out[y * w * 3..(y + 1) * w * 3];
                for (px, dst) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(3)) {
                    let word = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
                    let rgb = hdr10_word_to_srgb8_with_lut(word, pq_lut);
                    dst.copy_from_slice(&rgb);
                }
            }
        }
    }

    Some(out)
}

#[inline]
fn unorm10_to_u8(v10: u32) -> u8 {
    (((v10 & 0x3FF) * 255 + 511) / 1023) as u8
}

/// SMPTE ST 2084 PQ EOTF constants.
const PQ_M1: f64 = 2610.0 / 16384.0;
const PQ_M2: f64 = 2523.0 / 4096.0 * 128.0;
const PQ_C1: f64 = 3424.0 / 4096.0;
const PQ_C2: f64 = 2413.0 / 4096.0 * 32.0;
const PQ_C3: f64 = 2392.0 / 4096.0 * 32.0;

/// ITU-R BT.2408 SDR reference diffuse white in nits used to normalize HDR
/// luminance prior to Reinhard tone mapping.
const HDR_TONEMAP_REF_WHITE_NITS: f32 = 203.0;

/// Linear BT.2020 to linear BT.709 color gamut matrix (exact inverse of
/// `crate::hdr::P709_TO_P2020`, preserving D65 white).
const P2020_TO_P709: [[f32; 3]; 3] = [
    [1.660491, -0.5876411, -0.0728499],
    [-0.1245505, 1.1328999, -0.0083494],
    [-0.0181508, -0.1005789, 1.1187297],
];

/// SMPTE ST 2084 EOTF: 0..=1 PQ signal to absolute luminance in nits (0..=10000).
pub fn pq_decode_nits(pq: f64) -> f64 {
    let x = pq.clamp(0.0, 1.0);
    if x == 0.0 {
        return 0.0;
    }
    let v = x.powf(1.0 / PQ_M2);
    let num = (v - PQ_C1).max(0.0);
    let den = (PQ_C2 - PQ_C3 * v).max(1e-12);
    10_000.0 * (num / den).powf(1.0 / PQ_M1)
}

fn pq_eotf_lut() -> &'static [f32; 1024] {
    static LUT: OnceLock<[f32; 1024]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = [0.0f32; 1024];
        for (i, slot) in table.iter_mut().enumerate() {
            *slot = pq_decode_nits(i as f64 / 1023.0) as f32;
        }
        table
    })
}

/// Converts a linear `[0, 1]` sRGB channel to IEC 61966-2-1 gamma-encoded 8-bit.
#[inline]
fn linear_to_srgb8(c: f32) -> u8 {
    let x = c.clamp(0.0, 1.0);
    let srgb = if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Converts one `R10G10B10A2_UNORM` HDR10 PQ BT.2020 texel to SDR sRGB8 via
/// PQ EOTF -> linear BT.2020 -> linear BT.709 -> Reinhard -> sRGB OETF.
pub fn hdr10_word_to_srgb8(word: u32) -> [u8; 3] {
    hdr10_word_to_srgb8_with_lut(word, pq_eotf_lut())
}

#[inline]
fn hdr10_word_to_srgb8_with_lut(word: u32, pq_lut: &[f32; 1024]) -> [u8; 3] {
    let r2020 = pq_lut[(word & 0x3FF) as usize];
    let g2020 = pq_lut[((word >> 10) & 0x3FF) as usize];
    let b2020 = pq_lut[((word >> 20) & 0x3FF) as usize];

    let inv_white = 1.0 / HDR_TONEMAP_REF_WHITE_NITS;
    let mut rgb = [0u8; 3];
    for (i, row) in P2020_TO_P709.iter().enumerate() {
        let lin709_nits = (row[0] * r2020 + row[1] * g2020 + row[2] * b2020).max(0.0);
        let scaled = lin709_nits * inv_white;
        let mapped = scaled / (1.0 + scaled);
        rgb[i] = linear_to_srgb8(mapped);
    }
    rgb
}

/// Encodes tightly packed 8-bit RGB pixels (`width * height * 3` bytes) as a
/// standard lossless PNG (`IHDR` color type 2 + Sub-filtered zlib `IDAT` + `IEND`).
pub fn encode_png_rgb8(width: u32, height: u32, rgb: &[u8]) -> Option<Vec<u8>> {
    let w = width as usize;
    let h = height as usize;
    let stride = w.checked_mul(3)?;
    let expected = stride.checked_mul(h)?;
    if w == 0 || h == 0 || rgb.len() != expected {
        return None;
    }

    // PNG filter type 1 (Sub): 100% lossless and compresses 3D scenes ~35% smaller
    // than filter type 0 at negligible CPU cost.
    let mut filtered = Vec::with_capacity(h.checked_mul(stride.checked_add(1)?)?);
    for y in 0..h {
        let row = &rgb[y * stride..(y + 1) * stride];
        filtered.push(1);
        for (i, &b) in row.iter().enumerate() {
            let left = if i >= 3 { row[i - 3] } else { 0 };
            filtered.push(b.wrapping_sub(left));
        }
    }

    let mut compressed = vec![0u8; zlib_rs::compress_bound(filtered.len())];
    let (idat, rc) =
        zlib_rs::compress_slice(&mut compressed, &filtered, zlib_rs::DeflateConfig::new(3));
    if rc != zlib_rs::ReturnCode::Ok {
        return None;
    }

    let mut png = Vec::with_capacity(8 + 25 + 12 + idat.len() + 12);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth: 8
    ihdr[9] = 2; // color type: Truecolor RGB
    ihdr[10] = 0; // compression: deflate/inflate
    ihdr[11] = 0; // filter: adaptive
    ihdr[12] = 0; // interlace: none
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", idat);
    write_png_chunk(&mut png, b"IEND", &[]);
    Some(png)
}

fn write_png_chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let crc = ieee_crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 8 {
            c = if (c & 1) != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

/// Standard IEEE 802.3 CRC-32 (`0xEDB88320`) used by PNG chunks.
pub fn ieee_crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc = CRC32_TABLE[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

/// Local calendar timestamp components used for screenshot filenames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenshotTimestamp {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub millis: u16,
}

/// Formats `absinth-YYYYMMDD-HHMMSS-mmm.png` (or `-<suffix>.png` on sub-ms collision).
pub fn format_screenshot_filename(
    ts: ScreenshotTimestamp,
    collision_suffix: Option<u32>,
) -> String {
    match collision_suffix {
        None => format!(
            "absinth-{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}.png",
            ts.year, ts.month, ts.day, ts.hour, ts.minute, ts.second, ts.millis
        ),
        Some(n) => format!(
            "absinth-{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}-{n}.png",
            ts.year, ts.month, ts.day, ts.hour, ts.minute, ts.second, ts.millis
        ),
    }
}

fn local_timestamp() -> ScreenshotTimestamp {
    let mut st = windows_sys::Win32::Foundation::SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    // SAFETY: valid out-pointer to `SYSTEMTIME`.
    unsafe {
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st);
    }
    ScreenshotTimestamp {
        year: st.wYear,
        month: st.wMonth,
        day: st.wDay,
        hour: st.wHour,
        minute: st.wMinute,
        second: st.wSecond,
        millis: st.wMilliseconds,
    }
}

/// Atomically writes `bytes` to `photos_dir/<filename>` via `.tmp` + `sync_all` + `rename`.
/// Creates `photos_dir` if it does not exist yet.
pub fn write_file_atomic(photos_dir: &Path, filename: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    if photos_dir.as_os_str().is_empty()
        || filename.is_empty()
        || filename.contains(['/', '\\', ':'])
        || filename.contains("..")
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid screenshot destination path",
        ));
    }
    fs::create_dir_all(photos_dir)?;

    static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let tmp = photos_dir.join(format!(".{filename}.{}.{seq}.tmp", std::process::id()));
    let dest = photos_dir.join(filename);

    let write_res = (|| -> io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }

    if let Err(e) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(dest)
}

fn save_png_to_photos_dir(photos_dir: &Path, png: &[u8]) -> io::Result<String> {
    fs::create_dir_all(photos_dir)?;
    let ts = local_timestamp();
    let mut chosen = format_screenshot_filename(ts, None);
    if photos_dir.join(&chosen).exists() {
        for suffix in 1u32..=999 {
            let candidate = format_screenshot_filename(ts, Some(suffix));
            if !photos_dir.join(&candidate).exists() {
                chosen = candidate;
                break;
            }
        }
    }
    write_file_atomic(photos_dir, &chosen, png)?;
    Ok(chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_png_chunks(png: &[u8]) -> Vec<([u8; 4], &[u8])> {
        assert!(png.len() >= 8);
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let mut chunks = Vec::new();
        let mut pos = 8usize;
        while pos < png.len() {
            let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
            let kind: [u8; 4] = png[pos + 4..pos + 8].try_into().unwrap();
            let data = &png[pos + 8..pos + 8 + len];
            let stored_crc =
                u32::from_be_bytes(png[pos + 8 + len..pos + 12 + len].try_into().unwrap());
            let computed_crc = ieee_crc32(&png[pos + 4..pos + 8 + len]);
            assert_eq!(
                stored_crc,
                computed_crc,
                "CRC mismatch for chunk {:?}",
                std::str::from_utf8(&kind)
            );
            chunks.push((kind, data));
            pos += 12 + len;
        }
        assert_eq!(pos, png.len());
        chunks
    }

    fn unfilter_sub_rgb8(width: usize, height: usize, filtered: &[u8]) -> Vec<u8> {
        let stride = width * 3;
        assert_eq!(filtered.len(), height * (stride + 1));
        let mut out = Vec::with_capacity(height * stride);
        for y in 0..height {
            let row_in = &filtered[y * (stride + 1)..(y + 1) * (stride + 1)];
            assert_eq!(row_in[0], 1, "expected Sub filter byte");
            let row_start = out.len();
            for i in 0..stride {
                let left = if i >= 3 { out[row_start + i - 3] } else { 0 };
                out.push(row_in[1 + i].wrapping_add(left));
            }
        }
        out
    }

    #[test]
    fn png_encoder_produces_valid_signature_ihdr_idat_iend_crc32_and_lossless_pixels() {
        // Known IEEE CRC-32 check vector ("123456789" -> 0xCBF43926).
        assert_eq!(ieee_crc32(b"123456789"), 0xCBF4_3926);

        let width = 4u32;
        let height = 3u32;
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                rgb.push((x * 60 + y * 15) as u8);
                rgb.push((255 - x * 40) as u8);
                rgb.push((y * 90 + x * 7) as u8);
            }
        }

        let png = encode_png_rgb8(width, height, &rgb).expect("PNG encode");
        let chunks = parse_png_chunks(&png);
        assert_eq!(chunks.len(), 3);
        assert_eq!(&chunks[0].0, b"IHDR");
        assert_eq!(&chunks[1].0, b"IDAT");
        assert_eq!(&chunks[2].0, b"IEND");
        assert!(chunks[2].1.is_empty());

        let ihdr = chunks[0].1;
        assert_eq!(ihdr.len(), 13);
        assert_eq!(u32::from_be_bytes(ihdr[0..4].try_into().unwrap()), width);
        assert_eq!(u32::from_be_bytes(ihdr[4..8].try_into().unwrap()), height);
        assert_eq!(&ihdr[8..13], &[8, 2, 0, 0, 0]);

        let expected_filtered_len = height as usize * (width as usize * 3 + 1);
        let mut inflated = vec![0u8; expected_filtered_len];
        let (decoded, rc) = zlib_rs::decompress_slice(
            &mut inflated,
            chunks[1].1,
            zlib_rs::InflateConfig::default(),
        );
        assert_eq!(rc, zlib_rs::ReturnCode::Ok);
        let roundtrip = unfilter_sub_rgb8(width as usize, height as usize, decoded);
        assert_eq!(roundtrip, rgb);
    }

    #[test]
    fn pixel_converters_handle_rgba8_bgra8_and_r10g10b10a2_sdr_with_row_padding() {
        // 2x2 image with row_pitch = 16 (8 bytes pixels + 8 bytes padding).
        let bgra_rows: [u8; 32] = [
            // Row 0: (B=10, G=20, R=30, A=255), (B=200, G=150, R=100, A=128) + padding
            10, 20, 30, 255, 200, 150, 100, 128, 0xDE, 0xAD, 0xBE, 0xEF, 0, 0, 0, 0,
            // Row 1: (B=0, G=255, R=0, A=255), (B=255, G=0, R=255, A=0) + padding
            0, 255, 0, 255, 255, 0, 255, 0, 0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 0,
        ];
        let bgra_rgb = convert_to_rgb8(PixelFormat::Bgra8, 2, 2, 16, &bgra_rows).unwrap();
        assert_eq!(
            bgra_rgb,
            vec![30, 20, 10, 100, 150, 200, 0, 255, 0, 255, 0, 255]
        );

        let rgba_rgb = convert_to_rgb8(PixelFormat::Rgba8, 2, 2, 16, &bgra_rows).unwrap();
        assert_eq!(
            rgba_rgb,
            vec![10, 20, 30, 200, 150, 100, 0, 255, 0, 255, 0, 255]
        );

        // R10G10B10A2 SDR: pack pure red (1023,0,0), pure green (0,1023,0), mid grey (512,512,512), white (1023,1023,1023)
        let pack = |r: u32, g: u32, b: u32| (r & 0x3FF) | ((g & 0x3FF) << 10) | ((b & 0x3FF) << 20) | (3 << 30);
        let words = [
            pack(1023, 0, 0),
            pack(0, 1023, 0),
            0xDEAD_BEEF, // row 0 padding
            pack(512, 512, 512),
            pack(1023, 1023, 1023),
            0xCAFE_BABE, // row 1 padding
        ];
        let raw: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let sdr_rgb = convert_to_rgb8(PixelFormat::R10G10B10A2Sdr, 2, 2, 12, &raw).unwrap();
        assert_eq!(
            sdr_rgb,
            vec![255, 0, 0, 0, 255, 0, 128, 128, 128, 255, 255, 255]
        );
    }

    #[test]
    fn hdr10_pq_tonemap_is_monotonic_preserves_neutral_white_and_compresses_highlights() {
        // Verify ST.2084 PQ encode/decode round-trip against `crate::hdr::pq_encode`.
        for &nits in &[0.0_f64, 10.0, 100.0, 203.0, 1000.0, 4000.0, 10_000.0] {
            let encoded = crate::hdr::pq_encode(nits);
            let decoded = pq_decode_nits(encoded);
            let tol = (nits * 1e-4).max(1e-3);
            assert!(
                (decoded - nits).abs() <= tol,
                "PQ round-trip mismatch at {nits} nits: got {decoded}"
            );
        }

        let pack_pq_white = |nits: f64| {
            let code = (crate::hdr::pq_encode(nits) * 1023.0).round() as u32;
            code | (code << 10) | (code << 20) | (3 << 30)
        };

        let black = hdr10_word_to_srgb8(pack_pq_white(0.0));
        let dim = hdr10_word_to_srgb8(pack_pq_white(36.0));
        let diffuse_white = hdr10_word_to_srgb8(pack_pq_white(203.0));
        let bright_hdr = hdr10_word_to_srgb8(pack_pq_white(1000.0));
        let peak_hdr = hdr10_word_to_srgb8(pack_pq_white(10_000.0));

        assert_eq!(black, [0, 0, 0]);
        // D65 neutral grays remain neutral across BT.2020 -> BT.709 matrix.
        for rgb in [dim, diffuse_white, bright_hdr, peak_hdr] {
            assert!(rgb[0].abs_diff(rgb[1]) <= 1 && rgb[1].abs_diff(rgb[2]) <= 1, "neutral shift: {rgb:?}");
        }
        assert!(dim[0] > black[0] && diffuse_white[0] > dim[0]);
        assert!(bright_hdr[0] > diffuse_white[0] && peak_hdr[0] >= bright_hdr[0]);
        // Diffuse white (203 nits) maps cleanly into natural SDR white range (~185..195),
        // while 1000-nit highlights preserve headroom without clipping to pure white prematurely.
        assert!((180..=196).contains(&diffuse_white[0]), "diffuse_white={diffuse_white:?}");
        assert!((225..=245).contains(&bright_hdr[0]), "bright_hdr={bright_hdr:?}");

        // Convert via full buffer API too.
        let words = [pack_pq_white(0.0), pack_pq_white(203.0)];
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let out = convert_to_rgb8(PixelFormat::R10G10B10A2Hdr10, 2, 1, 8, &bytes).unwrap();
        assert_eq!(&out[0..3], &black);
        assert_eq!(&out[3..6], &diffuse_white);
    }

    #[test]
    fn atomic_file_write_creates_dir_and_leaves_no_tmp_files() {
        static TEST_SEQ: AtomicU64 = AtomicU64::new(0);
        let id = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "absinth_screenshot_test_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let photos_dir = root.join("7952987A").join("Photos");

        let ts = ScreenshotTimestamp {
            year: 2026,
            month: 12,
            day: 14,
            hour: 15,
            minute: 30,
            second: 45,
            millis: 7,
        };
        let filename = format_screenshot_filename(ts, None);
        assert_eq!(filename, "absinth-20261214-153045-007.png");
        let colliding = format_screenshot_filename(ts, Some(2));
        assert_eq!(colliding, "absinth-20261214-153045-007-2.png");

        let png = encode_png_rgb8(2, 1, &[255, 0, 0, 0, 255, 0]).unwrap();
        let dest = write_file_atomic(&photos_dir, &filename, &png).unwrap();
        assert_eq!(dest, photos_dir.join(&filename));
        assert_eq!(fs::read(&dest).unwrap(), png);

        let entries: Vec<_> = fs::read_dir(&photos_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].to_str(), Some(filename.as_str()));

        // Reject path traversal filenames.
        assert!(write_file_atomic(&photos_dir, "../escape.png", &png).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn dxgi_format_classification_covers_sdr_and_hdr10() {
        assert_eq!(
            PixelFormat::from_dxgi(DXGI_FORMAT_R8G8B8A8_UNORM, false),
            Some(PixelFormat::Rgba8)
        );
        assert_eq!(
            PixelFormat::from_dxgi(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, false),
            Some(PixelFormat::Rgba8)
        );
        assert_eq!(
            PixelFormat::from_dxgi(DXGI_FORMAT_B8G8R8A8_UNORM, false),
            Some(PixelFormat::Bgra8)
        );
        assert_eq!(
            PixelFormat::from_dxgi(DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, false),
            Some(PixelFormat::Bgra8)
        );
        assert_eq!(
            PixelFormat::from_dxgi(DXGI_FORMAT_R10G10B10A2_UNORM, false),
            Some(PixelFormat::R10G10B10A2Sdr)
        );
        assert_eq!(
            PixelFormat::from_dxgi(DXGI_FORMAT_R10G10B10A2_UNORM, true),
            Some(PixelFormat::R10G10B10A2Hdr10)
        );
        assert_eq!(PixelFormat::from_dxgi(DXGI_FORMAT_UNKNOWN, false), None);
    }
}
