//! Live runtime toggle for title screen effects on retail build 1.0.2.1
//! (currently `lens_flares`).
//!
//! Once a frame the title builds its post-processing settings from the frame's
//! time-of-day array (`VALUES`, one `f32` per variable index). We redirect the
//! single call that builds those settings (`RVA 0x0162_dda4 -> 0x0162_ddb0`):
//! when lens flares are enabled (the default), the hook returns immediately
//! with zero writes and no return-stub rewrite. When disabled, it temporarily
//! zeroes `VALUES[0x33c]` (`postfx_lens_flares_intensity`, JOAAT `0x62c65d0a`,
//! default `1.0`) for the duration of the builder and restores the original
//! value immediately on return so toggling back on works live with zero shader
//! or pipeline cache impact.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use larp_loader::callhook::{self, Regs};

/// The first 16 hex digits of retail build 1.0.2.1's BLAKE3 hash.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

/// `title+0x0162_dda4: call title+0x0162_ddb0`, post-processing settings build.
const BUILD_CALL_SITE: usize = 0x0162_dda4;
const BUILDER: usize = 0x0162_ddb0;
/// Per-frame timecycle variable values (`f32` indexed by variable id).
const VALUES: usize = 0x0ab4_8d40;
/// `postfx_lens_flares_intensity` in timecycle table `0x065d_9a20` (`0x62c65d0a`).
const LENS_FLARES_INDEX: usize = 0x33c;

/// Whether the title's lens flares are enabled (`true` = default / untouched).
static LENS_FLARES_ENABLED: AtomicBool = AtomicBool::new(true);
static BASE: AtomicUsize = AtomicUsize::new(0);
static RETURN_STUB: AtomicUsize = AtomicUsize::new(0);

/// Saved state while the builder is executing on the current thread.
struct UnderWay {
    back: u64,
    saved: Option<f32>,
}

thread_local! {
    static UNDER_WAY: RefCell<UnderWay> = const { RefCell::new(UnderWay { back: 0, saved: None }) };
}

/// Enables (`true`, default) or disables (`false`) lens flares live.
pub fn set_lens_flares(enabled: bool) {
    LENS_FLARES_ENABLED.store(enabled, Ordering::Release);
}

/// Whether lens flares are currently enabled (`true` by default).
pub fn lens_flares_enabled() -> bool {
    LENS_FLARES_ENABLED.load(Ordering::Acquire)
}

/// Zeroes `values[LENS_FLARES_INDEX]` and returns the previous value.
///
/// # Safety
/// `values` must point to an array holding at least `LENS_FLARES_INDEX + 1` floats.
unsafe fn neutralise_lens_flares(values: *mut f32) -> f32 {
    // SAFETY: caller guarantees `LENS_FLARES_INDEX` is in bounds.
    unsafe {
        let slot = values.add(LENS_FLARES_INDEX);
        let prev = slot.read();
        slot.write(0.0);
        prev
    }
}

/// Restores `values[LENS_FLARES_INDEX]` to `was`.
///
/// # Safety
/// `values` must point to an array holding at least `LENS_FLARES_INDEX + 1` floats.
unsafe fn restore_lens_flares(values: *mut f32, was: f32) {
    // SAFETY: caller guarantees `LENS_FLARES_INDEX` is in bounds.
    unsafe { values.add(LENS_FLARES_INDEX).write(was) };
}

/// Before the post-processing builder runs: zero `postfx_lens_flares_intensity`
/// only when lens flares are disabled. Default (`enabled`) is a pure fast-path
/// return with zero memory writes and no return-address rewrite.
unsafe extern "C" fn building(regs: *mut Regs) {
    if lens_flares_enabled() {
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    let stub = RETURN_STUB.load(Ordering::Acquire);
    if base == 0 || stub == 0 {
        return;
    }
    UNDER_WAY.with_borrow_mut(|under_way| {
        if under_way.saved.is_some() {
            return;
        }
        // SAFETY: `VALUES` is the title's timecycle array for verified build 1.0.2.1;
        // `regs` is `callhook`'s saved register frame whose `ret` may be redirected.
        unsafe {
            let prev = neutralise_lens_flares((base + VALUES) as *mut f32);
            under_way.saved = Some(prev);
            under_way.back = (*regs).ret;
            (*regs).ret = stub as u64;
        }
    });
}

/// After the post-processing builder returns: restore `postfx_lens_flares_intensity`
/// and resume at the original caller.
unsafe extern "C" fn built(_rax: u64, back_to: *mut u64) {
    UNDER_WAY.with_borrow_mut(|under_way| {
        let base = BASE.load(Ordering::Acquire);
        // SAFETY: restores the slot saved by `building` on this thread and
        // writes the real return address into `after_stub`'s return slot.
        unsafe {
            if let Some(was) = under_way.saved.take()
                && base != 0
            {
                restore_lens_flares((base + VALUES) as *mut f32, was);
            }
            *back_to = under_way.back;
        }
    });
}

/// Redirects the post-processing builder call on retail build 1.0.2.1 (`blake3_hex`).
///
/// # Safety
/// `base` is the mapped title image and no title thread is running yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        tracing::warn!("screenfx: not build 1.0.2.1, lens_flares option does nothing");
        return;
    }
    let stub = match callhook::after_stub(built) {
        Ok(stub) => stub,
        Err(e) => {
            tracing::warn!(error = %e, "screenfx: no return stub, lens_flares option does nothing");
            return;
        }
    };
    BASE.store(base, Ordering::Release);
    RETURN_STUB.store(stub, Ordering::Release);
    // SAFETY: caller's invariant; `redirect_call` verifies the 5-byte call instruction first.
    match unsafe { callhook::redirect_call(base + BUILD_CALL_SITE, base + BUILDER, building) } {
        Ok(()) => tracing::info!("screenfx: lens_flares hook installed (live toggle)"),
        Err(e) => tracing::warn!(error = %e, "screenfx: lens_flares hook not installed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lens_flares_defaults_enabled_and_toggles_cleanly() {
        assert!(lens_flares_enabled());
        set_lens_flares(false);
        assert!(!lens_flares_enabled());
        set_lens_flares(true);
        assert!(lens_flares_enabled());
    }

    #[test]
    fn neutralise_and_restore_touch_only_lens_flares_index() {
        let before: Vec<f32> = (0..0x400).map(|i| i as f32 * 0.25 + 1.0).collect();
        let mut now = before.clone();
        // SAFETY: `now` has 0x400 elements (> LENS_FLARES_INDEX).
        let saved = unsafe { neutralise_lens_flares(now.as_mut_ptr()) };
        assert_eq!(saved, before[LENS_FLARES_INDEX]);
        assert_eq!(now[LENS_FLARES_INDEX], 0.0);
        let changed: Vec<usize> = (0..now.len()).filter(|&i| now[i] != before[i]).collect();
        assert_eq!(changed, vec![LENS_FLARES_INDEX]);
        // SAFETY: `now` has 0x400 elements (> LENS_FLARES_INDEX).
        unsafe { restore_lens_flares(now.as_mut_ptr(), saved) };
        assert_eq!(now, before);
    }

    #[test]
    fn install_ignores_unknown_build_hash_without_touching_base() {
        // SAFETY: unknown hash returns before touching `base` or installing any hook.
        unsafe { install("0000000000000000", 0) };
        assert_eq!(BASE.load(Ordering::Acquire), 0);
        assert_eq!(RETURN_STUB.load(Ordering::Acquire), 0);
    }
}
