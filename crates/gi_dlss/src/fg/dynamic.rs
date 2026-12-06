//! gi-dlss Dynamic: the lowest multiplier that holds the target, rendering capped at target / m.

use std::collections::VecDeque;
use std::time::Duration;

/// Above x2, fewer rendered frames than this cost more in latency than they add in smoothness.
pub const MIN_RENDERED: f32 = 50.0;
const MAX_MULTIPLIER: u32 = 6;
/// The DLSS-G pacer and Reflex re-settle after any change; samples from then would mislead.
const SETTLE: Duration = Duration::from_millis(750);
const RATE_WINDOW: Duration = Duration::from_millis(500);
const RATE_MIN_SPAN: Duration = Duration::from_millis(400);
const PRESENTED_WINDOW: Duration = Duration::from_secs(1);
const COST_WINDOW: Duration = Duration::from_secs(2);
const COST_SAMPLES: usize = 256;
const COST_MIN_SAMPLES: usize = 16;
const SHORT_HOLD: Duration = Duration::from_secs(1);
const STEADY_HOLD: Duration = Duration::from_secs(5);
const TRIAL: Duration = Duration::from_secs(3);
const TRIAL_FAIL: Duration = Duration::from_millis(500);
const TRIAL_FAIL_VSYNC: Duration = Duration::from_millis(250);
const BASE_COOLDOWN: Duration = Duration::from_secs(10);
const MAX_COOLDOWN: Duration = Duration::from_secs(300);
/// A freeze longer than this is a new scene: loading, teleport, a long menu visit.
const SCENE_GAP: Duration = Duration::from_secs(2);
const HITCH: Duration = Duration::from_secs(1);
const OVERLOAD_HOLD: Duration = Duration::from_secs(1);
const LIMITED_NOTE: Duration = Duration::from_secs(30);
const CHECK_AFTER: Duration = Duration::from_secs(2);
/// An upshift this soon after a passed trial counts as that trial failing.
const PASSED_WINDOW: Duration = Duration::from_secs(60);
/// A misread or a lighter moment must not pin the range for the rest of the session.
const CEILING_LIFETIME: Duration = Duration::from_secs(120);
const FG_ALPHA: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// Presented frames a second to hold.
    pub target: f32,
    /// Highest multiplier the settings and the GPU allow.
    pub max_multiplier: u32,
    /// A shortfall under VSync is judder, not a soft dip, so thresholds tighten.
    pub vsync: bool,
}

