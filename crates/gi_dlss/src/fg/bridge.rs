use std::ffi::{CStr, c_char, c_void};
use std::mem::ManuallyDrop;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::result::Result;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, DXGI_STATUS_OCCLUDED, GENERIC_ALL, HANDLE, HWND, LUID, S_OK, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::{
    D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_12_0, D3D_SRV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::{BOOL, HRESULT, HSTRING, IUnknown, Interface, Owned, PCWSTR, w};

use super::dynamic::{Controller, DynamicStatus, Frame, Limits};
use super::gpu_timer::GpuTimer;
use super::{CameraConstants, FrameInputs};
use crate::d3d11::state::OwnWork;
use crate::diag::{self, Pass};
use crate::ffi::sl::*;
use crate::ffi::sl::Result as SlResult;
use crate::fps::FgPacing;

const NVIDIA_VENDOR_ID: u32 = 0x10de;
const PROJECT_ID: &CStr = c"b6a4d1c2-7f3e-4a58-9c0d-2e81f5a7c3b9";
const ENGINE_VERSION: &CStr = c"2017.4.30f1";
const BACK_BUFFER_COUNT: u32 = 3;
const FRAMES_IN_FLIGHT: usize = 2;
const STATUS_BACKOFF_FRAMES: u64 = 300;
const STATS_LOG_INTERVAL: u64 = 600;
const STATE_COMMON: u32 = 0;
const FENCE_TIMEOUT_MS: u32 = 2000;
const MAX_PRESENT_ERRORS: u32 = 30;
const PROBE_TRIGGER_INTERVAL: u64 = 30;
const REFLEX_POLL: Duration = Duration::from_millis(250);
/// Presents after an engage during which both devices are checked for removal every present.
const ENGAGE_WATCH_PRESENTS: u64 = 300;
const REMOVAL_CHECK_INTERVAL: u64 = 60;
const ENGAGE_LOG_GAP: u64 = 60;
/// Presents a retired texture outlives DLSS-G's fence, plus RETIRE_OFF_PRESENTS while FG is off.
const RETIRE_EXTRA_PRESENTS: u64 = 2;
const RETIRE_OFF_PRESENTS: u64 = 2;
/// A DLSS-G fence value that never lands (resources dropped first) must not pin textures forever.
const RETIRE_DLSSG_TIMEOUT: u64 = 600;

static FLIP_SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fg_flip.cso"));

pub struct SharedTexture {
    d3d12: ID3D12Resource,
    d3d11: ID3D11Texture2D,
    uav: Option<ID3D11UnorderedAccessView>,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
}

/// Turns the game's bottom-up depth and motion upright in a context state of its own.
struct FlipPass {
    state: ID3DDeviceContextState,
    shader: ID3D11ComputeShader,
    inputs: Option<([usize; 2], [Option<ID3D11ShaderResourceView>; 2])>,
}

/// Streamline's flip swap chain on the real window and the display-size textures that feed it.
struct Presentation {
    chain: IDXGISwapChain3,
    format: DXGI_FORMAT,
    final_frame: SharedTexture,
    hudless: SharedTexture,
    ui: SharedTexture,
    ui_target: ID3D11RenderTargetView,
}

#[derive(Clone, Copy)]
struct PendingResize {
    size: (u32, u32),
    format: DXGI_FORMAT,
    off_presented: bool,
}

/// A replaced shared texture, freed once our fences, DLSS-G's fence and a few presents passed it.
struct Retired {
    texture: SharedTexture,
    fences: (u64, u64),
    dlssg: Option<(ID3D12Fence, u64)>,
    present: u64,
}

/// Counts presents frame generation was wanted in a row; DLSS-G engages only past the delay.
#[derive(Default)]
struct EngageGate {
    stable: u32,
}

impl EngageGate {
    fn hold(&mut self) {
        self.stable = 0;
    }

    fn admit(&mut self, wanted: bool, delay: u32) -> bool {
        if !wanted {
            self.stable = 0;
            return false;
        }
        if self.stable < delay {
            self.stable += 1;
            return false;
        }
        true
    }
}

/// `[diagnostics] wait_dlssg_fence`: only "never" skips; skipping lets D3D11 overwrite inputs DLSS-G still reads.
fn wait_on_dlssg(policy: &str) -> bool {
    !policy.eq_ignore_ascii_case("never")
}

fn retire_ready(ours_done: bool, dlssg_done: bool, retired_at: u64, now: u64, generating: bool, defer: bool) -> bool {
    if !defer {
        return ours_done;
    }
    let extra = RETIRE_EXTRA_PRESENTS + if generating { 0 } else { RETIRE_OFF_PRESENTS };
    let dlssg_done = dlssg_done || now >= retired_at + RETIRE_DLSSG_TIMEOUT;
    ours_done && dlssg_done && now >= retired_at + extra
}

#[derive(Default)]
struct FrameState {
    inputs: bool,
    hudless: bool,
    ui: bool,
    render_size: (u32, u32),
    constants: Option<Constants>,
    submit_marked: bool,
    resized: bool,
}

pub struct Bridge {
    sl: SlApi,
    dlssg: DlssgFunctions,
    reflex: ReflexFunctions,
    pcl: PclFunctions,
    device: ID3D12Device,
    _device_proxy: ID3D12Device,
    queue: ID3D12CommandQueue,
    queue_proxy: ID3D12CommandQueue,
    factory: IDXGIFactory6,
    factory_proxy: IDXGIFactory2,
    tearing: bool,
    chain_flags: u32,
    presentation: Option<Presentation>,
    pending_resize: Option<PendingResize>,
    allocators: Vec<(ID3D12CommandAllocator, u64)>,
    list: ID3D12GraphicsCommandList,
    to_d3d12: ID3D12Fence,
    to_d3d12_from_d3d11: ID3D11Fence,
    d3d11_signalled: u64,
    to_d3d11: ID3D12Fence,
    to_d3d11_from_d3d11: ID3D11Fence,
    d3d12_signalled: u64,
    fence_event: Owned<HANDLE>,
    d3d11_device: ID3D11Device5,
    context: ID3D11DeviceContext4,
    flip: Option<FlipPass>,
    inputs_flipped: Option<bool>,
    depth: Option<SharedTexture>,
    motion_vectors: Option<SharedTexture>,
    retired: Vec<Retired>,
    failed_render_size: Option<(u32, u32)>,
    gate: EngageGate,
    /// general.enabled, upscaler.enabled and DLSS replacing FSR 2, as of the last present.
    engage_key: (bool, bool, bool),
    /// Our own reference to DLSS-G's inputs fence, so its address can't be reused under us.
    dlssg_fence: Option<ID3D12Fence>,
    dlssg_last_value: u64,
    last_increased: bool,
    /// Sized for inputs we have since replaced; released on the next engage, not in a menu.
    drop_resources_pending: bool,
    /// This frame's eOff goes out without eRetainResourcesWhenOff.
    release_now: bool,
    /// DLSS-G may hold resources and kernels from an earlier engage.
    dlssg_loaded: bool,
    applied_flags: DLSSGFlags,
    engaged_at: u64,
    engage_logged_at: Option<u64>,
    /// Both devices are checked every present for ENGAGE_WATCH_PRESENTS from here.
    watch_from: u64,
    inputs_created_at: u64,
    removal_reported: bool,
    token: *mut FrameToken,
    frame: FrameState,
    frame_count: u64,
    applied: (DLSSGMode, u32),
    frames_to_generate_max: u32,
    frames_to_generate_max_known: bool,
    frames_cap: u32,
    multi_frame_failures: u32,
    failed_apply: (DLSSGMode, u32),
    /// dynamicTargetFrameRate sent with the applied eDynamic, 0 = display refresh.
    applied_target: f32,
    applied_ui_recomposition: bool,
    reported_ui: bool,
    dynamic_supported: Option<bool>,
    dynamic_failures: u32,
    dynamic_retry_at: u64,
    reported_dynamic_fallback: &'static str,
    reflex_applied: Option<(String, u32)>,
    backoff_until: u64,
    reset_pending: bool,
    presented_per_rendered: u32,
    last_generated_at: Option<Instant>,
    focus_paused: bool,
    inputs_fence: (usize, u64),
    dynamic: Controller,
    gpu_timer: Option<GpuTimer>,
    epoch: Instant,
    last_present_at: Option<Instant>,
    reflex_polled: Option<Instant>,
    last_report_id: u64,
    /// DLSS-G's numFramesActuallyPresented for the last frame, unsmoothed.
    last_presented: u32,
    pacing: FgPacing,
    client_override: bool,
    render_size_seen: (u32, u32),
    present_errors: u32,
    reported_statuses: u32,
    reported_present_error: bool,
    reported_signal_error: bool,
    reported_input_mismatch: bool,
    reported_flip_error: bool,
    reported_second_size: bool,
    pub failure: Option<String>,
    pub game_device: usize,
    pub real_window: HWND,
    pub dummy_window: HWND,
    pub game_backbuffer: usize,
    pub fullscreen: bool,
}

unsafe impl Send for Bridge {}

/// R8G8B8A8 and B8G8R8A8 copy byte-for-byte into a flip-model buffer; anything else is not redirected.
pub fn presentable_format(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_R8G8B8A8_TYPELESS => Some(DXGI_FORMAT_R8G8B8A8_UNORM),
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_TYPELESS => Some(DXGI_FORMAT_B8G8R8A8_UNORM),
        _ => None,
    }
}

pub fn is_nvidia_device(game_device: &ID3D11Device) -> Result<LUID, String> {
    let adapter = unsafe { game_device.cast::<IDXGIDevice>().and_then(|d| d.GetAdapter()) }.map_err(|e| format!("adapter: {e}"))?;
    let desc = unsafe { adapter.GetDesc() }.map_err(|e| format!("adapter desc: {e}"))?;
    if desc.VendorId != NVIDIA_VENDOR_ID {
        return Err(format!("adapter vendor {:#x} is not NVIDIA", desc.VendorId));
    }
    Ok(desc.AdapterLuid)
}

fn streamline(luid: LUID) -> Result<SlApi, String> {
    static API: OnceLock<Result<SlApi, String>> = OnceLock::new();
    API.get_or_init(|| {
        let dir = crate::config::resolve_runtime(&crate::config::get().paths.streamline);
        super::mfg::prepare(&dir, luid);
        SlApi::load(&dir, true)
    })
    .clone()
}

unsafe extern "C" fn forward_streamline_log(kind: LogType, message: *const c_char) {
    let _ = std::panic::catch_unwind(|| {
        if message.is_null() {
            return;
        }
        let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
        let text = text.trim_end();
        match kind {
            LogType::eError => crate::error!("sl: {text}"),
            LogType::eWarn => crate::warn!("sl: {text}"),
            _ => crate::info!("sl: {text}"),
        }
    });
}

