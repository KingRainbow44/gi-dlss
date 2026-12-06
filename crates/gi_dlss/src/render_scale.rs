//! Render Resolution under DLSS: the game's own scale getter answers with the DLSS mode's scale.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::engine::versions::SettingsMenu;
use crate::hooks::Original;

/// DLAA to Ultra Performance, used until NGX has seen the display.
const TABLE: [f32; 5] = [1.0, 0.6667, 0.58, 0.5, 0.3333];
const MODES: [&str; 5] = ["dlaa", "quality", "balanced", "performance", "ultra_performance"];
const DRIFT_FRAMES: u32 = 120;
const DRIFT_TOLERANCE: u32 = 2;
const MAX_FORCED_VISITS: u32 = 3;
/// Values of LAST that are not the bits of a managed scale.
const NEVER: u32 = u32::MAX;
const ORIGINAL: u32 = u32::MAX - 1;
const AA_UNKNOWN: u8 = 0;
const AA_OTHER: u8 = 1;
const AA_FSR2: u8 = 2;

type GetFn = unsafe extern "C-unwind" fn(*const c_void) -> f32;
type ApplyFn = unsafe extern "C-unwind" fn(*const c_void);
type SettingGetFn = unsafe extern "C-unwind" fn(i32, *const c_void) -> i32;

static GET: Original = Original::new();
static APPLY: AtomicUsize = AtomicUsize::new(0);
static SETTING_GET: AtomicUsize = AtomicUsize::new(0);
static TYPES: OnceLock<Types> = OnceLock::new();
/// Anti-Aliasing as last read in the settings context.
static AA: AtomicU8 = AtomicU8::new(AA_UNKNOWN);
/// What the getter last handed the game.
static LAST: AtomicU32 = AtomicU32::new(NEVER);
static ATTEMPTED: AtomicU32 = AtomicU32::new(NEVER);
/// Getter calls so far, to tell whether an apply reached it.
static READS: AtomicU32 = AtomicU32::new(0);
/// For the present thread: f32 bits of the managed scale, 0 = the game's own.
static MANAGED_SCALE: AtomicU32 = AtomicU32::new(0);
/// The display that scale was computed for, 0 = from the table.
static MANAGED_DISPLAY: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU32 = AtomicU32::new(0);
static DRIFT: AtomicBool = AtomicBool::new(false);
static DRIFT_LOGGED: AtomicBool = AtomicBool::new(false);
static VISIT_FORCED: AtomicBool = AtomicBool::new(false);
static FORCED_VISITS: AtomicU32 = AtomicU32::new(0);
static GAVE_UP: AtomicBool = AtomicBool::new(false);
static OPTIMAL: Mutex<Option<((u32, u32), usize, f32)>> = Mutex::new(None);