pub struct Frame {
    pub now: Duration,
    /// Since the previous rendered frame.
    pub interval: Duration,
    /// DLSS-G's numFramesActuallyPresented for this frame, 0 when unknown.
    pub presented: u32,
    /// Frame generation would run: 3D frame, focused, no client override, no status backoff.
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Holding,
    Trial,
    /// Short of the target at the highest multiplier allowed.
    Limited,
    Frozen,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DynamicStatus {
    pub multiplier: u32,
    pub target: f32,
    pub render_cap: f32,
    pub reason: Reason,
    /// p90 milliseconds, 0 while unknown.
    pub cpu_ms: f32,
    pub gpu_ms: f32,
    /// Our D3D12 queue's time at this multiplier, 0 while unmeasured.
    pub fg_ms: f32,
    /// Estimated sustainable rendered rate at this multiplier, 0 while unknown.
    pub capacity: f32,
}

impl DynamicStatus {
    /// "CPU" or "GPU", whichever p90 cost is higher; GPU while unknown.
    pub fn bound_by(&self) -> &'static str {
        if self.cpu_ms > self.gpu_ms { "CPU" } else { "GPU" }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Steady,
    Trial { from: u32, until: Duration },
    Frozen { since: Duration },
}

pub struct Controller {
    multiplier: u32,
    phase: Phase,
    limits: Option<Limits>,
    settle_until: Duration,
    intervals: VecDeque<(Duration, Duration)>,
    presented: VecDeque<(Duration, u32)>,
    cpu: VecDeque<(Duration, u32)>,
    gpu: VecDeque<(Duration, u32)>,
    fg: [Option<f32>; MAX_MULTIPLIER as usize + 1],
    observed: [Option<f32>; MAX_MULTIPLIER as usize + 1],
    ceiling: u32,
    ceiling_until: Duration,
    cooldown: Duration,
    next_trial: Duration,
    short_since: Option<Duration>,
    steady_since: Option<Duration>,
    fail_since: Option<Duration>,
    overload_since: Option<Duration>,
    passed: Option<(Duration, Option<f32>)>,
    limited: bool,
    limited_noted: Option<Duration>,
    check: Option<(Duration, u32, u32)>,
}

/// Seeded FG cost in us: NVIDIA's 1440p table scaled up for Ada, 1 ms per extra generated frame.
fn seeded_fg(multiplier: u32) -> f32 {
    if multiplier <= 1 { 0.0 } else { 2000.0 + 1000.0 * (multiplier - 2) as f32 }
}

/// Share of the render cap a trial must hold; x1's sits above its 0.92 shortfall.
fn trial_floor(multiplier: u32) -> f32 {
    if multiplier == 1 { 0.98 } else { 0.95 }
}

fn p90(samples: &VecDeque<(Duration, u32)>) -> Option<f32> {
    if samples.len() < COST_MIN_SAMPLES {
        return None;
    }
    let mut values: Vec<u32> = samples.iter().map(|&(_, us)| us).collect();
    values.sort_unstable();
    Some(values[(values.len() * 9 / 10).min(values.len() - 1)] as f32)
}

fn push_cost(samples: &mut VecDeque<(Duration, u32)>, now: Duration, us: u32) {
    samples.push_back((now, us));
    while samples.len() > COST_SAMPLES || samples.front().is_some_and(|&(at, _)| now.saturating_sub(at) > COST_WINDOW) {
        samples.pop_front();
    }
}

fn ms(us: Option<f32>) -> f32 {
    us.map_or(0.0, |us| us / 1000.0)
}

/// "85.5", "90" for a whole rate, "?" while unknown.
pub fn rate_text(fps: f32) -> String {
    if fps <= 0.0 {
        return "?".into();
    }
    if (fps - fps.round()).abs() < 0.05 { format!("{}", fps.round()) } else { format!("{fps:.1}") }
}

impl Default for Controller {
    fn default() -> Self {
        Self::new()
    }
}

impl Controller {
    pub fn new() -> Self {
        Controller {
            multiplier: 2,
            phase: Phase::Steady,
            limits: None,
            settle_until: Duration::ZERO,
            intervals: VecDeque::new(),
            presented: VecDeque::new(),
            cpu: VecDeque::new(),
            gpu: VecDeque::new(),
            fg: [None; MAX_MULTIPLIER as usize + 1],
            observed: [None; MAX_MULTIPLIER as usize + 1],
            ceiling: MAX_MULTIPLIER,
            ceiling_until: Duration::ZERO,
            cooldown: BASE_COOLDOWN,
            next_trial: Duration::ZERO,
            short_since: None,
            steady_since: None,
            fail_since: None,
            overload_since: None,
            passed: None,
            limited: false,
            limited_noted: None,
            check: None,
        }
    }

    pub fn multiplier(&self) -> u32 {
        self.multiplier
    }

    pub fn reason(&self) -> Reason {
        match self.phase {
            Phase::Frozen { .. } => Reason::Frozen,
            Phase::Trial { .. } => Reason::Trial,
            Phase::Steady if self.limited => Reason::Limited,
            Phase::Steady => Reason::Holding,
        }
    }

    pub fn status(&self) -> DynamicStatus {
        let target = self.limits.map_or(0.0, |limits| limits.target);
        DynamicStatus {
            multiplier: self.multiplier,
            target,
            render_cap: target / self.multiplier as f32,
            reason: self.reason(),
            cpu_ms: ms(p90(&self.cpu)),
            gpu_ms: ms(p90(&self.gpu)),
            fg_ms: ms(self.fg[self.multiplier as usize]),
            capacity: self.estimate(self.multiplier).unwrap_or(0.0),
        }
    }

    fn sampling(&self, now: Duration) -> bool {
        now >= self.settle_until && !matches!(self.phase, Phase::Frozen { .. })
    }

    /// Reflex: the game's CPU time from simulation start to its Present reaching us.
    pub fn add_cpu(&mut self, now: Duration, us: u32) {
        if self.sampling(now) {
            push_cost(&mut self.cpu, now, us);
        }
    }

    /// The game's D3D11 span from our timestamps, an upper bound on its GPU time.
    pub fn add_gpu(&mut self, now: Duration, us: u32) {
        if self.sampling(now) {
            push_cost(&mut self.gpu, now, us);
        }
    }

    /// Reflex GPU time on our D3D12 queue: the copy, plus DLSS-G while generating.
    pub fn add_fg(&mut self, now: Duration, us: u32) {
        if self.sampling(now) {
            let slot = &mut self.fg[self.multiplier as usize];
            *slot = Some(slot.map_or(us as f32, |old| old + (us as f32 - old) * FG_ALPHA));
        }
    }

    /// Render size changed: FG cost scales with it and the game's cost changed too.
    pub fn inputs_changed(&mut self) {
        self.cpu.clear();
        self.gpu.clear();
        self.fg = [None; MAX_MULTIPLIER as usize + 1];
    }

