mod bridge;
mod camera;
mod dynamic;
mod gpu_timer;
mod mfg;
mod ui;
mod window;

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use windows::Win32::Foundation::{HWND, S_OK};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Resource, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::Win32::Graphics::Dxgi::{DXGI_PRESENT_TEST, IDXGIOutput, IDXGISwapChain};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
use windows::core::{HRESULT, IUnknown, Interface};

use crate::d3d11::state::OwnWork;
use bridge::Bridge;
pub use dynamic::{DynamicStatus, Reason, rate_text};

const CAP_FG_AVAILABLE: u32 = 0x2;
const CAP_FG_ACTIVE: u32 = 0x4;
const CAP_FG_PRESENTING: u32 = 0x10;

/// Unity's non-jittered world->clip matrices as stored in the cbuffer (`[col*4 + row]`, reversed-Z D3D clip).
pub struct CameraConstants {
    pub view_proj: [f32; 16],
    pub prev_view_proj: [f32; 16],
    pub camera_pos: [f32; 3],
    pub near: f32,
    pub far: f32,
}

/// One frame's DLSS-G inputs: R32_FLOAT reversed-Z depth and R16G16_FLOAT pixel motion (prev - cur), render size.
pub struct FrameInputs<'a> {
    pub context: &'a ID3D11DeviceContext,
    pub depth: &'a ID3D11Texture2D,
    pub motion_vectors: &'a ID3D11Texture2D,
    pub render_width: u32,
    pub render_height: u32,
    pub jitter_pixels: [f32; 2],
    pub camera: Option<CameraConstants>,
    pub reset: bool,
}

/// The game chain we gave back to D3D11 after a fatal error, with its now visible hidden window.
struct FallbackTarget {
    swap_chain: usize,
    child: usize,
    parent: usize,
}

static BRIDGE: Mutex<Option<Bridge>> = Mutex::new(None);
static GAME_SWAP_CHAIN: AtomicUsize = AtomicUsize::new(0);
static BRIDGE_ALIVE: AtomicBool = AtomicBool::new(false);
static REDIRECTED_CHAIN: AtomicUsize = AtomicUsize::new(0);
static REDIRECTED_PARENT: AtomicUsize = AtomicUsize::new(0);
static FAILED: AtomicBool = AtomicBool::new(false);
static CLIENT_OVERRIDE: AtomicBool = AtomicBool::new(false);
static GENERATING: AtomicBool = AtomicBool::new(false);
static PRESENTED_PER_RENDERED: AtomicU32 = AtomicU32::new(0);
static FOCUS_PAUSED: AtomicBool = AtomicBool::new(false);
static FRAMES_TO_GENERATE_MAX: AtomicU32 = AtomicU32::new(0);
static DYNAMIC_ACTIVE: AtomicBool = AtomicBool::new(false);
static DYNAMIC_AVAILABLE: AtomicBool = AtomicBool::new(false);
static REFLEX_LIMIT: AtomicU32 = AtomicU32::new(0);
static DYNAMIC_STATUS: Mutex<Option<DynamicStatus>> = Mutex::new(None);
/// f32 bits, 0 while unknown.
static REFLEX_LATENCY: AtomicU32 = AtomicU32::new(0);
static LATENCY_WANTED: AtomicBool = AtomicBool::new(false);
static FALLBACK: OnceLock<FallbackTarget> = OnceLock::new();
static ENGAGE_HOLD: AtomicBool = AtomicBool::new(false);

/// The render scale changed hands; the bridge holds DLSS-G off for its engage delay.
pub fn hold_engage() {
    ENGAGE_HOLD.store(true, Ordering::Release);
}

fn take_engage_hold() -> bool {
    ENGAGE_HOLD.swap(false, Ordering::AcqRel)
}

thread_local! {
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread as inside our own DXGI work, so swap chains Streamline creates are left alone.
struct Busy(bool);

impl Busy {
    fn begin() -> Self {
        Busy(BUSY.with(|busy| busy.replace(true)))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.with(|busy| busy.set(self.0));
    }
}

fn shielded<T>(fallback: T, body: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)).unwrap_or_else(|_| {
        crate::error!("fg: panic");
        fallback
    })
}

