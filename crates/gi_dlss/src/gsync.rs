//! G-SYNC state for the overlay and Target FPS: read-only NVAPI queries, never a driver setting.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Resource};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW, MonitorFromWindow};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{Interface, s, w};

// Ids from NVIDIA's public nvapi_interface.h (github.com/NVIDIA/nvapi).
const ID_INITIALIZE: u32 = 0x0150_E828;
const ID_GET_OBJECT_HANDLE_FOR_RESOURCE: u32 = 0xFCEA_C864;
const ID_IS_GSYNC_CAPABLE: u32 = 0x9C1E_ED78;
const ID_IS_GSYNC_ACTIVE: u32 = 0xE942_B0FF;
const ID_GET_DISPLAY_ID_BY_DISPLAY_NAME: u32 = 0xAE45_7190;
const ID_GET_VRR_INFO: u32 = 0xDF8F_DA57;
const NVAPI_OK: i32 = 0;
const VRR_POSSIBLE: u32 = 1 << 1;
const VRR_DISPLAY_IN_VRR_MODE: u32 = 1 << 4;
const INTERVAL: Duration = Duration::from_secs(1);
const PENDING: u8 = u8::MAX;

type QueryInterfaceFn = unsafe extern "C" fn(u32) -> *mut c_void;
type InitializeFn = unsafe extern "C" fn() -> i32;
type ObjectHandleFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> i32;
type GsyncFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut i32) -> i32;
type DisplayIdFn = unsafe extern "C" fn(*const u8, *mut u32) -> i32;
type VrrInfoFn = unsafe extern "C" fn(u32, *mut VrrInfo) -> i32;

/// NV_GET_VRR_INFO_V1.
#[repr(C)]
#[derive(Default)]
struct VrrInfo {
    version: u32,
    flags: u32,
    reserved: [u32; 4],
}

const VRR_INFO_VERSION: u32 = size_of::<VrrInfo>() as u32 | 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GsyncState {
    /// No query has answered yet.
    Pending,
    /// NVAPI missing or failed to start.
    Unknown,
    Active,
    /// The monitor or swap chain could use G-SYNC, but it is not engaged.
    Inactive,
    Unsupported,
}

impl GsyncState {
    fn from_u8(value: u8) -> Self {
        match value {
            1 => GsyncState::Active,
            2 => GsyncState::Inactive,
            3 => GsyncState::Unsupported,
            PENDING => GsyncState::Pending,
            _ => GsyncState::Unknown,
        }
    }

    fn to_u8(self) -> u8 {
        match self {
            GsyncState::Unknown => 0,
            GsyncState::Active => 1,
            GsyncState::Inactive => 2,
            GsyncState::Unsupported => 3,
            GsyncState::Pending => PENDING,
        }
    }
}

