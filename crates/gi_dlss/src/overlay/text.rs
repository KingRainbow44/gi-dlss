//! The overlay's lines from one snapshot of gi-dlss's state; English only, like the rest of the overlay.

use crate::fg::{FgStatus, Reason, rate_text};
use crate::fps::Pacing;
use crate::gsync::GsyncState;

use super::layout::Line;

pub const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
pub const GREY: [f32; 4] = [0.7, 0.7, 0.7, 1.0];
pub const YELLOW: [f32; 4] = [1.0, 0.85, 0.3, 1.0];
pub const RED: [f32; 4] = [1.0, 0.4, 0.4, 1.0];

const QUALITY_NAMES: [&str; 5] = ["DLAA", "Quality", "Balanced", "Performance", "Ultra Performance"];

pub enum Dlss {
    /// `other_instance`: no entry matches the backbuffer; `paused`: ran before 3D stopped.
    Active { render: (u32, u32), display: (u32, u32), quality: i32, preset: String, quality_overridden: bool, other_instance: bool, paused: bool },
    Idle(String),
}

pub struct Snapshot {
    /// 0 until the first full refresh window, shown as unknown.
    pub rendered_fps: f32,
    pub frame_ms: f32,
    pub output: (u32, u32),
    /// Target FPS gi-dlss enforces; Some(0) is Unlimited, None leaves the rate to the game.
    pub target_fps: Option<u32>,
    /// The rate Dynamic MFG and Reflex hold; 0 lets DLSS-G pick the refresh rate.
    pub dynamic_target_fps: u32,
    pub pacing: Pacing,
    pub dlss: Dlss,
    pub scale_drifting: bool,
    pub fg: FgStatus,
    pub fg_enabled: bool,
    pub unlock_mfg: bool,
    pub reflex: String,
    pub latency_ms: f32,
    pub gsync: GsyncState,
}

pub fn lines(s: &Snapshot) -> Vec<Line> {
    let mut lines = vec![Line::new(format!("gi-dlss {} debug", env!("CARGO_PKG_VERSION")), GREY)];
    let mut fps = if s.rendered_fps > 0.0 { format!("FPS {:.1} ({:.2} ms)", s.rendered_fps, s.frame_ms) } else { "FPS --".into() };
    // The multiplier is this frame's, so under Dynamic the product moves between refreshes.
    if s.fg.presented_per_rendered > 1 && s.rendered_fps > 0.0 {
        let presented = s.rendered_fps * s.fg.presented_per_rendered as f32;
        fps += &format!(", presented {presented:.1} (x{})", s.fg.presented_per_rendered);
    }
    lines.push(Line::new(fps, WHITE));
    lines.push(Line::new(format!("Target FPS {}, limiter {}", target(s), pacing(s.pacing)), WHITE));
    lines.extend(dlss(s));
    lines.push(frame_generation(s));
    lines.extend(dynamic_costs(s));
    lines.push(reflex(s));
    lines.push(Line::new(format!("G-SYNC {}", gsync(s.gsync)), WHITE));
    lines
}

fn target(s: &Snapshot) -> String {
    if let (true, Some(d)) = (s.fg.dynamic, s.fg.managed) {
        return format!("dynamic {}", rate_text(d.target));
    }
    if s.fg.dynamic {
        return match s.dynamic_target_fps {
            0 => "dynamic (refresh)".into(),
            fps => format!("dynamic {fps}"),
        };
    }
    match s.target_fps {
        None => "game".into(),
        Some(0) => "unlimited".into(),
        Some(fps) => fps.to_string(),
    }
}

/// Reflex limits presented frames, so its rate is the presented one.
fn pacing(pacing: Pacing) -> String {
    match pacing {
        Pacing::None => "none".into(),
        Pacing::Reflex(us) => format!("Reflex {us} us ({:.1} fps presented)", 1_000_000.0 / us as f32),
        Pacing::Unity(fps) => format!("Unity cap {fps}"),
    }
}