fn lock_bridge() -> MutexGuard<'static, Option<Bridge>> {
    BRIDGE.lock().unwrap_or_else(|e| e.into_inner())
}

/// `reason` plus its likely Wine cause.
fn explain(reason: &str) -> String {
    match crate::platform::fg_wine_hint(reason) {
        Some(hint) => format!("{reason} ({hint})"),
        None => reason.to_string(),
    }
}

/// The game window for a chain we moved to the hidden window; overlays hook whatever GetDesc reports.
pub fn real_window_of(swap_chain: *mut c_void) -> Option<HWND> {
    if swap_chain.is_null() || REDIRECTED_CHAIN.load(Ordering::Acquire) != swap_chain as usize {
        return None;
    }
    Some(HWND(REDIRECTED_PARENT.load(Ordering::Acquire) as *mut _))
}

pub use window::is_main_game_window;

fn is_game_swap_chain(swap_chain: *mut c_void) -> bool {
    !swap_chain.is_null() && GAME_SWAP_CHAIN.load(Ordering::Acquire) == swap_chain as usize
}

fn backbuffer_of(swap_chain: *mut c_void) -> Option<ID3D11Resource> {
    let chain = unsafe { IDXGISwapChain::from_raw_borrowed(&swap_chain) }?;
    unsafe { chain.GetBuffer::<ID3D11Resource>(0) }.ok()
}

fn substitute_client_size(window: HWND, width: u32, height: u32) -> (u32, u32) {
    let real = window::client_size(window);
    (if width == 0 { real.0 } else { width }, if height == 0 { real.1 } else { height })
}

/// Inputs feed only DLSS-G, so under a client override or with it switched off they are pure texture churn.
fn inputs_wanted() -> bool {
    let root = crate::config::get();
    let config = &root.frame_generation;
    GAME_SWAP_CHAIN.load(Ordering::Acquire) != 0
        && !CLIENT_OVERRIDE.load(Ordering::Acquire)
        && root.general.enabled
        && config.enabled
        && config.multiplier >= 2
}

/// Copies the render-size inputs into the shared textures; call once per frame after the upscaler.
pub fn submit_frame_inputs(inputs: &FrameInputs) {
    if GAME_SWAP_CHAIN.load(Ordering::Acquire) == 0 {
        return;
    }
    // Reflex still needs its render-submit marker when the inputs themselves are skipped.
    let wanted = inputs_wanted();
    shielded((), || {
        let _busy = Busy::begin();
        let mut slot = lock_bridge();
        if let Some(bridge) = slot.as_mut() {
            bridge.submit(inputs, wanted);
        }
        fall_back_on_failure(&mut slot);
    });
}

/// Copies the pre-UI frame when `backbuffer` is the game's swap chain buffer; other targets are ignored.
pub fn capture_hudless(context: &ID3D11DeviceContext, backbuffer: &ID3D11Resource, view: usize) {
    if !inputs_wanted() {
        return;
    }
    shielded((), || {
        let _busy = Busy::begin();
        if let Some(bridge) = lock_bridge().as_mut() {
            bridge.capture_hudless(context, backbuffer, view);
        }
    });
}

/// True for a draw into the game's backbuffer between the final blit and Present.
pub fn mirrors_ui(views: &[usize]) -> bool {
    ui::wants(views)
}

/// Binds the UI target for a replay of the current draw; None skips the replay.
pub fn redirect_ui(context: *mut c_void, depth: usize) -> Option<ui::Redirect> {
    shielded(None, || ui::redirect(context, depth))
}

/// The UI target for gi-dlss's own overlay, Some only while this frame's HUD is being mirrored.
pub fn ui_overlay_target() -> Option<ID3D11RenderTargetView> {
    shielded(None, ui::overlay_target)
}