fn wide(path: &std::path::Path) -> Vec<u16> {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    absolute.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn check(result: SlResult, what: &str) -> Result<(), String> {
    if result.is_ok() { Ok(()) } else { Err(format!("{what}: {result}")) }
}

fn initialize_streamline(sl: &SlApi) -> Result<(), String> {
    let config = crate::config::get();
    let plugins = wide(&crate::config::resolve_runtime(&config.paths.streamline));
    let logs_path = crate::config::resolve(&config.paths.logs);
    let _ = std::fs::create_dir_all(&logs_path);
    let logs = wide(&logs_path);
    let plugin_paths = [plugins.as_ptr()];
    let features = [kFeatureDLSS_G, kFeatureReflex, kFeaturePCL];
    let mut preferences = Preferences::default();
    preferences.logLevel = LogLevel::eDefault;
    preferences.pathsToPlugins = plugin_paths.as_ptr();
    preferences.numPathsToPlugins = plugin_paths.len() as u32;
    preferences.pathToLogsAndData = logs.as_ptr();
    preferences.logMessageCallback = Some(forward_streamline_log);
    preferences.flags = PreferenceFlags::eDisableCLStateTracking
        | PreferenceFlags::eUseManualHooking
        | PreferenceFlags::eUseFrameBasedResourceTagging
        | PreferenceFlags::eDisableDebugText;
    preferences.featuresToLoad = features.as_ptr();
    preferences.numFeaturesToLoad = features.len() as u32;
    preferences.engine = EngineType::eUnity;
    preferences.engineVersion = ENGINE_VERSION.as_ptr();
    preferences.projectId = PROJECT_ID.as_ptr();
    preferences.renderAPI = RenderAPI::eD3D12;
    check(unsafe { (sl.slInit)(&preferences, kSDKVersion) }, "slInit")
}

/// Streamline returns a new proxy object, or the input itself when its interposer is disabled.
fn upgrade<T: Interface + Clone>(sl: &SlApi, native: &T) -> Result<T, String> {
    let mut raw = native.as_raw();
    check(unsafe { (sl.slUpgradeInterface)(&mut raw) }, "slUpgradeInterface")?;
    if raw == native.as_raw() {
        return Ok(native.clone());
    }
    unsafe { IUnknown::from_raw(raw) }.cast::<T>().map_err(|e| format!("proxy cast: {e}"))
}

fn native_of<T: Interface>(sl: &SlApi, proxy: &T) -> Result<T, String> {
    let mut raw = null_mut();
    check(unsafe { (sl.slGetNativeInterface)(proxy.as_raw(), &mut raw) }, "slGetNativeInterface")?;
    if raw.is_null() {
        return Err("slGetNativeInterface returned null".into());
    }
    unsafe { IUnknown::from_raw(raw) }.cast::<T>().map_err(|e| format!("native cast: {e}"))
}

fn create_shared_fence(device: &ID3D12Device, d3d11: &ID3D11Device5) -> Result<(ID3D12Fence, ID3D11Fence), String> {
    unsafe {
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_SHARED).map_err(|e| format!("CreateFence: {e}"))?;
        let handle = device.CreateSharedHandle(&fence, None, GENERIC_ALL.0, PCWSTR::null()).map_err(|e| format!("fence handle: {e}"))?;
        let mut opened: Option<ID3D11Fence> = None;
        let result = d3d11.OpenSharedFence(handle, &mut opened);
        let _ = CloseHandle(handle);
        result.map_err(|e| format!("OpenSharedFence: {e}"))?;
        Ok((fence, opened.ok_or("OpenSharedFence returned null")?))
    }
}

/// `name` goes on the D3D12 resource with its size, so a DRED page fault names the texture.
fn create_shared_texture(
    device: &ID3D12Device,
    d3d11: &ID3D11Device5,
    name: &str,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    unordered: bool,
) -> Result<SharedTexture, String> {
    let (width, height) = (width.max(1), height.max(1));
    let mut flags = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS;
    if unordered {
        flags |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    }
    unsafe {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width as u64,
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: flags,
            ..Default::default()
        };
        let mut resource: Option<ID3D12Resource> = None;
        device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_SHARED, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut resource)
            .map_err(|e| format!("shared texture {width}x{height} fmt{}: {e}", format.0))?;
        let resource = resource.ok_or("CreateCommittedResource returned null")?;
        let _ = resource.SetName(&HSTRING::from(format!("{name}_{width}x{height}")));
        let handle = device.CreateSharedHandle(&resource, None, GENERIC_ALL.0, PCWSTR::null()).map_err(|e| format!("texture handle: {e}"))?;
        let opened = d3d11.OpenSharedResource1::<ID3D11Texture2D>(handle);
        let _ = CloseHandle(handle);
        let texture = opened.map_err(|e| format!("OpenSharedResource1: {e}"))?;
        let mut uav = None;
        if unordered {
            d3d11.CreateUnorderedAccessView(&texture, None, Some(&mut uav)).map_err(|e| format!("shared texture UAV: {e}"))?;
        }
        Ok(SharedTexture { d3d12: resource, d3d11: texture, uav, width, height, format })
    }
}

fn create_ui_target(
    device: &ID3D12Device,
    d3d11: &ID3D11Device5,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> Result<(SharedTexture, ID3D11RenderTargetView), String> {
    let texture = create_shared_texture(device, d3d11, "ui", width, height, format, false)?;
    let mut view = None;
    unsafe { d3d11.CreateRenderTargetView(&texture.d3d11, None, Some(&mut view)) }.map_err(|e| format!("UI target view: {e}"))?;
    Ok((texture, view.ok_or("CreateRenderTargetView returned null")?))
}

fn transition(resource: &ID3D12Resource, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

fn first_subresource(resource: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(resource) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    }
}

fn same_copy_family(a: DXGI_FORMAT, b: DXGI_FORMAT) -> bool {
    let family = |f: DXGI_FORMAT| match f {
        DXGI_FORMAT_R32_FLOAT | DXGI_FORMAT_R32_TYPELESS => 1,
        DXGI_FORMAT_R16G16_FLOAT | DXGI_FORMAT_R16G16_TYPELESS => 2,
        _ => presentable_format(f).map_or(0, |p| 3 + p.0 as i64),
    };
    family(a) != 0 && family(a) == family(b)
}

fn texture_desc(texture: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    desc
}

pub fn backbuffer_desc(backbuffer: &ID3D11Resource) -> Option<D3D11_TEXTURE2D_DESC> {
    backbuffer.cast::<ID3D11Texture2D>().ok().map(|texture| texture_desc(&texture))
}

/// Mean of one span over the reported frames; Reflex timestamps are microseconds.
fn mean_span_ms(state: &ReflexState, span: fn(&ReflexReport) -> (u64, u64)) -> f64 {
    let spans: Vec<u64> = state
        .frameReport
        .iter()
        .filter(|report| report.frameID != 0)
        .map(span)
        .filter(|&(start, end)| start != 0 && end >= start)
        .map(|(start, end)| end - start)
        .collect();
    spans.iter().sum::<u64>() as f64 / spans.len().max(1) as f64 / 1000.0
}

/// Copies the overlapping top-left region; formats outside `target`'s copy family are skipped.
fn copy_clamped(context: &ID3D11DeviceContext, target: &SharedTexture, source: &ID3D11Resource, source_desc: &D3D11_TEXTURE2D_DESC) {
    if source_desc.SampleDesc.Count != 1 || !same_copy_family(source_desc.Format, target.format) {
        return;
    }
    let region = D3D11_BOX {
        left: 0,
        top: 0,
        front: 0,
        right: source_desc.Width.min(target.width),
        bottom: source_desc.Height.min(target.height),
        back: 1,
    };
    unsafe { context.CopySubresourceRegion(&target.d3d11, 0, 0, 0, 0, source, 0, Some(&region)) };
}

fn f16_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let mantissa = (bits & 0x3ff) as f32;
    sign * match (bits >> 10) & 0x1f {
        0 => mantissa * 2f32.powi(-24),
        31 => f32::NAN,
        exponent => (1.0 + mantissa / 1024.0) * 2f32.powi(exponent as i32 - 15),
    }
}

/// Means of the top and bottom 10% of rows of a 4-byte-per-texel texture, via a staging copy.
fn read_row_bands(
    device: &ID3D11Device5,
    context: &ID3D11DeviceContext,
    texture: &SharedTexture,
    texel: impl Fn([u8; 4]) -> f32,
) -> Result<(f64, f64), String> {
    let mut desc = texture_desc(&texture.d3d11);
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;
    unsafe {
        let mut staging = None;
        device.CreateTexture2D(&desc, None, Some(&mut staging)).map_err(|e| format!("staging texture: {e}"))?;
        let staging = staging.ok_or("CreateTexture2D returned null")?;
        context.CopyResource(&staging, &texture.d3d11);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).map_err(|e| format!("Map: {e}"))?;
        let (width, height) = (desc.Width as usize, desc.Height as usize);
        let band = (height / 10).max(1);
        let mean = |rows: std::ops::Range<usize>| {
            let count = rows.len() * width;
            let sum: f64 = rows
                .map(|y| std::slice::from_raw_parts((mapped.pData as *const u8).add(y * mapped.RowPitch as usize), width * 4))
                .flat_map(|row| row.chunks_exact(4))
                .map(|t| texel([t[0], t[1], t[2], t[3]]) as f64)
                .sum();
            sum / count as f64
        };
        let bands = (mean(0..band), mean(height - band..height));
        context.Unmap(&staging, 0);
        Ok(bands)
    }
}

fn input_view(device: &ID3D11Device5, texture: &ID3D11Texture2D, format: DXGI_FORMAT) -> Result<Option<ID3D11ShaderResourceView>, String> {
    let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 } },
    };
    let mut view = None;
    unsafe { device.CreateShaderResourceView(texture, Some(&desc), Some(&mut view)) }.map_err(|e| format!("input view: {e}"))?;
    Ok(view)
}

impl FlipPass {
    fn create(device: &ID3D11Device5) -> Result<FlipPass, String> {
        unsafe {
            let single_threaded = device.GetCreationFlags() & D3D11_CREATE_DEVICE_SINGLETHREADED.0 as u32 != 0;
            let flags = if single_threaded { D3D11_1_CREATE_DEVICE_CONTEXT_STATE_SINGLETHREADED.0 as u32 } else { 0 };
            let levels: [D3D_FEATURE_LEVEL; 2] = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let mut state = None;
            device
                .CreateDeviceContextState(flags, &levels, D3D11_SDK_VERSION, &ID3D11Device::IID, None, Some(&mut state))
                .map_err(|e| format!("CreateDeviceContextState: {e}"))?;
            let mut shader = None;
            device.CreateComputeShader(FLIP_SHADER, None, Some(&mut shader)).map_err(|e| format!("flip shader: {e}"))?;
            Ok(FlipPass { state: state.ok_or("no context state")?, shader: shader.ok_or("no flip shader")?, inputs: None })
        }
    }