fn dlss(s: &Snapshot) -> Vec<Line> {
    let (width, height) = s.output;
    let mut lines = match &s.dlss {
        Dlss::Active { render, display, quality, preset, quality_overridden, other_instance, paused } => {
            let scale = if display.1 > 0 { render.1 as f32 / display.1 as f32 } else { 0.0 };
            let quality = QUALITY_NAMES.get(*quality as usize).copied().unwrap_or("?");
            let preset = if preset.eq_ignore_ascii_case("default") { "default".into() } else { preset.to_ascii_uppercase() };
            let source = if *quality_overridden { " (override)" } else { "" };
            let other = if *other_instance { format!(" (other instance, output {width}x{height})") } else { String::new() };
            let mut lines = vec![
                Line::new(format!("Render {}x{} -> {}x{} ({scale:.2}x){other}", render.0, render.1, display.0, display.1), WHITE),
                Line::new(format!("DLSS {quality}{source}, preset {preset}"), WHITE),
            ];
            if *paused {
                lines[1].text += ", paused: no 3D frame";
                lines[1].colour = YELLOW;
            }
            lines
        }
        Dlss::Idle(reason) => vec![Line::new(format!("Output {width}x{height}"), WHITE), Line::new(format!("DLSS idle: {reason}"), YELLOW)],
    };
    if s.scale_drifting {
        lines.push(Line::new("Render scale not applied, reopen Settings", YELLOW));
    }
    lines
}

fn frame_generation(s: &Snapshot) -> Line {
    let fg = &s.fg;
    let (state, colour) = if !s.fg_enabled {
        ("FG off".to_string(), WHITE)
    } else if fg.failed {
        ("FG failed, see gi_dlss.log".into(), RED)
    } else if !fg.swap_chain_redirected {
        ("FG off until the game restarts".into(), YELLOW)
    } else if fg.client_override {
        ("FG paused: client override".into(), YELLOW)
    } else if fg.focus_paused {
        ("FG paused: focus".into(), YELLOW)
    } else if let (true, Some(d)) = (fg.dynamic, fg.managed) {
        let (reason, colour) = match d.reason {
            Reason::Holding => ("", WHITE),
            Reason::Trial => (", trial", WHITE),
            Reason::Limited => (if d.bound_by() == "CPU" { ", CPU-limited" } else { ", GPU-limited" }, YELLOW),
            Reason::Frozen => (", paused: menu or no 3D frame", YELLOW),
        };
        (format!("FG Dynamic x{}, render cap {}, target {}{reason}", d.multiplier, rate_text(d.render_cap), rate_text(d.target)), colour)
    } else if fg.dynamic {
        (format!("FG NVIDIA Dynamic x{}", fg.presented_per_rendered.max(1)), WHITE)
    } else if fg.generating {
        (format!("FG fixed x{}", fg.presented_per_rendered.max(2)), WHITE)
    } else {
        ("FG paused: menu or no 3D frame".into(), YELLOW)
    };
    let max = if fg.max_multiplier > 0 { format!("x{}", fg.max_multiplier) } else { "?".into() };
    let unlock = if s.unlock_mfg { "on" } else { "off" };
    Line::new(format!("{state}, max {max}, MFG unlock {unlock}"), colour)
}

/// What gi-dlss Dynamic estimates from, once it has measured anything.
fn dynamic_costs(s: &Snapshot) -> Option<Line> {
    let d = s.fg.managed.filter(|_| s.fg.dynamic)?;
    let known = |ms: f32| if ms > 0.0 { format!("{ms:.1}") } else { "?".into() };
    if d.cpu_ms == 0.0 && d.gpu_ms == 0.0 && d.fg_ms == 0.0 {
        return None;
    }
    let capacity = if d.capacity > 0.0 { format!("{:.0}", d.capacity) } else { "?".into() };
    let text = format!("Dynamic cost cpu {} / gpu {} ms, fg {} ms, est x{} {capacity} fps", known(d.cpu_ms), known(d.gpu_ms), known(d.fg_ms), d.multiplier);
    Some(Line::new(text, GREY))
}