/// Has the next D3D12 present read Reflex latency; the debug overlay asks a few times a second.
pub fn request_reflex_latency() {
    LATENCY_WANTED.store(true, Ordering::Release);
}

/// Mean Reflex sim start -> GPU render end in ms from the last request; 0 while unknown.
pub fn reflex_latency_ms() -> f32 {
    f32::from_bits(REFLEX_LATENCY.load(Ordering::Acquire))
}

/// While a client override runs, frame generation stays off but frames keep presenting through D3D12.
pub fn set_client_override(active: bool) {
    CLIENT_OVERRIDE.store(active, Ordering::Release);
}

/// GIDLSS_CAP_* bits; 0x4 only while DLSS-G actually presented generated frames in the last second.
pub fn capabilities() -> u32 {
    let mut bits = 0;
    if GAME_SWAP_CHAIN.load(Ordering::Acquire) != 0 {
        bits |= CAP_FG_AVAILABLE | CAP_FG_PRESENTING;
    }
    if GENERATING.load(Ordering::Acquire) {
        bits |= CAP_FG_ACTIVE;
    }
    bits
}

/// Frames shown per rendered frame (2 = FG x2), 1 when not generating, 0 when not presenting via D3D12.
pub fn presented_per_rendered() -> u32 {
    PRESENTED_PER_RENDERED.load(Ordering::Acquire)
}

/// Frame generation is requested but the game window is not in the foreground, so DLSS-G skips it.
pub fn focus_paused() -> bool {
    FOCUS_PAUSED.load(Ordering::Acquire)
}

fn publish_presentation(bridge: Option<&Bridge>) {
    GENERATING.store(bridge.is_some_and(Bridge::is_presenting_generated), Ordering::Release);
    PRESENTED_PER_RENDERED.store(bridge.map_or(0, Bridge::presented_per_rendered), Ordering::Release);
    FOCUS_PAUSED.store(bridge.is_some_and(Bridge::is_focus_paused), Ordering::Release);
    DYNAMIC_ACTIVE.store(bridge.is_some_and(Bridge::paces_dynamically), Ordering::Release);
    if let Some(max) = bridge.and_then(Bridge::frames_to_generate_max) {
        FRAMES_TO_GENERATE_MAX.store(max, Ordering::Release);
    }
    DYNAMIC_AVAILABLE.store(bridge.is_some_and(Bridge::dynamic_offered), Ordering::Release);
    REFLEX_LIMIT.store(bridge.map_or(0, Bridge::reflex_limit), Ordering::Release);
    *DYNAMIC_STATUS.lock().unwrap_or_else(|e| e.into_inner()) = bridge.and_then(Bridge::dynamic_status);
}

/// Dynamic frame generation paces the bridge, gi-dlss's or NVIDIA's eDynamic.
pub fn dynamic_active() -> bool {
    DYNAMIC_ACTIVE.load(Ordering::Acquire)
}

/// The Reflex frameLimitUs the bridge last applied, 0 = none.
pub fn reflex_limit() -> u32 {
    REFLEX_LIMIT.load(Ordering::Acquire)
}

/// Where the game's swap chain is created instead of its own window.
pub struct Redirect {
    pub window: HWND,
    pub parent: HWND,
    pub width: u32,
    pub height: u32,
    pub format: DXGI_FORMAT,
}