    fn top(&self, limits: Limits) -> u32 {
        let mut top = limits.max_multiplier.clamp(1, MAX_MULTIPLIER);
        if limits.vsync {
            // DLSS-G guide 22.7: x4 is the most 60 Hz takes, x5 at 75 Hz.
            top = top.min((limits.target / 15.0) as u32);
        }
        // x2 only runs when native misses the target, so the floor never takes it away.
        let floor = ((limits.target / MIN_RENDERED) as u32).max(2);
        top.min(floor).min(self.ceiling).max(1)
    }

    /// Measured where both ends are; None when it is under half the seed (Reflex missing DLSS-G).
    fn measured_delta(&self, from: u32, to: u32) -> Option<f32> {
        let measured = |m: u32| self.fg[m as usize].or((m == 1).then_some(0.0));
        let delta = measured(to)? - measured(from)?;
        (delta.abs() >= 0.5 * (seeded_fg(to) - seeded_fg(from)).abs()).then_some(delta)
    }

    fn fg_delta(&self, from: u32, to: u32) -> f32 {
        self.measured_delta(from, to).unwrap_or_else(|| seeded_fg(to) - seeded_fg(from))
    }

    /// Worst of CPU and GPU at this multiplier; the D3D11 span already includes FG contention.
    fn busy(&self) -> Option<f32> {
        match (p90(&self.cpu), p90(&self.gpu)) {
            (Some(cpu), Some(gpu)) => Some(cpu.max(gpu)),
            (cpu, gpu) => cpu.or(gpu),
        }
    }

    /// Sustainable rendered rate at `to`, relative to what the current multiplier costs.
    fn estimate(&self, to: u32) -> Option<f32> {
        let cost = self.busy()? + self.fg_delta(self.multiplier, to);
        Some(1e6 / cost.max(1000.0))
    }

    /// Rendered rate at `to` from a rate observed while bound at the current multiplier.
    fn predict(&self, rate: f32, to: u32) -> f32 {
        1e6 / (1e6 / rate + self.fg_delta(self.multiplier, to)).max(1000.0)
    }

    fn rate(&self) -> Option<f32> {
        let span: Duration = self.intervals.iter().map(|&(_, interval)| interval).sum();
        if span < RATE_MIN_SPAN {
            return None;
        }
        let mut values: Vec<Duration> = self.intervals.iter().map(|&(_, interval)| interval).collect();
        values.sort_unstable();
        let median = values[values.len() / 2].as_secs_f32();
        (median > 0.0).then(|| 1.0 / median)
    }

    fn presented_ratio(&self) -> Option<f32> {
        let known: Vec<u32> = self.presented.iter().map(|&(_, n)| n).filter(|&n| n > 0).collect();
        (known.len() >= 10).then(|| known.iter().sum::<u32>() as f32 / known.len() as f32)
    }

    fn settle(&mut self, now: Duration) {
        self.settle_until = now + SETTLE;
        self.intervals.clear();
        self.presented.clear();
        self.short_since = None;
        self.steady_since = None;
        self.fail_since = None;
        self.overload_since = None;
    }

    fn set(&mut self, now: Duration, multiplier: u32) {
        if multiplier != self.multiplier {
            self.check = Some((now + SETTLE + CHECK_AFTER, self.multiplier, multiplier));
            self.multiplier = multiplier;
            // Costs measured at another multiplier never mix with this one's.
            self.cpu.clear();
            self.gpu.clear();
        }
        self.limited = false;
        self.settle(now);
    }

    fn new_scene(&mut self) {
        self.cpu.clear();
        self.gpu.clear();
        self.observed = [None; MAX_MULTIPLIER as usize + 1];
        self.ceiling = MAX_MULTIPLIER;
        self.passed = None;
    }

    fn freeze(&mut self, now: Duration) -> Option<String> {
        let note = match self.phase {
            Phase::Frozen { .. } => return None,
            Phase::Trial { from, .. } => {
                self.multiplier = from;
                self.cpu.clear();
                self.gpu.clear();
                Some(format!("trial aborted, back to x{from}"))
            }
            Phase::Steady => None,
        };
        self.phase = Phase::Frozen { since: now };
        self.limited = false;
        self.settle(now);
        note
    }

    fn retarget(&mut self, now: Duration, limits: Limits) -> String {
        self.cooldown = BASE_COOLDOWN;
        self.next_trial = now + BASE_COOLDOWN;
        self.ceiling = MAX_MULTIPLIER;
        self.observed = [None; MAX_MULTIPLIER as usize + 1];
        self.passed = None;
        self.phase = Phase::Steady;
        let top = self.top(limits);
        let first = self.limits.is_none();
        let picked = (1..=top).find(|&m| self.estimate(m).is_some_and(|c| c >= 1.1 * limits.target / m as f32));
        let multiplier = match picked {
            Some(m) => m,
            None if first || self.busy().is_none() => 2.min(top),
            None => top,
        };
        self.set(now, multiplier);
        let sync = if limits.vsync { "vsync" } else { "rate" };
        format!("target {} ({sync}), x1..x{top}, starting at x{multiplier}", rate_text(limits.target))
    }

