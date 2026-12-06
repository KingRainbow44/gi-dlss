//! The game's Anti-Aliasing: FSR 2 with its row hidden while DLSS runs, put back when it stops.

use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, TryLockError};

use super::{offsets, read};
use crate::config::Config;
use crate::il2cpp::{self, Obj, game_object, list_items};
use crate::render_scale::Types;

const MAX_FAILURES: u32 = 3;
const TABLE: &str = "general";
const KEY: &str = "saved_anti_aliasing";

type IndexFn = unsafe extern "C-unwind" fn(i32, i32, *const c_void) -> i32;
type HandlerFn = unsafe extern "C-unwind" fn(*mut c_void, i32, i32, *const c_void);

static BINDING: OnceLock<Binding> = OnceLock::new();
/// Switch and restore errors; row errors count apart so a cosmetic one never blocks a restore.
static FAILURES: AtomicU32 = AtomicU32::new(0);
static ROW_FAILURES: AtomicU32 = AtomicU32::new(0);
/// Set by an error, cleared by the next Graphics build or ClosePage: one try per visit.
static PAUSED: AtomicBool = AtomicBool::new(false);
static TICKING: AtomicBool = AtomicBool::new(false);
static LOGGED_HIDDEN: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<State> = Mutex::new(State { row: Obj(null_mut()), hidden: Obj(null_mut()), was_active: true, label: None });

struct Binding {
    index: usize,
    /// The hooked value-changed handler, entered like a click would.
    handler: usize,
}

struct State {
    /// The pooled row the game last filled as Anti-Aliasing.
    row: Obj,
    /// The row we hid; only this one is shown again.
    hidden: Obj,
    was_active: bool,
    /// Its label when filled; another one means another tab took the pooled row.
    label: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Keep,
    /// Remember the game's value, then pick FSR 2.
    Switch { previous: i32 },
    Restore(i32),
    /// The remembered value no longer applies: a saved FSR 2, or something else changed it.
    Forget,
}

/// What DLSS does with the game's Anti-Aliasing value; `saved` is what it replaced earlier.
fn step(dlss: bool, current: i32, fsr2: i32, saved: Option<i32>) -> Step {
    match saved {
        _ if dlss && current != fsr2 => Step::Switch { previous: current },
        _ if dlss => Step::Keep,
        Some(value) if current == fsr2 && value != fsr2 => Step::Restore(value),
        Some(_) => Step::Forget,
        None => Step::Keep,
    }
}

/// DLSS needs the game's FSR 2 pass to replace, so it owns Anti-Aliasing exactly while it can run.
fn dlss_on(config: &Config, available: bool) -> bool {
    config.general.enabled && config.upscaler.enabled && available
}

/// After render_scale::install: rides on its AA read, so any missing piece leaves the row alone.
pub(super) fn install(handler: usize) {
    if crate::render_scale::types().is_none() {
        return crate::warn!("anti-aliasing: off (no anti-aliasing read)");
    }
    match crate::engine::bind_setting_index() {
        Ok(index) => {
            let _ = BINDING.set(Binding { index, handler });
            crate::info!("anti-aliasing: FSR 2 while DLSS runs");
        }
        Err(error) => crate::warn!("anti-aliasing: off ({error})"),
    }
}

/// Whether gi-dlss still sets Anti-Aliasing itself.
pub(super) fn working() -> bool {
    BINDING.get().is_some() && FAILURES.load(Ordering::Relaxed) < MAX_FAILURES
}

/// The row stays hidden only while the switch held: a failed one leaves it to the user.
fn locked() -> bool {
    working() && dlss_on(&crate::config::get(), crate::sr::is_available()) && crate::render_scale::aa_fsr2() == Some(true)
}

/// Off Graphics, the handler's ctx+0x308/0x358 rows may be pooled rows another tab now owns.
fn on_graphics(ctx: Obj) -> bool {
    read::<i32>(ctx, offsets().context_selected_tab) == offsets().graphics_tab_index as i32
}

/// Runs after the game fills any Custom graphics dropdown.
pub(super) fn bound(row: Obj, kind: i32) {
    let Some(types) = crate::render_scale::types().filter(|_| BINDING.get().is_some()) else { return };
    shielded(|state| {
        if kind != types.anti_aliasing {
            if state.row == row {
                state.row = Obj::default();
            }
            return if state.hidden == row { reveal(state) } else { Ok(()) };
        }
        state.row = row;
        state.label = description(row);
        sync(state)
    });
}

/// Every UpdateView, after the DLSS rows saved a pick: switches or restores, then fixes the row.
pub(super) fn tick(ctx: Obj) {
    let Some(binding) = BINDING.get() else { return };
    // The handler's UI helpers can re-enter UpdateView, like UpdateSelect does.
    if TICKING.swap(true, Ordering::Relaxed) {
        return;
    }
    // Sync first, so a pooled row another tab took is dropped before pick could fire it.
    shielded(sync);
    if working() && !PAUSED.load(Ordering::Relaxed) && on_graphics(ctx) {
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| reconcile(ctx, binding))).unwrap_or_else(|_| Err("panic".into()));
        if let Err(error) = result {
            fail(error);
        }
        shielded(sync);
    }
    TICKING.store(false, Ordering::Relaxed);
}