/// The game's setting enum values this needs, from `[version.settings_menu]`.
#[derive(Clone, Copy, Debug)]
pub struct Types {
    pub render_resolution: i32,
    pub anti_aliasing: i32,
    pub aa_fsr2: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Managed {
    scale: f32,
    display: Option<(u32, u32)>,
}

/// Hooks the getter; any missing piece leaves the game's Render Resolution alone.
pub fn install(offsets: &SettingsMenu) {
    let (Some(render_resolution), Some(anti_aliasing), Some(aa_fsr2)) =
        (offsets.render_resolution_type, offsets.anti_aliasing_type, offsets.aa_fsr2_value)
    else {
        return crate::warn!("render resolution: off (setting types missing in versions.toml)");
    };
    let functions = match crate::engine::bind_render_scale() {
        Ok(functions) => functions,
        Err(error) => return crate::warn!("render resolution: off ({error})"),
    };
    // Without the AA read an SMAA switch would keep the DLSS scale with no upscaler.
    let Some(setting_get) = functions.setting_get else {
        return crate::warn!("render resolution: off (no anti-aliasing check)");
    };
    SETTING_GET.store(setting_get, Ordering::Relaxed);
    if !unsafe { crate::hooks::install(&GET, "render scale getter", functions.get as *const (), get_scale as *const ()) } {
        return crate::warn!("render resolution: off (getter hook failed)");
    }
    let _ = TYPES.set(Types { render_resolution, anti_aliasing, aa_fsr2 });
    APPLY.store(functions.apply, Ordering::Release);
    crate::info!("render resolution: on");
}

pub fn types() -> Option<Types> {
    TYPES.get().copied().filter(|_| APPLY.load(Ordering::Acquire) != 0)
}

/// Settings context only: the scale reconcile asks for, None while the game uses its own.
pub fn wanted() -> Option<f32> {
    types()?;
    std::panic::catch_unwind(current).ok().flatten().map(|m| m.scale)
}

pub fn drifting() -> bool {
    DRIFT.load(Ordering::Relaxed) && !GAVE_UP.load(Ordering::Relaxed)
}

/// MAEPPPPNGJD.AOCMNBHCEGE: the original runs first so IFix patches and its caches still do.
unsafe extern "C-unwind" fn get_scale(method: *const c_void) -> f32 {
    let original = unsafe { GET.get::<GetFn>()(method) };
    READS.fetch_add(1, Ordering::Relaxed);
    let managed = std::panic::catch_unwind(managed_scale).ok().flatten();
    publish(managed);
    managed.map_or(original, |m| m.scale)
}

fn publish(managed: Option<Managed>) {
    MANAGED_DISPLAY.store(managed.and_then(|m| m.display).map_or(0, pack), Ordering::Relaxed);
    MANAGED_SCALE.store(managed.map_or(0, |m| m.scale.to_bits()), Ordering::Relaxed);
    let now = encode(managed.map(|m| m.scale));
    if LAST.swap(now, Ordering::Relaxed) == now {
        return;
    }
    crate::fg::hold_engage();
    match managed {
        Some(m) => crate::info!("render resolution: {} for DLSS", caption_scale(m.scale)),
        None => crate::info!("render resolution: the game's own"),
    }
}

fn encode(scale: Option<f32>) -> u32 {
    scale.map_or(ORIGINAL, f32::to_bits)
}

fn pack(display: (u32, u32)) -> u64 {
    (display.0 as u64) << 32 | display.1 as u64
}

fn unpack(display: u64) -> (u32, u32) {
    ((display >> 32) as u32, display as u32)
}

/// Within 1%: a resize keeps the shape, another camera's target usually does not.
fn same_aspect(a: (u32, u32), b: (u32, u32)) -> bool {
    let (left, right) = (a.0 as u64 * b.1 as u64, b.0 as u64 * a.1 as u64);
    left.abs_diff(right) * 100 <= left.max(right)
}

fn managed_scale() -> Option<Managed> {
    let config = crate::config::get();
    if !config.general.enabled || !config.upscaler.enabled || !crate::sr::is_available() || crate::api::client_override() || !aa_is_fsr2() {
        return None;
    }
    let mode = mode_index(&config.upscaler.mode);
    let display = display();
    let optimal = display.filter(|_| mode != 0).and_then(|d| optimal_scale(d, mode));
    Some(Managed { scale: scale_for(mode, optimal), display: display.filter(|_| optimal.is_some()) })
}

/// A legacy "auto"/"game" or an unknown mode runs as Quality.
fn mode_index(mode: &str) -> usize {
    MODES.iter().position(|m| m.eq_ignore_ascii_case(mode)).unwrap_or(1)
}

fn scale_for(mode: usize, optimal: Option<f32>) -> f32 {
    if mode == 0 { 1.0 } else { optimal.unwrap_or(TABLE[mode]) }
}

/// The largest output DLSS last ran at; Settings expires the live instances, so the last active one.
fn display() -> Option<(u32, u32)> {
    let entry =
        |status: std::sync::Arc<crate::sr::SrStatus>| status.entries.iter().map(|e| e.display).max_by_key(|d| d.0 as u64 * d.1 as u64);
    crate::sr::status().and_then(entry).or_else(|| crate::sr::last_active().and_then(entry)).filter(|d| d.0 > 0 && d.1 > 0)
}

/// Height ratio, so the game's even rounding lands within a pixel of NGX's optimal size.
fn optimal_scale(display: (u32, u32), mode: usize) -> Option<f32> {
    let mut cache = OPTIMAL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((d, m, scale)) = *cache {
        if (d, m) == (display, mode) {
            return Some(scale);
        }
    }
    let (_, height) = crate::sr::optimal_render_size(display.0, display.1, mode as i32)?;
    let scale = height as f32 / display.1 as f32;
    if !(scale > 0.0 && scale <= 1.0) {
        return None;
    }
    *cache = Some((display, mode, scale));
    Some(scale)
}

/// Before the first Settings visit, a DLSS replacement this session stands in for FSR 2.
fn aa_is_fsr2() -> bool {
    match AA.load(Ordering::Relaxed) {
        AA_FSR2 => true,
        AA_OTHER => false,
        _ => crate::sr::last_active().is_some(),
    }
}

/// Whether Anti-Aliasing read FSR 2 at the last Settings tick; None before any read.
pub fn aa_fsr2() -> Option<bool> {
    match AA.load(Ordering::Relaxed) {
        AA_FSR2 => Some(true),
        AA_OTHER => Some(false),
        _ => None,
    }
}

/// Main thread, settings context only: the game reads the same value there itself.
pub fn refresh_aa() {
    read_aa();
}

/// The stored Anti-Aliasing value, refreshing the cached FSR 2 answer; same rules as `refresh_aa`.
pub fn read_aa() -> Option<i32> {
    let function = SETTING_GET.load(Ordering::Relaxed);
    let types = types().filter(|_| function != 0)?;
    let value = unsafe { std::mem::transmute::<usize, SettingGetFn>(function)(types.anti_aliasing, std::ptr::null()) };
    let aa = if value == types.aa_fsr2 { AA_FSR2 } else { AA_OTHER };
    if AA.swap(aa, Ordering::Relaxed) != aa {
        crate::info!("render resolution: anti-aliasing value {value} (FSR 2 is {})", types.aa_fsr2);
    }
    Some(value)
}

fn current() -> Option<Managed> {
    refresh_aa();
    managed_scale()
}

/// Every UpdateView: asks the game to re-apply when the wanted scale changed; returns it.
pub fn reconcile() -> Option<f32> {
    settle(true)
}

/// ClosePage, after the game's own: Settings can leave no Camera.main, so a missed apply retries here.
pub fn after_close() {
    ATTEMPTED.store(NEVER, Ordering::Relaxed);
    settle(false);
    ATTEMPTED.store(NEVER, Ordering::Relaxed);
    VISIT_FORCED.store(false, Ordering::Relaxed);
}

fn settle(may_force: bool) -> Option<f32> {
    types()?;
    let managed = std::panic::catch_unwind(current).ok().flatten();
    let scale = managed.map(|m| m.scale);
    let want = encode(scale);
    let last = LAST.load(Ordering::Relaxed);
    let stale = if last == NEVER { managed.is_some() } else { last != want };
    let force = may_force && managed.is_some() && force_for_drift();
    if !stale && !force {
        ATTEMPTED.store(NEVER, Ordering::Relaxed);
        return scale;
    }
    // Once per visit and once after it: a missing Camera.main means the getter is never read.
    if ATTEMPTED.swap(want, Ordering::Relaxed) == want && !force {
        return scale;
    }
    let reads = READS.load(Ordering::Relaxed);
    unsafe { std::mem::transmute::<usize, ApplyFn>(APPLY.load(Ordering::Acquire))(std::ptr::null()) };
    if READS.load(Ordering::Relaxed) == reads {
        crate::info!("render resolution: the game's apply did not read the scale (no Camera.main)");
    }
    scale
}

/// One forced re-apply per Settings visit while the game renders at another scale.
fn force_for_drift() -> bool {
    if !DRIFT.load(Ordering::Relaxed) || GAVE_UP.load(Ordering::Relaxed) || VISIT_FORCED.swap(true, Ordering::Relaxed) {
        return false;
    }
    if FORCED_VISITS.fetch_add(1, Ordering::Relaxed) < MAX_FORCED_VISITS {
        return true;
    }
    GAVE_UP.store(true, Ordering::Relaxed);
    crate::warn!("render scale: something else sets it; leaving it");
    false
}

/// Present thread, for each FSR 2 pass DLSS replaced.
pub fn observe(render: (u32, u32), display: (u32, u32)) {
    let bits = MANAGED_SCALE.load(Ordering::Relaxed);
    if bits == 0 || crate::api::client_override() {
        MISSES.store(0, Ordering::Relaxed);
        DRIFT.store(false, Ordering::Relaxed);
        return;
    }
    let computed_for = MANAGED_DISPLAY.load(Ordering::Relaxed);
    if computed_for != 0 && !same_aspect(unpack(computed_for), display) {
        return;
    }
    let scale = f32::from_bits(bits);
    if render.1.abs_diff(expected_height(display.1, scale)) <= DRIFT_TOLERANCE {
        MISSES.store(0, Ordering::Relaxed);
        DRIFT.store(false, Ordering::Relaxed);
        // Only drift that outlives forced visits back to back counts toward giving up.
        FORCED_VISITS.store(0, Ordering::Relaxed);
        GAVE_UP.store(false, Ordering::Relaxed);
        return;
    }
    if MISSES.fetch_add(1, Ordering::Relaxed) + 1 == DRIFT_FRAMES {
        DRIFT.store(true, Ordering::Relaxed);
        if !DRIFT_LOGGED.swap(true, Ordering::Relaxed) {
            crate::warn!("render scale: game renders {}x{} for managed {scale}", render.0, render.1);
        }
    }
}

/// PostProcessLayer.UpdateInnerTarget's even rounding.
fn expected_height(display: u32, scale: f32) -> u32 {
    2 * ((display as f32 * scale).round() as u32 / 2)
}

/// Two decimals, one trailing zero dropped: 1.0, 0.67, 0.58, 0.5, 0.33.
pub fn caption_scale(scale: f32) -> String {
    let mut text = format!("{scale:.2}");
    if text.ends_with('0') {
        text.pop();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sr::ngx::{quality_for_ratio, quality_from_index};

    #[test]
    fn legacy_and_unknown_modes_run_as_quality() {
        assert_eq!(mode_index("auto"), 1);
        assert_eq!(mode_index("game"), 1);
        assert_eq!(mode_index("Ultra_Performance"), 4);
        assert_eq!(mode_index("dlaa"), 0);
    }

    #[test]
    fn scales_follow_the_table_until_ngx_knows_the_display() {
        let scales: Vec<f32> = (0..5).map(|mode| scale_for(mode, None)).collect();
        assert_eq!(scales, TABLE);
        assert_eq!(scale_for(1, Some(960.0 / 1440.0)), 960.0 / 1440.0);
        assert_eq!(scale_for(0, Some(0.5)), 1.0);
    }

    #[test]
    fn captions_keep_one_decimal_at_least() {
        let captions: Vec<String> = TABLE.iter().map(|&s| caption_scale(s)).collect();
        assert_eq!(captions, ["1.0", "0.67", "0.58", "0.5", "0.33"]);
        assert_eq!(caption_scale(960.0 / 1440.0), "0.67");
    }

    #[test]
    fn the_game_renders_quality_at_ngx_optimal_height() {
        assert_eq!(expected_height(1440, 960.0 / 1440.0), 960);
        assert_eq!(expected_height(1440, TABLE[1]), 960);
    }

    #[test]
    fn a_resize_keeps_checking_another_shape_does_not() {
        assert!(same_aspect((2560, 1440), (1920, 1080)));
        assert!(same_aspect((1920, 1080), (1366, 768)));
        assert!(!same_aspect((2560, 1440), (1920, 1200)));
        assert!(!same_aspect((2560, 1440), (1024, 1024)));
        assert_eq!(unpack(pack((2560, 1440))), (2560, 1440));
    }

    #[test]
    fn the_rendered_ratio_maps_back_to_the_mode() {
        for display in [720u32, 900, 1080, 1200, 1440, 1600, 2160] {
            for (mode, &scale) in TABLE.iter().enumerate() {
                let height = expected_height(display, scale);
                assert_eq!(quality_for_ratio(height as f32 / display as f32), quality_from_index(mode as i32).unwrap(), "{display} mode {mode}");
            }
        }
    }
}
