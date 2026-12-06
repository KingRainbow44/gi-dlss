//! "Target FPS": the displayed frame rate gi-dlss holds, through Reflex or Unity's targetFrameRate.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW, MonitorFromWindow,
};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::PCWSTR;

use crate::vsync::Sync;

/// Who paces frames while the D3D12 bridge presents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
enum Limiter {
    /// Reflex frameLimitUs counts rendered frames.
    ReflexRendered,
    /// Reflex frameLimitUs counts presented frames.
    ReflexPresented,
    /// Reflex does not limit under DLSS-G, so Unity renders at target / multiplier.
    Unity,
}

/// Measured on 7.2 with DLSS-G x2: an 11111 us limit gave 22.2 ms rendered frames.
const LIMITER: Limiter = Limiter::ReflexPresented;
const OPTIONS: [u32; 8] = [30, 45, 60, 90, 120, 144, 165, 240];
const UNLIMITED: i32 = -1;
const FIGHT_WRITES: usize = 20;
const FIGHT_WINDOW: Duration = Duration::from_secs(10);

/// Address of the engine's targetFrameRate int; 0 until `bind` succeeds.
static FRAME_RATE: AtomicUsize = AtomicUsize::new(0);
static BACKED_OFF: AtomicBool = AtomicBool::new(false);
static LATENCY_WARNED: AtomicBool = AtomicBool::new(false);
static DISPLAY_RATE: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
static STATE: Mutex<Enforcer> = Mutex::new(Enforcer { last_written: None, game_value: 0, foreign: Vec::new() });

struct Enforcer {
    last_written: Option<i32>,
    game_value: i32,
    foreign: Vec<Instant>,
}

impl Enforcer {
    /// Counts a write that was not ours; true once something keeps rewriting the value.
    fn foreign_write(&mut self, now: Instant) -> bool {
        self.foreign.retain(|at| now.duration_since(*at) < FIGHT_WINDOW);
        self.foreign.push(now);
        self.foreign.len() > FIGHT_WRITES
    }
}

pub fn bind() {
    match crate::engine::bind_frame_rate_setter().and_then(frame_rate_global) {
        Ok(address) => {
            FRAME_RATE.store(address, Ordering::Release);
            crate::info!("target fps: on");
        }
        Err(error) => crate::warn!("target fps: off ({error})"),
    }
}

pub fn is_bound() -> bool {
    FRAME_RATE.load(Ordering::Acquire) != 0
}

fn frame_rate_global(setter: usize) -> Result<usize, String> {
    let getter = setter.checked_sub(16).ok_or("setter address too low")?;
    let mut bytes = [0u8; 23];
    let mut read = 0usize;
    let source = getter as *const _;
    unsafe { ReadProcessMemory(GetCurrentProcess(), source, bytes.as_mut_ptr() as *mut _, bytes.len(), Some(&mut read)) }
        .map_err(|error| format!("reading the setter: {error}"))?;
    if read != bytes.len() {
        return Err("setter bytes unreadable".into());
    }
    decode_global(getter, &bytes).ok_or_else(|| format!("unexpected code at the setter {setter:#x}"))
}

/// `mov eax, [rip+X]; ret`, int3 padding, then `mov [rip+X], ecx; ret`; both must name one int.
fn decode_global(getter: usize, bytes: &[u8; 23]) -> Option<usize> {
    if bytes[..2] != [0x8B, 0x05] || bytes[6] != 0xC3 || bytes[16..18] != [0x89, 0x0D] || bytes[22] != 0xC3 {
        return None;
    }
    let target = |at: usize| {
        let displacement = i32::from_le_bytes(bytes[at + 2..at + 6].try_into().ok()?);
        (getter + at + 6).checked_add_signed(displacement as isize)
    };
    let read = target(0)?;
    (target(16)? == read).then_some(read)
}

