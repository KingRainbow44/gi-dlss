//! Replaces the game's FSR 2 pass with DLSS on the D3D11 command stream and feeds frame generation.

pub mod ngx;
pub mod world_ui;

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::d3d11::describe;
use crate::d3d11::state::{ContextState, OwnWork};
use crate::ffi::ngx::{DlssCreateParams, DlssEvalParams, NVSDK_NGX_DLSS_Feature_Flags, NVSDK_NGX_Dimensions, NVSDK_NGX_PerfQuality_Value};
use crate::passes::ShaderRole;

static PREPARE_SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/prepare.cso"));

const RETRY_FRAMES: u64 = 300;
const EXPIRY_FRAMES: u64 = 120;
const ACTIVE_WINDOW: u32 = 60;
/// Past FG's two frames in flight, in case NGX runs off the immediate context's queue.
const RETIRE_FRAMES: u64 = 3;

pub enum DrawAction {
    Run,
    Skip,
    RunThenNotify,
    /// Issue it with `world_ui::redirect` bound, at display size.
    WorldUi,
}

/// Which side of the game's FSR 2 draw a call to `replace_fsr2` runs on.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Before,
    After,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Work {
    Evaluate,
    CreateFeature,
    Vanilla,
}

/// Only an evaluate with a ready feature precedes the game's draw; the rest waits for it.
fn plan(phase: Phase, wants_dlss: bool, ready: bool, fg_with_vanilla_fsr2: bool) -> Option<Work> {
    match phase {
        Phase::Before => ready.then_some(Work::Evaluate),
        Phase::After if ready => None,
        Phase::After if wants_dlss => Some(Work::CreateFeature),
        Phase::After => fg_with_vanilla_fsr2.then_some(Work::Vanilla),
    }
}

struct Textures {
    texture: ID3D11Texture2D,
    uav: ID3D11UnorderedAccessView,
}

#[derive(Clone, PartialEq)]
struct Settings {
    render: (u32, u32),
    display: (u32, u32),
    quality: NVSDK_NGX_PerfQuality_Value,
    preset: String,
    dlss_enabled: bool,
    auto_exposure: bool,
}

struct Instance {
    settings: Settings,
    feature: Option<ngx::Feature>,
    color: Textures,
    depth: Textures,
    motion: Textures,
    output: Textures,
    /// Keeps the keyed game textures alive so their pointers can't be reused.
    _targets: Vec<ID3D11Resource>,
    last_frame: u64,
    last_evaluate: Option<Instant>,
    evaluations: u64,
    generation: u64,
    camera_position: Option<[f32; 3]>,
}

/// A replaced instance kept until its last queued DLSS work has finished.
struct Retiring {
    instance: Instance,
    query: Option<ID3D11Query>,
    frame: u64,
}

struct Failure {
    settings: Settings,
    retry_frame: u64,
}

#[derive(Clone, Copy)]
struct Camera {
    view_proj: [f32; 16],
    prev_view_proj: [f32; 16],
    position: [f32; 3],
    near: f32,
    far: f32,
}

struct Upscaler {
    device: ID3D11Device,
    own_state: ID3DDeviceContextState,
    prepare: ID3D11ComputeShader,
    params: ID3D11Buffer,
    /// Read once per frame so a menu toggle can't split SMAA skip from the FSR 2 replace.
    config: Arc<crate::config::Config>,
    runtime_failed: bool,
    device_lost: bool,
    instances: HashMap<(usize, usize), Instance>,
    retiring: Vec<Retiring>,
    /// Keyed by instance and dlss_enabled, so a DLSS failure leaves the vanilla fallback running.
    failures: HashMap<((usize, usize), bool), Failure>,
    fits: HashMap<((u32, u32), (u32, u32), i32), bool>,
    reported: HashSet<String>,
    frame: u64,
    camera: Option<Camera>,
    replaced_this_frame: bool,
    replaced_last_frame: bool,
    smaa_chain: Vec<usize>,
    smaa_replaced: HashSet<usize>,
    smaa_kept: HashSet<usize>,
    smaa_skip: HashSet<usize>,
    /// Holds the SMAA targets the sets name, so a freed target's address can't come back as another.
    smaa_targets: HashMap<usize, ID3D11Resource>,
    /// Render size of each frame's first FSR 2 pass, replaced or not; a change means Unity reallocated.
    fsr2_render: Option<(u32, u32)>,
    fsr2_seen: bool,
    shadows_stale: bool,
}

unsafe impl Send for Upscaler {}

static UPSCALER: Mutex<Option<Upscaler>> = Mutex::new(None);
static RUNTIME: Mutex<Option<ngx::Runtime>> = Mutex::new(None);
static SR_AVAILABLE: AtomicBool = AtomicBool::new(false);
static SETUP_FAILED: AtomicBool = AtomicBool::new(false);
static SHADOW_WIDTHS: Mutex<Option<HashSet<u32>>> = Mutex::new(None);
static RESET_GENERATION: AtomicU64 = AtomicU64::new(0);
static ACTIVE_FRAMES: AtomicU32 = AtomicU32::new(0);
static QUALITY_OVERRIDES: Mutex<Vec<((u32, u32), i32)>> = Mutex::new(Vec::new());
static SR_STATUS: Mutex<Option<Arc<SrStatus>>> = Mutex::new(None);
static LAST_ACTIVE: Mutex<Option<Arc<SrStatus>>> = Mutex::new(None);
static SR_ERROR: OnceLock<String> = OnceLock::new();

/// One DLSS feature as the debug overlay and render scale read it; quality is the 0 (DLAA) to 4 index.
pub struct SrEntry {
    pub render: (u32, u32),
    pub display: (u32, u32),
    pub quality: i32,
    pub preset: String,
}

/// Snapshot published every 30 frames; entries are most recently used first.
pub struct SrStatus {
    pub entries: Vec<SrEntry>,
    pub overridden: bool,
}