    fn costs_text(&self) -> String {
        let mut parts = Vec::new();
        if let Some(cpu) = p90(&self.cpu) {
            parts.push(format!("cpu {:.1}", cpu / 1000.0));
        }
        if let Some(gpu) = p90(&self.gpu) {
            parts.push(format!("gpu {:.1}", gpu / 1000.0));
        }
        if let Some(fg) = self.fg[self.multiplier as usize] {
            parts.push(format!("fg {:.1}", fg / 1000.0));
        }
        if parts.is_empty() { "no cost samples".into() } else { format!("{} ms", parts.join(" ")) }
    }

    /// One line for the periodic log.
    pub fn summary(&self) -> String {
        let target = self.limits.map_or(0.0, |limits| limits.target);
        let rate = self.rate().map_or("--".into(), |rate| format!("{rate:.1}"));
        let fg: Vec<String> = (1..=MAX_MULTIPLIER)
            .filter_map(|m| self.fg[m as usize].map(|us| format!("x{m} {:.1}", us / 1000.0)))
            .collect();
        let capacity: Vec<String> = (1..=MAX_MULTIPLIER)
            .filter_map(|m| self.estimate(m).filter(|_| self.limits.is_some_and(|limits| m <= self.top(limits))).map(|c| format!("x{m} {c:.0}")))
            .collect();
        let m = self.multiplier;
        let seeded = m > 1 && self.fg[m as usize].is_some() && self.measured_delta(1, m).is_none();
        let seeded = if seeded { " (seeded, Reflex GPU time misses DLSS-G)" } else { "" };
        format!(
            "x{} {:?}, target {}, render cap {}, rendered {rate}, {}, fg ms [{}]{seeded}, est fps [{}], cooldown {} s",
            self.multiplier,
            self.reason(),
            rate_text(target),
            rate_text(target / self.multiplier as f32),
            self.costs_text(),
            fg.join(", "),
            capacity.join(", "),
            self.cooldown.as_secs()
        )
    }

    /// Dynamic is not pacing this frame (fixed mode, client override): hold everything still.
    pub fn pause(&mut self, now: Duration) -> Option<String> {
        self.freeze(now)
    }

    /// Feeds one rendered frame; returns a line worth logging when something changed.
    pub fn update(&mut self, frame: &Frame, limits: Limits) -> Option<String> {
        let now = frame.now;
        if !frame.active || limits.target <= 0.0 {
            return self.freeze(now);
        }
        let mut notes = Vec::new();
        if let Phase::Frozen { since } = self.phase {
            self.phase = Phase::Steady;
            if now.saturating_sub(since) >= SCENE_GAP {
                self.new_scene();
                notes.push(format!("resumed after {:.1} s, new scene", now.saturating_sub(since).as_secs_f32()));
            }
            self.settle(now);
        } else if frame.interval >= HITCH {
            self.settle(now);
        }
        if self.limits.is_none_or(|old| (old.target - limits.target).abs() >= 0.5 || old.vsync != limits.vsync) {
            notes.push(self.retarget(now, limits));
        }
        self.limits = Some(limits);
        if self.ceiling < MAX_MULTIPLIER && now >= self.ceiling_until {
            notes.push(format!("ceiling x{} expired", self.ceiling));
            self.ceiling = MAX_MULTIPLIER;
        }
        let top = self.top(limits);
        if self.multiplier > top {
            let from = self.multiplier;
            if let Phase::Trial { .. } = self.phase {
                self.phase = Phase::Steady;
            }
            self.set(now, top);
            notes.push(format!("x{from} -> x{top}, the most allowed now"));
        }
        if now >= self.settle_until {
            self.intervals.push_back((now, frame.interval));
            self.intervals.retain(|&(at, _)| now.saturating_sub(at) <= RATE_WINDOW);
            self.presented.push_back((now, frame.presented));
            self.presented.retain(|&(at, _)| now.saturating_sub(at) <= PRESENTED_WINDOW);
            if let Some(note) = self.decide(now, limits) {
                notes.push(note);
            }
        }
        (!notes.is_empty()).then(|| notes.join("; "))
    }