/// A Graphics build or ClosePage hands every row back to the pool first.
pub(super) fn release() {
    PAUSED.store(false, Ordering::Relaxed);
    shielded(|state| {
        state.row = Obj::default();
        show(state)
    });
}

fn reconcile(ctx: Obj, binding: &Binding) -> Result<(), String> {
    let Some(types) = crate::render_scale::types() else { return Ok(()) };
    let Some(current) = crate::render_scale::read_aa() else { return Ok(()) };
    let config = crate::config::get();
    match step(dlss_on(&config, crate::sr::is_available()), current, types.aa_fsr2, config.general.saved_anti_aliasing) {
        Step::Keep => Ok(()),
        Step::Switch { previous } => {
            // Saved first: a value that never reached the file could not be put back.
            crate::config::save(&[(TABLE, KEY, toml_edit::Value::from(previous as i64))]).map_err(|e| format!("saving {KEY}: {e}"))?;
            if let Err(error) = pick(ctx, binding, types, types.aa_fsr2) {
                // Left behind, it would later override a pick made with DLSS off.
                if crate::render_scale::read_aa() == Some(previous) {
                    let _ = crate::config::remove(TABLE, KEY);
                }
                return Err(error);
            }
            crate::info!("anti-aliasing: FSR 2 for DLSS, the game's {previous} kept as {TABLE}.{KEY}");
            Ok(())
        }
        Step::Restore(value) => {
            if let Err(error) = pick(ctx, binding, types, value) {
                // A value this game doesn't know is refused before the handler sees it.
                let _ = crate::config::remove(TABLE, KEY);
                return Err(format!("{error}, {TABLE}.{KEY} dropped"));
            }
            crate::config::remove(TABLE, KEY).map_err(|e| format!("clearing {KEY}: {e}"))?;
            crate::info!("anti-aliasing: back to the game's {value}");
            Ok(())
        }
        Step::Forget => {
            crate::config::remove(TABLE, KEY).map_err(|e| format!("clearing {KEY}: {e}"))?;
            crate::info!("anti-aliasing: {current} stays, {TABLE}.{KEY} dropped");
            Ok(())
        }
    }
}

/// Picks a value like a click: the game's handler, then the filled row's display to match.
fn pick(ctx: Obj, binding: &Binding, types: Types, value: i32) -> Result<(), String> {
    let index = unsafe { std::mem::transmute::<usize, IndexFn>(binding.index)(value, types.anti_aliasing, std::ptr::null()) };
    // The handler throws on an index outside the game's option list, and nothing here can catch that.
    let options = list_items(il2cpp::graphic_setting_labels(types.anti_aliasing)?).len();
    if ctx.is_null() || !(0..options as i32).contains(&index) {
        return Err(format!("anti-aliasing {value} (index {index}) is not one of the game's {options} options"));
    }
    // Handler first: Dropdown.set_value would clamp an unknown index into some other mode.
    unsafe { std::mem::transmute::<usize, HandlerFn>(binding.handler)(ctx.0, index, types.anti_aliasing, std::ptr::null()) };
    match crate::render_scale::read_aa() {
        Some(now) if now == value => {}
        now => return Err(format!("anti-aliasing reads {now:?} after picking {value} (index {index})")),
    }
    // The listener re-runs the handler with the same index, so the lock is not held across it.
    if let Some(dropdown) = filled_dropdown()?
        && il2cpp::value(dropdown)? != index
    {
        il2cpp::set_value(dropdown, index)?;
    }
    Ok(())
}

/// Only while the row still carries the label it was filled with, else it is another setting now.
fn filled_dropdown() -> Result<Option<Obj>, String> {
    let (row, label) = match STATE.try_lock() {
        Ok(state) => (state.row, state.label.clone()),
        Err(TryLockError::Poisoned(poisoned)) => {
            let state = poisoned.into_inner();
            (state.row, state.label.clone())
        }
        Err(TryLockError::WouldBlock) => return Ok(None),
    };
    if row.is_null() || !il2cpp::alive(row) || label.is_none() || description(row) != label {
        return Ok(None);
    }
    il2cpp::dropdown(row).map(|dropdown| Some(dropdown).filter(|d| !d.is_null()))
}

fn fail(error: String) {
    PAUSED.store(true, Ordering::Relaxed);
    let failures = FAILURES.fetch_add(1, Ordering::Relaxed) + 1;
    if failures >= MAX_FAILURES {
        crate::error!("anti-aliasing: the game's own after {MAX_FAILURES} errors, last: {error}");
    } else {
        crate::warn!("anti-aliasing: {error}");
    }
}