/// Called before the game creates a swap chain; Some means create it on `Redirect::window` instead.
pub unsafe fn redirect_window(device: *mut c_void, window: HWND, width: u32, height: u32, format: DXGI_FORMAT, samples: u32) -> Option<Redirect> {
    if BUSY.with(|busy| busy.get()) || FAILED.load(Ordering::Acquire) || !crate::config::get().frame_generation.enabled {
        return None;
    }
    if samples != 1 || bridge::presentable_format(format).is_none() || !window::is_main_game_window(window) {
        return None;
    }
    let game_device = unsafe { IUnknown::from_raw_borrowed(&device) }?.cast::<ID3D11Device>().ok()?;
    let (width, height) = substitute_client_size(window, width, height);
    let _busy = Busy::begin();
    let _own = OwnWork::begin();
    let mut slot = lock_bridge();
    match slot.as_ref() {
        Some(bridge) => {
            let adopted = GAME_SWAP_CHAIN.load(Ordering::Acquire) != 0;
            if bridge.real_window != window
                || bridge.game_device != game_device.as_raw() as usize
                || (adopted && (width, height) != window::client_size(window))
            {
                return None;
            }
        }
        None => {
            BRIDGE_ALIVE.store(true, Ordering::Release);
            match Bridge::create(&game_device, window) {
                Ok(bridge) => *slot = Some(bridge),
                Err(error) => {
                    BRIDGE_ALIVE.store(false, Ordering::Release);
                    crate::error!("fg: frame generation unavailable: {}", explain(&error));
                    FAILED.store(true, Ordering::Release);
                    return None;
                }
            }
        }
    }
    let Some(dummy) = window::create_hidden_child(window, width, height) else {
        crate::error!("fg: no hidden window, frame generation unavailable");
        shut_down_bridge(&mut slot);
        return None;
    };
    crate::info!("fg: game swap chain redirected from {window:?} to {dummy:?}");
    Some(Redirect { window: dummy, parent: window, width, height, format })
}

/// The game's swap chain now lives on the hidden window; D3D12 presents in its place from here on.
pub unsafe fn adopt_swap_chain(swap_chain: *mut c_void, redirect: Redirect, fullscreen: bool) {
    REDIRECTED_PARENT.store(redirect.parent.0 as usize, Ordering::Release);
    REDIRECTED_CHAIN.store(swap_chain as usize, Ordering::Release);
    let _busy = Busy::begin();
    let _own = OwnWork::begin();
    let mut slot = lock_bridge();
    let Some(bridge) = slot.as_mut() else {
        reveal_game_window(swap_chain as usize, redirect.window, redirect.parent);
        return;
    };
    bridge.dummy_window = redirect.window;
    bridge.game_backbuffer = backbuffer_of(swap_chain).map_or(0, |b| b.as_raw() as usize);
    if let Err(error) = bridge.ensure_presentation(redirect.width, redirect.height, redirect.format) {
        fall_back(&mut slot, swap_chain as usize, &error);
        return;
    }
    GAME_SWAP_CHAIN.store(swap_chain as usize, Ordering::Release);
    if fullscreen {
        set_borderless(bridge, true);
    }
}

/// The redirected creation failed; drop D3D12 so the game can create its swap chain on the real window.
pub fn abandon_redirect(redirect: Redirect) {
    shielded((), || {
        let _busy = Busy::begin();
        let _own = OwnWork::begin();
        crate::error!("fg: redirected swap chain creation failed, frame generation unavailable");
        let _ = unsafe { PostMessageW(Some(redirect.window), WM_CLOSE, Default::default(), Default::default()) };
        shut_down_bridge(&mut lock_bridge());
    });
}

fn shut_down_bridge(slot: &mut Option<Bridge>) {
    GAME_SWAP_CHAIN.store(0, Ordering::Release);
    publish_presentation(None);
    FAILED.store(true, Ordering::Release);
    REFLEX_LATENCY.store(0, Ordering::Release);
    ui::release();
    if let Some(bridge) = slot.take() {
        bridge.shut_down();
    }
    BRIDGE_ALIVE.store(false, Ordering::Release);
}

/// The game window is being destroyed; Streamline left running at process exit crashes with 0xC0000409.
pub(crate) fn shut_down_for_destroyed_window(child: HWND) {
    shielded((), || {
        let _busy = Busy::begin();
        let _own = OwnWork::begin();
        let mut slot = lock_bridge();
        if slot.as_ref().is_some_and(|bridge| bridge.dummy_window == child) {
            crate::info!("fg: game window destroyed, shutting frame generation down");
            shut_down_bridge(&mut slot);
        }
    });
}