    fn decide(&mut self, now: Duration, limits: Limits) -> Option<String> {
        let rate = self.rate()?;
        let m = self.multiplier;
        if let Some((_, from, to)) = self.check.filter(|&(at, ..)| now >= at) {
            self.check = None;
            let ratio = self.presented_ratio().map_or("?".into(), |ratio| format!("{ratio:.2}"));
            // Reflex measured counting presented frames at x2 only; x3+ is an assumption.
            let over = if rate > 1.2 * limits.target / to as f32 { ", above the render cap: Reflex is not counting presented frames here" } else { "" };
            return Some(format!("x{from} -> x{to} settled: rendered {rate:.1}, presented x{ratio}{over}"));
        }
        let cap = limits.target / m as f32;
        if let Phase::Trial { from, until } = self.phase {
            return self.judge_trial(now, limits, rate, cap, from, until);
        }
        if m >= 2
            && let Some(ratio) = self.presented_ratio()
        {
            if ratio < m as f32 - 0.3 {
                let since = *self.overload_since.get_or_insert(now);
                if now - since >= OVERLOAD_HOLD {
                    self.ceiling = m - 1;
                    self.ceiling_until = now + CEILING_LIFETIME;
                    self.set(now, m - 1);
                    return Some(format!("DLSS-G presents x{ratio:.2} of x{m}, at most x{} for up to 2 min", m - 1));
                }
            } else {
                self.overload_since = None;
            }
        }
        // x1 gets a dead band under its trial floor, or it would swap with x2 as native wanders.
        let short_at = if limits.vsync { 0.95 } else if m == 1 { 0.92 } else { 0.85 } * limits.target;
        if (rate * m as f32) < short_at {
            self.steady_since = None;
            let since = *self.short_since.get_or_insert(now);
            if now - since < SHORT_HOLD {
                return None;
            }
            return self.short(now, limits, rate, short_at);
        }
        self.short_since = None;
        self.limited = false;
        if rate >= 0.95 * cap {
            self.steady_since.get_or_insert(now);
        } else {
            self.steady_since = None;
        }
        let steady = self.steady_since.is_some_and(|since| now - since >= STEADY_HOLD);
        if m > 1 && steady && now >= self.next_trial && self.trial_allowed(limits) {
            let estimate = self.estimate(m - 1).map_or("no estimate".into(), |c| format!("est {c:.0} fps"));
            self.phase = Phase::Trial { from: m, until: now + SETTLE + TRIAL };
            self.set(now, m - 1);
            return Some(format!("trial x{m} -> x{} ({estimate}, needs {:.1}; cooldown {} s)", m - 1, limits.target / (m - 1) as f32, self.cooldown.as_secs()));
        }
        None
    }

    fn judge_trial(&mut self, now: Duration, limits: Limits, rate: f32, cap: f32, from: u32, until: Duration) -> Option<String> {
        let m = self.multiplier;
        let floor = trial_floor(m) * cap;
        if rate < floor {
            let since = *self.fail_since.get_or_insert(now);
            let hold = if limits.vsync { TRIAL_FAIL_VSYNC } else { TRIAL_FAIL };
            if now - since < hold {
                return None;
            }
            self.cooldown = (self.cooldown * 2).min(MAX_COOLDOWN);
            self.next_trial = now + self.cooldown;
            self.phase = Phase::Steady;
            self.set(now, from);
            return Some(format!(
                "trial x{m} failed (rendered {rate:.1} < {floor:.1}), back to x{from}, next try in {} s",
                self.cooldown.as_secs()
            ));
        }
        self.fail_since = None;
        if now < until {
            return None;
        }
        self.phase = Phase::Steady;
        self.cooldown = BASE_COOLDOWN;
        self.next_trial = now + BASE_COOLDOWN;
        self.passed = Some((now, self.busy()));
        Some(format!("trial x{m} passed (rendered {rate:.1}), keeping it"))
    }

    fn short(&mut self, now: Duration, limits: Limits, rate: f32, short_at: f32) -> Option<String> {
        let m = self.multiplier;
        self.observed[m as usize] = Some(rate);
        let top = self.top(limits);
        let to = (m + 1..=top).find(|&to| self.predict(rate, to) >= 1.1 * limits.target / to as f32).unwrap_or(top);
        if to > m {
            // Content that got heavier does not count against the trial that passed before it.
            if let Some((at, then)) = self.passed.take()
                && now - at < PASSED_WINDOW
                && !matches!((then, self.busy()), (Some(then), Some(busy)) if busy > 1.1 * then)
            {
                self.cooldown = (self.cooldown * 2).min(MAX_COOLDOWN);
                self.next_trial = now + self.cooldown;
            }
            let reason = format!("rendered {rate:.1} < {:.1} for 1.0 s; {}", short_at / m as f32, self.costs_text());
            let predicted = self.predict(rate, to);
            self.set(now, to);
            return Some(format!("x{m} -> x{to} ({reason}; est x{to} {predicted:.0} fps)"));
        }
        let native = self.observed[1].unwrap_or_else(|| self.predict(rate, 1));
        if m > 1 && native >= 0.8 * rate * m as f32 {
            self.ceiling = 1;
            self.ceiling_until = now + CEILING_LIFETIME;
            self.set(now, 1);
            return Some(format!("x{m} only reaches {:.1}, native {native:.1} is close: x1 for up to 2 min", rate * m as f32));
        }
        self.limited = true;
        if self.limited_noted.is_some_and(|at| now - at < LIMITED_NOTE) {
            return None;
        }
        self.limited_noted = Some(now);
        let bound = self.status().bound_by();
        Some(format!("{bound}-limited at x{m}: rendered {rate:.1}, presented {:.1} of {}", rate * m as f32, rate_text(limits.target)))
    }