pub fn status() -> Option<Arc<SrStatus>> {
    SR_STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The last status published while DLSS was replacing FSR 2; kept while nothing renders.
pub fn last_active() -> Option<Arc<SrStatus>> {
    LAST_ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Why NGX or the upscaler could not start, if it could not.
pub fn error() -> Option<&'static str> {
    SR_ERROR.get().map(String::as_str)
}

pub fn wants_shadow(width: u32) -> bool {
    if crate::config::get().trace.enabled {
        return true;
    }
    SHADOW_WIDTHS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|w| w.contains(&width))
}

fn learn_shadow_width(buffer: usize) {
    if buffer == 0 {
        return;
    }
    if let Some((true, width)) = unsafe { describe::buffer_info(buffer as *mut c_void) } {
        SHADOW_WIDTHS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(width);
    }
}

pub fn request_reset() {
    RESET_GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// True when DLSS replaced an FSR 2 pass within the last second or so.
pub fn is_active() -> bool {
    ACTIVE_FRAMES.load(Ordering::Relaxed) > 0
}

/// True when DLSS replaced an FSR 2 pass in one of the last two frames.
pub fn is_rendering() -> bool {
    ACTIVE_FRAMES.load(Ordering::Relaxed) + 1 >= ACTIVE_WINDOW
}

pub fn is_available() -> bool {
    SR_AVAILABLE.load(Ordering::Acquire)
}

pub fn set_quality_override(width: u32, height: u32, quality: i32) {
    if !(-1..=4).contains(&quality) {
        return;
    }
    let mut overrides = QUALITY_OVERRIDES.lock().unwrap_or_else(|e| e.into_inner());
    overrides.retain(|(size, _)| *size != (width, height));
    if quality >= 0 {
        overrides.push(((width, height), quality));
    }
}

pub fn optimal_render_size(width: u32, height: u32, quality: i32) -> Option<(u32, u32)> {
    if !is_available() || !crate::config::get().general.enabled {
        return None;
    }
    let quality = match quality {
        -1 => ngx::quality_from_name(&crate::config::get().upscaler.mode).unwrap_or(NVSDK_NGX_PerfQuality_Value::MaxQuality),
        index => ngx::quality_from_index(index)?,
    };
    if quality == NVSDK_NGX_PerfQuality_Value::DLAA {
        return Some((width, height));
    }
    let runtime = RUNTIME.lock().unwrap_or_else(|e| e.into_inner());
    unsafe { runtime.as_ref()?.optimal_render_size(width, height, quality) }
}

fn read_f32s<const N: usize>(bytes: &[u8], offset: usize) -> Option<[f32; N]> {
    let slice = bytes.get(offset..offset + N * 4)?;
    let mut values = [0f32; N];
    for (index, chunk) in slice.chunks_exact(4).enumerate() {
        values[index] = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    Some(values)
}

pub fn on_draw(context: *mut c_void, s: &mut ContextState) -> DrawAction {
    let Some(role) = s.ps.as_ref().map(|ps| ps.role) else { return DrawAction::Run };
    match role {
        ShaderRole::None => DrawAction::Run,
        ShaderRole::CameraMotion => {
            capture_camera(s);
            DrawAction::Run
        }
        ShaderRole::SmaaPrepass => {
            if should_skip_smaa(s) { DrawAction::Skip } else { DrawAction::Run }
        }
        ShaderRole::FinalBlit => DrawAction::RunThenNotify,
        ShaderRole::Fsr2 => {
            if replace_fsr2(context, s, Phase::Before) {
                DrawAction::Skip
            } else {
                world_ui::on_vanilla_fsr2(s.ps_srv.get(crate::profile::get().fsr2_color_slot).copied().unwrap_or(0));
                if !crate::config::get().general.enabled {
                    return DrawAction::Run;
                }
                // CPU only: no GPU work of ours may precede a game draw we let run.
                crate::diag::crumb(crate::diag::Pass::Fsr2VanillaBefore, viewport_size(s), 0);
                DrawAction::RunThenNotify
            }
        }
        ShaderRole::WorldUi => world_ui::classify(context, s),
    }
}

fn viewport_size(s: &ContextState) -> (u32, u32) {
    (s.viewport[2] as u32, s.viewport[3] as u32)
}

/// Runs after a draw that asked for RunThenNotify: the game's own FSR 2, or the final blit's pre-UI frame.
pub fn after_draw(context: *mut c_void, s: &ContextState) {
    let Some(role) = s.ps.as_ref().map(|ps| ps.role) else { return };
    if role == ShaderRole::Fsr2 {
        if let Some(context_ref) = unsafe { ID3D11DeviceContext::from_raw_borrowed(&context) } {
            crate::diag::crumb_gpu(context_ref, crate::diag::Pass::Fsr2VanillaAfter, viewport_size(s), 0);
        }
        replace_fsr2(context, s, Phase::After);
        return;
    }
    if role != ShaderRole::FinalBlit || s.rtv[0] == 0 {
        return;
    }
    let Some(context) = (unsafe { ID3D11DeviceContext::from_raw_borrowed(&context) }) else { return };
    world_ui::on_final_blit(context, s.rtv[0]);
    if !crate::config::get().general.enabled {
        return;
    }
    let Some(target) = (unsafe { describe::view_resource(s.rtv[0] as *mut c_void) }) else { return };
    let _own = OwnWork::begin();
    crate::fg::capture_hudless(context, &target, s.rtv[0]);
}

/// Records the SMAA target; skips it if last frame's chain fed a replaced FSR 2 pass.
fn should_skip_smaa(s: &ContextState) -> bool {
    if s.rtv[0] == 0 {
        return false;
    }
    let mut guard = UPSCALER.lock().unwrap_or_else(|e| e.into_inner());
    let Some(upscaler) = guard.as_mut() else { return false };
    let config = &upscaler.config;
    if !config.general.enabled || !config.upscaler.enabled || !config.upscaler.skip_smaa_prepass {
        return false;
    }
    let Some(resource) = (unsafe { describe::view_resource(s.rtv[0] as *mut c_void) }) else { return false };
    let target = resource.as_raw() as usize;
    upscaler.smaa_targets.insert(target, resource);
    upscaler.smaa_chain.push(target);
    upscaler.smaa_skip.contains(&target)
}

fn capture_camera(s: &ContextState) {
    let profile = crate::profile::get();
    let motion_buffer = s.ps_cb.get(profile.motion_constants_slot).copied().unwrap_or(0);
    let camera_buffer = s.ps_cb.get(profile.camera_constants_slot).copied().unwrap_or(0);
    let (Some(motion), Some(camera)) = (s.shadow(motion_buffer), s.shadow(camera_buffer)) else {
        learn_shadow_width(motion_buffer);
        learn_shadow_width(camera_buffer);
        return;
    };
    let (Some(view_proj), Some(prev_view_proj), Some(position), Some(projection)) = (
        read_f32s::<16>(motion, profile.motion_view_proj_offset),
        read_f32s::<16>(motion, profile.motion_previous_view_proj_offset),
        read_f32s::<3>(camera, profile.camera_position_offset),
        read_f32s::<4>(camera, profile.camera_projection_params_offset),
    ) else {
        return;
    };
    let mut guard = UPSCALER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(upscaler) = guard.as_mut() {
        upscaler.camera = Some(Camera { view_proj, prev_view_proj, position, near: projection[1], far: projection[2] });
    }
}

/// Swaps our own context state in; dropping it swaps the game's back, panics included.
struct StateSwap {
    context: ID3D11DeviceContext1,
    game: Option<ID3DDeviceContextState>,
}

impl StateSwap {
    unsafe fn begin(context: &ID3D11DeviceContext, own: &ID3DDeviceContextState) -> Option<StateSwap> {
        let context: ID3D11DeviceContext1 = context.cast().ok()?;
        let mut game = None;
        unsafe { context.SwapDeviceContextState(own, Some(&mut game)) };
        Some(StateSwap { context, game })
    }
}

impl Drop for StateSwap {
    fn drop(&mut self) {
        if let Some(game) = self.game.take() {
            unsafe { self.context.SwapDeviceContextState(&game, None) };
        }
    }
}

/// Whether an event query has passed, without flushing; false on a removed device too.
unsafe fn event_done(context: &ID3D11DeviceContext, query: &ID3D11Query) -> bool {
    let mut done = windows::core::BOOL(0);
    let size = size_of::<windows::core::BOOL>() as u32;
    let flags = D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32;
    let ok = unsafe { context.GetData(query, Some((&mut done as *mut windows::core::BOOL).cast()), size, flags) }.is_ok();
    ok && done.as_bool()
}

/// The swap chain's D3D11 device, if it is the game's.
unsafe fn game_device_of(swap_chain: *mut c_void) -> Option<ID3D11Device> {
    let swap_chain = unsafe { windows::Win32::Graphics::Dxgi::IDXGISwapChain::from_raw_borrowed(&swap_chain)? };
    let device: ID3D11Device = unsafe { swap_chain.GetDevice() }.ok()?;
    (device.as_raw() as usize == crate::d3d11::GAME_DEVICE.load(Ordering::Acquire)).then_some(device)
}

/// Brings NGX up at the first present so GiDlss_GetOptimalRenderSize works before any FSR 2 pass ran.
unsafe fn create_with_runtime(device: &ID3D11Device) -> Result<Upscaler, String> {
    unsafe {
        let _own = OwnWork::begin();
        let context = device.GetImmediateContext().map_err(|e| e.to_string())?;
        let mut upscaler = Upscaler::create(&context)?;
        let _state = StateSwap::begin(&context, &upscaler.own_state).ok_or("ID3D11DeviceContext1")?;
        upscaler.ensure_runtime(&crate::config::get());
        Ok(upscaler)
    }
}

pub fn on_present(swap_chain: *mut c_void) {
    world_ui::on_present();
    let mut guard = UPSCALER.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() && !SETUP_FAILED.load(Ordering::Relaxed) {
        if let Some(device) = unsafe { game_device_of(swap_chain) } {
            match unsafe { create_with_runtime(&device) } {
                Ok(upscaler) => *guard = Some(upscaler),
                Err(error) => {
                    crate::error!("upscaler setup: {error}");
                    let _ = SR_ERROR.set(error);
                    SETUP_FAILED.store(true, Ordering::Relaxed);
                }
            }
        }
    }
    let Some(upscaler) = guard.as_mut() else { return };
    upscaler.config = crate::config::get();
    crate::diag::refresh(&upscaler.config);
    if let Ok(context) = unsafe { upscaler.device.GetImmediateContext() } {
        crate::diag::poll_gpu(&context);
    }
    upscaler.fsr2_seen = false;
    if std::mem::take(&mut upscaler.shadows_stale) {
        crate::d3d11::state::clear_shadows();
    }
    // Turned on after launch: Settings holds FSR 2 back, and the managed scale needs NGX up.
    if !is_available() && !upscaler.runtime_failed && upscaler.config.general.enabled && upscaler.config.upscaler.enabled {
        let config = upscaler.config.clone();
        unsafe {
            let _own = OwnWork::begin();
            if let Ok(context) = upscaler.device.GetImmediateContext() {
                if let Some(_state) = StateSwap::begin(&context, &upscaler.own_state) {
                    upscaler.ensure_runtime(&config);
                }
            }
        }
    }
    upscaler.frame += 1;
    upscaler.camera = None;
    upscaler.replaced_last_frame = upscaler.replaced_this_frame;
    upscaler.replaced_this_frame = false;
    let mut kept = std::mem::take(&mut upscaler.smaa_kept);
    kept.extend(upscaler.smaa_chain.drain(..));
    upscaler.smaa_skip = std::mem::take(&mut upscaler.smaa_replaced);
    upscaler.smaa_skip.retain(|target| !kept.contains(target));
    let skip = &upscaler.smaa_skip;
    upscaler.smaa_targets.retain(|target, _| skip.contains(target));
    let frame = upscaler.frame;
    upscaler.failures.retain(|_, failure| frame < failure.retry_frame);
    // Master toggle off frees DLSS now, so turning it back on starts from fresh history.
    let enabled = upscaler.config.general.enabled;
    let expired: Vec<Instance> = upscaler
        .instances
        .extract_if(|_, instance| !enabled || frame - instance.last_frame >= EXPIRY_FRAMES)
        .map(|(_, instance)| instance)
        .collect();
    unsafe { upscaler.release(expired) };
    let active = ACTIVE_FRAMES.load(Ordering::Relaxed);
    if active > 0 && !upscaler.replaced_last_frame {
        ACTIVE_FRAMES.store(active - 1, Ordering::Relaxed);
    }
    if frame % 30 == 0 {
        upscaler.publish_status();
    }
    if frame % 60 == 0 {
        drop(guard);
        crate::config::reload_if_changed();
    }
}

/// Before: DLSS in place of the draw plus bookkeeping. After: everything else, on a kept draw.
fn replace_fsr2(context: *mut c_void, s: &ContextState, phase: Phase) -> bool {
    let profile = crate::profile::get();
    let constants = s.ps_cb.get(profile.fsr2_constants_slot).copied().unwrap_or(0);
    let Some(bytes) = s.shadow(constants) else {
        learn_shadow_width(constants);
        return false;
    };
    let (Some(render), Some(display), Some(jitter)) = (
        read_f32s::<2>(bytes, profile.fsr2_render_size_offset),
        read_f32s::<2>(bytes, profile.fsr2_display_size_offset),
        read_f32s::<2>(bytes, profile.fsr2_jitter_offset),
    ) else {
        return false;
    };
    let render = (render[0] as u32, render[1] as u32);
    let display = (display[0] as u32, display[1] as u32);
    if render.0 == 0 || render.1 == 0 || display.0 == 0 || display.1 == 0 {
        return false;
    }
    let srv = |slot: usize| s.ps_srv.get(slot).copied().unwrap_or(0);
    let (color, depth, motion) = (srv(profile.fsr2_color_slot), srv(profile.fsr2_depth_slot), srv(profile.fsr2_motion_slot));
    let previous_history = srv(profile.fsr2_previous_history_slot);
    let output_view = s.rtv.get(profile.fsr2_output_target).copied().unwrap_or(0);
    if color == 0 || depth == 0 || motion == 0 || output_view == 0 {
        return false;
    }
    let Some(output) = (unsafe { describe::view_resource(output_view as *mut c_void) }) else { return false };
    let previous = if previous_history == 0 { None } else { unsafe { describe::view_resource(previous_history as *mut c_void) } };
    let output_key = output.as_raw() as usize;
    let previous_key = previous.as_ref().map_or(output_key, |p| p.as_raw() as usize);
    let key = (output_key.min(previous_key), output_key.max(previous_key));

    let Some(context_ref) = (unsafe { ID3D11DeviceContext::from_raw_borrowed(&context) }) else { return false };
    let mut guard = UPSCALER.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        if SETUP_FAILED.load(Ordering::Relaxed) {
            return false;
        }
        match unsafe { Upscaler::create(context_ref) } {
            Ok(upscaler) => *guard = Some(upscaler),
            Err(error) => {
                crate::error!("upscaler setup: {error}");
                let _ = SR_ERROR.set(error);
                SETUP_FAILED.store(true, Ordering::Relaxed);
                return false;
            }
        }
    }
    let upscaler = guard.as_mut().unwrap();
    if phase == Phase::Before
        && !std::mem::replace(&mut upscaler.fsr2_seen, true)
        && upscaler.fsr2_render.replace(render).is_some_and(|old| old != render)
    {
        upscaler.shadows_stale = true;
    }
    if !upscaler.config.general.enabled {
        return false;
    }
    let same_device = unsafe { context_ref.GetDevice() }.is_ok_and(|d| d.as_raw() == upscaler.device.as_raw());
    let replaced = same_device && {
        let inputs = FsrInputs { color, depth, motion, render, display, jitter_uv: jitter, output: &output, previous: previous.as_ref(), key };
        unsafe { upscaler.process(context_ref, &inputs, phase) }
    };
    if phase == Phase::After {
        return false;
    }
    let chain = std::mem::take(&mut upscaler.smaa_chain);
    let color_resource = unsafe { describe::view_resource(color as *mut c_void) }.map_or(0, |r| r.as_raw() as usize);
    if replaced && chain.contains(&color_resource) {
        upscaler.smaa_replaced.extend(chain);
    } else {
        upscaler.smaa_kept.extend(chain);
    }
    if replaced {
        upscaler.replaced_this_frame = true;
        ACTIVE_FRAMES.store(ACTIVE_WINDOW, Ordering::Relaxed);
        crate::render_scale::observe(render, display);
        let phases = read_f32s::<1>(bytes, profile.fsr2_jitter_offset + 12).map_or(0, |p| p[0] as u32);
        world_ui::on_upscale(context_ref, color, output_view, render, display, jitter, phases);
    }
    replaced
}

struct FsrInputs<'a> {
    color: usize,
    depth: usize,
    motion: usize,
    render: (u32, u32),
    display: (u32, u32),
    jitter_uv: [f32; 2],
    output: &'a ID3D11Resource,
    previous: Option<&'a ID3D11Resource>,
    key: (usize, usize),
}

