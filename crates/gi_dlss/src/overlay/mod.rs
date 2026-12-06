//! Debug overlay drawn at Present; English only, a developer aid outside the localized settings UI.

mod font;
mod layout;
mod render;
mod text;

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain;
use windows::core::Interface;

use crate::d3d11::state::OwnWork;
use crate::sr::SrStatus;

use render::Renderer;
use text::{Dlss, Snapshot};

const REFRESH: Duration = Duration::from_millis(250);
/// A longer gap is a pause (hidden, loading), not a frame, so timing starts over.
const MAX_FRAME: Duration = Duration::from_secs(1);
/// A failed renderer is retried this often; a removed device may come back at the same address.
const RETRY: Duration = Duration::from_secs(5);
/// Each G-SYNC request is an NVAPI query on the Present thread.
const GSYNC_REQUEST: Duration = Duration::from_secs(10);

static VISIBLE: AtomicBool = AtomicBool::new(false);
static OVERLAY: Mutex<Option<Overlay>> = Mutex::new(None);

/// Shows or hides the overlay; stays hidden without the launch flag.
pub fn set_visible(visible: bool) {
    let visible = visible && crate::debug::enabled();
    if VISIBLE.swap(visible, Ordering::AcqRel) == visible {
        return;
    }
    if visible {
        // Frames while hidden were never timed; the gap must not count as one.
        if let Some(overlay) = OVERLAY.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            overlay.timing = Timing::default();
            overlay.refreshed = None;
        }
    }
    crate::info!("debug overlay: {}", if visible { "shown" } else { "hidden" });
}

pub fn is_visible() -> bool {
    VISIBLE.load(Ordering::Acquire)
}

/// Present hook, before the frame is handed on: draws into the game's desktop backbuffer only.
pub fn on_present(swap_chain: *mut c_void) {
    if !is_visible() || !crate::config::get().diagnostics.overlay || !is_game_chain(swap_chain) {
        return;
    }
    let _own = OwnWork::begin();
    let mut overlay = OVERLAY.lock().unwrap_or_else(|e| e.into_inner());
    overlay.get_or_insert_with(Overlay::new).present(swap_chain);
    crate::diag::crumb(crate::diag::Pass::OverlayDraw, (0, 0), 0);
}

/// The chain on the Unity window, or the one frame generation moved to its hidden window.
fn is_game_chain(swap_chain: *mut c_void) -> bool {
    if crate::fg::real_window_of(swap_chain).is_some() {
        return true;
    }
    let Some(chain) = (unsafe { IDXGISwapChain::from_raw_borrowed(&swap_chain) }) else { return false };
    unsafe { chain.GetDesc() }.is_ok_and(|desc| crate::fg::is_main_game_window(desc.OutputWindow))
}

/// Present intervals averaged over each refresh window, then eased toward that; 0 fps is unknown.
#[derive(Default)]
struct Timing {
    last_present: Option<Instant>,
    window: Duration,
    frames: u32,
    fps: f32,
    frame_ms: f32,
}

impl Timing {
    fn present(&mut self, now: Instant) {
        let Some(last) = self.last_present.replace(now) else { return };
        let interval = now.duration_since(last);
        if interval > MAX_FRAME {
            *self = Timing { last_present: Some(now), ..Timing::default() };
            return;
        }
        self.window += interval;
        self.frames += 1;
        if self.window < REFRESH {
            return;
        }
        let frame_ms = self.window.as_secs_f32() * 1000.0 / self.frames as f32;
        self.frame_ms = if self.frame_ms > 0.0 { self.frame_ms * 0.5 + frame_ms * 0.5 } else { frame_ms };
        self.fps = 1000.0 / self.frame_ms;
        (self.window, self.frames) = (Duration::ZERO, 0);
    }
}

struct Overlay {
    renderer: Option<Renderer>,
    retry_at: Option<Instant>,
    reported: bool,
    timing: Timing,
    gsync_requested: Option<Instant>,
    refreshed: Option<Instant>,
    laid_out: Vec<layout::Vertex>,
    uploaded: bool,
}

impl Overlay {
    fn new() -> Self {
        Overlay {
            renderer: None,
            retry_at: None,
            reported: false,
            timing: Timing::default(),
            gsync_requested: None,
            refreshed: None,
            laid_out: Vec::new(),
            uploaded: false,
        }
    }