fn reflex(s: &Snapshot) -> Line {
    if s.fg.presented_per_rendered == 0 {
        return Line::new(format!("Reflex {} (D3D11 present, not applied)", s.reflex), GREY);
    }
    let latency = if s.latency_ms > 0.0 { format!("{:.1} ms", s.latency_ms) } else { "?".into() };
    Line::new(format!("Reflex {}, sim start -> GPU end {latency}", s.reflex), WHITE)
}

fn gsync(state: GsyncState) -> &'static str {
    match state {
        GsyncState::Active => "active",
        GsyncState::Inactive => "inactive",
        GsyncState::Unsupported => "unsupported",
        GsyncState::Unknown => "unknown",
        GsyncState::Pending => "checking",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fg() -> FgStatus {
        FgStatus {
            swap_chain_redirected: true,
            generating: true,
            failed: false,
            client_override: false,
            presented_per_rendered: 2,
            max_multiplier: 4,
            dynamic: false,
            dynamic_available: true,
            focus_paused: false,
            managed: None,
        }
    }

    fn active() -> Dlss {
        Dlss::Active {
            render: (1708, 960),
            display: (2560, 1440),
            quality: 1,
            preset: "k".into(),
            quality_overridden: false,
            other_instance: false,
            paused: false,
        }
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            rendered_fps: 60.0,
            frame_ms: 16.667,
            output: (2560, 1440),
            target_fps: Some(120),
            dynamic_target_fps: 138,
            pacing: Pacing::Reflex(8333),
            dlss: active(),
            scale_drifting: false,
            fg: fg(),
            fg_enabled: true,
            unlock_mfg: false,
            reflex: "boost".into(),
            latency_ms: 21.3,
            gsync: GsyncState::Active,
        }
    }

    fn texts(s: &Snapshot) -> Vec<String> {
        lines(s).into_iter().map(|line| line.text).collect()
    }

    #[test]
    fn generating_frame_shows_every_line() {
        let texts = texts(&snapshot());
        assert_eq!(texts[1], "FPS 60.0 (16.67 ms), presented 120.0 (x2)");
        assert_eq!(texts[2], "Target FPS 120, limiter Reflex 8333 us (120.0 fps presented)");
        assert_eq!(texts[3], "Render 1708x960 -> 2560x1440 (0.67x)");
        assert_eq!(texts[4], "DLSS Quality, preset K");
        assert_eq!(texts[5], "FG fixed x2, max x4, MFG unlock off");
        assert_eq!(texts[6], "Reflex boost, sim start -> GPU end 21.3 ms");
        assert_eq!(texts[7], "G-SYNC active");
        assert!(texts.iter().all(|text| text.is_ascii()));
    }

    #[test]
    fn d3d11_present_has_no_presented_rate_or_reflex() {
        let mut s = snapshot();
        s.fg = FgStatus { presented_per_rendered: 0, generating: false, swap_chain_redirected: false, ..fg() };
        s.pacing = Pacing::Unity(60);
        s.dlss = Dlss::Idle("waiting for FSR 2".into());
        let texts = texts(&s);
        assert_eq!(texts[1], "FPS 60.0 (16.67 ms)");
        assert_eq!(texts[2], "Target FPS 120, limiter Unity cap 60");
        assert_eq!(texts[3], "Output 2560x1440");
        assert_eq!(texts[4], "DLSS idle: waiting for FSR 2");
        assert_eq!(texts[5], "FG off until the game restarts, max x4, MFG unlock off");
        assert!(texts[6].ends_with("(D3D11 present, not applied)"));
    }

    #[test]
    fn fps_is_unknown_until_measured_and_x1_presents_add_nothing() {
        let mut s = snapshot();
        s.rendered_fps = 0.0;
        assert_eq!(texts(&s)[1], "FPS --");
        s.rendered_fps = 60.0;
        s.fg = FgStatus { presented_per_rendered: 1, generating: false, ..fg() };
        assert_eq!(texts(&s)[1], "FPS 60.0 (16.67 ms)");
    }

    #[test]
    fn dlss_names_its_own_display_and_a_paused_or_foreign_entry() {
        let mut s = snapshot();
        s.dlss = Dlss::Active {
            render: (1008, 1120),
            display: (2016, 2240),
            quality: 1,
            preset: "k".into(),
            quality_overridden: false,
            other_instance: true,
            paused: true,
        };
        let lines = lines(&s);
        assert_eq!(lines[3].text, "Render 1008x1120 -> 2016x2240 (0.50x) (other instance, output 2560x1440)");
        assert_eq!(lines[4].text, "DLSS Quality, preset K, paused: no 3D frame");
        assert_eq!(lines[4].colour, YELLOW);
    }

    #[test]
    fn frame_generation_names_why_it_pauses() {
        let mut s = snapshot();
        s.fg = FgStatus { focus_paused: true, generating: false, ..fg() };
        assert!(frame_generation(&s).text.starts_with("FG paused: focus"));
        s.fg = FgStatus { client_override: true, generating: false, ..fg() };
        assert!(frame_generation(&s).text.starts_with("FG paused: client override"));
        s.fg = FgStatus { generating: false, ..fg() };
        assert!(frame_generation(&s).text.starts_with("FG paused: menu"));
        s.fg = FgStatus { dynamic: true, presented_per_rendered: 3, ..fg() };
        s.unlock_mfg = true;
        assert_eq!(frame_generation(&s).text, "FG NVIDIA Dynamic x3, max x4, MFG unlock on");
        s.fg_enabled = false;
        assert!(frame_generation(&s).text.starts_with("FG off,"));
    }

    #[test]
    fn gi_dlss_dynamic_shows_its_pick_cap_and_costs() {
        let mut s = snapshot();
        let managed = crate::fg::DynamicStatus {
            multiplier: 2,
            target: 171.0,
            render_cap: 85.5,
            reason: Reason::Holding,
            cpu_ms: 4.12,
            gpu_ms: 0.0,
            fg_ms: 2.3,
            capacity: 98.4,
        };
        s.rendered_fps = 85.5;
        s.fg = FgStatus { dynamic: true, managed: Some(managed), ..fg() };
        let texts = texts(&s);
        assert_eq!(texts[1], "FPS 85.5 (16.67 ms), presented 171.0 (x2)");
        assert!(texts[2].starts_with("Target FPS dynamic 171,"));
        assert_eq!(texts[5], "FG Dynamic x2, render cap 85.5, target 171, max x4, MFG unlock off");
        assert_eq!(texts[6], "Dynamic cost cpu 4.1 / gpu ? ms, fg 2.3 ms, est x2 98 fps");
        s.fg.managed = Some(crate::fg::DynamicStatus { reason: Reason::Limited, multiplier: 3, render_cap: 57.0, ..managed });
        let line = frame_generation(&s);
        assert_eq!((line.text.as_str(), line.colour), ("FG Dynamic x3, render cap 57, target 171, CPU-limited, max x4, MFG unlock off", YELLOW));
        s.fg.managed = Some(crate::fg::DynamicStatus { reason: Reason::Limited, gpu_ms: 9.0, ..managed });
        assert!(frame_generation(&s).text.contains(", GPU-limited,"));
        s.fg.managed = Some(crate::fg::DynamicStatus { cpu_ms: 0.0, fg_ms: 0.0, ..managed });
        assert!(dynamic_costs(&s).is_none());
    }

    #[test]
    fn target_and_limiter_cover_every_case() {
        let mut s = snapshot();
        s.target_fps = None;
        assert_eq!(target(&s), "game");
        s.target_fps = Some(0);
        assert_eq!(target(&s), "unlimited");
        s.fg.dynamic = true;
        assert_eq!(target(&s), "dynamic 138");
        s.dynamic_target_fps = 0;
        assert_eq!(target(&s), "dynamic (refresh)");
        assert_eq!(pacing(Pacing::None), "none");
        assert_eq!(pacing(Pacing::Unity(60)), "Unity cap 60");
        assert_eq!(pacing(Pacing::Reflex(16667)), "Reflex 16667 us (60.0 fps presented)");
    }
}
