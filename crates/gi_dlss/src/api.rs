//! C API that other mods call; contract in docs/API.md.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::System::LibraryLoader::GetProcAddress;
use windows::core::{PCSTR, s};

pub const API_VERSION: u32 = 2;
const CAP_SR_AVAILABLE: u32 = 0x1;
const CAP_SR_ACTIVE: u32 = 0x8;

static CLIENT_OVERRIDE: AtomicBool = AtomicBool::new(false);

pub fn client_override() -> bool {
    CLIENT_OVERRIDE.load(Ordering::Relaxed)
}

/// The running copy's export of the same name when this copy is the idle one; `F` must match its signature.
fn primary<F: Copy>(name: PCSTR) -> Option<F> {
    if crate::is_primary() {
        return None;
    }
    let function = unsafe { GetProcAddress(crate::primary_module()?, name) }?;
    Some(unsafe { std::mem::transmute_copy(&function) })
}

#[unsafe(no_mangle)]
pub extern "C" fn GiDlss_GetApiVersion() -> u32 {
    if let Some(forward) = primary::<extern "C" fn() -> u32>(s!("GiDlss_GetApiVersion")) {
        return forward();
    }
    API_VERSION
}

#[unsafe(no_mangle)]
pub extern "C" fn GiDlss_GetCapabilities() -> u32 {
    if let Some(forward) = primary::<extern "C" fn() -> u32>(s!("GiDlss_GetCapabilities")) {
        return forward();
    }
    std::panic::catch_unwind(|| {
        let mut caps = crate::fg::capabilities();
        if crate::sr::is_available() {
            caps |= CAP_SR_AVAILABLE;
        }
        if crate::sr::is_active() {
            caps |= CAP_SR_ACTIVE;
        }
        caps
    })
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn GiDlss_SetClientOverride(active: i32) {
    if let Some(forward) = primary::<extern "C" fn(i32)>(s!("GiDlss_SetClientOverride")) {
        return forward(active);
    }
    let active = active != 0;
    if CLIENT_OVERRIDE.swap(active, Ordering::Relaxed) != active {
        crate::info!("client override: {active}");
        let _ = std::panic::catch_unwind(|| crate::fg::set_client_override(active));
        crate::sr::request_reset();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn GiDlss_GetOptimalRenderSize(width: u32, height: u32, quality: i32, render_width: *mut u32, render_height: *mut u32) -> i32 {
    type Function = unsafe extern "C" fn(u32, u32, i32, *mut u32, *mut u32) -> i32;
    if let Some(forward) = primary::<Function>(s!("GiDlss_GetOptimalRenderSize")) {
        return unsafe { forward(width, height, quality, render_width, render_height) };
    }
    if render_width.is_null() || render_height.is_null() {
        return -2;
    }
    match std::panic::catch_unwind(|| crate::sr::optimal_render_size(width, height, quality)) {
        Ok(Some((w, h))) => {
            unsafe {
                *render_width = w;
                *render_height = h;
            }
            0
        }
        _ => -1,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn GiDlss_SetQualityForOutputSize(width: u32, height: u32, quality: i32) {
    if let Some(forward) = primary::<extern "C" fn(u32, u32, i32)>(s!("GiDlss_SetQualityForOutputSize")) {
        return forward(width, height, quality);
    }
    let _ = std::panic::catch_unwind(|| crate::sr::set_quality_override(width, height, quality));
}

#[unsafe(no_mangle)]
pub extern "C" fn GiDlss_RequestReset() {
    if let Some(forward) = primary::<extern "C" fn()>(s!("GiDlss_RequestReset")) {
        return forward();
    }
    crate::sr::request_reset();
}