    fn present(&mut self, swap_chain: *mut c_void) {
        let now = Instant::now();
        self.timing.present(now);
        let Some(chain) = (unsafe { IDXGISwapChain::from_raw_borrowed(&swap_chain) }) else { return };
        let (Ok(device), Ok(backbuffer)) = (unsafe { chain.GetDevice::<ID3D11Device>() }, unsafe { chain.GetBuffer::<ID3D11Texture2D>(0) }) else {
            return;
        };
        let mut desc = Default::default();
        unsafe { backbuffer.GetDesc(&mut desc) };
        let output = (desc.Width, desc.Height);
        if self.refreshed.is_none_or(|at| now.duration_since(at) >= REFRESH) {
            self.refreshed = Some(now);
            if self.gsync_requested.is_none_or(|at| now.duration_since(at) >= GSYNC_REQUEST) {
                self.gsync_requested = Some(now);
                crate::gsync::request();
            }
            let scale = layout::scale_for_height(output.1);
            let lines = layout::fit(text::lines(&snapshot(self.timing.fps, self.timing.frame_ms, output)), layout::columns_for_width(output.0, scale));
            self.laid_out = layout::vertices(&layout::layout(&lines, scale));
            self.uploaded = false;
        }
        if self.renderer.as_ref().is_some_and(|r| r.device != device) {
            self.renderer = None;
        }
        if self.renderer.is_none() {
            if self.retry_at.is_some_and(|at| now < at) {
                return;
            }
            match unsafe { Renderer::create(&device) } {
                Ok(renderer) => self.renderer = Some(renderer),
                Err(error) => {
                    self.retry_at = Some(now + RETRY);
                    if !std::mem::replace(&mut self.reported, true) {
                        crate::warn!("debug overlay: {error}");
                    }
                    return;
                }
            }
            self.uploaded = false;
        }
        let Some(renderer) = self.renderer.as_mut() else { return };
        let Ok(context) = (unsafe { device.GetImmediateContext() }) else { return };
        let mut result = Ok(());
        if !self.uploaded {
            result = unsafe { renderer.upload(&context, &self.laid_out) };
            self.uploaded = result.is_ok();
        }
        // Drawn after capture_hudless, so with frame generation on it belongs to the UI layer.
        if result.is_ok() {
            result = unsafe { renderer.draw(&context, &backbuffer, crate::fg::ui_overlay_target()) };
        }
        if let Err(error) = result {
            if unsafe { device.GetDeviceRemovedReason() }.is_err() {
                self.renderer = None;
                self.retry_at = Some(now + RETRY);
            }
            if !std::mem::replace(&mut self.reported, true) {
                crate::warn!("debug overlay: {error}");
            }
        }
    }
}

fn snapshot(rendered_fps: f32, frame_ms: f32, output: (u32, u32)) -> Snapshot {
    let config = crate::config::get();
    let fg = crate::fg::status();
    // The answer lands on a later present; the next refresh shows it.
    crate::fg::request_reflex_latency();
    Snapshot {
        rendered_fps,
        frame_ms,
        output,
        target_fps: crate::fps::managed(),
        dynamic_target_fps: crate::fps::dynamic_target_fps() as u32,
        pacing: crate::fps::pacing(),
        dlss: dlss(&config, output),
        scale_drifting: crate::render_scale::drifting(),
        fg,
        fg_enabled: config.general.enabled && config.frame_generation.enabled,
        unlock_mfg: config.frame_generation.unlock_mfg,
        reflex: config.frame_generation.reflex.to_ascii_lowercase(),
        latency_ms: crate::fg::reflex_latency_ms(),
        gsync: crate::gsync::state(),
    }
}

fn dlss(config: &crate::config::Config, output: (u32, u32)) -> Dlss {
    if !config.general.enabled {
        return Dlss::Idle("gi-dlss off".into());
    }
    if !config.upscaler.enabled {
        return Dlss::Idle("upscaler off".into());
    }
    if let Some(error) = crate::sr::error() {
        return Dlss::Idle(format!("unavailable, {error}"));
    }
    if !crate::sr::is_available() {
        return Dlss::Idle("starting".into());
    }
    let live = crate::sr::status().filter(|_| crate::sr::is_active());
    pick(live.as_deref(), crate::sr::last_active().as_deref(), crate::render_scale::aa_fsr2(), output)
}

