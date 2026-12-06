//! Forwards the game's Astrolabe.dll exports when gi_dlss.dll is installed in its place.

mod exports;

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub use exports::ASTROLABE_EXPORTS;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
use windows::core::{PCSTR, PCWSTR, w};

std::arch::global_asm!(include_str!(concat!(env!("OUT_DIR"), "/astrolabe.s")), resolve = sym resolve_astrolabe_export);

unsafe extern "C" {
    static gi_dlss_astrolabe_slots: [AtomicUsize; ASTROLABE_EXPORTS.len()];
    fn gi_dlss_astrolabe_zero();
}

static PROXY: AtomicBool = AtomicBool::new(false);
// 0 until the first Astrolabe call, then the original's handle, or 1 when none loaded.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// Records whether the module the game knows as Astrolabe.dll is this image; call from DllMain.
pub fn detect_proxy() -> bool {
    let proxy = loaded_as_astrolabe();
    PROXY.store(proxy, Ordering::Relaxed);
    proxy
}

pub fn is_proxy() -> bool {
    PROXY.load(Ordering::Relaxed)
}

fn loaded_as_astrolabe() -> bool {
    let Ok(base) = (unsafe { GetModuleHandleW(w!("Astrolabe.dll")) }) else { return false };
    let base = base.0 as usize;
    let size = unsafe {
        let nt = base + *((base + 0x3C) as *const u32) as usize;
        *((nt + 0x50) as *const u32) as usize
    };
    let slots = &raw const gi_dlss_astrolabe_slots as usize;
    (base..base + size).contains(&slots)
}

/// Called once per export on its first use, with every argument register saved by the stub.
extern "C" fn resolve_astrolabe_export(index: u32) -> usize {
    let name = ASTROLABE_EXPORTS[index as usize];
    let symbol = format!("{name}\0");
    let found = original().and_then(|module| unsafe { GetProcAddress(module, PCSTR(symbol.as_ptr())) });
    let address = match found {
        Some(function) => function as usize,
        None => {
            crate::warn!("Astrolabe: unresolved {name}, returns 0");
            gi_dlss_astrolabe_zero as *const () as usize
        }
    };
    unsafe { gi_dlss_astrolabe_slots[index as usize].store(address, Ordering::Release) };
    address
}

fn original() -> Option<HMODULE> {
    let mut handle = ORIGINAL.load(Ordering::Acquire);
    if handle == 0 {
        handle = load_original().map_or(1, |module| module.0 as usize);
        ORIGINAL.store(handle, Ordering::Release);
    }
    (handle != 1).then_some(HMODULE(handle as *mut c_void))
}

fn load_original() -> Option<HMODULE> {
    if !is_proxy() {
        crate::warn!("Astrolabe export called while not loaded as Astrolabe.dll; no original in this mode");
        return None;
    }
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let own_path = crate::module_path();
    let own_dir = own_path.parent().unwrap_or(&exe_dir);
    // The original finds crashreport.exe beside itself, so Plugins\ comes first.
    let candidates = [own_dir.join("Astrolabe.dll.orig"), exe_dir.join("AstrolabeOrig.dll"), exe_dir.join("Astrolabe.dll.orig")];
    for path in candidates.iter().filter(|path| path.is_file()) {
        match unsafe { LoadLibraryExW(PCWSTR(wide(path).as_ptr()), None, LOAD_WITH_ALTERED_SEARCH_PATH) } {
            Ok(module) => {
                crate::info!("Astrolabe: original {}", path.display());
                return Some(module);
            }
            Err(error) => crate::error!("Astrolabe: failed {}: {error}", path.display()),
        }
    }
    crate::error!("Astrolabe: no original (Astrolabe.dll.orig or AstrolabeOrig.dll), its exports return 0");
    None
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::ASTROLABE_EXPORTS;

    // Export names of the 7.2 client's Astrolabe.dll (llvm-readobj), sorted, joined by `\n`.
    const CLIENT_EXPORTS_SHA256: &str = "bde669e0b850b3dc9c0186b67a0ea94b1892cf1f18d56424cdbc892a0decfb7f";

    #[test]
    fn the_export_list_matches_the_7_2_client_astrolabe_dll() {
        assert!(ASTROLABE_EXPORTS.is_sorted());
        let digest = Sha256::digest(ASTROLABE_EXPORTS.join("\n"));
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, CLIENT_EXPORTS_SHA256);
    }
}