unsafe fn create_texture(device: &ID3D11Device, width: u32, height: u32, format: DXGI_FORMAT) -> windows::core::Result<Textures> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_UNORDERED_ACCESS.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    unsafe {
        let mut texture = None;
        device.CreateTexture2D(&desc, None, Some(&mut texture))?;
        let texture = texture.ok_or_else(windows::core::Error::empty)?;
        let mut uav = None;
        device.CreateUnorderedAccessView(&texture, None, Some(&mut uav))?;
        Ok(Textures { texture, uav: uav.ok_or_else(windows::core::Error::empty)? })
    }
}

/// Why `resource` can't take a CopyResource of our display-size RGBA8 output, if it can't.
unsafe fn output_problem(resource: &ID3D11Resource, display: (u32, u32)) -> Option<String> {
    let Some(info) = (unsafe { describe::texture_info(resource) }) else { return Some("output is not a 2D texture".into()) };
    let rgba8 = matches!(info.format, DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB);
    if !rgba8 || (info.width, info.height) != display || info.mips != 1 || info.array != 1 || info.samples != 1 {
        return Some(format!("output {info} is not a {}x{} RGBA8 texture", display.0, display.1));
    }
    None
}

impl Upscaler {
    unsafe fn create(context: &ID3D11DeviceContext) -> Result<Upscaler, String> {
        unsafe {
            let _own = OwnWork::begin();
            let device = context.GetDevice().map_err(|e| e.to_string())?;
            let device1: ID3D11Device1 = device.cast().map_err(|e| format!("ID3D11Device1: {e}"))?;
            let single_threaded = device.GetCreationFlags() & D3D11_CREATE_DEVICE_SINGLETHREADED.0 as u32 != 0;
            let flags = if single_threaded { D3D11_1_CREATE_DEVICE_CONTEXT_STATE_SINGLETHREADED.0 as u32 } else { 0 };
            let levels: [D3D_FEATURE_LEVEL; 2] = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let mut own_state = None;
            device1
                .CreateDeviceContextState(flags, &levels, D3D11_SDK_VERSION, &ID3D11Device::IID, None, Some(&mut own_state))
                .map_err(|e| format!("CreateDeviceContextState: {e}"))?;
            let mut prepare = None;
            device.CreateComputeShader(PREPARE_SHADER, None, Some(&mut prepare)).map_err(|e| format!("prepare shader: {e}"))?;
            let params_desc = D3D11_BUFFER_DESC {
                ByteWidth: 32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut params = None;
            device.CreateBuffer(&params_desc, None, Some(&mut params)).map_err(|e| format!("params buffer: {e}"))?;
            crate::info!("upscaler ready on device {:p} (single-threaded: {single_threaded})", device.as_raw());
            Ok(Upscaler {
                device,
                own_state: own_state.ok_or("no context state")?,
                prepare: prepare.ok_or("no prepare shader")?,
                params: params.ok_or("no params buffer")?,
                config: crate::config::get(),
                runtime_failed: false,
                device_lost: false,
                instances: HashMap::new(),
                retiring: Vec::new(),
                failures: HashMap::new(),
                fits: HashMap::new(),
                reported: HashSet::new(),
                frame: 0,
                camera: None,
                replaced_this_frame: false,
                replaced_last_frame: false,
                smaa_chain: Vec::new(),
                smaa_replaced: HashSet::new(),
                smaa_kept: HashSet::new(),
                smaa_skip: HashSet::new(),
                smaa_targets: HashMap::new(),
                fsr2_render: None,
                fsr2_seen: false,
                shadows_stale: false,
            })
        }
    }

    /// Runs inside our own context state: NGX init touches the immediate context.
    unsafe fn ensure_runtime(&mut self, config: &crate::config::Config) {
        if !config.general.enabled || !config.upscaler.enabled || is_available() || self.runtime_failed {
            return;
        }
        match unsafe { ngx::Runtime::initialise(self.device.as_raw()) } {
            Ok(runtime) => {
                *RUNTIME.lock().unwrap_or_else(|e| e.into_inner()) = Some(runtime);
                SR_AVAILABLE.store(true, Ordering::Release);
            }
            Err(error) => {
                let error = crate::platform::explain_sr(error, &self.device);
                crate::error!("DLSS disabled: {error}");
                let _ = SR_ERROR.set(error);
                self.runtime_failed = true;
            }
        }
    }

    /// Retires `instances` and frees those whose work is done, in our own state like creation.
    unsafe fn release(&mut self, instances: Vec<Instance>) {
        let _own = OwnWork::begin();
        let Ok(context) = (unsafe { self.device.GetImmediateContext() }) else { return };
        for instance in instances {
            unsafe { self.retire(&context, instance, "unused or DLSS master off") };
        }
        let frame = self.frame;
        let (ready, waiting): (Vec<Retiring>, Vec<Retiring>) = std::mem::take(&mut self.retiring)
            .into_iter()
            .partition(|r| frame >= r.frame + RETIRE_FRAMES && r.query.as_ref().is_none_or(|q| unsafe { event_done(&context, q) }));
        self.retiring = waiting;
        if ready.is_empty() {
            return;
        }
        let _state = unsafe { StateSwap::begin(&context, &self.own_state) };
        for retired in ready {
            let (rw, rh) = retired.instance.settings.render;
            let (dw, dh) = retired.instance.settings.display;
            crate::diag::crumb_gpu(&context, crate::diag::Pass::DlssReleaseBefore, (rw, rh), 0);
            drop(retired.instance);
            crate::diag::crumb_gpu(&context, crate::diag::Pass::DlssReleaseAfter, (rw, rh), 0);
            crate::info!("DLSS feature {rw}x{rh} -> {dw}x{dh} released {} frames after retiring", frame - retired.frame);
        }
    }

    /// Defers the free: NGX releases feature memory that queued kernels may still read.
    unsafe fn retire(&mut self, context: &ID3D11DeviceContext, instance: Instance, reason: &str) {
        if instance.feature.is_none() {
            return;
        }
        let (rw, rh) = instance.settings.render;
        let (dw, dh) = instance.settings.display;
        crate::info!("DLSS feature {rw}x{rh} -> {dw}x{dh} retiring ({reason})");
        crate::diag::crumb(crate::diag::Pass::DlssRetire, (rw, rh), 0);
        let desc = D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 };
        let mut query = None;
        unsafe {
            if self.device.CreateQuery(&desc, Some(&mut query)).is_ok() {
                if let Some(query) = query.as_ref() {
                    context.End(query);
                }
            }
        }
        self.retiring.push(Retiring { instance, query, frame: self.frame });
    }