    /// The estimate reads high, so it only vetoes; VSync judders on a miss, so there it must agree.
    fn trial_allowed(&self, limits: Limits) -> bool {
        let to = self.multiplier - 1;
        let needed = limits.target / to as f32;
        match self.estimate(to) {
            None => true,
            Some(capacity) if limits.vsync => capacity >= 1.25 * needed,
            Some(capacity) => capacity >= 0.9 * needed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VRR: Limits = Limits { target: 171.0, max_multiplier: 6, vsync: false };

    struct Sim {
        c: Controller,
        now: Duration,
        notes: Vec<String>,
        /// Reflex GPU time on our queue per multiplier, fed every frame.
        fg: Option<fn(u32) -> u32>,
    }

    impl Sim {
        fn new() -> Self {
            Sim { c: Controller::new(), now: Duration::from_secs(1), notes: Vec::new(), fg: None }
        }

        /// Renders at min(capacity, target / m) for `secs`, DLSS-G presenting `presented(m)`.
        fn run_with(&mut self, secs: f32, limits: Limits, active: bool, capacity: &dyn Fn(u32) -> f32, presented: &dyn Fn(u32) -> u32) {
            let end = self.now + Duration::from_secs_f32(secs);
            while self.now < end {
                let m = self.c.multiplier();
                let rate = capacity(m).min(limits.target / m as f32);
                let interval = Duration::from_secs_f32(1.0 / rate);
                self.now += interval;
                if let Some(fg) = self.fg {
                    self.c.add_fg(self.now, fg(m));
                }
                let frame = Frame { now: self.now, interval, presented: presented(m), active };
                if let Some(note) = self.c.update(&frame, limits) {
                    self.notes.push(note);
                }
            }
        }

        fn run(&mut self, secs: f32, limits: Limits, capacity: &dyn Fn(u32) -> f32) {
            self.run_with(secs, limits, true, capacity, &|m| m);
        }
    }

    /// Native rate `fps`, each generated frame costing the seeded GPU time.
    fn native(fps: f32) -> impl Fn(u32) -> f32 {
        move |m| 1e6 / (1e6 / fps + seeded_fg(m))
    }

    #[test]
    fn a_120_fps_gpu_holds_171_at_x2_with_a_render_cap_of_85_5() {
        let mut sim = Sim::new();
        sim.run(40.0, VRR, &native(120.0));
        assert_eq!(sim.c.multiplier(), 2);
        assert_eq!(sim.c.status().render_cap, 85.5);
        assert!(sim.notes[0].starts_with("target 171 (rate), x1..x3, starting at x2"), "{:?}", sim.notes);
        assert!(sim.notes.iter().any(|note| note.starts_with("trial x2 -> x1")));
        assert!(sim.notes.iter().any(|note| note.starts_with("trial x1 failed")));
    }

    #[test]
    fn native_at_the_target_needs_no_frame_generation() {
        let mut sim = Sim::new();
        sim.run(30.0, VRR, &native(200.0));
        assert_eq!(sim.c.multiplier(), 1);
        assert_eq!(sim.c.cooldown, BASE_COOLDOWN);
        assert!(sim.notes.iter().any(|note| note.starts_with("trial x1 passed")), "{:?}", sim.notes);
    }

    #[test]
    fn a_heavier_scene_upshifts_within_seconds_and_can_skip_a_level() {
        let limits = Limits { target: 240.0, max_multiplier: 6, vsync: false };
        let mut sim = Sim::new();
        sim.run(4.0, limits, &native(150.0));
        assert_eq!(sim.c.multiplier(), 2);
        sim.run(3.0, limits, &native(70.0));
        assert_eq!(sim.c.multiplier(), 4);
        assert!(sim.notes.iter().any(|note| note.starts_with("x2 -> x4 (rendered")), "{:?}", sim.notes);
    }

    #[test]
    fn failed_trials_back_off_exponentially_up_to_five_minutes() {
        let mut sim = Sim::new();
        let mut cooldowns = Vec::new();
        for _ in 0..8 {
            let before = sim.notes.len();
            while !sim.notes[before..].iter().any(|note| note.starts_with("trial x1 failed")) {
                sim.run(1.0, VRR, &native(120.0));
            }
            cooldowns.push(sim.c.cooldown.as_secs());
        }
        assert_eq!(cooldowns, [20, 40, 80, 160, 300, 300, 300, 300]);
        assert_eq!(sim.c.multiplier(), 2);
    }

    #[test]
    fn freezing_keeps_the_multiplier_and_a_long_one_starts_a_new_scene() {
        let mut sim = Sim::new();
        sim.run(3.0, VRR, &native(120.0));
        for t in 0..40 {
            sim.c.add_cpu(sim.now + Duration::from_millis(t), 4000);
        }
        assert!(p90(&sim.c.cpu).is_some());
        sim.run_with(1.0, VRR, false, &native(120.0), &|m| m);
        assert_eq!((sim.c.multiplier(), sim.c.reason()), (2, Reason::Frozen));
        assert!(p90(&sim.c.cpu).is_some());
        sim.run_with(2.0, VRR, false, &native(120.0), &|m| m);
        sim.run(1.0, VRR, &native(120.0));
        assert_eq!(sim.c.multiplier(), 2);
        assert!(p90(&sim.c.cpu).is_none());
        assert!(sim.notes.iter().any(|note| note.starts_with("resumed after 3.0 s, new scene")), "{:?}", sim.notes);
    }

    #[test]
    fn a_freeze_aborts_a_trial_without_counting_it() {
        let mut sim = Sim::new();
        while sim.c.reason() != Reason::Trial {
            sim.run(0.05, VRR, &native(120.0));
        }
        sim.run_with(0.5, VRR, false, &native(120.0), &|m| m);
        assert_eq!((sim.c.multiplier(), sim.c.cooldown), (2, BASE_COOLDOWN));
        assert!(sim.notes.last().unwrap().starts_with("trial aborted, back to x2"));
    }

    #[test]
    fn a_game_cap_settles_on_the_multiplier_that_fits_under_it() {
        let mut sim = Sim::new();
        sim.run(60.0, VRR, &|_| 60.0);
        assert_eq!(sim.c.multiplier(), 3);
        assert!(sim.c.cooldown > BASE_COOLDOWN);
    }

    #[test]
    fn a_new_target_retargets_at_once() {
        let mut sim = Sim::new();
        sim.run(3.0, VRR, &native(60.0));
        assert_eq!(sim.c.multiplier(), 3);
        let lower = Limits { target: 100.0, ..VRR };
        sim.run(0.1, lower, &native(60.0));
        assert_eq!(sim.c.multiplier(), 2);
        assert_eq!(sim.c.next_trial, sim.c.settle_until - SETTLE + BASE_COOLDOWN);
        assert!(sim.notes.iter().any(|note| note.starts_with("target 100 (rate), x1..x2")), "{:?}", sim.notes);
    }

    #[test]
    fn the_range_respects_the_rendered_floor_vsync_and_the_ceiling() {
        let mut c = Controller::new();
        assert_eq!(c.top(VRR), 3);
        assert_eq!(c.top(Limits { target: 60.0, ..VRR }), 2);
        assert_eq!(c.top(Limits { target: 60.0, max_multiplier: 6, vsync: true }), 2);
        assert_eq!(c.top(Limits { target: 60.0, max_multiplier: 1, vsync: false }), 1);
        assert_eq!(c.top(Limits { target: 300.0, ..VRR }), 6);
        assert_eq!(c.top(Limits { target: 300.0, max_multiplier: 2, vsync: false }), 2);
        assert_eq!(c.top(Limits { target: 240.0, max_multiplier: 6, vsync: true }), 4);
        c.ceiling = 2;
        assert_eq!(c.top(Limits { target: 300.0, ..VRR }), 2);
    }

    #[test]
    fn vsync_upshifts_on_a_shortfall_vrr_accepts() {
        // x2 at 77 rendered presents 154: 90% of 171.
        let capacity = |m: u32| if m == 2 { 77.0 } else { 60.0 * m as f32 };
        let mut vrr = Sim::new();
        vrr.run(4.0, VRR, &capacity);
        assert_eq!(vrr.c.multiplier(), 2);
        let mut vsync = Sim::new();
        vsync.run(4.0, Limits { vsync: true, ..VRR }, &capacity);
        assert_eq!(vsync.c.multiplier(), 3);
    }

    #[test]
    fn dropped_generated_frames_lower_the_multiplier_and_cap_it() {
        let limits = Limits { target: 240.0, max_multiplier: 6, vsync: false };
        let mut sim = Sim::new();
        sim.run(3.0, limits, &native(70.0));
        assert_eq!(sim.c.multiplier(), 4);
        sim.run_with(3.0, limits, true, &native(70.0), &|m| if m == 4 { 3 } else { m });
        assert_eq!((sim.c.multiplier(), sim.c.ceiling), (3, 3));
    }

    #[test]
    fn frame_generation_that_barely_helps_falls_back_to_native() {
        // Native 100 fps, generated frames so costly that x3 only presents 115.
        fn fg(m: u32) -> u32 {
            [0, 0, 10_000, 16_000][m as usize]
        }
        let capacity = |m: u32| 1e6 / (10_000.0 + fg(m) as f32);
        let mut sim = Sim { fg: Some(fg), ..Sim::new() };
        sim.run(10.0, VRR, &capacity);
        assert!(sim.notes.iter().any(|note| note.starts_with("x3 only reaches 115.")), "{:?}", sim.notes);
        assert_eq!(sim.c.multiplier(), 1);
        assert_eq!(sim.c.ceiling, 1);
    }

    #[test]
    fn upshift_right_after_a_passed_trial_counts_as_a_failure() {
        let mut sim = Sim::new();
        sim.run(20.0, VRR, &native(200.0));
        assert_eq!(sim.c.multiplier(), 1);
        sim.run(2.0, VRR, &native(120.0));
        assert_eq!(sim.c.multiplier(), 2);
        assert_eq!(sim.c.cooldown, BASE_COOLDOWN * 2);
    }

    #[test]
    fn native_wandering_under_the_target_keeps_x1() {
        let mut sim = Sim::new();
        sim.run(20.0, VRR, &native(170.0));
        assert_eq!(sim.c.multiplier(), 1);
        let before = sim.notes.len();
        sim.run(30.0, VRR, &native(160.0));
        assert_eq!(sim.c.multiplier(), 1, "{:?}", &sim.notes[before..]);
    }

    #[test]
    fn native_just_under_the_target_does_not_pass_an_x1_trial() {
        let mut sim = Sim::new();
        sim.run(20.0, VRR, &native(165.0));
        assert_eq!(sim.c.multiplier(), 2);
        assert!(sim.notes.iter().any(|note| note.starts_with("trial x1 failed")), "{:?}", sim.notes);
    }

    #[test]
    fn pausing_mid_trial_reverts_and_drops_its_costs() {
        let mut sim = Sim::new();
        while sim.c.reason() != Reason::Trial {
            sim.run(0.05, VRR, &native(120.0));
        }
        for t in 0..40 {
            sim.c.add_cpu(sim.now + Duration::from_millis(t), 4000);
        }
        assert!(sim.c.pause(sim.now).unwrap().starts_with("trial aborted, back to x2"));
        assert_eq!((sim.c.multiplier(), sim.c.reason()), (2, Reason::Frozen));
        assert!(p90(&sim.c.cpu).is_none());
        assert_eq!(sim.c.pause(sim.now), None);
    }

    #[test]
    fn a_ceiling_expires() {
        fn fg(m: u32) -> u32 {
            [0, 0, 10_000, 16_000][m as usize]
        }
        let capacity = |m: u32| 1e6 / (10_000.0 + fg(m) as f32);
        let mut sim = Sim { fg: Some(fg), ..Sim::new() };
        sim.run(10.0, VRR, &capacity);
        assert_eq!(sim.c.ceiling, 1);
        sim.run(CEILING_LIFETIME.as_secs_f32(), VRR, &capacity);
        assert!(sim.notes.iter().any(|note| note == "ceiling x1 expired" || note.starts_with("ceiling x1 expired;")), "{:?}", sim.notes);
    }

    #[test]
    fn fg_cost_that_misses_dlss_g_falls_back_to_the_seed() {
        let mut c = Controller::new();
        c.fg[1] = Some(300.0);
        c.fg[2] = Some(320.0);
        assert_eq!(c.fg_delta(2, 1), -2000.0);
        c.fg[2] = Some(2500.0);
        assert_eq!(c.fg_delta(2, 1), -2200.0);
        assert_eq!(c.fg_delta(2, 2), 0.0);
    }

    #[test]
    fn the_limiter_is_the_higher_cost() {
        let status = DynamicStatus { multiplier: 3, target: 171.0, render_cap: 57.0, reason: Reason::Limited, cpu_ms: 9.0, gpu_ms: 7.0, fg_ms: 0.0, capacity: 0.0 };
        assert_eq!(status.bound_by(), "CPU");
        assert_eq!(DynamicStatus { gpu_ms: 12.0, ..status }.bound_by(), "GPU");
        assert_eq!(DynamicStatus { cpu_ms: 0.0, gpu_ms: 0.0, ..status }.bound_by(), "GPU");
    }

    #[test]
    fn rates_print_short() {
        assert_eq!(rate_text(85.5), "85.5");
        assert_eq!(rate_text(90.0), "90");
        assert_eq!(rate_text(57.0), "57");
        assert_eq!(rate_text(56.99), "57");
        assert_eq!(rate_text(0.0), "?");
    }
}