/// The refresh rate of the monitor showing the game, else the primary's; 0 when Windows reports none.
pub fn refresh_rate() -> u32 {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let device = match game_window() {
        Some(window) => {
            let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY) };
            let found = unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) }.as_bool();
            if found { PCWSTR(info.szDevice.as_ptr()) } else { PCWSTR::null() }
        }
        None => PCWSTR::null(),
    };
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    if unsafe { EnumDisplaySettingsW(device, ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool() { mode.dmDisplayFrequency } else { 0 }
}

/// The foreground window when it is ours, which it is while the player uses Settings.
fn game_window() -> Option<HWND> {
    let window = unsafe { GetForegroundWindow() };
    let mut process = 0u32;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    (!window.is_invalid() && process == std::process::id()).then_some(window)
}

/// The game's own values at their own indices, then higher rates, then 0 for Unlimited.
pub fn options(native: &[u32], refresh: u32, target: Option<u32>) -> Vec<u32> {
    let top = native.iter().copied().max().unwrap_or(0);
    let mut extra: Vec<u32> = OPTIONS.into_iter().chain([refresh]).filter(|&fps| fps > top && fps > 1).collect();
    // A hand-edited value still gets a slot, even one below the game's own.
    extra.extend(target.filter(|&fps| fps > 0));
    extra.retain(|fps| !native.contains(fps));
    extra.sort_unstable();
    extra.dedup();
    native.iter().copied().chain(extra).chain([0]).collect()
}

/// What holds the displayed frame rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
    /// The game's own FPS setting.
    Game,
    /// A rate, 0 = unlimited.
    Rate(u32),
    /// Vertical sync alone.
    VSync,
}

/// VRR holds Reflex's cap under refresh; VSync that DLSS-G can't honour while generating, refresh itself.
fn hold(sync: Option<Sync>, target: Option<u32>, generating: bool, dlssg_vsync: bool, refresh: impl FnOnce() -> u32) -> Hold {
    let target = target.map_or(Hold::Game, Hold::Rate);
    match sync {
        Some(Sync::VSync) if !generating || dlssg_vsync => Hold::VSync,
        Some(sync @ (Sync::VSync | Sync::Vrr)) => match refresh() {
            0 => target,
            // Under refresh at a fixed rate repeats a frame every few vblanks.
            refresh if sync == Sync::VSync => Hold::Rate(refresh),
            refresh => Hold::Rate(display_cap(refresh)),
        },
        Some(Sync::Off) | None => target,
    }
}

/// Game: no key, client override, no binding, or another tool owns the frame rate.
fn managed_hold() -> Hold {
    if !is_bound() || BACKED_OFF.load(Ordering::Relaxed) || crate::api::client_override() {
        return Hold::Game;
    }
    let sync = crate::vsync::mode();
    let generating = crate::vsync::generating();
    let hold = hold(sync, crate::config::get().display.target_fps, generating, crate::vsync::dlssg_vsync(), display_rate);
    let queued = hold == Hold::VSync && generating && too_many_for_vsync(crate::fg::presented_per_rendered(), display_rate());
    if LATENCY_WARNED.swap(queued, Ordering::Relaxed) != queued && queued {
        crate::warn!("target fps: VSync with this many generated frames queues them (DLSS-G guide 22.7), lower the multiplier");
    }
    hold
}

/// DLSS-G guide 22.7: x4 is the most 60 Hz takes, x5 at 75 Hz.
fn too_many_for_vsync(presented_per_rendered: u32, refresh: u32) -> bool {
    refresh > 0 && presented_per_rendered > refresh / 15
}

/// None leaves the frame rate to the game; VSync runs Unity and Reflex unlimited.
fn managed_target() -> Option<u32> {
    match managed_hold() {
        Hold::Game => None,
        Hold::Rate(rate) => Some(rate),
        Hold::VSync => Some(0),
    }
}

/// Presented frames per rendered frame; DLSS-G pauses while unfocused, so then the configured one.
fn multiplier(presented_per_rendered: u32, focus_paused: bool) -> u32 {
    if !focus_paused {
        return presented_per_rendered.max(1);
    }
    let configured = crate::config::get().frame_generation.multiplier.max(1);
    match crate::fg::status().max_multiplier {
        0 => configured,
        max => configured.min(max),
    }
}

fn limit_us(limiter: Limiter, target: u32, multiplier: u32) -> u32 {
    if target == 0 {
        return 0;
    }
    match limiter {
        Limiter::ReflexRendered => (1e6 * multiplier as f64 / target as f64).round() as u32,
        Limiter::ReflexPresented => (1e6 / target as f64).round() as u32,
        Limiter::Unity => 0,
    }
}