fn sync(state: &mut State) -> Result<(), String> {
    let row = state.row;
    if row.is_null() {
        return Ok(());
    }
    if !il2cpp::alive(row) {
        state.row = Obj::default();
        if state.hidden == row {
            state.hidden = Obj::default();
        }
        return Ok(());
    }
    if state.label.as_ref().is_some_and(|label| description(row).is_some_and(|now| now != *label)) {
        state.row = Obj::default();
        return if state.hidden == row { show(state) } else { Ok(()) };
    }
    if !locked() {
        if LOGGED_HIDDEN.swap(false, Ordering::Relaxed) {
            crate::info!("anti-aliasing: the game's row is back");
        }
        return if state.hidden == row { show(state) } else { Ok(()) };
    }
    let active = offsets().setting_active.map(|offset| read::<u8>(row, offset) != 0);
    if state.hidden != row {
        if !state.hidden.is_null() {
            show(state)?;
        }
        state.was_active = active.unwrap_or(true);
        il2cpp::set_setting_active(row, false)?;
        state.hidden = row;
        if !LOGGED_HIDDEN.swap(true, Ordering::Relaxed) {
            crate::info!("anti-aliasing: the game's row hidden");
        }
    } else if active == Some(true) {
        // A refill of this same row turned it back on.
        state.was_active = true;
        il2cpp::set_setting_active(row, false)?;
    }
    let object = game_object(row)?;
    if il2cpp::active_self(object)? {
        il2cpp::set_active(object, false)?;
    }
    Ok(())
}

fn show(state: &mut State) -> Result<(), String> {
    let row = std::mem::take(&mut state.hidden);
    if row.is_null() || !il2cpp::alive(row) {
        return Ok(());
    }
    il2cpp::set_active(game_object(row)?, true)?;
    il2cpp::set_setting_active(row, state.was_active)
}

/// Refilled as another setting with its own active flag; only the object comes back.
fn reveal(state: &mut State) -> Result<(), String> {
    let row = std::mem::take(&mut state.hidden);
    if row.is_null() || !il2cpp::alive(row) {
        return Ok(());
    }
    il2cpp::set_active(game_object(row)?, true)
}

fn description(row: Obj) -> Option<String> {
    let text: Obj = read(row, offsets().setting_description?);
    if text.is_null() {
        return None;
    }
    il2cpp::text(text).ok().map(|label| label.trim().to_string()).filter(|label| !label.is_empty())
}

fn shielded(body: impl FnOnce(&mut State) -> Result<(), String>) {
    if ROW_FAILURES.load(Ordering::Relaxed) >= MAX_FAILURES {
        return;
    }
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let mut guard = match STATE.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| body(&mut guard))).unwrap_or_else(|_| Err("panic".into()));
        let Err(error) = result else { return };
        guard.row = Obj::default();
        let _ = show(&mut guard);
        if ROW_FAILURES.fetch_add(1, Ordering::Relaxed) + 1 >= MAX_FAILURES {
            crate::error!("anti-aliasing: the game's row left alone after {MAX_FAILURES} errors, last: {error}");
        } else {
            crate::warn!("anti-aliasing: row: {error}");
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    const FSR2: i32 = 1;
    const SMAA: i32 = 2;
    const OFF: i32 = 0;

    #[test]
    fn dlss_on_switches_to_fsr2_and_remembers_the_game_value() {
        assert_eq!(step(true, SMAA, FSR2, None), Step::Switch { previous: SMAA });
        assert_eq!(step(true, OFF, FSR2, None), Step::Switch { previous: OFF });
        // A pick made where gi-dlss could not stop it becomes the value to put back.
        assert_eq!(step(true, OFF, FSR2, Some(SMAA)), Step::Switch { previous: OFF });
        assert_eq!(step(true, FSR2, FSR2, Some(SMAA)), Step::Keep);
        // FSR 2 was the user's own choice: nothing to put back later.
        assert_eq!(step(true, FSR2, FSR2, None), Step::Keep);
    }

    #[test]
    fn dlss_off_puts_the_game_value_back_once() {
        assert_eq!(step(false, FSR2, FSR2, Some(SMAA)), Step::Restore(SMAA));
        assert_eq!(step(false, FSR2, FSR2, Some(OFF)), Step::Restore(OFF));
        assert_eq!(step(false, SMAA, FSR2, None), Step::Keep);
        assert_eq!(step(false, FSR2, FSR2, None), Step::Keep);
        // Changed elsewhere while DLSS held it, or a saved FSR 2: the current value wins.
        assert_eq!(step(false, OFF, FSR2, Some(SMAA)), Step::Forget);
        assert_eq!(step(false, FSR2, FSR2, Some(FSR2)), Step::Forget);
    }

    #[test]
    fn dlss_owns_anti_aliasing_only_while_it_can_run() {
        let mut config = Config::default();
        assert!(dlss_on(&config, true));
        assert!(!dlss_on(&config, false));
        config.upscaler.enabled = false;
        assert!(!dlss_on(&config, true));
        config.upscaler.enabled = true;
        config.general.enabled = false;
        assert!(!dlss_on(&config, true));
    }
}