/// Fatal error: hand presentation back to the game's own chain and show the window it draws into.
fn fall_back(slot: &mut Option<Bridge>, swap_chain: usize, reason: &str) {
    let Some(bridge) = slot.as_ref() else { return };
    let (child, parent) = (bridge.dummy_window, bridge.real_window);
    crate::error!("fg: {}; frame generation off, the game presents on its own", explain(reason));
    shut_down_bridge(slot);
    reveal_game_window(swap_chain, child, parent);
}

fn fall_back_on_failure(slot: &mut Option<Bridge>) -> bool {
    let Some(reason) = slot.as_mut().and_then(|bridge| bridge.failure.take()) else { return false };
    fall_back(slot, GAME_SWAP_CHAIN.load(Ordering::Acquire), &reason);
    true
}

fn reveal_game_window(swap_chain: usize, child: HWND, parent: HWND) {
    if swap_chain == 0 || child.is_invalid() {
        return;
    }
    window::show_hidden_child(child, parent);
    let _ = FALLBACK.set(FallbackTarget { swap_chain, child: child.0 as usize, parent: parent.0 as usize });
}

/// True for swap chains on our D3D12 side (Streamline's, presented from its pacer thread): hooks skip them.
pub fn is_foreign_swap_chain(swap_chain: *mut c_void) -> bool {
    if !BRIDGE_ALIVE.load(Ordering::Acquire) || swap_chain.is_null() || is_game_swap_chain(swap_chain) {
        return false;
    }
    let Some(chain) = (unsafe { IDXGISwapChain::from_raw_borrowed(&swap_chain) }) else { return false };
    unsafe { chain.GetDevice::<ID3D11Device>() }.is_err()
}

/// Presents the redirected game frame through D3D12; None leaves other swap chains to the original Present.
pub fn on_present(swap_chain: *mut c_void, sync: u32, flags: u32) -> Option<HRESULT> {
    if !is_game_swap_chain(swap_chain) {
        return None;
    }
    ui::end();
    if flags & DXGI_PRESENT_TEST.0 != 0 {
        return Some(S_OK);
    }
    let _busy = Busy::begin();
    let _own = OwnWork::begin();
    let Some(backbuffer) = backbuffer_of(swap_chain) else { return Some(S_OK) };
    let mut slot = lock_bridge();
    let bridge = slot.as_mut()?;
    let result = bridge.present(&backbuffer, sync, CLIENT_OVERRIDE.load(Ordering::Acquire));
    publish_presentation(Some(&*bridge));
    if LATENCY_WANTED.swap(false, Ordering::AcqRel) {
        REFLEX_LATENCY.store(bridge.reflex_latency_ms().unwrap_or(0.0).to_bits(), Ordering::Release);
    }
    if fall_back_on_failure(&mut slot) {
        return None;
    }
    Some(result)
}

/// Turns generation off before the game's resize; returns the size to pass on (0 means the real window's).
pub fn before_resize(swap_chain: *mut c_void, width: u32, height: u32) -> (u32, u32) {
    if let Some(target) = FALLBACK.get().filter(|target| target.swap_chain == swap_chain as usize) {
        let parent = HWND(target.parent as *mut _);
        window::show_hidden_child(HWND(target.child as *mut _), parent);
        return substitute_client_size(parent, width, height);
    }
    if !is_game_swap_chain(swap_chain) {
        return (width, height);
    }
    // The game's view dies here and its address can come back as a new one.
    ui::end();
    let _busy = Busy::begin();
    let _own = OwnWork::begin();
    let mut slot = lock_bridge();
    let Some(bridge) = slot.as_mut() else { return (width, height) };
    bridge.begin_resize();
    GENERATING.store(false, Ordering::Release);
    substitute_client_size(bridge.real_window, width, height)
}