/// `presented_per_rendered` 0 means the game presents on its own, so Unity is the only limiter.
fn unity_frame_rate(limiter: Limiter, target: u32, presented_per_rendered: u32, multiplier: u32) -> i32 {
    if target == 0 {
        return UNLIMITED;
    }
    if presented_per_rendered == 0 {
        return target as i32;
    }
    match limiter {
        Limiter::Unity => ((target as f64 / multiplier.max(1) as f64).round() as i32).max(1),
        Limiter::ReflexRendered | Limiter::ReflexPresented => UNLIMITED,
    }
}

fn limiter(presented_per_rendered: u32, dynamic: bool) -> Limiter {
    // NVIDIA's DLSS-G guide 6.3: Dynamic MFG is built for the Reflex limiter, others may misbehave.
    if dynamic {
        return Limiter::ReflexPresented;
    }
    let reflex_off = crate::config::get().frame_generation.reflex.eq_ignore_ascii_case("off");
    if reflex_off && presented_per_rendered <= 1 { Limiter::Unity } else { LIMITER }
}

/// How the bridge's frame generation picks its multiplier, for its Reflex limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FgPacing {
    Fixed,
    /// NVIDIA's eDynamic.
    Nvidia,
    /// gi-dlss Dynamic at `multiplier`; `presenting` is DLSS-G's live numFramesActuallyPresented.
    Managed { multiplier: u32, presenting: u32 },
}

/// Reflex frameLimitUs for the bridge to apply every frame it presents; 0 = no limit.
pub fn reflex_limit_us(presented_per_rendered: u32, focus_paused: bool, fg: FgPacing) -> u32 {
    match fg {
        FgPacing::Nvidia => return limit_us(Limiter::ReflexPresented, dynamic_target(), 1),
        FgPacing::Managed { multiplier, presenting } => return managed_limit_us(dynamic_plan(), multiplier, presenting, focus_paused),
        FgPacing::Fixed => {}
    }
    match managed_target() {
        Some(target) => limit_us(limiter(presented_per_rendered, false), target, multiplier(presented_per_rendered, focus_paused)),
        None => 0,
    }
}

/// What holds the frame rate right now, for the debug overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pacing {
    None,
    /// Reflex frameLimitUs the bridge applies.
    Reflex(u32),
    /// Unity's targetFrameRate as gi-dlss last wrote it.
    Unity(i32),
}

pub fn pacing() -> Pacing {
    let limit = crate::fg::reflex_limit();
    if crate::fg::presented_per_rendered() > 0 && limit > 0 {
        return Pacing::Reflex(limit);
    }
    match STATE.try_lock().ok().and_then(|state| state.last_written) {
        Some(fps) if fps > 0 => Pacing::Unity(fps),
        _ => Pacing::None,
    }
}

/// Target FPS when gi-dlss enforces it; None when the game, a client override or another tool sets the rate.
pub fn managed() -> Option<u32> {
    managed_target()
}

/// DLSSGOptions::dynamicTargetFrameRate, the rate Reflex holds too; 0 lets DLSS-G pick refresh.
pub fn dynamic_target_fps() -> f32 {
    dynamic_target() as f32
}

fn dynamic_target() -> u32 {
    dynamic_rate(managed_hold(), display_rate)
}

/// Target FPS, else just under refresh: DLSS-G can't go below x2, so unlimited overshoots it.
fn dynamic_rate(hold: Hold, refresh: impl FnOnce() -> u32) -> u32 {
    match hold {
        Hold::Rate(target) if target > 0 => target,
        // DLSS-G guide 6.3: under VSync it ignores the target for the refresh rate.
        Hold::VSync => 0,
        _ => display_cap(refresh()),
    }
}

/// What gi-dlss Dynamic holds: presented frames a second, and how they are paced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DynamicTarget {
    pub fps: u32,
    /// DLSS-G paces to vblank, so Reflex stays unlimited and backpressure holds the rate.
    pub vblank: bool,
    /// Target FPS's VSync, where a shortfall judders.
    pub vsync: bool,
}

pub fn dynamic_plan() -> DynamicTarget {
    let vsync = crate::vsync::mode() == Some(Sync::VSync);
    managed_rate(managed_hold(), vsync, display_rate)
}

/// Unlike eDynamic's target, VSync needs a number here: the refresh rate itself.
fn managed_rate(hold: Hold, vsync: bool, refresh: impl FnOnce() -> u32) -> DynamicTarget {
    match hold {
        Hold::VSync => DynamicTarget { fps: refresh(), vblank: true, vsync: true },
        Hold::Rate(target) if target > 0 => DynamicTarget { fps: target, vblank: false, vsync },
        _ => DynamicTarget { fps: display_cap(refresh()), vblank: false, vsync },
    }
}