    fn publish_status(&self) {
        let on = self.config.upscaler.enabled;
        let mut live: Vec<&Instance> = self.instances.values().filter(|i| on && i.feature.is_some()).collect();
        live.sort_by_key(|i| std::cmp::Reverse(i.last_frame));
        let entries: Vec<SrEntry> = live
            .iter()
            .map(|i| SrEntry {
                render: i.settings.render,
                display: i.settings.display,
                quality: ngx::quality_index(i.settings.quality),
                preset: i.settings.preset.clone(),
            })
            .collect();
        let overrides = QUALITY_OVERRIDES.lock().unwrap_or_else(|e| e.into_inner());
        let overridden = entries.first().is_some_and(|e| overrides.iter().any(|(size, _)| *size == e.display));
        drop(overrides);
        let status = Arc::new(SrStatus { entries, overridden });
        if is_active() && !status.entries.is_empty() {
            *LAST_ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(status.clone());
        }
        *SR_STATUS.lock().unwrap_or_else(|e| e.into_inner()) = Some(status);
    }

    fn report(&mut self, message: String) {
        if self.reported.insert(message.clone()) {
            crate::warn!("{message}");
        }
    }

    fn quality_for(&mut self, render: (u32, u32), display: (u32, u32)) -> NVSDK_NGX_PerfQuality_Value {
        let from_ratio = ngx::quality_for_ratio(render.1 as f32 / display.1 as f32);
        let overridden = QUALITY_OVERRIDES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(size, _)| *size == display)
            .and_then(|(_, q)| ngx::quality_from_index(*q));
        let forced = match overridden {
            Some(quality) => quality,
            None if from_ratio == NVSDK_NGX_PerfQuality_Value::DLAA => return from_ratio,
            // A legacy "auto" runs as Quality, the managed scale's mode, else follows the game's scale.
            None => match ngx::quality_from_name(&crate::config::get().upscaler.mode) {
                Some(quality) => quality,
                None if crate::render_scale::types().is_none() => return from_ratio,
                None => NVSDK_NGX_PerfQuality_Value::MaxQuality,
            },
        };
        if forced == from_ratio || self.mode_fits(forced, from_ratio, render, display) { forced } else { from_ratio }
    }

    /// Whether a forced mode fits: NGX's render range, else one step from the ratio's mode.
    fn mode_fits(
        &mut self,
        forced: NVSDK_NGX_PerfQuality_Value,
        from_ratio: NVSDK_NGX_PerfQuality_Value,
        render: (u32, u32),
        display: (u32, u32),
    ) -> bool {
        let key = (render, display, forced.0);
        if let Some(fits) = self.fits.get(&key) {
            return *fits;
        }
        let range = RUNTIME.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|r| unsafe { r.render_size_range(display.0, display.1, forced) });
        let fits = match range {
            // Old DLLs report min == max == optimal; the game rounds a pixel off.
            Some((min, max)) => {
                (min.0.saturating_sub(1)..=max.0 + 1).contains(&render.0) && (min.1.saturating_sub(1)..=max.1 + 1).contains(&render.1)
            }
            None => ngx::quality_index(forced).abs_diff(ngx::quality_index(from_ratio)) <= 1,
        };
        if range.is_some() {
            self.fits.insert(key, fits);
        }
        if !fits {
            self.report(format!(
                "DLSS mode {forced:?} does not fit {}x{} -> {}x{}; using {from_ratio:?}",
                render.0, render.1, display.0, display.1
            ));
        }
        fits
    }

    /// Whether the colour view decodes sRGB on load; None for formats prepare can't copy.
    unsafe fn color_srgb(&mut self, inputs: &FsrInputs) -> Option<bool> {
        let format = unsafe { describe::srv_info(inputs.color as *mut c_void) }.map(|info| info.view_format);
        match format {
            Some(DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM) => Some(false),
            Some(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB) => Some(true),
            _ => {
                let format = format.map_or(-1, |f| f.0);
                self.report(format!("FSR 2 instance {:x?}: colour view fmt{format} is not 8-bit RGBA; leaving FSR 2 in place", inputs.key));
                None
            }
        }
    }

    unsafe fn ensure_instance(&mut self, context: &ID3D11DeviceContext, inputs: &FsrInputs, settings: &Settings) -> bool {
        if self.instances.get(&inputs.key).is_some_and(|i| i.settings == *settings) {
            return true;
        }
        let kept_on = Settings { dlss_enabled: true, ..settings.clone() };
        let keep = self.config.diagnostics.keep_dlss_feature_when_off && !settings.dlss_enabled;
        if keep && self.instances.get(&inputs.key).is_some_and(|i| i.feature.is_some() && i.settings == kept_on) {
            return true;
        }
        if let Some(stale) = self.instances.remove(&inputs.key) {
            let reason = match (&stale.settings, settings) {
                (old, new) if old.dlss_enabled != new.dlss_enabled => "Upscaler turned off",
                (old, new) if (old.render, old.display) != (new.render, new.display) => "size changed",
                _ => "quality, preset or exposure changed",
            };
            unsafe { self.retire(context, stale, reason) };
        }
        for target in [Some(inputs.output), inputs.previous].into_iter().flatten() {
            if let Some(problem) = unsafe { output_problem(target, settings.display) } {
                self.report(format!("FSR 2 instance {:x?}: {problem}; leaving FSR 2 in place", inputs.key));
                return false;
            }
        }
        match unsafe { self.create_instance(context, inputs, settings) } {
            Ok(instance) => {
                self.instances.insert(inputs.key, instance);
                true
            }
            Err(error) => {
                match unsafe { self.device.GetDeviceRemovedReason() } {
                    Err(reason) => {
                        crate::error!("{error}; device removed ({reason}), DLSS off until restart");
                        self.device_lost = true;
                    }
                    Ok(()) => crate::error!("{error}; leaving FSR 2 in place"),
                }
                false
            }
        }
    }

    unsafe fn create_instance(&self, context: &ID3D11DeviceContext, inputs: &FsrInputs, settings: &Settings) -> Result<Instance, String> {
        let (rw, rh) = settings.render;
        let (dw, dh) = settings.display;
        unsafe {
            let make = |w, h, f| create_texture(&self.device, w, h, f).map_err(|e| format!("texture {w}x{h}: {e}"));
            let mut instance = Instance {
                settings: settings.clone(),
                feature: None,
                color: make(rw, rh, DXGI_FORMAT_R8G8B8A8_UNORM)?,
                depth: make(rw, rh, DXGI_FORMAT_R32_FLOAT)?,
                motion: make(rw, rh, DXGI_FORMAT_R16G16_FLOAT)?,
                output: make(dw, dh, DXGI_FORMAT_R8G8B8A8_UNORM)?,
                _targets: [Some(inputs.output), inputs.previous].into_iter().flatten().cloned().collect(),
                last_frame: self.frame,
                last_evaluate: None,
                evaluations: 0,
                generation: RESET_GENERATION.load(Ordering::Relaxed),
                camera_position: None,
            };
            if settings.dlss_enabled && is_available() {
                let hint = ngx::preset_from_name(&settings.preset);
                let mut flags = NVSDK_NGX_DLSS_Feature_Flags::MVLowRes | NVSDK_NGX_DLSS_Feature_Flags::DepthInverted;
                if settings.auto_exposure {
                    flags |= NVSDK_NGX_DLSS_Feature_Flags::AutoExposure;
                }
                let create = DlssCreateParams {
                    width: rw,
                    height: rh,
                    target_width: dw,
                    target_height: dh,
                    perf_quality: settings.quality,
                    feature_create_flags: flags,
                    enable_output_subrects: false,
                    preset_dlaa: hint,
                    preset_quality: hint,
                    preset_balanced: hint,
                    preset_performance: hint,
                    preset_ultra_performance: hint,
                    preset_ultra_quality: hint,
                };
                let started = Instant::now();
                instance.feature = Some(ngx::Feature::create(context.as_raw(), &create)?);
                crate::info!(
                    "DLSS feature {rw}x{rh} -> {dw}x{dh} quality {:?} preset {} created in {} ms",
                    settings.quality,
                    settings.preset,
                    started.elapsed().as_millis()
                );
            }
            Ok(instance)
        }
    }

    fn failed(&self, key: (usize, usize), settings: &Settings) -> bool {
        self.failures.get(&(key, settings.dlss_enabled)).is_some_and(|f| f.settings == *settings)
    }

    /// Decides on the CPU whether this phase has work, so none of ours precedes a kept draw.
    unsafe fn process(&mut self, context: &ID3D11DeviceContext, inputs: &FsrInputs, phase: Phase) -> bool {
        if self.device_lost {
            return false;
        }
        let config = self.config.clone();
        let Some(color_srgb) = (unsafe { self.color_srgb(inputs) }) else { return false };
        let dlss = Settings {
            render: inputs.render,
            display: inputs.display,
            quality: self.quality_for(inputs.render, inputs.display),
            preset: config.upscaler.preset.clone(),
            dlss_enabled: config.upscaler.enabled,
            auto_exposure: config.upscaler.auto_exposure,
        };
        // NGX comes up at present: init here would touch the context ahead of a kept draw.
        let wants_dlss = dlss.dlss_enabled && is_available() && !self.failed(inputs.key, &dlss);
        let ready = wants_dlss && self.instances.get(&inputs.key).is_some_and(|i| i.settings == dlss && i.feature.is_some());
        // fg_with_vanilla_fsr2=false: no prepare or FG inputs on frames the game's FSR 2 draws.
        let Some(work) = plan(phase, wants_dlss, ready, config.diagnostics.fg_with_vanilla_fsr2) else { return false };
        let settings = if work == Work::Vanilla { Settings { dlss_enabled: false, ..dlss } } else { dlss };
        if self.failed(inputs.key, &settings) {
            return false;
        }
        let _own = OwnWork::begin();
        let Some(_state) = (unsafe { StateSwap::begin(context, &self.own_state) }) else { return false };
        unsafe { self.process_in_own_state(context, inputs, &config, settings, color_srgb, work) }
    }

    unsafe fn process_in_own_state(
        &mut self,
        context: &ID3D11DeviceContext,
        inputs: &FsrInputs,
        config: &crate::config::Config,
        settings: Settings,
        color_srgb: bool,
        work: Work,
    ) -> bool {
        if !unsafe { self.ensure_instance(context, inputs, &settings) } {
            self.failures.insert((inputs.key, settings.dlss_enabled), Failure { settings, retry_frame: self.frame + RETRY_FRAMES });
            return false;
        }
        if work == Work::CreateFeature && !config.diagnostics.fg_with_vanilla_fsr2 {
            return false;
        }
        let evaluate = work == Work::Evaluate;
        let generation = RESET_GENERATION.load(Ordering::Relaxed);
        let frame = self.frame;
        let camera = self.camera;
        let Some(instance) = self.instances.get_mut(&inputs.key) else { return false };
        let (rw, rh) = inputs.render;
        let fresh = instance.last_evaluate.is_none();
        let cut = camera.is_some_and(|c| {
            instance.camera_position.is_none_or(|p| {
                (0..3).map(|i| (c.position[i] - p[i]).powi(2)).sum::<f32>().sqrt() > config.upscaler.cut_distance
            })
        });
        let reset = instance.generation != generation || cut;
        instance.last_frame = frame;
        unsafe {
            if !run_prepare(context, &self.prepare, &self.params, instance, inputs, color_srgb) {
                return false;
            }
        }
        crate::diag::crumb_gpu(context, crate::diag::Pass::Prepare, inputs.render, instance.feature.is_some() as u32);
        instance.generation = generation;
        if let Some(c) = camera {
            instance.camera_position = Some(c.position);
        }
        let jitter_px = [inputs.jitter_uv[0] * rw as f32, inputs.jitter_uv[1] * rh as f32];
        let center = if config.upscaler.center_jitter { 0.5 } else { 0.0 };
        let dlss_jitter = [(jitter_px[0] - center) * config.upscaler.jitter_sign[0], (jitter_px[1] - center) * config.upscaler.jitter_sign[1]];

        let mut replaced = false;
        let mut failed = false;
        if !evaluate {
            // A kept feature's history is stale once DLSS comes back.
            instance.last_evaluate = None;
        }
        if let Some(feature) = instance.feature.as_ref().filter(|_| evaluate) {
            let now = Instant::now();
            let delta = instance.last_evaluate.map_or(16.6, |t| now.duration_since(t).as_secs_f32() * 1000.0);
            instance.last_evaluate = Some(now);
            let eval = DlssEvalParams {
                color: instance.color.texture.as_raw(),
                output: instance.output.texture.as_raw(),
                depth: instance.depth.texture.as_raw(),
                motion_vectors: instance.motion.texture.as_raw(),
                jitter_offset_x: dlss_jitter[0],
                jitter_offset_y: dlss_jitter[1],
                render_subrect_dimensions: NVSDK_NGX_Dimensions { Width: rw, Height: rh },
                reset: (reset || fresh) as i32,
                mv_scale_x: 1.0,
                mv_scale_y: 1.0,
                pre_exposure: 1.0,
                exposure_scale: 1.0,
                frame_time_delta_in_msec: delta,
                ..Default::default()
            };
            let result = unsafe { feature.evaluate(context.as_raw(), &eval) };
            if result.is_ok() {
                unsafe { context.CopyResource(inputs.output, &instance.output.texture) };
                crate::diag::crumb_gpu(context, crate::diag::Pass::DlssEval, inputs.display, 0);
                replaced = true;
                instance.evaluations += 1;
                if instance.evaluations == 1 || instance.evaluations % 3600 == 0 {
                    crate::info!(
                        "DLSS evaluate #{} {rw}x{rh} -> {}x{} jitter ({:.3}, {:.3}) reset {}",
                        instance.evaluations,
                        inputs.display.0,
                        inputs.display.1,
                        dlss_jitter[0],
                        dlss_jitter[1],
                        reset
                    );
                }
            } else {
                crate::error!("DLSS evaluate: {result}; skipping this frame, FSR 2 from the next");
                failed = true;
            }
        }
        let frame_camera = camera.map(|c| crate::fg::CameraConstants {
            view_proj: c.view_proj,
            prev_view_proj: c.prev_view_proj,
            camera_pos: c.position,
            near: c.near,
            far: c.far,
        });
        crate::fg::submit_frame_inputs(&crate::fg::FrameInputs {
            context,
            depth: &instance.depth.texture,
            motion_vectors: &instance.motion.texture,
            render_width: rw,
            render_height: rh,
            jitter_pixels: dlss_jitter,
            camera: frame_camera,
            reset,
        });
        if failed {
            if let Some(instance) = self.instances.remove(&inputs.key) {
                let failure = Failure { settings: instance.settings.clone(), retry_frame: frame + RETRY_FRAMES };
                self.failures.insert((inputs.key, true), failure);
                unsafe { self.retire(context, instance, "evaluate failed") };
            }
        }
        // A failed evaluate still skips the draw: one stale frame beats our work ahead of it.
        replaced || failed
    }
}