/// Follows a game resize on the hidden window; the D3D12 side catches up at a later present.
pub fn after_resize(swap_chain: *mut c_void, succeeded: bool) {
    if !succeeded || !is_game_swap_chain(swap_chain) {
        return;
    }
    let _busy = Busy::begin();
    let _own = OwnWork::begin();
    let mut slot = lock_bridge();
    let Some(bridge) = slot.as_mut() else { return };
    let backbuffer = backbuffer_of(swap_chain);
    bridge.game_backbuffer = backbuffer.as_ref().map_or(0, |b| b.as_raw() as usize);
    let Some(desc) = backbuffer.as_ref().and_then(bridge::backbuffer_desc) else { return };
    if bridge::presentable_format(desc.Format).is_none() {
        let reason = format!("swap chain format {} after ResizeBuffers is not presentable", desc.Format.0);
        fall_back(&mut slot, swap_chain as usize, &reason);
        return;
    }
    if desc.Width != 0 && desc.Height != 0 {
        window::resize_hidden_child(bridge.dummy_window, desc.Width, desc.Height);
    }
}

fn set_borderless(bridge: &mut Bridge, fullscreen: bool) {
    if bridge.fullscreen == fullscreen {
        return;
    }
    bridge.begin_resize();
    GENERATING.store(false, Ordering::Release);
    if fullscreen {
        window::enter_borderless(bridge.real_window);
    } else {
        window::leave_borderless(bridge.real_window);
    }
    bridge.fullscreen = fullscreen;
}

/// Fullscreen on the redirected chain becomes a borderless window; the hidden window never goes exclusive.
pub fn on_set_fullscreen(swap_chain: *mut c_void, fullscreen: bool) -> Option<HRESULT> {
    if !is_game_swap_chain(swap_chain) {
        return None;
    }
    let _busy = Busy::begin();
    let _own = OwnWork::begin();
    let mut slot = lock_bridge();
    set_borderless(slot.as_mut()?, fullscreen);
    Some(S_OK)
}

/// The game's last SetFullscreenState on the redirected chain, plus our output while that is TRUE.
pub fn faked_fullscreen(swap_chain: *mut c_void, want_output: bool) -> Option<(bool, Option<IDXGIOutput>)> {
    if !is_game_swap_chain(swap_chain) {
        return None;
    }
    let _busy = Busy::begin();
    let _own = OwnWork::begin();
    let slot = lock_bridge();
    let bridge = slot.as_ref()?;
    let output = if bridge.fullscreen && want_output { bridge.containing_output() } else { None };
    Some((bridge.fullscreen, output))
}

/// Frame generation state for the settings rows and debug overlay; read-only.
#[derive(Clone, Copy, Debug)]
pub struct FgStatus {
    pub swap_chain_redirected: bool,
    pub generating: bool,
    pub failed: bool,
    pub client_override: bool,
    pub presented_per_rendered: u32,
    /// Highest multiplier DLSS-G reports (raised by MFG Unlocker); 0 until known.
    pub max_multiplier: u32,
    /// Dynamic paces the bridge; under eDynamic `presented_per_rendered` is DLSS-G's last pick.
    pub dynamic: bool,
    /// Dynamic would run if configured; false before DLSS-G reports in.
    pub dynamic_available: bool,
    pub focus_paused: bool,
    /// gi-dlss Dynamic's pick, None under NVIDIA eDynamic or a fixed multiplier.
    pub managed: Option<DynamicStatus>,
}

pub fn status() -> FgStatus {
    FgStatus {
        swap_chain_redirected: capabilities() & CAP_FG_PRESENTING != 0,
        generating: GENERATING.load(Ordering::Acquire),
        failed: FAILED.load(Ordering::Acquire),
        client_override: CLIENT_OVERRIDE.load(Ordering::Acquire),
        presented_per_rendered: presented_per_rendered(),
        max_multiplier: match FRAMES_TO_GENERATE_MAX.load(Ordering::Acquire) {
            0 => 0,
            frames => frames + 1,
        },
        dynamic: dynamic_active(),
        dynamic_available: DYNAMIC_AVAILABLE.load(Ordering::Acquire),
        focus_paused: focus_paused(),
        managed: *DYNAMIC_STATUS.lock().unwrap_or_else(|e| e.into_inner()),
    }
}