    /// `dst[x, H-1-y] = src[x, y]` for depth and motion (motion y negated), then the caller's state is back.
    fn run(&mut self, device: &ID3D11Device5, inputs: &FrameInputs, depth: &SharedTexture, motion: &SharedTexture) -> Result<(), String> {
        let key = [inputs.depth.as_raw() as usize, inputs.motion_vectors.as_raw() as usize];
        // The cached views keep their textures alive, so a recreated input can't reuse a key.
        if self.inputs.as_ref().is_none_or(|(cached, _)| *cached != key) {
            let views = [
                input_view(device, inputs.depth, DXGI_FORMAT_R32_FLOAT)?,
                input_view(device, inputs.motion_vectors, DXGI_FORMAT_R16G16_FLOAT)?,
            ];
            self.inputs = Some((key, views));
        }
        let Some((_, views)) = &self.inputs else { return Ok(()) };
        let context: ID3D11DeviceContext1 = inputs.context.cast().map_err(|e| format!("ID3D11DeviceContext1: {e}"))?;
        let uavs = [depth.uav.clone(), motion.uav.clone()];
        let unbound: [Option<ID3D11UnorderedAccessView>; 2] = [None, None];
        let _own = OwnWork::begin();
        unsafe {
            let mut previous = None;
            context.SwapDeviceContextState(&self.state, Some(&mut previous));
            context.CSSetShader(&self.shader, None);
            context.CSSetShaderResources(0, Some(&views[..]));
            context.CSSetUnorderedAccessViews(0, 2, Some(uavs.as_ptr()), None);
            // The shader mirrors by the source height; submit only lets equal sizes through.
            context.Dispatch(depth.width.div_ceil(8), depth.height.div_ceil(8), 1);
            context.CSSetShaderResources(0, Some(&[None, None]));
            context.CSSetUnorderedAccessViews(0, 2, Some(unbound.as_ptr()), None);
            if let Some(previous) = previous {
                context.SwapDeviceContextState(&previous, None);
            }
        }
        diag::crumb(Pass::FlipDepth, (depth.width, depth.height), depth.format.0 as u32);
        diag::crumb_gpu(inputs.context, Pass::FlipMv, (motion.width, motion.height), motion.format.0 as u32);
        Ok(())
    }
}

impl Bridge {
    /// Brings up Streamline and a D3D12 device on the game's adapter; the swap chain comes later.
    pub fn create(game_device: &ID3D11Device, real_window: HWND) -> Result<Bridge, String> {
        let luid = is_nvidia_device(game_device)?;
        let d3d11_device = game_device.cast::<ID3D11Device5>().map_err(|e| format!("ID3D11Device5: {e}"))?;
        let context = unsafe { d3d11_device.GetImmediateContext() }
            .map_err(|e| format!("immediate context: {e}"))?
            .cast::<ID3D11DeviceContext4>()
            .map_err(|e| format!("ID3D11DeviceContext4: {e}"))?;
        let sl = streamline(luid)?;
        initialize_streamline(&sl)?;
        match Self::create_after_init(sl, luid, game_device.as_raw() as usize, d3d11_device, context, real_window) {
            Ok(mut bridge) => {
                bridge.frames_cap = super::mfg::frames_cap();
                Ok(bridge)
            }
            Err(error) => {
                super::mfg::release();
                let _ = unsafe { (sl.slShutdown)() };
                Err(error)
            }
        }
    }

    fn create_after_init(
        sl: SlApi,
        luid: LUID,
        game_device: usize,
        d3d11_device: ID3D11Device5,
        context: ID3D11DeviceContext4,
        real_window: HWND,
    ) -> Result<Bridge, String> {
        unsafe {
            // May be MFG Unlocker's wrapper, which is how its menu reaches the chain we present.
            let factory: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(|e| format!("CreateDXGIFactory2: {e}"))?;
            let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(luid).map_err(|e| format!("EnumAdapterByLuid: {e}"))?;
            let mut luid_bytes = luid;
            let mut adapter_info = AdapterInfo::default();
            adapter_info.deviceLUID = (&mut luid_bytes as *mut LUID).cast();
            adapter_info.deviceLUIDSizeInBytes = size_of::<LUID>() as u32;
            check((sl.slIsFeatureSupported)(kFeatureDLSS_G, &adapter_info), "DLSS-G not supported")?;

            if crate::config::get().diagnostics.dred {
                diag::enable_dred();
            }
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).map_err(|e| format!("D3D12CreateDevice: {e}"))?;
            if crate::config::get().diagnostics.dred {
                diag::restore_dred_defaults();
            }
            let device = device.ok_or("D3D12CreateDevice returned null")?;
            check((sl.slSetD3DDevice)(device.as_raw()), "slSetD3DDevice")?;
            let dlssg = sl.dlssg_functions()?;
            let reflex = sl.reflex_functions()?;
            let pcl = sl.pcl_functions()?;

            let device_proxy = upgrade(&sl, &device)?;
            let queue_desc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
            let queue_proxy: ID3D12CommandQueue = device_proxy.CreateCommandQueue(&queue_desc).map_err(|e| format!("CreateCommandQueue: {e}"))?;
            let queue: ID3D12CommandQueue = native_of(&sl, &queue_proxy)?;
            let _ = queue.SetName(w!("gi-dlss bridge queue"));

            let mut tearing = BOOL(0);
            let tearing = factory
                .CheckFeatureSupport(DXGI_FEATURE_PRESENT_ALLOW_TEARING, (&mut tearing as *mut BOOL).cast(), size_of::<BOOL>() as u32)
                .is_ok()
                && tearing.as_bool();
            let chain_flags = if tearing { DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32 } else { 0 };
            let factory_proxy = upgrade(&sl, &factory.cast::<IDXGIFactory2>().map_err(|e| format!("IDXGIFactory2: {e}"))?)?;

            let mut allocators = Vec::with_capacity(FRAMES_IN_FLIGHT);
            for _ in 0..FRAMES_IN_FLIGHT {
                let allocator: ID3D12CommandAllocator =
                    device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(|e| format!("CreateCommandAllocator: {e}"))?;
                allocators.push((allocator, 0));
            }
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocators[0].0, None)
                .map_err(|e| format!("CreateCommandList: {e}"))?;
            list.Close().map_err(|e| format!("Close: {e}"))?;
            let _ = list.SetName(w!("gi-dlss bridge copy"));

            let (to_d3d12, to_d3d12_from_d3d11) = create_shared_fence(&device, &d3d11_device)?;
            let (to_d3d11, to_d3d11_from_d3d11) = create_shared_fence(&device, &d3d11_device)?;
            let fence_event = Owned::new(CreateEventW(None, false, false, PCWSTR::null()).map_err(|e| format!("CreateEventW: {e}"))?);
            let flip = FlipPass::create(&d3d11_device).inspect_err(|e| crate::error!("fg: {e}, bottom-up inputs stay off")).ok();
            let gpu_timer = GpuTimer::create(&d3d11_device).inspect_err(|e| crate::warn!("fg: GPU timer: {e}, Dynamic estimates from Reflex alone")).ok();

