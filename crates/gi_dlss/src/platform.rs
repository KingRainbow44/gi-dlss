//! Wine/Proton detection and the hints added to DLSS errors there.

use std::ffi::{CStr, c_char};
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{Interface, s, w};

const NVIDIA_VENDOR_ID: u32 = 0x10de;
const CERT_E_UNTRUSTEDROOT: &str = "0x800b0109";

const HINT_VENDOR: &str = "DXVK hides the NVIDIA GPU, set DXVK_ENABLE_NVAPI=1 or use Proton 9+ with NVAPI on";
const HINT_NGX: &str = "needs nvngx.dll and _nvngx.dll in the prefix's system32 and dxvk-nvapi";
const HINT_CERTIFICATES: &str = "the host's CA certificates are missing, install ca-certificates";
const HINT_SIGNATURE: &str = "this Wine cannot verify NVIDIA's signatures, update Wine or use Proton 9+";
const HINT_SCHEDULING: &str = "this Wine build does not report GPU scheduling, use Proton 9+";
const HINT_INTEROP: &str = "needs Proton 9+ (DXVK 2.x and vkd3d-proton 3.x)";
const HINT_UPDATE_PROTON: &str = "update Proton and report the log if it persists";
const HINT_NEEDS_RTX40: &str = "frame generation needs an RTX 40 or 50 series GPU";

pub struct Wine {
    pub version: String,
    /// `uname` sysname and release, such as "Linux 6.12.4".
    pub host: String,
    pub proton: bool,
}

static WINE: OnceLock<Option<Wine>> = OnceLock::new();

pub fn wine() -> Option<&'static Wine> {
    WINE.get_or_init(detect).as_ref()
}

pub fn is_wine() -> bool {
    wine().is_some()
}

fn detect() -> Option<Wine> {
    type VersionFn = unsafe extern "C" fn() -> *const c_char;
    type HostFn = unsafe extern "C" fn(*mut *const c_char, *mut *const c_char);
    let text = |p: *const c_char| if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() };
    let ntdll = unsafe { GetModuleHandleW(w!("ntdll.dll")) }.ok()?;
    let version: VersionFn = unsafe { std::mem::transmute(GetProcAddress(ntdll, s!("wine_get_version"))?) };
    let host = unsafe { GetProcAddress(ntdll, s!("wine_get_host_version")) }.map_or_else(
        || "unknown host".to_string(),
        |host| {
            let host: HostFn = unsafe { std::mem::transmute(host) };
            let (mut sysname, mut release) = (std::ptr::null(), std::ptr::null());
            unsafe { host(&mut sysname, &mut release) };
            format!("{} {}", text(sysname), text(release)).trim().to_string()
        },
    );
    let proton = ["STEAM_COMPAT_DATA_PATH", "SteamGameId"].iter().any(|name| std::env::var_os(name).is_some());
    Some(Wine { version: text(unsafe { version() }), host, proton })
}

/// Logs the platform once at startup, only when it is not plain Windows.
pub fn log() {
    if let Some(wine) = wine() {
        let proton = if wine.proton { " (Proton)" } else { "" };
        crate::info!("platform: Wine {} on {}{proton}", wine.version, wine.host);
    }
}

/// The host's NVIDIA kernel driver, through Z: or Wine's \\?\unix\ prefix when Z: is unmapped.
fn nvidia_host() -> bool {
    [r"Z:\proc\driver\nvidia\version", r"\\?\unix\proc\driver\nvidia\version"]
        .iter()
        .any(|path| std::path::Path::new(path).is_file())
}

fn adapter_vendor(device: &ID3D11Device) -> Option<u32> {
    let adapter = unsafe { device.cast::<IDXGIDevice>().and_then(|d| d.GetAdapter()) }.ok()?;
    unsafe { adapter.GetDesc() }.ok().map(|desc| desc.VendorId)
}

/// Only NGX init failing points at missing files; a host without NVIDIA's driver gets no hint.
fn sr_hint(error: &str, vendor: Option<u32>, nvidia_host: bool) -> Option<&'static str> {
    if !nvidia_host {
        None
    } else if vendor.is_some_and(|id| id != NVIDIA_VENDOR_ID) {
        Some(HINT_VENDOR)
    } else if error.contains("NVSDK_NGX_D3D11_Init_with_ProjectID") {
        Some(HINT_NGX)
    } else {
        None
    }
}

