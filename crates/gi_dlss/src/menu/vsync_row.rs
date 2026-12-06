//! The game's V-Sync row: hidden while Target FPS's VSync and Dynamic (VRR) entries own vSyncCount.

use std::panic::AssertUnwindSafe;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, TryLockError};

use super::{offsets, read};
use crate::il2cpp::{self, Obj, game_object};

const MAX_FAILURES: u32 = 3;

static FAILURES: AtomicU32 = AtomicU32::new(0);
/// Logged per change of the mode, not per Graphics build.
static LOGGED_HIDDEN: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<State> = Mutex::new(State { row: Obj(null_mut()), hidden: Obj(null_mut()), was_active: true, label: None });

struct State {
    /// The pooled row the game last filled as V-Sync.
    row: Obj,
    /// The row we hid; only this one is shown again.
    hidden: Obj,
    /// Its SetSettingActive flag before we cleared it, which also keeps joypad navigation off it.
    was_active: bool,
    /// Its label when hidden; another one means another tab took the pooled row.
    label: Option<String>,
}

/// Runs after the game fills any Custom graphics dropdown.
pub(super) fn bound(row: Obj, kind: i32) {
    let Some(vsync) = offsets().vsync_setting_type else { return };
    shielded(|state| {
        if kind != vsync {
            if state.row == row {
                state.row = Obj::default();
            }
            return if state.hidden == row { reveal(state) } else { Ok(()) };
        }
        state.row = row;
        sync(state)
    });
}

/// Every UpdateView: follows the DLSS row and re-hides a row the game showed again.
pub(super) fn tick() {
    shielded(sync);
}

/// A Graphics build or ClosePage hands every row back to the pool first.
pub(super) fn release() {
    shielded(|state| {
        state.row = Obj::default();
        show(state)
    });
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
    if crate::vsync::mode().is_none() {
        if LOGGED_HIDDEN.swap(false, Ordering::Relaxed) {
            crate::info!("vsync row: the game's V-Sync row is back");
        }
        return if state.hidden == row { show(state) } else { Ok(()) };
    }
    let active = offsets().setting_active.map(|offset| read::<u8>(row, offset) != 0);
    if state.hidden != row {
        if !state.hidden.is_null() {
            show(state)?;
        }
        state.was_active = active.unwrap_or(true);
        state.label = description(row);
        il2cpp::set_setting_active(row, false)?;
        state.hidden = row;
        if !LOGGED_HIDDEN.swap(true, Ordering::Relaxed) {
            crate::info!("vsync row: the game's V-Sync row hidden");
        }
    } else if state.label.as_ref().is_some_and(|label| description(row).is_some_and(|now| now != *label)) {
        state.row = Obj::default();
        return show(state);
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

/// The bind hook refilled it as another setting with its own active flag; only the object comes back.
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
            let _ = show(&mut guard);
            crate::error!("vsync row: native after {MAX_FAILURES} errors, last: {error}");
            crate::vsync::give_up();
        } else {
            crate::warn!("vsync row: {error}");
        }
    }));
}