/// Presented cap 1e6/T holds rendering at T/m; unfocused DLSS-G may show only real frames.
fn managed_limit_us(target: DynamicTarget, multiplier: u32, presenting: u32, focus_paused: bool) -> u32 {
    if target.vblank || target.fps == 0 {
        return 0;
    }
    let multiplier = multiplier.max(1);
    let shown = if focus_paused { presenting.clamp(1, multiplier) } else { multiplier };
    (1e6 * multiplier as f64 / (shown as f64 * target.fps as f64)).round() as u32
}

/// Reflex's own VRR cap, 3600r/(r+3600): 144 Hz -> 138.
fn display_cap(refresh: u32) -> u32 {
    (3600 * refresh as u64 / (refresh as u64 + 3600)) as u32
}

/// Re-read once a second while focused; unfocused, refresh_rate falls back to the primary.
fn display_rate() -> u32 {
    let mut cached = DISPLAY_RATE.lock().unwrap_or_else(|e| e.into_inner());
    match *cached {
        Some((at, rate)) if at.elapsed() < Duration::from_secs(1) || game_window().is_none() => rate,
        _ => {
            let rate = refresh_rate();
            *cached = Some((Instant::now(), rate));
            rate
        }
    }
}

/// Runs every Present: keeps Unity's targetFrameRate at ours and hands the game's back when done.
pub fn on_present() {
    let address = FRAME_RATE.load(Ordering::Acquire);
    if address == 0 {
        return;
    }
    // The engine's setter is this same aligned 4-byte store.
    let frame_rate = unsafe { &*(address as *const AtomicI32) };
    let wanted = managed_target().map(|target| {
        let presented = crate::fg::presented_per_rendered();
        let limiter = limiter(presented, crate::fg::dynamic_active());
        unity_frame_rate(limiter, target, presented, multiplier(presented, crate::fg::focus_paused()))
    });
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let current = frame_rate.load(Ordering::Relaxed);
    if state.last_written != Some(current) {
        if state.last_written.is_some() && state.foreign_write(Instant::now()) {
            BACKED_OFF.store(true, Ordering::Relaxed);
            state.last_written = None;
            return crate::warn!("target fps: something else keeps setting the frame rate; gi-dlss leaves it alone");
        }
        state.game_value = current;
    }
    match wanted {
        Some(value) => {
            if state.last_written != Some(value) {
                crate::info!("target fps: Unity targetFrameRate {value}");
            }
            if current != value {
                frame_rate.store(value, Ordering::Relaxed);
            }
            state.last_written = Some(value);
        }
        None => {
            if state.last_written.take().is_some() {
                frame_rate.store(state.game_value, Ordering::Relaxed);
                crate::info!("target fps: targetFrameRate back to the game's {}", state.game_value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_keep_native_indices_and_append_higher_rates() {
        assert_eq!(options(&[30, 45, 60], 180, None), [30, 45, 60, 90, 120, 144, 165, 180, 240, 0]);
        assert_eq!(options(&[30, 45, 60], 144, None), [30, 45, 60, 90, 120, 144, 165, 240, 0]);
        assert_eq!(options(&[30, 45, 60], 0, Some(100)), [30, 45, 60, 90, 100, 120, 144, 165, 240, 0]);
        assert_eq!(options(&[30, 60], 1, Some(50)), [30, 60, 50, 90, 120, 144, 165, 240, 0]);
        assert_eq!(options(&[30, 45, 60], 59, Some(0)), [30, 45, 60, 90, 120, 144, 165, 240, 0]);
    }

    #[test]
    fn limits_follow_the_limiter() {
        assert_eq!(limit_us(Limiter::ReflexRendered, 120, 2), 16667);
        assert_eq!(limit_us(Limiter::ReflexRendered, 120, 1), 8333);
        assert_eq!(limit_us(Limiter::ReflexPresented, 120, 2), 8333);
        assert_eq!(limit_us(Limiter::Unity, 120, 2), 0);
        assert_eq!(limit_us(Limiter::ReflexRendered, 0, 2), 0);
    }

    #[test]
    fn unity_is_unlimited_while_reflex_paces_the_bridge() {
        assert_eq!(unity_frame_rate(Limiter::ReflexRendered, 120, 2, 2), UNLIMITED);
        assert_eq!(unity_frame_rate(Limiter::ReflexRendered, 120, 0, 1), 120);
        assert_eq!(unity_frame_rate(Limiter::ReflexRendered, 0, 0, 1), UNLIMITED);
        assert_eq!(unity_frame_rate(Limiter::Unity, 120, 3, 3), 40);
        assert_eq!(unity_frame_rate(Limiter::Unity, 120, 1, 1), 120);
    }

    #[test]
    fn dynamic_frame_generation_paces_with_reflex_only() {
        for presented in [0, 1, 3] {
            let limiter = limiter(presented, true);
            assert_eq!(limiter, Limiter::ReflexPresented);
            assert_eq!(limit_us(limiter, 120, presented), 8333);
            assert_eq!(unity_frame_rate(limiter, 120, presented.max(1), presented), UNLIMITED);
        }
        assert_eq!(limit_us(limiter(4, true), 0, 4), 0);
    }

    #[test]
    fn dynamic_without_a_target_holds_just_under_refresh() {
        assert_eq!(display_cap(144), 138);
        assert_eq!(display_cap(60), 59);
        assert_eq!(display_cap(240), 225);
        assert_eq!(display_cap(0), 0);
    }

    #[test]
    fn decodes_the_setter_and_getter_pair() {
        let getter = 0x1000usize;
        let global = 0x5000usize;
        let mut bytes = [0xCCu8; 23];
        bytes[..2].copy_from_slice(&[0x8B, 0x05]);
        bytes[2..6].copy_from_slice(&((global - (getter + 6)) as i32).to_le_bytes());
        bytes[6] = 0xC3;
        bytes[16..18].copy_from_slice(&[0x89, 0x0D]);
        bytes[18..22].copy_from_slice(&((global - (getter + 22)) as i32).to_le_bytes());
        bytes[22] = 0xC3;
        assert_eq!(decode_global(getter, &bytes), Some(global));
        bytes[18] ^= 1;
        assert_eq!(decode_global(getter, &bytes), None);
    }

    #[test]
    fn backs_off_after_repeated_foreign_writes() {
        let mut state = Enforcer { last_written: Some(-1), game_value: 60, foreign: Vec::new() };
        let start = Instant::now();
        assert!(!(0..FIGHT_WRITES).any(|i| state.foreign_write(start + Duration::from_millis(i as u64))));
        assert!(state.foreign_write(start + Duration::from_secs(1)));
        assert!(!state.foreign_write(start + FIGHT_WINDOW * 3));
    }

    #[derive(Clone, Copy, Debug)]
    enum Fg {
        Off,
        Fixed,
        Dynamic,
    }

    /// Hold, Unity targetFrameRate, Reflex frameLimitUs, dynamic target, vSyncCount, bridge Present; 120 set at 144 Hz.
    fn plan(sync: Option<Sync>, fg: Fg, dlssg_vsync: bool) -> (Hold, Option<i32>, u32, u32, i32, (u32, bool)) {
        let (presented, dynamic) = match fg {
            Fg::Off => (0, false),
            Fg::Fixed => (2, false),
            Fg::Dynamic => (3, true),
        };
        let generating = presented > 1 || dynamic;
        let hold = hold(sync, Some(120), generating, dlssg_vsync, || 144);
        let target = match hold {
            Hold::Game => None,
            Hold::Rate(rate) => Some(rate),
            Hold::VSync => Some(0),
        };
        let limiter = if dynamic { Limiter::ReflexPresented } else { LIMITER };
        let unity = target.map(|target| unity_frame_rate(limiter, target, presented, presented.max(1)));
        let dynamic_target = if dynamic { dynamic_rate(hold, || 144) } else { 0 };
        let reflex = if dynamic { limit_us(limiter, dynamic_target, 1) } else { target.map_or(0, |t| limit_us(limiter, t, presented.max(1))) };
        let count = sync.map_or(-1, Sync::vsync_count);
        (hold, unity, reflex, dynamic_target, count, crate::vsync::present(sync, generating, 1, true, dlssg_vsync))
    }

    #[test]
    fn sync_modes_decide_every_limiter() {
        use Fg::{Dynamic, Fixed, Off};
        use Hold::{Rate, VSync};
        let vsync = Some(Sync::VSync);
        let vrr = Some(Sync::Vrr);
        let off = Some(Sync::Off);
        #[rustfmt::skip]
        let table = [
            (off, Off, true, (Rate(120), Some(120), 8333, 0, 0, (0, true))),
            (off, Fixed, true, (Rate(120), Some(-1), 8333, 0, 0, (0, true))),
            (off, Dynamic, true, (Rate(120), Some(-1), 8333, 120, 0, (0, true))),
            (vsync, Off, false, (VSync, Some(-1), 0, 0, 1, (1, false))),
            (vsync, Fixed, true, (VSync, Some(-1), 0, 0, 1, (1, false))),
            (vsync, Fixed, false, (Rate(144), Some(-1), 6944, 0, 1, (0, false))),
            (vsync, Dynamic, true, (VSync, Some(-1), 0, 0, 1, (1, false))),
            (vsync, Dynamic, false, (Rate(144), Some(-1), 6944, 144, 1, (0, false))),
            (vrr, Off, true, (Rate(138), Some(138), 7246, 0, 0, (0, true))),
            (vrr, Fixed, true, (Rate(138), Some(-1), 7246, 0, 0, (0, true))),
            (vrr, Dynamic, true, (Rate(138), Some(-1), 7246, 138, 0, (0, true))),
            // DLSS off or client override: the game's V-Sync, Target FPS as before.
            (None, Off, true, (Rate(120), Some(120), 8333, 0, -1, (1, false))),
            (None, Fixed, true, (Rate(120), Some(-1), 8333, 0, -1, (0, true))),
        ];
        for (sync, fg, dlssg_vsync, expected) in table {
            assert_eq!(plan(sync, fg, dlssg_vsync), expected, "{sync:?} {fg:?} dlssg vsync {dlssg_vsync}");
        }
    }

    #[test]
    fn sync_holds_without_a_target_or_refresh() {
        assert_eq!(hold(Some(Sync::VSync), None, false, false, || 144), Hold::VSync);
        assert_eq!(hold(Some(Sync::Vrr), None, true, true, || 240), Hold::Rate(225));
        assert_eq!(hold(Some(Sync::Vrr), Some(90), false, true, || 0), Hold::Rate(90));
        assert_eq!(hold(Some(Sync::Vrr), None, false, true, || 0), Hold::Game);
        assert_eq!(hold(Some(Sync::Off), None, false, true, || 144), Hold::Game);
        assert_eq!(hold(Some(Sync::Off), Some(0), false, true, || 144), Hold::Rate(0));
        assert_eq!(dynamic_rate(Hold::Rate(0), || 144), 138);
        assert_eq!(dynamic_rate(Hold::Game, || 0), 0);
        assert_eq!(hold(Some(Sync::VSync), None, true, false, || 60), Hold::Rate(60));
    }

    #[test]
    fn managed_dynamic_caps_presented_frames_at_the_target() {
        let vrr = managed_rate(Hold::Rate(171), false, || 180);
        assert_eq!(vrr, DynamicTarget { fps: 171, vblank: false, vsync: false });
        assert_eq!(managed_rate(Hold::Rate(0), false, || 180).fps, 171);
        assert_eq!(managed_rate(Hold::Game, false, || 144).fps, 138);
        assert_eq!(managed_rate(Hold::VSync, true, || 60), DynamicTarget { fps: 60, vblank: true, vsync: true });
        assert_eq!(managed_rate(Hold::Rate(144), true, || 144), DynamicTarget { fps: 144, vblank: false, vsync: true });
        assert_eq!(managed_limit_us(vrr, 2, 2, false), 5848);
        assert_eq!(managed_limit_us(vrr, 1, 1, false), 5848);
        // Unfocused DLSS-G shows only rendered frames: the limit doubles, rendering stays 85.5.
        assert_eq!(managed_limit_us(vrr, 2, 1, true), 11696);
        assert_eq!(managed_limit_us(vrr, 3, 3, true), 5848);
        assert_eq!(managed_limit_us(managed_rate(Hold::VSync, true, || 60), 2, 2, false), 0);
    }

    #[test]
    fn vsync_warns_past_the_guides_multipliers() {
        assert!(!too_many_for_vsync(4, 60));
        assert!(too_many_for_vsync(5, 60));
        assert!(!too_many_for_vsync(5, 75));
        assert!(too_many_for_vsync(6, 75));
        assert!(!too_many_for_vsync(6, 144));
        assert!(!too_many_for_vsync(6, 0));
    }
}
