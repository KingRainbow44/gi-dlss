//! The game's Render Resolution row: greyed and captioned with the DLSS scale while it is managed.

use std::panic::AssertUnwindSafe;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, TryLockError};

use super::{offsets, read};
use crate::il2cpp::{self, Obj};
use crate::locale::fmt;

const MAX_FAILURES: u32 = 3;

static FAILURES: AtomicU32 = AtomicU32::new(0);
static STATE: Mutex<State> = Mutex::new(State { row: Obj(null_mut()), greyed: Obj(null_mut()), label: None });

struct State {
    /// The pooled row the game last filled as Render Resolution.
    row: Obj,
    /// The row we disabled; only this one is ever enabled again.
    greyed: Obj,
    /// The game's own row label, to tell when another tab takes the pooled row.
    label: Option<String>,
}

/// Runs after the game fills any Custom graphics dropdown.
pub(super) fn bound(row: Obj, kind: i32) {
    let Some(types) = crate::render_scale::types() else { return };
    let desired = if kind == types.render_resolution { crate::render_scale::wanted() } else { None };
    shielded(|state| {
        if kind != types.render_resolution {
            if state.row == row {
                state.row = Obj::default();
            }
            if state.greyed == row {
                state.greyed = Obj::default();
                restore(row)?;
            }
            return Ok(());
        }
        state.row = row;
        if let Some(text) = description(row) {
            state.label = Some(text);
        }
        sync(state, desired)
    });
}

/// Every UpdateView: lets the game re-apply a changed scale, then fixes the row's state.
pub(super) fn tick() {
    if crate::render_scale::types().is_none() {
        return;
    }
    let Ok(desired) = std::panic::catch_unwind(crate::render_scale::reconcile) else { return };
    shielded(|state| sync(state, desired));
}

/// A Graphics build or ClosePage hands every row back to the pool first.
pub(super) fn release() {
    shielded(|state| {
        state.row = Obj::default();
        let greyed = std::mem::take(&mut state.greyed);
        if greyed.is_null() || !il2cpp::alive(greyed) { Ok(()) } else { restore(greyed) }
    });
}

/// The game's value-changed handler: a disabled row has nothing to say while we manage the scale.
pub(super) fn swallows(kind: i32) -> bool {
    crate::render_scale::types().is_some_and(|types| types.render_resolution == kind) && crate::render_scale::wanted().is_some()
}

fn sync(state: &mut State, desired: Option<f32>) -> Result<(), String> {
    let row = state.row;
    if row.is_null() {
        return Ok(());
    }
    if !il2cpp::alive(row) {
        state.row = Obj::default();
        if state.greyed == row {
            state.greyed = Obj::default();
        }
        return Ok(());
    }
    // Another tab took the pooled row; release() still restores it if we greyed it.
    if state.label.as_ref().is_some_and(|label| description(row).is_some_and(|now| now != *label)) {
        state.row = Obj::default();
        return Ok(());
    }
    let dropdown = il2cpp::dropdown(row)?;
    match desired {
        Some(scale) => {
            let active = offsets().setting_active.map(|offset| read::<u8>(row, offset) != 0);
            if state.greyed != row {
                // The game disabled it itself.
                if active == Some(false) {
                    return Ok(());
                }
                il2cpp::set_setting_active(row, false)?;
                state.greyed = row;
            } else if active == Some(true) {
                // A refill of this same row turned it back on.
                il2cpp::set_setting_active(row, false)?;
            }
            if il2cpp::interactable(dropdown)? {
                il2cpp::set_interactable(dropdown, false)?;
            }
            // Caption only: set_value would fire the listener and save the pick.
            let text = fmt("render_scale_managed", &[("scale", &crate::render_scale::caption_scale(scale))]);
            let caption = il2cpp::caption_text(dropdown)?;
            if !caption.is_null() && il2cpp::text(caption)? != text {
                il2cpp::set_text(caption, &text)?;
            }
        }
        None if state.greyed == row => {
            state.greyed = Obj::default();
            restore(row)?;
            il2cpp::refresh_shown_value(dropdown)?;
        }
        None => {}
    }
    Ok(())
}

fn restore(row: Obj) -> Result<(), String> {
    il2cpp::set_setting_active(row, true)?;
    il2cpp::set_interactable(il2cpp::dropdown(row)?, true)
}

fn description(row: Obj) -> Option<String> {
    let text: Obj = read(row, offsets().setting_description?);
    if text.is_null() {
        return None;
    }
    il2cpp::text(text).ok().map(|label| label.trim().to_string()).filter(|label| !label.is_empty())
}

fn shielded(body: impl FnOnce(&mut State) -> Result<(), String>) {
    if FAILURES.load(Ordering::Relaxed) >= MAX_FAILURES {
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
        let failures = FAILURES.fetch_add(1, Ordering::Relaxed) + 1;
        if failures >= MAX_FAILURES {
            let greyed = std::mem::take(&mut guard.greyed);
            if !greyed.is_null() && il2cpp::alive(greyed) {
                let _ = restore(greyed);
            }
            crate::error!("render resolution row: native after {MAX_FAILURES} errors, last: {error}");
        } else {
            crate::warn!("render resolution row: {error}");
        }
    }));
}