fn fg_hint(error: &str, nvidia_host: bool, proton: bool) -> Option<&'static str> {
    const INTEROP: [&str; 9] = [
        "D3D12CreateDevice",
        "CreateFence",
        "fence handle",
        "OpenSharedFence",
        "shared texture",
        "texture handle",
        "OpenSharedResource1",
        "ID3D11Device5",
        "ID3D11DeviceContext4",
    ];
    // Telling a Proton user to use Proton leaves them nothing to do.
    let use_proton = |hint| Some(if proton { HINT_UPDATE_PROTON } else { hint });
    if error.contains("adapter vendor") {
        nvidia_host.then_some(HINT_VENDOR)
    } else if error.contains(CERT_E_UNTRUSTEDROOT) {
        Some(HINT_CERTIFICATES)
    } else if error.contains("secondary NVIDIA signature") || error.contains("secondary signature is not NVIDIA") {
        Some(HINT_SIGNATURE)
    } else if error.contains("DLSS-G not supported") {
        if error.contains("eErrorOSDisabledHWS") {
            use_proton(HINT_SCHEDULING)
        } else if error.contains("eErrorAdapterNotSupported") {
            Some(HINT_NEEDS_RTX40)
        } else {
            None
        }
    } else if INTEROP.iter().any(|needle| error.contains(needle)) {
        use_proton(HINT_INTEROP)
    } else {
        None
    }
}

/// `error` with the likely Wine cause appended; unchanged on Windows or when nothing fits.
pub fn explain_sr(error: String, device: &ID3D11Device) -> String {
    if !is_wine() {
        return error;
    }
    match sr_hint(&error, adapter_vendor(device), nvidia_host()) {
        Some(hint) => format!("{error} ({hint})"),
        None => error,
    }
}

/// The likely Wine cause of a frame generation error; None on Windows or when nothing fits.
pub fn fg_wine_hint(error: &str) -> Option<&'static str> {
    let wine = wine()?;
    fg_hint(error, nvidia_host(), wine.proton)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sr_hint_needs_an_nvidia_host() {
        let init = "NVSDK_NGX_D3D11_Init_with_ProjectID: FAIL_PlatformError";
        assert_eq!(sr_hint(init, Some(0x1002), true), Some(HINT_VENDOR));
        assert_eq!(sr_hint(init, Some(0x1002), false), None);
        assert_eq!(sr_hint(init, Some(NVIDIA_VENDOR_ID), true), Some(HINT_NGX));
        assert_eq!(sr_hint("DLSS unavailable (FeatureInitResult 0x1, needs newer driver: true)", Some(NVIDIA_VENDOR_ID), true), None);
        assert_eq!(sr_hint("CreateFeature(DLSS 1280x720 -> 1920x1080): FAIL_Denied", Some(NVIDIA_VENDOR_ID), true), None);
    }

    #[test]
    fn fg_hint_maps_each_failure() {
        assert_eq!(fg_hint("adapter vendor 0x1002 is not NVIDIA", true, false), Some(HINT_VENDOR));
        assert_eq!(fg_hint("adapter vendor 0x1002 is not NVIDIA", false, false), None);
        assert_eq!(fg_hint("DLSS-G not supported: eErrorOSDisabledHWS", true, false), Some(HINT_SCHEDULING));
        assert_eq!(fg_hint("DLSS-G not supported: eErrorOSDisabledHWS", true, true), Some(HINT_UPDATE_PROTON));
        assert_eq!(fg_hint("DLSS-G not supported: eErrorAdapterNotSupported", true, true), Some(HINT_NEEDS_RTX40));
        assert_eq!(fg_hint("DLSS-G not supported: eErrorFeatureNotSupported", true, false), None);
        assert_eq!(fg_hint("D3D12CreateDevice: E_NOTIMPL", true, false), Some(HINT_INTEROP));
        assert_eq!(fg_hint("D3D12CreateDevice: E_NOTIMPL", true, true), Some(HINT_UPDATE_PROTON));
        assert_eq!(fg_hint("fence handle: E_NOTIMPL", true, false), Some(HINT_INTEROP));
        assert_eq!(fg_hint("OpenSharedResource1: E_INVALIDARG", true, false), Some(HINT_INTEROP));
        assert_eq!(fg_hint("shared texture 1920x1080 fmt41: E_FAIL", true, false), Some(HINT_INTEROP));
        assert_eq!(
            fg_hint("sl.interposer.dll is NOT correctly signed (WinVerifyTrust 0x800b0109)", true, false),
            Some(HINT_CERTIFICATES)
        );
        assert_eq!(fg_hint("sl.interposer.dll secondary signature is not NVIDIA's Streamline key", true, false), Some(HINT_SIGNATURE));
        assert_eq!(fg_hint("sl.interposer.dll does not have the secondary NVIDIA signature", true, false), Some(HINT_SIGNATURE));
        assert_eq!(fg_hint("D3D12 fence wait for 3 timed out", true, false), None);
        assert_eq!(fg_hint("swap chain format 24 not supported", true, false), None);
    }
}