struct Api {
    object_handle: Option<ObjectHandleFn>,
    capable: Option<GsyncFn>,
    active: Option<GsyncFn>,
    display_id: Option<DisplayIdFn>,
    vrr_info: Option<VrrInfoFn>,
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();
static STATE: AtomicU8 = AtomicU8::new(PENDING);
static REQUESTED: AtomicBool = AtomicBool::new(false);
static LAST_QUERY: Mutex<Option<Instant>> = Mutex::new(None);

/// What the last query found; Pending until the first one ran.
pub fn state() -> GsyncState {
    GsyncState::from_u8(STATE.load(Ordering::Relaxed))
}

/// The display can do VRR, engaged or not, so Target FPS offers Dynamic (VRR).
pub fn vrr_capable() -> bool {
    matches!(state(), GsyncState::Active | GsyncState::Inactive)
}

/// Asks the present thread for a fresh answer, at most one query a second.
pub fn request() {
    REQUESTED.store(true, Ordering::Relaxed);
}

/// Present thread: one query a second after the first present, then only when the menu asks.
pub fn on_present(swap_chain: *mut c_void) {
    if STATE.load(Ordering::Relaxed) != PENDING && !REQUESTED.load(Ordering::Relaxed) {
        return;
    }
    let Ok(mut last) = LAST_QUERY.try_lock() else { return };
    let now = Instant::now();
    match *last {
        // NVIDIA: only reliable after the first present has completed.
        None => {
            *last = Some(now);
            return;
        }
        Some(at) if now.duration_since(at) < INTERVAL => return,
        Some(_) => *last = Some(now),
    }
    REQUESTED.store(false, Ordering::Relaxed);
    let (state, detail) = query(swap_chain);
    if STATE.swap(state.to_u8(), Ordering::Relaxed) != state.to_u8() {
        crate::info!("gsync: {state:?} ({detail})");
    }
}

fn api() -> Result<&'static Api, &'static str> {
    API.get_or_init(|| {
        let api = load();
        if let Err(error) = &api {
            crate::warn!("gsync: NVAPI unavailable ({error})");
        }
        api
    })
    .as_ref()
    .map_err(String::as_str)
}

fn load() -> Result<Api, String> {
    let module = unsafe { LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.map_err(|e| format!("nvapi64.dll: {e}"))?;
    let query = unsafe { GetProcAddress(module, s!("nvapi_QueryInterface")) }.ok_or("no nvapi_QueryInterface")?;
    let query: QueryInterfaceFn = unsafe { std::mem::transmute(query) };
    let get = |id: u32| Some(unsafe { query(id) }).filter(|f| !f.is_null());
    let initialize: InitializeFn = unsafe { std::mem::transmute(get(ID_INITIALIZE).ok_or("no NvAPI_Initialize")?) };
    let status = unsafe { initialize() };
    if status != NVAPI_OK {
        return Err(format!("NvAPI_Initialize returned {status}"));
    }
    unsafe {
        Ok(Api {
            object_handle: get(ID_GET_OBJECT_HANDLE_FOR_RESOURCE).map(|f| std::mem::transmute::<*mut c_void, ObjectHandleFn>(f)),
            capable: get(ID_IS_GSYNC_CAPABLE).map(|f| std::mem::transmute::<*mut c_void, GsyncFn>(f)),
            active: get(ID_IS_GSYNC_ACTIVE).map(|f| std::mem::transmute::<*mut c_void, GsyncFn>(f)),
            display_id: get(ID_GET_DISPLAY_ID_BY_DISPLAY_NAME).map(|f| std::mem::transmute::<*mut c_void, DisplayIdFn>(f)),
            vrr_info: get(ID_GET_VRR_INFO).map(|f| std::mem::transmute::<*mut c_void, VrrInfoFn>(f)),
        })
    }
}

fn check(name: &str, status: i32) -> Result<(), String> {
    if status == NVAPI_OK { Ok(()) } else { Err(format!("{name} returned {status}")) }
}

fn query(swap_chain: *mut c_void) -> (GsyncState, String) {
    let api = match api() {
        Ok(api) => api,
        Err(error) => return (GsyncState::Unknown, error.into()),
    };
    let Some(chain) = (unsafe { IDXGISwapChain::from_raw_borrowed(&swap_chain) }) else {
        return (GsyncState::Unknown, "no swap chain".into());
    };
    // GetDesc names the real window for the redirected chain too.
    let display = match unsafe { chain.GetDesc() } {
        Ok(desc) => display_vrr(api, desc.OutputWindow),
        Err(error) => Err(format!("GetDesc: {error}")),
    };
    // IsGSync* take D3D9-11 devices only, so the D3D12 bridge's chain is judged by its display.
    let bridge = crate::fg::status().swap_chain_redirected && crate::fg::real_window_of(swap_chain).is_some();
    let surface = if bridge { Err("D3D12 bridge presents".to_string()) } else { surface_gsync(api, chain) };
    let detail = format!(
        "swap chain {}, display {}",
        surface.as_ref().map_or_else(|e| e.clone(), |(capable, active)| format!("capable {capable} active {active}")),
        display.as_ref().map_or_else(|e| e.clone(), |flags| format!("VRR bits {flags:#x}")),
    );
    let possible = display.as_ref().is_ok_and(|flags| flags & VRR_POSSIBLE != 0);
    let state = match (&surface, &display) {
        (Ok((_, true)), _) => GsyncState::Active,
        (_, Ok(flags)) if flags & VRR_DISPLAY_IN_VRR_MODE != 0 => GsyncState::Active,
        (Ok((capable, false)), _) if *capable || possible => GsyncState::Inactive,
        (Ok(_), _) => GsyncState::Unsupported,
        (Err(_), Ok(_)) if possible => GsyncState::Inactive,
        // dxvk-nvapi has neither IsGSync* nor GetVRRInfo, so silence proves nothing there.
        (Err(_), Err(_)) if crate::platform::is_wine() => GsyncState::Unknown,
        // NVAPI is up but found nothing for this window: "not detected".
        (Err(_), _) => GsyncState::Unsupported,
    };
    (state, detail)
}

/// NvAPI_D3D_IsGSyncCapable/IsGSyncActive on the game's D3D11 device and backbuffer.
fn surface_gsync(api: &Api, chain: &IDXGISwapChain) -> Result<(bool, bool), String> {
    let (Some(handle_of), Some(capable), Some(active)) = (api.object_handle, api.capable, api.active) else {
        return Err("no IsGSync entry points".into());
    };
    let device: ID3D11Device = unsafe { chain.GetDevice() }.map_err(|e| format!("GetDevice: {e}"))?;
    if device.as_raw() as usize != crate::d3d11::GAME_DEVICE.load(Ordering::Acquire) {
        return Err("not the game's device".into());
    }
    let backbuffer: ID3D11Resource = unsafe { chain.GetBuffer(0) }.map_err(|e| format!("GetBuffer: {e}"))?;
    let _own = crate::d3d11::state::OwnWork::begin();
    let mut handle = null_mut();
    check("GetObjectHandleForResource", unsafe { handle_of(device.as_raw(), backbuffer.as_raw(), &mut handle) })?;
    let (mut is_capable, mut is_active) = (0i32, 0i32);
    check("IsGSyncCapable", unsafe { capable(device.as_raw(), handle, &mut is_capable) })?;
    check("IsGSyncActive", unsafe { active(device.as_raw(), handle, &mut is_active) })?;
    Ok((is_capable != 0, is_active != 0))
}

/// NV_GET_VRR_INFO flags of the monitor showing `window`.
fn display_vrr(api: &Api, window: HWND) -> Result<u32, String> {
    let (Some(display_id), Some(vrr_info)) = (api.display_id, api.vrr_info) else {
        return Err("no VRR entry points".into());
    };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    if !unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) }.as_bool() {
        return Err("GetMonitorInfoW failed".into());
    }
    // GDI device names are ASCII (\\.\DISPLAY1).
    let name: Vec<u8> = info.szDevice.iter().take_while(|&&c| c != 0).map(|&c| c as u8).chain(Some(0)).collect();
    let mut id = 0u32;
    check("GetDisplayIdByDisplayName", unsafe { display_id(name.as_ptr(), &mut id) })?;
    let mut vrr = VrrInfo { version: VRR_INFO_VERSION, ..Default::default() };
    check("GetVRRInfo", unsafe { vrr_info(id, &mut vrr) })?;
    Ok(vrr.flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vrr_info_matches_the_header() {
        assert_eq!(size_of::<VrrInfo>(), 24);
        assert_eq!(VRR_INFO_VERSION, 0x0001_0018);
    }

    #[test]
    fn states_round_trip() {
        for state in [GsyncState::Pending, GsyncState::Unknown, GsyncState::Active, GsyncState::Inactive, GsyncState::Unsupported] {
            assert_eq!(GsyncState::from_u8(state.to_u8()), state);
        }
    }
}