/// `live` runs now; `last` ran before 3D rendering stopped (Settings, loading screens).
fn pick(live: Option<&SrStatus>, last: Option<&SrStatus>, aa_fsr2: Option<bool>, output: (u32, u32)) -> Dlss {
    if let Some(dlss) = live.and_then(|status| entry(status, output, false)) {
        return dlss;
    }
    if aa_fsr2 == Some(false) {
        return Dlss::Idle("Anti-Aliasing is not FSR 2".into());
    }
    if let Some(dlss) = last.and_then(|status| entry(status, output, true)) {
        return dlss;
    }
    Dlss::Idle(if aa_fsr2 == Some(true) { "no FSR 2 pass yet" } else { "no FSR 2 pass, is Anti-Aliasing FSR 2?" }.into())
}

/// A client's outputs have entries too; the desktop one has the backbuffer's size.
fn entry(status: &SrStatus, output: (u32, u32), paused: bool) -> Option<Dlss> {
    let matched = status.entries.iter().find(|e| e.display == output);
    let e = matched.or(status.entries.first())?;
    Some(Dlss::Active {
        render: e.render,
        display: e.display,
        quality: e.quality,
        preset: e.preset.clone(),
        quality_overridden: status.overridden,
        other_instance: matched.is_none(),
        paused,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sr::SrEntry;

    fn status(displays: &[(u32, u32)]) -> SrStatus {
        let entries = displays
            .iter()
            .map(|&display| SrEntry { render: (display.0 / 2, display.1 / 2), display, quality: 3, preset: "k".into() })
            .collect();
        SrStatus { entries, overridden: false }
    }

    #[test]
    fn timing_waits_for_a_full_window_and_restarts_after_a_gap() {
        let start = Instant::now();
        let mut timing = Timing::default();
        for frame in 0..=12 {
            timing.present(start + Duration::from_millis(20 * frame));
        }
        assert_eq!(timing.fps, 0.0);
        timing.present(start + Duration::from_millis(260));
        assert!((timing.frame_ms - 20.0).abs() < 0.01 && (timing.fps - 50.0).abs() < 0.1);
        for frame in 1..=25 {
            timing.present(start + Duration::from_millis(260 + 10 * frame));
        }
        // Eased halfway from 20 ms toward 10 ms.
        assert!((timing.frame_ms - 15.0).abs() < 0.01);
        timing.present(start + Duration::from_secs(5));
        assert_eq!((timing.fps, timing.frame_ms, timing.frames), (0.0, 0.0, 0));
        assert_eq!(timing.last_present, Some(start + Duration::from_secs(5)));
    }

    #[test]
    fn dlss_prefers_the_desktop_entry_and_flags_another() {
        let both = status(&[(1920, 1080), (2560, 1440)]);
        let Dlss::Active { display, other_instance, paused, .. } = pick(Some(&both), None, Some(true), (2560, 1440)) else { panic!() };
        assert_eq!((display, other_instance, paused), ((2560, 1440), false, false));
        let client = status(&[(2016, 2240)]);
        let Dlss::Active { display, other_instance, .. } = pick(Some(&client), None, None, (2560, 1440)) else { panic!() };
        assert_eq!((display, other_instance), ((2016, 2240), true));
    }

    #[test]
    fn idle_dlss_only_blames_anti_aliasing_when_it_reads_so() {
        let last = status(&[(2560, 1440)]);
        let Dlss::Active { paused, .. } = pick(None, Some(&last), Some(true), (2560, 1440)) else { panic!() };
        assert!(paused);
        let idle = |dlss: Dlss| match dlss {
            Dlss::Idle(reason) => reason,
            Dlss::Active { .. } => panic!(),
        };
        assert_eq!(idle(pick(None, Some(&last), Some(false), (2560, 1440))), "Anti-Aliasing is not FSR 2");
        assert_eq!(idle(pick(None, None, Some(true), (2560, 1440))), "no FSR 2 pass yet");
        assert!(idle(pick(None, None, None, (2560, 1440))).ends_with('?'));
    }
}