            let mut bridge = Bridge {
                sl,
                dlssg,
                reflex,
                pcl,
                device,
                _device_proxy: device_proxy,
                queue,
                queue_proxy,
                factory,
                factory_proxy,
                tearing,
                chain_flags,
                presentation: None,
                pending_resize: None,
                allocators,
                list,
                to_d3d12,
                to_d3d12_from_d3d11,
                d3d11_signalled: 0,
                to_d3d11,
                to_d3d11_from_d3d11,
                d3d12_signalled: 0,
                fence_event,
                d3d11_device,
                context,
                flip,
                inputs_flipped: None,
                depth: None,
                motion_vectors: None,
                retired: Vec::new(),
                failed_render_size: None,
                gate: EngageGate::default(),
                engage_key: (false, false, false),
                dlssg_fence: None,
                dlssg_last_value: 0,
                last_increased: false,
                drop_resources_pending: false,
                release_now: false,
                dlssg_loaded: false,
                applied_flags: DLSSGFlags(0),
                engaged_at: 0,
                engage_logged_at: None,
                watch_from: 0,
                inputs_created_at: 0,
                removal_reported: false,
                token: null_mut(),
                frame: FrameState::default(),
                frame_count: 0,
                applied: (DLSSGMode(u32::MAX), 0),
                frames_to_generate_max: 1,
                frames_to_generate_max_known: false,
                frames_cap: u32::MAX,
                multi_frame_failures: 0,
                failed_apply: (DLSSGMode(u32::MAX), 0),
                applied_target: 0.0,
                applied_ui_recomposition: false,
                reported_ui: false,
                dynamic_supported: None,
                dynamic_failures: 0,
                dynamic_retry_at: 0,
                reported_dynamic_fallback: "",
                reflex_applied: None,
                backoff_until: 0,
                reset_pending: true,
                presented_per_rendered: 1,
                last_generated_at: None,
                focus_paused: false,
                inputs_fence: (0, 0),
                dynamic: Controller::new(),
                gpu_timer,
                epoch: Instant::now(),
                last_present_at: None,
                reflex_polled: None,
                last_report_id: 0,
                last_presented: 0,
                pacing: FgPacing::Fixed,
                client_override: false,
                render_size_seen: (0, 0),
                present_errors: 0,
                reported_statuses: 0,
                reported_present_error: false,
                reported_signal_error: false,
                reported_input_mismatch: false,
                reported_flip_error: false,
                reported_second_size: false,
                failure: None,
                game_device,
                real_window,
                dummy_window: HWND::default(),
                game_backbuffer: 0,
                fullscreen: false,
            };
            bridge.apply_reflex_options(crate::fps::reflex_limit_us(1, false, FgPacing::Fixed));
            bridge.start_frame(false);
            diag::start_watchdog(diag::Watch {
                device: bridge.device.clone(),
                to_d3d12: bridge.to_d3d12.clone(),
                to_d3d11: bridge.to_d3d11.clone(),
            });
            crate::info!("fg: D3D12 bridge up, tearing {tearing}");
            Ok(bridge)
        }
    }

    /// Creates the flip swap chain on the real window once the game's chain sits on the hidden one.
    pub fn ensure_presentation(&mut self, width: u32, height: u32, format: DXGI_FORMAT) -> Result<(), String> {
        if self.presentation.is_some() {
            return Ok(());
        }
        let format = presentable_format(format).ok_or_else(|| format!("swap chain format {} not supported", format.0))?;
        let (width, height) = (width.max(1), height.max(1));
        let chain_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: BACK_BUFFER_COUNT,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
            Flags: self.chain_flags,
            ..Default::default()
        };
        unsafe {
            let chain = self
                .factory_proxy
                .CreateSwapChainForHwnd(&self.queue_proxy, self.real_window, &chain_desc, None, None)
                .map_err(|e| format!("CreateSwapChainForHwnd: {e}"))?
                .cast::<IDXGISwapChain3>()
                .map_err(|e| format!("IDXGISwapChain3: {e}"))?;
            let _ = self.factory.MakeWindowAssociation(self.real_window, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES);
            let final_frame = create_shared_texture(&self.device, &self.d3d11_device, "final", width, height, format, false)?;
            let hudless = create_shared_texture(&self.device, &self.d3d11_device, "hudless", width, height, format, false)?;
            let (ui, ui_target) = create_ui_target(&self.device, &self.d3d11_device, width, height, format)?;
            self.presentation = Some(Presentation { chain, format, final_frame, hudless, ui, ui_target });
        }
        crate::info!("fg: presenting through D3D12 at {width}x{height} fmt{}", format.0);
        Ok(())
    }

    pub fn containing_output(&self) -> Option<IDXGIOutput> {
        unsafe { self.presentation.as_ref()?.chain.GetContainingOutput() }.ok()
    }

    fn viewport() -> ViewportHandle {
        ViewportHandle::new(0)
    }

    /// Re-applied whenever the mode or limit changes; every call must carry the frame limit.
    fn apply_reflex_options(&mut self, frame_limit_us: u32) {
        let config = crate::config::get();
        let wanted = config.frame_generation.reflex.as_str();
        if self.reflex_applied.as_ref().is_some_and(|(mode, limit)| mode.eq_ignore_ascii_case(wanted) && *limit == frame_limit_us) {
            return;
        }
        let mut options = ReflexOptions::default();
        options.mode = match wanted.to_ascii_lowercase().as_str() {
            "off" => ReflexMode::eOff,
            "boost" => ReflexMode::eLowLatencyWithBoost,
            _ => ReflexMode::eLowLatency,
        };
        options.frameLimitUs = frame_limit_us;
        let result = unsafe { (self.reflex.slReflexSetOptions)(&options) };
        if result.is_ok() {
            crate::info!("fg: Reflex {:?}, frame limit {frame_limit_us} us", options.mode);
        } else {
            crate::warn!("fg: slReflexSetOptions: {result}");
        }
        self.reflex_applied = Some((wanted.to_string(), frame_limit_us));
    }

    fn fail(&mut self, reason: String) {
        if self.failure.is_none() {
            self.failure = Some(reason);
        }
    }

    fn mark(&self, marker: PCLMarker) {
        if !self.token.is_null() {
            let _ = unsafe { (self.pcl.slPCLSetMarker)(marker, self.token) };
        }
    }

    /// Frame boundary: new token, Reflex sleep, simulation start.
    fn start_frame(&mut self, sleep: bool) {
        // The cached input views would otherwise keep sr's dropped textures alive.
        if let (false, Some(flip)) = (self.frame.inputs, &mut self.flip) {
            flip.inputs = None;
        }
        self.frame = FrameState::default();
        if !self.retired.is_empty() {
            self.free_retired();
        }
        let mut token = null_mut();
        let result = unsafe { (self.sl.slGetNewFrameToken)(&mut token, null()) };
        if !result.is_ok() || token.is_null() {
            crate::warn!("fg: slGetNewFrameToken: {result}");
            self.token = null_mut();
            return;
        }
        self.token = token;
        if sleep {
            let _ = unsafe { (self.reflex.slReflexSleep)(token) };
            if let Some(timer) = self.gpu_timer.as_mut() {
                timer.begin(&self.context);
            }
        }
        self.mark(PCLMarker::eSimulationStart);
    }

    fn free_retired(&mut self) {
        let done = unsafe { (self.to_d3d12.GetCompletedValue(), self.to_d3d11.GetCompletedValue()) };
        let defer = crate::config::get().diagnostics.defer_free_on_dlssg_fence;
        let (now, generating) = (self.frame_count, self.is_generating());
        let mut freed = Vec::new();
        self.retired.retain(|retired| {
            let ours = done.0 >= retired.fences.0 && done.1 >= retired.fences.1;
            let dlssg = retired.dlssg.as_ref().is_none_or(|(fence, value)| unsafe { fence.GetCompletedValue() } >= *value);
            let ready = retire_ready(ours, dlssg, retired.present, now, generating, defer);
            if ready {
                freed.push((retired.texture.width, retired.texture.height, retired.texture.format.0 as u32));
            }
            !ready
        });
        for (width, height, format) in freed {
            diag::crumb(Pass::RetireFree, (width, height), format);
        }
    }

    /// Queues `texture` for `free_retired`, past the work and the DLSS-G frame already queued on it.
    fn retire(&mut self, texture: SharedTexture) {
        let fences = (self.d3d11_signalled + 1, self.d3d12_signalled + 1);
        let dlssg = self.dlssg_fence.clone().map(|fence| (fence, self.dlssg_last_value));
        self.retired.push(Retired { texture, fences, dlssg, present: self.frame_count });
    }

    /// Holds DLSS-G off for `engage_delay_frames` presents from now.
    fn hold_engage(&mut self, reason: &str) {
        let delay = crate::config::get().diagnostics.engage_delay_frames;
        if delay > 0 && self.is_generating() {
            crate::info!("fg: DLSS-G off for {delay} presents ({reason})");
        }
        self.gate.hold();
    }

    fn mark_render_submit_start(&mut self) {
        if !self.frame.submit_marked {
            self.frame.submit_marked = true;
            self.mark(PCLMarker::eSimulationEnd);
            self.mark(PCLMarker::eRenderSubmitStart);
        }
    }

    fn read_dlssg_state(&mut self) -> DLSSGState {
        let mut state = DLSSGState::default();
        let result = unsafe { (self.dlssg.slDLSSGGetState)(&Self::viewport(), &mut state, null()) };
        if result.is_ok() {
            let max = state.numFramesToGenerateMax.max(1);
            if !self.frames_to_generate_max_known || max != self.frames_to_generate_max {
                crate::info!(
                    "fg: DLSS-G numFramesToGenerateMax {} (using {max})",
                    state.numFramesToGenerateMax
                );
            }
            self.frames_to_generate_max = max;
            self.frames_to_generate_max_known = true;
            let dynamic = state.bIsDynamicMFGSupported == Boolean::eTrue;
            if self.dynamic_supported != Some(dynamic) {
                crate::info!("fg: DLSS-G dynamic multi frame generation supported: {dynamic}");
                self.dynamic_supported = Some(dynamic);
            }
            crate::vsync::note_dlssg_vsync(state.bIsVsyncSupportAvailable == Boolean::eTrue);
        }
        state
    }

    fn apply_mode(&mut self, mode: DLSSGMode, frames: u32) {
        let target = if mode == DLSSGMode::eDynamic { crate::fps::dynamic_target_fps() } else { 0.0 };
        let root = crate::config::get();
        let recompose = root.frame_generation.ui_recomposition && root.frame_generation.ui_buffer;
        let retain = root.diagnostics.retain_dlssg_resources && !(mode == DLSSGMode::eOff && self.release_now);
        let flags = if retain { DLSSGFlags::eRetainResourcesWhenOff } else { DLSSGFlags(0) };
        // eDynamic ignores the frame count, so a multiplier change must not re-send it.
        let same_frames = self.applied.1 == frames || mode == DLSSGMode::eDynamic;
        if self.applied.0 == mode
            && same_frames
            && self.applied_target == target
            && self.applied_ui_recomposition == recompose
            && self.applied_flags == flags
        {
            return;
        }
        if (mode == DLSSGMode::eOn && frames > 1) || mode == DLSSGMode::eDynamic {
            self.frames_cap = self.frames_cap.min(super::mfg::frames_cap());
        }
        // Dynamic generates several frames, so it goes once the cap is down to one.
        let (mode, target) = if mode == DLSSGMode::eDynamic && self.frames_cap <= 1 { (DLSSGMode::eOn, 0.0) } else { (mode, target) };
        let frames = if mode == DLSSGMode::eOn { frames.min(self.frames_cap) } else { frames };
        let mut options = DLSSGOptions::default();
        options.mode = mode;
        // eDynamic ignores numFramesToGenerate and picks its own count per frame.
        options.numFramesToGenerate = frames;
        options.dynamicTargetFrameRate = target;
        options.flags = flags;
        if recompose {
            options.enableUserInterfaceRecomposition = Boolean::eTrue;
        }
        let result = unsafe { (self.dlssg.slDLSSGSetOptions)(&Self::viewport(), &options) };
        if result.is_ok() {
            if mode == DLSSGMode::eDynamic {
                crate::info!("fg: DLSS-G eDynamic, target {target} fps (0 = display refresh)");
            } else if mode == DLSSGMode::eOff && !retain {
                crate::info!("fg: DLSS-G eOff, resources released");
            } else {
                crate::info!("fg: DLSS-G {mode:?}, {frames} generated per rendered frame");
            }
            diag::crumb(Pass::ApplyMode, (frames, target as u32), mode.0 << 8 | flags.0);
            if mode == DLSSGMode::eOff && !retain {
                self.drop_resources_pending = false;
                self.dlssg_loaded = false;
            } else if mode != DLSSGMode::eOff {
                self.dlssg_loaded = true;
            }
            self.applied = (mode, frames);
            self.applied_target = target;
            self.applied_ui_recomposition = recompose;
            self.applied_flags = flags;
            self.failed_apply = (DLSSGMode(u32::MAX), 0);
        } else {
            if self.failed_apply != (mode, frames) {
                self.failed_apply = (mode, frames);
                crate::warn!("fg: slDLSSGSetOptions({mode:?}, {frames} generated): {result}");
            }
            if mode == DLSSGMode::eOn {
                self.multi_frame_failed(frames);
            }
            if mode == DLSSGMode::eDynamic {
                self.dynamic_failures += 1;
                self.dynamic_retry_at = self.frame_count + STATUS_BACKOFF_FRAMES;
                if self.dynamic_failures >= 2 {
                    crate::warn!("fg: DLSS-G refused eDynamic twice, fixed x{} for this session", frames + 1);
                }
                self.apply_mode(DLSSGMode::eOn, frames);
            }
        }
    }


    /// A second failure while asking for more than one generated frame drops to one for the session.
    fn multi_frame_failed(&mut self, frames: u32) {
        if frames <= 1 || self.frames_cap <= 1 {
            return;
        }
        self.multi_frame_failures += 1;
        if self.multi_frame_failures >= 2 {
            self.frames_cap = 1;
            crate::warn!("fg: DLSS-G failed twice with {frames} generated frames, capping at 1 (x2)");
        }
    }

    pub fn is_generating(&self) -> bool {
        self.applied.0 == DLSSGMode::eOn || self.applied.0 == DLSSGMode::eDynamic
    }

    pub fn is_dynamic(&self) -> bool {
        self.applied.0 == DLSSGMode::eDynamic
    }

    /// Generating this frame; eDynamic counts only once DLSS-G picked more than x1.
    fn generating_now(&self) -> bool {
        match self.applied.0 {
            DLSSGMode::eOn => true,
            DLSSGMode::eDynamic => self.last_presented > 1,
            _ => false,
        }
    }

    pub fn paces_dynamically(&self) -> bool {
        self.pacing != FgPacing::Fixed
    }

    /// Settings may offer Dynamic: NVIDIA's needs eDynamic support, gi-dlss's any DLSS-G report.
    pub fn dynamic_offered(&self) -> bool {
        if crate::config::get().frame_generation.nvidia_dynamic { self.dynamic_available() } else { self.frames_to_generate_max_known }
    }

    pub fn reflex_limit(&self) -> u32 {
        self.reflex_applied.as_ref().map_or(0, |(_, limit)| *limit)
    }

    pub fn dynamic_status(&self) -> Option<DynamicStatus> {
        matches!(self.pacing, FgPacing::Managed { .. }).then(|| self.dynamic.status())
    }

    /// eDynamic would run if asked: supported, multi frame not capped, not refused or backing off.
    pub fn dynamic_available(&self) -> bool {
        self.dynamic_supported == Some(true)
            && self.frames_cap > 1
            && self.dynamic_failures < 2
            && self.frame_count >= self.dynamic_retry_at
    }

    /// DLSS-G presented generated frames within the last second (it skips them while unfocused).
    pub fn is_presenting_generated(&self) -> bool {
        self.last_generated_at.is_some_and(|at| at.elapsed() < Duration::from_secs(1))
    }

    pub fn presented_per_rendered(&self) -> u32 {
        if self.is_presenting_generated() { self.presented_per_rendered } else { 1 }
    }

    pub fn is_focus_paused(&self) -> bool {
        self.focus_paused
    }

    /// Generated frames per rendered frame the GPU supports, once DLSS-G has reported it.
    pub fn frames_to_generate_max(&self) -> Option<u32> {
        self.frames_to_generate_max_known.then_some(self.frames_to_generate_max.min(self.frames_cap))
    }

    fn track_presentation(&mut self, state: &DLSSGState, requested: bool) {
        self.last_presented = state.numFramesActuallyPresented;
        if state.numFramesActuallyPresented > 1 {
            self.presented_per_rendered = state.numFramesActuallyPresented;
            self.last_generated_at = Some(Instant::now());
        } else if self.applied.0 == DLSSGMode::eDynamic && state.numFramesActuallyPresented == 1 {
            // eDynamic picked x1 itself; the last xN must not linger.
            self.presented_per_rendered = 1;
        }
        self.focus_paused = requested && unsafe { GetForegroundWindow() } != self.real_window;
    }

    /// The D3D11 queue must not overwrite shared inputs until D3D12 has consumed the last frame's.
    fn wait_for_d3d12_on_d3d11(&self) {
        let _ = unsafe { self.context.Wait(&self.to_d3d11_from_d3d11, self.d3d12_signalled) };
        diag::crumb(Pass::D3d11Wait, (0, 0), self.d3d12_signalled as u32);
    }

    fn hand_over_to_d3d12(&mut self) -> Result<(), String> {
        let value = self.d3d11_signalled + 1;
        unsafe {
            self.context.Signal(&self.to_d3d12_from_d3d11, value).map_err(|e| format!("D3D11 Signal: {e}"))?;
            self.d3d11_signalled = value;
            self.context.Flush();
            self.queue.Wait(&self.to_d3d12, value).map_err(|e| format!("queue Wait: {e}"))
        }
    }

    fn signal_from_d3d12(&mut self) -> Option<u64> {
        let value = self.d3d12_signalled + 1;
        match unsafe { self.queue.Signal(&self.to_d3d11, value) } {
            Ok(()) => {
                self.d3d12_signalled = value;
                Some(value)
            }
            Err(error) => {
                if !self.reported_signal_error {
                    self.reported_signal_error = true;
                    crate::warn!("fg: queue Signal: {error}");
                }
                None
            }
        }
    }

    fn wait_on_cpu(&mut self, value: u64) -> bool {
        let reached = unsafe {
            self.to_d3d11.GetCompletedValue() >= value
                || (self.to_d3d11.SetEventOnCompletion(value, *self.fence_event).is_ok()
                    && WaitForSingleObject(*self.fence_event, FENCE_TIMEOUT_MS) == WAIT_OBJECT_0)
        };
        if !reached {
            self.fail(format!("D3D12 fence wait for {value} timed out"));
        }
        reached
    }

    fn wait_for_idle(&mut self) -> bool {
        match self.signal_from_d3d12() {
            Some(value) => self.wait_on_cpu(value),
            None => false,
        }
    }

    pub fn submit(&mut self, inputs: &FrameInputs, wanted: bool) {
        self.mark_render_submit_start();
        if !wanted {
            return;
        }
        let size = (inputs.render_width, inputs.render_height);
        // A second camera at another size would recreate the inputs mid-frame, so the first size wins.
        if self.frame.inputs && self.frame.render_size != size {
            if !self.reported_second_size {
                self.reported_second_size = true;
                let first = self.frame.render_size;
                crate::warn!("fg: {}x{} pass ignored, frame already has {}x{} inputs", size.0, size.1, first.0, first.1);
            }
            return;
        }
        let depth_desc = texture_desc(inputs.depth);
        let motion_desc = texture_desc(inputs.motion_vectors);
        let matches = |desc: &D3D11_TEXTURE2D_DESC, format: DXGI_FORMAT| {
            (desc.Width, desc.Height) == size && desc.SampleDesc.Count == 1 && same_copy_family(desc.Format, format)
        };
        if !matches(&depth_desc, DXGI_FORMAT_R32_FLOAT) || !matches(&motion_desc, DXGI_FORMAT_R16G16_FLOAT) {
            if !self.reported_input_mismatch {
                self.reported_input_mismatch = true;
                crate::warn!(
                    "fg: inputs ignored: depth {}x{} fmt{}, motion {}x{} fmt{}, render {}x{}",
                    depth_desc.Width,
                    depth_desc.Height,
                    depth_desc.Format.0,
                    motion_desc.Width,
                    motion_desc.Height,
                    motion_desc.Format.0,
                    size.0,
                    size.1
                );
            }
            return;
        }
        if let Err(error) = self.ensure_render_size_textures(size) {
            if !self.reported_input_mismatch {
                self.reported_input_mismatch = true;
                crate::error!("fg: {error}");
            }
            return;
        }
        // Textures and matrices must agree, so the flip follows the same test as build_constants.
        let flipped = inputs.camera.as_ref().is_none_or(|camera| super::camera::y_flipped(&camera.view_proj));
        if self.inputs_flipped != Some(flipped) {
            self.inputs_flipped = Some(flipped);
            self.reset_pending = true;
            crate::info!("fg: depth and motion {}", if flipped { "bottom-up, flipping" } else { "upright, copying" });
        }
        let (Some(depth), Some(motion)) = (&self.depth, &self.motion_vectors) else { return };
        self.wait_for_d3d12_on_d3d11();
        let handed_over = match (&mut self.flip, flipped) {
            (Some(flip), true) => flip.run(&self.d3d11_device, inputs, depth, motion),
            (None, true) => Err("flip pass unavailable".into()),
            (_, false) => {
                let _own = OwnWork::begin();
                unsafe {
                    inputs.context.CopyResource(&depth.d3d11, inputs.depth);
                    inputs.context.CopyResource(&motion.d3d11, inputs.motion_vectors);
                }
                diag::crumb_gpu(inputs.context, Pass::CopyInputs, size, 0);
                Ok(())
            }
        };
        if let Err(error) = handed_over {
            if !self.reported_flip_error {
                self.reported_flip_error = true;
                crate::error!("fg: {error}");
            }
            return;
        }
        if self.probe_due() {
            self.probe_orientation(inputs.context);
        }
        self.frame.inputs = true;
        self.frame.render_size = size;
        self.frame.constants = inputs
            .camera
            .as_ref()
            .and_then(|camera: &CameraConstants| super::camera::build_constants(camera, inputs.jitter_pixels, size.0, size.1, inputs.reset));
    }

    /// Whenever probe.trigger appears.
    fn probe_due(&self) -> bool {
        self.frame_count % PROBE_TRIGGER_INTERVAL == 0 && std::fs::remove_file(crate::config::resolve("probe.trigger")).is_ok()
    }

    /// Row-band means of the depth and motion we hand DLSS-G; the readback stalls this frame.
    fn probe_orientation(&self, context: &ID3D11DeviceContext) {
        let (Some(depth), Some(motion)) = (&self.depth, &self.motion_vectors) else { return };
        let depth_bands = read_row_bands(&self.d3d11_device, context, depth, f32::from_le_bytes);
        let motion_bands = read_row_bands(&self.d3d11_device, context, motion, |t| f16_to_f32(u16::from_le_bytes([t[2], t[3]])));
        match (depth_bands, motion_bands) {
            (Ok(d), Ok(m)) => crate::info!(
                "fg probe: frame {} {}x{}, depth top {:.5} bottom {:.5}, mv.y top {:.3} bottom {:.3} px, generating {}",
                self.frame_count,
                depth.width,
                depth.height,
                d.0,
                d.1,
                m.0,
                m.1,
                self.generating_now()
            ),
            (Err(error), _) | (_, Err(error)) => crate::warn!("fg probe: {error}"),
        }
    }

    fn ensure_render_size_textures(&mut self, size: (u32, u32)) -> Result<(), String> {
        if self.depth.as_ref().is_some_and(|t| (t.width, t.height) == size) && self.motion_vectors.is_some() {
            return Ok(());
        }
        if self.failed_render_size == Some(size) {
            return Err(format!("render-size inputs {}x{} unavailable", size.0, size.1));
        }
        let created = self.recreate_render_size_textures(size);
        self.failed_render_size = created.is_err().then_some(size);
        created
    }

    fn recreate_render_size_textures(&mut self, size: (u32, u32)) -> Result<(), String> {
        let old: Vec<SharedTexture> = self.depth.take().into_iter().chain(self.motion_vectors.take()).collect();
        let replaced = !old.is_empty();
        for texture in old {
            self.retire(texture);
        }
        self.depth = Some(create_shared_texture(&self.device, &self.d3d11_device, "fg_depth", size.0, size.1, DXGI_FORMAT_R32_FLOAT, true)?);
        self.motion_vectors =
            Some(create_shared_texture(&self.device, &self.d3d11_device, "fg_mv", size.0, size.1, DXGI_FORMAT_R16G16_FLOAT, true)?);
        self.reset_pending = true;
        self.inputs_created_at = self.frame_count;
        self.hold_engage("render size changed");
        // DLSS-G sized its own buffers for the old inputs.
        self.drop_resources_pending |= replaced && self.dlssg_loaded;
        crate::info!("fg: render-size inputs {}x{}", size.0, size.1);
        Ok(())
    }

    pub fn capture_hudless(&mut self, context: &ID3D11DeviceContext, backbuffer: &ID3D11Resource, view: usize) {
        if self.game_backbuffer == 0 || backbuffer.as_raw() as usize != self.game_backbuffer {
            return;
        }
        let Some(desc) = backbuffer_desc(backbuffer) else { return };
        let Some(presentation) = &self.presentation else { return };
        let hudless = &presentation.hudless;
        if (desc.Width, desc.Height) != (hudless.width, hudless.height) || desc.SampleDesc.Count != 1 || !same_copy_family(desc.Format, hudless.format) {
            return;
        }
        self.wait_for_d3d12_on_d3d11();
        unsafe { context.CopyResource(&hudless.d3d11, backbuffer) };
        diag::crumb_gpu(context, Pass::HudlessCopy, (desc.Width, desc.Height), desc.Format.0 as u32);
        self.frame.hudless = true;
        // Our view has no sRGB twin, so the game's must blend in the same space.
        let view_pointer = view as *mut c_void;
        let game_view = unsafe { ID3D11RenderTargetView::from_raw_borrowed(&view_pointer) };
        let same_space = game_view.is_some_and(|v| {
            let mut view_desc = D3D11_RENDER_TARGET_VIEW_DESC::default();
            unsafe { v.GetDesc(&mut view_desc) };
            view_desc.Format == presentation.ui.format
        });
        let (ui_format, ui_target) = (presentation.ui.format, presentation.ui_target.clone());
        if !crate::config::get().frame_generation.ui_buffer || self.focus_paused {
            return;
        }
        if !same_space {
            if !std::mem::replace(&mut self.reported_ui, true) {
                crate::warn!("fg: UI buffer off, the game's view is not fmt{}", ui_format.0);
            }
            return;
        }
        // Not on a first eOn frame, unless recomposition would otherwise drop the HUD from it.
        if self.is_generating() || (self.applied_ui_recomposition && self.fg_wanted(self.client_override)) {
            super::ui::begin(context, view, &ui_target);
            self.frame.ui = true;
            diag::crumb(Pass::UiBegin, (desc.Width, desc.Height), ui_format.0 as u32);
        }
    }

    /// Frame generation could run: on in config, 3D inputs, no override, resize or backoff.
    fn fg_wanted(&self, client_override: bool) -> bool {
        let root = crate::config::get();
        let config = &root.frame_generation;
        root.general.enabled
            && config.enabled
            && config.multiplier >= 2
            && !client_override
            && !self.token.is_null()
            && self.frame.inputs
            && self.frame.constants.is_some()
            && !self.frame.resized
            && self.frame_count >= self.backoff_until
    }

    fn desired_mode(&mut self, client_override: bool) -> (DLSSGMode, u32) {
        if !self.fg_wanted(client_override) {
            return (DLSSGMode::eOff, 1);
        }
        let config = &crate::config::get().frame_generation;
        let max_frames = self.frames_to_generate_max.min(self.frames_cap);
        if config.dynamic && !config.nvidia_dynamic {
            return match self.dynamic.multiplier() {
                0 | 1 => (DLSSGMode::eOff, 1),
                multiplier => (DLSSGMode::eOn, (multiplier - 1).clamp(1, max_frames)),
            };
        }
        let frames = (config.multiplier - 1).clamp(1, max_frames);
        let mode = if config.dynamic && self.dynamic_usable() { DLSSGMode::eDynamic } else { DLSSGMode::eOn };
        (mode, frames)
    }

    /// Fixed outside Dynamic, under a client override, or with frame generation off.
    fn fg_pacing(&self) -> FgPacing {
        let root = crate::config::get();
        let config = &root.frame_generation;
        if !root.general.enabled || !config.enabled || config.multiplier < 2 || !config.dynamic || self.client_override {
            return FgPacing::Fixed;
        }
        if config.nvidia_dynamic {
            // Also while eOff in menus, so the limit does not flip between 0 and the target.
            return if self.dynamic_available() { FgPacing::Nvidia } else { FgPacing::Fixed };
        }
        FgPacing::Managed { multiplier: self.dynamic.multiplier(), presenting: self.presented_per_rendered() }
    }

    /// False until DLSS-G reports support; says why `dynamic` runs as fixed frame generation.
    fn dynamic_usable(&mut self) -> bool {
        if self.dynamic_available() {
            return true;
        }
        let reason = match self.dynamic_supported {
            Some(false) => "DLSSGState.bIsDynamicMFGSupported is false (needs multi frame generation and driver 595.41+)",
            Some(true) if self.frames_cap <= 1 => "multi frame generation is capped at x2 this session",
            _ => return false,
        };
        // Support can read false until the first eOn present loads NGX's provider.
        if self.applied.0 == DLSSGMode::eOn && self.reported_dynamic_fallback != reason {
            self.reported_dynamic_fallback = reason;
            crate::warn!("fg: dynamic frame generation unavailable, using the fixed multiplier: {reason}");
        }
        false
    }

    /// The backbuffer extent goes out every frame (DLSS-G warns on its first present otherwise).
    fn tag_frame(&self) {
        let Some(presentation) = &self.presentation else { return };
        let extent = |t: &SharedTexture| Extent { top: 0, left: 0, width: t.width, height: t.height };
        let mut tags = vec![ResourceTag::new(
            null_mut(),
            kBufferTypeBackbuffer,
            ResourceLifecycle::eValidUntilPresent,
            extent(&presentation.final_frame),
        )];
        let mut depth_resource;
        let mut motion_resource;
        let mut hudless_resource;
        let mut ui_resource;
        if let (true, Some(depth), Some(motion)) = (self.frame.inputs, &self.depth, &self.motion_vectors) {
            depth_resource = Resource::new(ResourceType::eTex2d, depth.d3d12.as_raw(), STATE_COMMON);
            motion_resource = Resource::new(ResourceType::eTex2d, motion.d3d12.as_raw(), STATE_COMMON);
            hudless_resource = Resource::new(ResourceType::eTex2d, presentation.hudless.d3d12.as_raw(), STATE_COMMON);
            ui_resource = Resource::new(ResourceType::eTex2d, presentation.ui.d3d12.as_raw(), STATE_COMMON);
            tags.push(ResourceTag::new(&mut depth_resource, kBufferTypeDepth, ResourceLifecycle::eValidUntilPresent, extent(depth)));
            tags.push(ResourceTag::new(&mut motion_resource, kBufferTypeMotionVectors, ResourceLifecycle::eValidUntilPresent, extent(motion)));
            tags.push(if self.frame.hudless {
                ResourceTag::new(&mut hudless_resource, kBufferTypeHUDLessColor, ResourceLifecycle::eValidUntilPresent, extent(&presentation.hudless))
            } else {
                ResourceTag::new(null_mut(), kBufferTypeHUDLessColor, ResourceLifecycle::eValidUntilPresent, Extent::default())
            });
            tags.push(if self.frame.ui {
                ResourceTag::new(&mut ui_resource, kBufferTypeUIColorAndAlpha, ResourceLifecycle::eValidUntilPresent, extent(&presentation.ui))
            } else {
                ResourceTag::new(null_mut(), kBufferTypeUIColorAndAlpha, ResourceLifecycle::eValidUntilPresent, Extent::default())
            });
        }
        let result = unsafe { (self.sl.slSetTagForFrame)(self.token, &Self::viewport(), tags.as_ptr(), tags.len() as u32, self.list.as_raw()) };
        if !result.is_ok() {
            crate::warn!("fg: slSetTagForFrame: {result}");
        }
    }

    /// Presents the game's frame through Streamline; returns S_OK or DXGI_STATUS_OCCLUDED.
    pub fn present(&mut self, game_backbuffer: &ID3D11Resource, sync: u32, client_override: bool) -> HRESULT {
        match self.present_frame(game_backbuffer, sync, client_override) {
            Ok(result) => {
                self.present_errors = 0;
                if result == DXGI_STATUS_OCCLUDED { result } else { S_OK }
            }
            Err(error) => {
                self.record_present_error(error);
                S_OK
            }
        }
    }

    fn record_present_error(&mut self, error: String) {
        self.present_errors += 1;
        if !self.reported_present_error {
            self.reported_present_error = true;
            crate::error!("fg: present: {error}");
        }
        if let Err(removed) = unsafe { self.device.GetDeviceRemovedReason() } {
            self.fail(format!("D3D12 device removed: {removed}"));
        } else if self.present_errors >= MAX_PRESENT_ERRORS {
            self.fail(format!("{} consecutive present errors, last: {error}", self.present_errors));
        }
    }

    fn present_frame(&mut self, game_backbuffer: &ID3D11Resource, sync: u32, client_override: bool) -> Result<HRESULT, String> {
        let game = backbuffer_desc(game_backbuffer).ok_or("game backbuffer is not a 2D texture")?;
        let Some(format) = presentable_format(game.Format) else {
            self.fail(format!("swap chain format {} is not presentable", game.Format.0));
            return Ok(S_OK);
        };
        self.follow_game_size((game.Width, game.Height), format)?;
        diag::poll_gpu(&self.context);
        self.check_removal();
        if self.token.is_null() {
            self.start_frame(false);
        }
        if self.backoff_until != 0 && self.frame_count == self.backoff_until {
            self.reset_pending = true;
        }
        self.mark_render_submit_start();
        self.mark(PCLMarker::eRenderSubmitEnd);
        if let Some(timer) = self.gpu_timer.as_mut() {
            timer.end(&self.context);
        }
        self.client_override = client_override;
        self.pacing = self.fg_pacing();
        self.apply_reflex_options(crate::fps::reflex_limit_us(self.presented_per_rendered(), self.focus_paused, self.pacing));

        let presentation = self.presentation.as_ref().ok_or("no D3D12 swap chain")?;
        let chain = presentation.chain.clone();
        self.wait_for_d3d12_on_d3d11();
        copy_clamped(&self.context, &presentation.final_frame, game_backbuffer, &game);
        diag::crumb_gpu(&self.context, Pass::PresentCopy, (game.Width, game.Height), game.Format.0 as u32);
        if self.frame.ui && !std::mem::replace(&mut self.reported_ui, true) {
            crate::info!("fg: UI buffer armed, {} HUD draws mirrored on its first frame", super::ui::mirrored());
        }
        // An armed pass that caught nothing would tell DLSS-G there is no HUD at all.
        self.frame.ui &= super::ui::mirrored() > 0;
        // Recomposition must always get a UI buffer, so frames without HUD send an empty one.
        if !self.frame.ui && self.applied_ui_recomposition {
            unsafe { self.context.ClearRenderTargetView(&presentation.ui_target, &[0.0; 4]) };
            self.frame.ui = true;
        }
        self.hand_over_to_d3d12()?;
        self.publish_diag();

        let slot = (self.frame_count % FRAMES_IN_FLIGHT as u64) as usize;
        if !self.wait_on_cpu(self.allocators[slot].1) {
            return Err("command allocator fence wait timed out".into());
        }
        let (mode, frames) = self.desired_mode(client_override);
        // gi-dlss Dynamic chose x1: no stale xN for the second DLSS-G would have kept it.
        let dynamic_x1 =
            mode == DLSSGMode::eOff && matches!(self.pacing, FgPacing::Managed { multiplier: 1, .. }) && self.fg_wanted(client_override);
        if dynamic_x1 {
            self.presented_per_rendered = 1;
            self.last_generated_at = None;
        }
        let (mode, frames) = self.gate_mode(mode, frames, dynamic_x1);
        unsafe {
            let index = chain.GetCurrentBackBufferIndex();
            let target: ID3D12Resource = chain.GetBuffer(index).map_err(|e| format!("GetBuffer({index}): {e}"))?;
            let list = self.list.cast::<ID3D12CommandList>().map_err(|e| format!("ID3D12CommandList: {e}"))?;
            let allocator = self.allocators[slot].0.clone();
            allocator.Reset().map_err(|e| format!("allocator Reset: {e}"))?;
            self.list.Reset(&allocator, None).map_err(|e| format!("list Reset: {e}"))?;
            self.record_frame(&target, mode, frames);
            self.list.Close().map_err(|e| format!("list Close: {e}"))?;
            self.queue.ExecuteCommandLists(&[Some(list)]);
        }

        let (sync, tearing) = crate::vsync::bridge_present(self.generating_now(), sync, self.tearing);
        let mut present_flags = DXGI_PRESENT(0);
        if tearing {
            present_flags |= DXGI_PRESENT_ALLOW_TEARING;
        }
        self.mark(PCLMarker::ePresentStart);
        let result = unsafe { chain.Present(sync, present_flags) };
        self.mark(PCLMarker::ePresentEnd);
        let signalled = self.finish_frame(slot);
        if result.is_err() {
            return Err(format!("Present: {result:?}"));
        }
        if !signalled {
            return Err("queue Signal failed".into());
        }
        Ok(result)
    }

    /// The engage gate between what's wanted and what DLSS-G gets; gi-dlss Dynamic's x1 keeps it open.
    fn gate_mode(&mut self, mode: DLSSGMode, frames: u32, dynamic_x1: bool) -> (DLSSGMode, u32) {
        self.release_now = false;
        let root = crate::config::get();
        let key = (root.general.enabled, root.upscaler.enabled, crate::sr::is_rendering());
        if key != self.engage_key {
            if (key.0, key.1) != (self.engage_key.0, self.engage_key.1) {
                self.watch_from = self.frame_count;
                diag::note_engage();
                crate::info!(
                    "fg: DLSS master {}, upscaler {}, DLSS replacing FSR 2 {}, DLSS-G {:?}",
                    key.0,
                    key.1,
                    key.2,
                    self.applied.0
                );
            }
            self.engage_key = key;
            self.hold_engage("DLSS turned on or off");
        }
        if super::take_engage_hold() {
            self.hold_engage("render resolution handed over");
        }
        let wanted = mode != DLSSGMode::eOff || dynamic_x1;
        if !self.gate.admit(wanted, root.diagnostics.engage_delay_frames) || mode == DLSSGMode::eOff {
            return (DLSSGMode::eOff, 1);
        }
        if !self.is_generating() && self.drop_resources_pending && self.dlssg_loaded {
            // One eOff present without retain, so this engage starts on buffers sized for the new inputs.
            self.release_now = true;
            self.drop_resources_pending = false;
            return (DLSSGMode::eOff, 1);
        }
        if !self.is_generating() {
            self.note_engage(mode, frames);
        }
        (mode, frames)
    }

    fn note_engage(&mut self, mode: DLSSGMode, frames: u32) {
        self.engaged_at = self.frame_count;
        self.watch_from = self.frame_count;
        if self.engage_logged_at.is_some_and(|at| self.frame_count < at + ENGAGE_LOG_GAP) {
            return;
        }
        self.engage_logged_at = Some(self.frame_count);
        diag::note_engage();
        let root = crate::config::get();
        let render = self.frame.render_size;
        let display = self.presentation.as_ref().map_or((0, 0), |p| (p.final_frame.width, p.final_frame.height));
        crate::info!(
            "fg: engaging DLSS-G {mode:?} ({frames} generated): upscaler {}, DLSS replacing FSR 2 {}, render {}x{}, display {}x{}, \
             inputs {} presents old, {} retired textures, {} HUD draws in the last UI pass, MFG {}",
            root.upscaler.enabled,
            crate::sr::is_rendering(),
            render.0,
            render.1,
            display.0,
            display.1,
            self.frame_count - self.inputs_created_at,
            self.retired.len(),
            super::ui::mirrored(),
            super::mfg::state()
        );
    }

    /// Both devices, every present right after an engage, else every REMOVAL_CHECK_INTERVAL.
    fn check_removal(&mut self) {
        let due = self.frame_count < self.watch_from + ENGAGE_WATCH_PRESENTS || self.frame_count % REMOVAL_CHECK_INTERVAL == 0;
        if self.removal_reported || !due {
            return;
        }
        let d3d12 = unsafe { self.device.GetDeviceRemovedReason() };
        let d3d11 = unsafe { self.d3d11_device.GetDeviceRemovedReason() };
        if d3d12.is_ok() && d3d11.is_ok() {
            return;
        }
        self.removal_reported = true;
        let describe = |result: windows::core::Result<()>| result.err().map_or("ok".to_string(), |e| e.to_string());
        let reason = format!(
            "game D3D11 device {}, D3D12 bridge device {}, {} presents since the last engage",
            describe(d3d11),
            describe(d3d12),
            self.frame_count - self.engaged_at.min(self.frame_count)
        );
        crate::error!("fg: device removed: {reason}");
        diag::device_removed(Some(&self.device), &reason);
    }

    fn publish_diag(&self) {
        diag::set_bridge(diag::BridgeState {
            frame: self.frame_count,
            d3d11_signalled: self.d3d11_signalled,
            d3d12_signalled: self.d3d12_signalled,
            dlssg_fence: self.dlssg_fence.as_ref().map_or(0, |f| f.as_raw() as usize),
            dlssg_value: self.dlssg_last_value,
            mode: self.applied.0.0,
            generated: self.applied.1,
            increased: self.last_increased,
        });
    }

    /// Keeps our own reference whenever DLSS-G reports another fence object.
    fn track_dlssg_fence(&mut self, pointer: *mut c_void, value: u64) {
        if pointer.is_null() {
            return;
        }
        if self.dlssg_fence.as_ref().is_none_or(|fence| fence.as_raw() != pointer) {
            self.dlssg_fence = unsafe { ID3D12Fence::from_raw_borrowed(&pointer) }.cloned();
            diag::set_dlssg_fence(self.dlssg_fence.clone());
            // The old fence's value means nothing on the new one, even when the new one reports 0.
            self.dlssg_last_value = value;
        } else if value > 0 {
            self.dlssg_last_value = value;
        }
    }

    /// Everything between list Reset and Close; nothing in here may bail out early.
    unsafe fn record_frame(&mut self, target: &ID3D12Resource, mode: DLSSGMode, frames: u32) {
        if let Some(presentation) = &self.presentation {
            let source = &presentation.final_frame;
            let target_desc = unsafe { target.GetDesc() };
            if same_copy_family(source.format, target_desc.Format) {
                let region = D3D12_BOX {
                    left: 0,
                    top: 0,
                    front: 0,
                    right: source.width.min(target_desc.Width as u32),
                    bottom: source.height.min(target_desc.Height),
                    back: 1,
                };
                unsafe {
                    self.list.ResourceBarrier(&[
                        transition(&source.d3d12, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE),
                        transition(target, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_DEST),
                    ]);
                    self.list.CopyTextureRegion(&first_subresource(target), 0, 0, 0, &first_subresource(&source.d3d12), Some(&region));
                    self.list.ResourceBarrier(&[
                        transition(&source.d3d12, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COMMON),
                        transition(target, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PRESENT),
                    ]);
                }
            }
        }
        if !self.token.is_null() {
            if mode != DLSSGMode::eOff && !self.is_generating() {
                self.reset_pending = true;
            }
            self.tag_frame();
            diag::crumb(Pass::TagFrame, self.frame.render_size, (self.frame.inputs as u32) | (self.frame.hudless as u32) << 1 | (self.frame.ui as u32) << 2);
            if let Some(constants) = self.frame.constants.as_mut() {
                if self.reset_pending {
                    constants.reset = Boolean::eTrue;
                    self.reset_pending = false;
                }
                let result = unsafe { (self.sl.slSetConstants)(constants, self.token, &Self::viewport()) };
                if !result.is_ok() {
                    crate::warn!("fg: slSetConstants: {result}");
                }
            }
        }
        self.apply_mode(mode, frames);
        self.release_now = false;
    }

    /// Post-present bookkeeping; false when the frame's completion could not be signalled.
    fn finish_frame(&mut self, slot: usize) -> bool {
        let generated = self.is_generating();
        let state = self.read_dlssg_state();
        self.track_presentation(&state, generated);
        self.feed_dynamic(state.numFramesActuallyPresented);
        let fence = (state.inputsProcessingCompletionFence as usize, state.lastPresentInputsProcessingCompletionFenceValue);
        let increased = fence.0 != self.inputs_fence.0 || fence.1 > self.inputs_fence.1;
        self.track_dlssg_fence(state.inputsProcessingCompletionFence, fence.1);
        self.last_increased = increased;
        if generated && fence.0 != 0 && fence.1 > 0 && increased {
            if let Some(completion) = self.dlssg_fence.clone() {
                let completed = unsafe { completion.GetCompletedValue() };
                let presented = state.numFramesActuallyPresented;
                let wait = wait_on_dlssg(&crate::config::get().diagnostics.wait_dlssg_fence);
                if wait {
                    let _ = unsafe { self.queue.Wait(&completion, fence.1) };
                }
                diag::crumb(Pass::DlssgWait, (wait as u32, presented), (fence.1 - completed.min(fence.1)).min(u32::MAX as u64) as u32);
            }
            self.inputs_fence = fence;
        }
        let signalled = self.signal_from_d3d12();
        if let Some(value) = signalled {
            self.allocators[slot].1 = value;
        }
        self.handle_status(&state);
        if let Some(pending) = self.pending_resize.as_mut()
            && !generated
        {
            pending.off_presented = true;
        }
        self.frame_count += 1;
        if self.frame_count % STATS_LOG_INTERVAL == 0 {
            self.log_reflex_latency();
            if matches!(self.pacing, FgPacing::Managed { .. }) {
                crate::info!("fg dynamic: {}", self.dynamic.summary());
            }
        }
        // NGX loads its provider at the first eOn present, possibly another one than ours.
        if self.frame_count % super::mfg::CHECK_INTERVAL == 0 && (self.is_dynamic() || (self.applied.0 == DLSSGMode::eOn && self.applied.1 > 1)) {
            self.frames_cap = self.frames_cap.min(super::mfg::frames_cap());
        }
        self.publish_diag();
        self.start_frame(true);
        signalled.is_some()
    }

    /// Present thread, after DLSS-G's state: costs and frame timing into the Dynamic controller.
    fn feed_dynamic(&mut self, presented: u32) {
        let now = Instant::now();
        let interval = self.last_present_at.replace(now).map_or(Duration::ZERO, |at| now - at);
        let at = now - self.epoch;
        if !matches!(self.pacing, FgPacing::Managed { .. }) {
            if let Some(note) = self.dynamic.pause(at) {
                crate::info!("fg dynamic: {note}");
            }
            return;
        }
        if let Some(timer) = self.gpu_timer.as_mut() {
            timer.collect(&self.context, |us| self.dynamic.add_gpu(at, us));
        }
        if self.reflex_polled.is_none_or(|polled| now - polled >= REFLEX_POLL) {
            self.reflex_polled = Some(now);
            self.poll_reflex_costs(at);
        }
        if self.frame.inputs && self.frame.render_size != self.render_size_seen {
            self.render_size_seen = self.frame.render_size;
            self.dynamic.inputs_changed();
        }
        let plan = crate::fps::dynamic_plan();
        let max_frames = self.frames_to_generate_max.min(self.frames_cap);
        // The multiplier dropdown is the Dynamic pick itself, so the GPU sets the ceiling.
        let limits = Limits {
            target: plan.fps as f32,
            max_multiplier: max_frames + 1,
            vsync: plan.vsync,
        };
        let focused = unsafe { GetForegroundWindow() } == self.real_window;
        let frame = Frame { now: at, interval, presented, active: focused && self.fg_wanted(self.client_override) };
        if let Some(note) = self.dynamic.update(&frame, limits) {
            crate::info!("fg dynamic: {note}");
        }
    }

    /// New Reflex reports: game CPU from sim start to its Present, GPU time on our D3D12 queue.
    fn poll_reflex_costs(&mut self, at: Duration) {
        let mut state = ReflexState::default();
        let result = unsafe { (self.reflex.slReflexGetState)(&mut state) };
        if !result.is_ok() || !state.latencyReportAvailable {
            return;
        }
        let newest = state.frameReport.iter().map(|report| report.frameID).max().unwrap_or(0);
        if newest < self.last_report_id {
            self.last_report_id = 0;
        }
        for report in state.frameReport.iter().filter(|report| report.frameID > self.last_report_id) {
            if report.simStartTime != 0 && report.renderSubmitEndTime > report.simStartTime {
                self.dynamic.add_cpu(at, (report.renderSubmitEndTime - report.simStartTime).min(u32::MAX as u64) as u32);
            }
            if report.gpuActiveRenderTimeUs > 0 {
                self.dynamic.add_fg(at, report.gpuActiveRenderTimeUs);
            }
        }
        self.last_report_id = self.last_report_id.max(newest);
    }

    /// Mean sim start -> GPU render end over Streamline's last Reflex reports; None without reports.
    pub fn reflex_latency_ms(&self) -> Option<f32> {
        let mut state = ReflexState::default();
        let result = unsafe { (self.reflex.slReflexGetState)(&mut state) };
        (result.is_ok() && state.latencyReportAvailable).then(|| mean_span_ms(&state, |r| (r.simStartTime, r.gpuRenderEndTime)) as f32)
    }

    fn log_reflex_latency(&self) {
        let mut state = ReflexState::default();
        let result = unsafe { (self.reflex.slReflexGetState)(&mut state) };
        if !result.is_ok() || !state.latencyReportAvailable {
            crate::info!("fg: reflex latency report unavailable ({result})");
            return;
        }
        let mean_ms = |span: fn(&ReflexReport) -> (u64, u64)| mean_span_ms(&state, span);
        crate::info!(
            "fg: reflex ms: sim start->gpu end {:.2}, present {:.2}, os queue->gpu start {:.2}, generating {}",
            mean_ms(|r| (r.simStartTime, r.gpuRenderEndTime)),
            mean_ms(|r| (r.presentStartTime, r.presentEndTime)),
            mean_ms(|r| (r.osRenderQueueStartTime, r.gpuRenderStartTime)),
            self.generating_now()
        );
    }

    fn handle_status(&mut self, state: &DLSSGState) {
        if self.frame_count % STATS_LOG_INTERVAL == STATS_LOG_INTERVAL / 2 && self.is_generating() {
            crate::info!(
                "fg: {} frames presented per rendered frame ({:?}), status {:?}",
                state.numFramesActuallyPresented,
                self.applied.0,
                state.status
            );
        }
        if state.status == DLSSGStatus::eOk {
            return;
        }
        if self.reported_statuses & state.status.0 != state.status.0 {
            self.reported_statuses |= state.status.0;
            crate::error!("fg: DLSS-G status {:?}, frame generation off for {STATUS_BACKOFF_FRAMES} frames", state.status);
        }
        if self.is_generating() {
            self.multi_frame_failed(self.applied.1);
        }
        self.backoff_until = self.frame_count + STATUS_BACKOFF_FRAMES;
        self.apply_mode(DLSSGMode::eOff, 1);
    }

    pub fn begin_resize(&mut self) {
        self.apply_mode(DLSSGMode::eOff, 1);
        self.frame.resized = true;
        self.reset_pending = true;
    }

    /// Resizes the D3D12 side to the game's backbuffer one eOff present after first seeing it.
    fn follow_game_size(&mut self, size: (u32, u32), format: DXGI_FORMAT) -> Result<(), String> {
        if size.0 == 0 || size.1 == 0 {
            return Ok(());
        }
        let current = self.presentation.as_ref().map(|p| ((p.final_frame.width, p.final_frame.height), p.format));
        if current == Some((size, format)) {
            self.pending_resize = None;
            return Ok(());
        }
        match self.pending_resize {
            Some(pending) if (pending.size, pending.format) == (size, format) => {
                if pending.off_presented {
                    self.resize_presentation(size, format)?;
                    self.pending_resize = None;
                    self.begin_resize();
                }
            }
            _ => {
                self.pending_resize = Some(PendingResize { size, format, off_presented: false });
                self.begin_resize();
            }
        }
        Ok(())
    }

    fn resize_presentation(&mut self, size: (u32, u32), format: DXGI_FORMAT) -> Result<(), String> {
        if !self.wait_for_idle() {
            return Err("D3D12 queue did not go idle before resizing".into());
        }
        let flags = DXGI_SWAP_CHAIN_FLAG(self.chain_flags as i32);
        let presentation = self.presentation.as_mut().ok_or("no D3D12 swap chain")?;
        unsafe { presentation.chain.ResizeBuffers(0, size.0, size.1, format, flags) }
            .map_err(|e| format!("ResizeBuffers({}x{}): {e}", size.0, size.1))?;
        presentation.format = format;
        let final_frame = create_shared_texture(&self.device, &self.d3d11_device, "final", size.0, size.1, format, false)?;
        let hudless = create_shared_texture(&self.device, &self.d3d11_device, "hudless", size.0, size.1, format, false)?;
        let (ui, ui_target) = create_ui_target(&self.device, &self.d3d11_device, size.0, size.1, format)?;
        let old = [
            std::mem::replace(&mut presentation.final_frame, final_frame),
            std::mem::replace(&mut presentation.hudless, hudless),
            std::mem::replace(&mut presentation.ui, ui),
        ];
        presentation.ui_target = ui_target;
        // DLSS-G may still read the old textures, so they wait for its fence like old inputs.
        for texture in old {
            self.retire(texture);
        }
        self.hold_engage("window resized");
        self.drop_resources_pending |= self.dlssg_loaded;
        crate::info!("fg: resized to {}x{} fmt{}", size.0, size.1, format.0);
        Ok(())
    }

    /// Releases every D3D12 object, then Streamline itself.
    pub fn shut_down(mut self) {
        diag::stop_watchdog();
        self.apply_mode(DLSSGMode::eOff, 1);
        self.wait_for_idle();
        let sl = self.sl;
        drop(self);
        super::mfg::release();
        let _ = unsafe { (sl.slShutdown)() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engage_gate_waits_the_delay_and_restarts_on_hold_or_unwanted() {
        let mut gate = EngageGate::default();
        assert!((0..8).all(|_| !gate.admit(true, 8)));
        assert!(gate.admit(true, 8));
        assert!(gate.admit(true, 8));
        gate.hold();
        assert!((0..8).all(|_| !gate.admit(true, 8)));
        assert!(gate.admit(true, 8));
        assert!(!gate.admit(false, 8));
        assert!((0..8).all(|_| !gate.admit(true, 8)));
        assert!(gate.admit(true, 8));
        let mut immediate = EngageGate::default();
        assert!(immediate.admit(true, 0));
        immediate.hold();
        assert!(immediate.admit(true, 0));
        assert!(!immediate.admit(false, 0));
    }

    #[test]
    fn dlssg_fence_wait_is_skipped_only_by_never() {
        assert!(wait_on_dlssg("always"));
        assert!(wait_on_dlssg("bounded"));
        assert!(wait_on_dlssg(""));
        assert!(!wait_on_dlssg("never"));
        assert!(!wait_on_dlssg("NEVER"));
    }

    #[test]
    fn retired_textures_wait_for_every_fence_and_extra_presents_while_off() {
        assert!(retire_ready(true, false, 10, 10, true, false));
        assert!(!retire_ready(false, true, 10, 99, true, false));
        assert!(!retire_ready(true, true, 10, 11, true, true));
        assert!(retire_ready(true, true, 10, 12, true, true));
        assert!(!retire_ready(true, false, 10, 99, true, true));
        assert!(retire_ready(true, false, 10, 10 + RETIRE_DLSSG_TIMEOUT, true, true));
        assert!(!retire_ready(false, false, 10, 10 + RETIRE_DLSSG_TIMEOUT, true, true));
        assert!(!retire_ready(true, true, 10, 13, false, true));
        assert!(retire_ready(true, true, 10, 14, false, true));
    }
}