unsafe fn run_prepare(
    context: &ID3D11DeviceContext,
    shader: &ID3D11ComputeShader,
    params: &ID3D11Buffer,
    instance: &Instance,
    inputs: &FsrInputs,
    color_srgb: bool,
) -> bool {
    let (rw, rh) = inputs.render;
    unsafe {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if context.Map(params, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_err() {
            return false;
        }
        let values: [u32; 8] = [rw, rh, (-(rw as f32)).to_bits(), (-(rh as f32)).to_bits(), color_srgb as u32, 0, 0, 0];
        std::ptr::copy_nonoverlapping(values.as_ptr(), mapped.pData as *mut u32, values.len());
        context.Unmap(params, 0);

        let views = [inputs.color, inputs.depth, inputs.motion].map(|p| ID3D11ShaderResourceView::from_raw_borrowed(&(p as *mut c_void)).cloned());
        let uavs = [Some(instance.color.uav.clone()), Some(instance.depth.uav.clone()), Some(instance.motion.uav.clone())];
        context.CSSetShader(shader, None);
        context.CSSetShaderResources(0, Some(&views));
        context.CSSetUnorderedAccessViews(0, 3, Some(uavs.as_ptr()), None);
        context.CSSetConstantBuffers(0, Some(&[Some(params.clone())]));
        context.Dispatch(rw.div_ceil(8), rh.div_ceil(8), 1);
        context.CSSetShaderResources(0, Some(&[None, None, None]));
        let empty: [Option<ID3D11UnorderedAccessView>; 3] = [None, None, None];
        context.CSSetUnorderedAccessViews(0, 3, Some(empty.as_ptr()), None);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dlss_evaluates_before_the_draw_only_with_a_ready_feature() {
        assert_eq!(plan(Phase::Before, true, true, true), Some(Work::Evaluate));
        assert_eq!(plan(Phase::Before, true, true, false), Some(Work::Evaluate));
        assert_eq!(plan(Phase::After, true, true, true), None);
    }

    #[test]
    fn feature_creation_waits_for_the_kept_draw() {
        assert_eq!(plan(Phase::Before, true, false, true), None);
        assert_eq!(plan(Phase::After, true, false, true), Some(Work::CreateFeature));
        assert_eq!(plan(Phase::After, true, false, false), Some(Work::CreateFeature));
    }

    #[test]
    fn vanilla_work_never_precedes_a_kept_draw() {
        assert_eq!(plan(Phase::Before, false, false, true), None);
        assert_eq!(plan(Phase::Before, false, false, false), None);
        assert_eq!(plan(Phase::After, false, false, true), Some(Work::Vanilla));
        assert_eq!(plan(Phase::After, false, false, false), None);
    }
}
