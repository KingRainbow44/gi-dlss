//! The Graphics tab's FPS row as "Target FPS": more rates, VSync and Dynamic (VRR), kept in config.toml.

use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};

use super::{append_options, offsets, poll_language};
use crate::locale::tr;
use crate::engine::FpsRowFunctions;
use crate::hooks::Original;
use crate::il2cpp::{self, Obj, list_items};
use crate::vsync::Sync;

const MAX_FAILURES: u32 = 3;

type BindFn = unsafe extern "C-unwind" fn(*mut c_void, *mut c_void, i32, *mut c_void, *const c_void);
type ValueChangedFn = unsafe extern "C-unwind" fn(*mut c_void, i32, i32, *const c_void);

static BIND: Original = Original::new();
static VALUE_CHANGED: Original = Original::new();
/// The game's own fill re-fires a stale value through the row's listener.
static REBUILDING: AtomicU32 = AtomicU32::new(0);
static OWN_SET: AtomicBool = AtomicBool::new(false);
static FAILURES: AtomicU32 = AtomicU32::new(0);
static RESYNC_OFF: AtomicBool = AtomicBool::new(false);
static SHOWN: Mutex<Shown> = Mutex::new(Shown::EMPTY);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    /// 0 = Unlimited.
    Rate(u32),
    Sync(Sync),
}

/// Entry per option index; the first `native` are the game's own.
struct Shown {
    entries: Vec<Entry>,
    native: usize,
    /// VSync was offered, so a rate pick turns `[display] sync` off.
    sync: bool,
    /// The FPS row these belong to, and the index the game's own fill chose.
    row: Obj,
    game_value: i32,
}

impl Shown {
    const EMPTY: Shown = Shown { entries: Vec::new(), native: 0, sync: false, row: Obj(std::ptr::null_mut()), game_value: 0 };
}

fn shown() -> MutexGuard<'static, Shown> {
    SHOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// True when both hooks are in.
pub(super) fn install(functions: FpsRowFunctions) -> bool {
    unsafe {
        // Extra options must never reach the game's handler, which throws on them.
        let changed = functions.value_changed as *const ();
        if !crate::hooks::install(&VALUE_CHANGED, "settings value changed", changed, value_changed as *const ()) {
            crate::warn!("fps row: off (value change hook failed)");
            return false;
        }
        if !crate::hooks::install(&BIND, "settings dropdown bind", functions.dropdown_bind as *const (), bind as *const ()) {
            crate::warn!("fps row: off (dropdown hook failed)");
            return false;
        }
    }
    true
}

pub(super) struct Rebuilding;

impl Rebuilding {
    pub(super) fn begin() -> Self {
        REBUILDING.fetch_add(1, Ordering::Relaxed);
        Rebuilding
    }
}

impl Drop for Rebuilding {
    fn drop(&mut self) {
        REBUILDING.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Runs after the game fills one Custom graphics dropdown, only ever on a Graphics tab build.
unsafe extern "C-unwind" fn bind(ctx: *mut c_void, row: *mut c_void, kind: i32, list: *mut c_void, method: *const c_void) {
    {
        let _rebuilding = Rebuilding::begin();
        unsafe { BIND.get::<BindFn>()(ctx, row, kind, list, method) };
    }
    super::render_row::bound(Obj(row), kind);
    super::vsync_row::bound(Obj(row), kind);
    super::aa_row::bound(Obj(row), kind);
    if kind != offsets().fps_setting_type {
        let _ = std::panic::catch_unwind(|| {
            let mut shown = shown();
            if shown.row == Obj(row) {
                shown.row = Obj::default();
            }
        });
        return;
    }
    let _ = std::panic::catch_unwind(|| *shown() = Shown::EMPTY);
    if !crate::fps::is_bound() || FAILURES.load(Ordering::Relaxed) >= MAX_FAILURES {
        return;
    }
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| extend(Obj(row)))).unwrap_or_else(|_| Err("panic".into()));
    if let Err(error) = result {
        fail(error);
    }
}

/// Every UpdateView: the DLSS row turned gi-dlss on or off, so VSync and Dynamic (VRR) come or go.
pub(super) fn tick() {
    if RESYNC_OFF.load(Ordering::Relaxed) || FAILURES.load(Ordering::Relaxed) >= MAX_FAILURES {
        return;
    }
    let result = std::panic::catch_unwind(resync).unwrap_or_else(|_| Err("panic".into()));
    if let Err(error) = result {
        RESYNC_OFF.store(true, Ordering::Relaxed);
        crate::warn!("fps row: VSync entries follow the DLSS row only on the next Graphics build ({error})");
    }
}

fn resync() -> Result<(), String> {
    let mode = crate::vsync::mode();
    let (row, rates, game_value) = {
        let mut shown = shown();
        if shown.row.is_null() || shown.sync == mode.is_some() {
            return Ok(());
        }
        if !il2cpp::alive(shown.row) {
            shown.row = Obj::default();
            return Ok(());
        }
        let rates: Vec<u32> = shown.entries.iter().filter_map(|&entry| if let Entry::Rate(fps) = entry { Some(fps) } else { None }).collect();
        (shown.row, rates, shown.game_value)
    };
    let dropdown = il2cpp::dropdown(row)?;
    let options = il2cpp::options(dropdown)?;
    let items = list_items(options);
    let first = items.first().copied().filter(|o| !o.is_null()).ok_or("the FPS row has no options")?;
    let option_type = il2cpp::get_type(first)?;
    let entries = entries(&rates, mode, crate::gsync::vrr_capable());
    let labels: Vec<String> = entries[rates.len()..].iter().map(|&entry| label(entry)).collect();
    // The longer list is recorded while options change, so none of ours can reach the game's handler.
    let record = || {
        let mut shown = shown();
        shown.entries = entries.clone();
        shown.sync = mode.is_some();
    };
    if mode.is_some() {
        record();
    }
    for index in (rates.len()..items.len()).rev() {
        il2cpp::list_remove_at(options, index)?;
    }
    append_options(dropdown, option_type, &labels.iter().map(String::as_str).collect::<Vec<_>>())?;
    if mode.is_none() {
        record();
    }
    let index = selected(&entries, mode, crate::config::get().display.target_fps).map_or(game_value, |index| index as i32);
    OWN_SET.store(true, Ordering::Relaxed);
    let set = il2cpp::set_value(dropdown, index);
    OWN_SET.store(false, Ordering::Relaxed);
    set?;
    il2cpp::refresh_shown_value(dropdown)?;
    crate::info!("fps row: VSync entries {}", if mode.is_some() { "offered" } else { "withdrawn" });
    Ok(())
}

fn fail(error: String) {
    let failures = FAILURES.fetch_add(1, Ordering::Relaxed) + 1;
    if failures >= MAX_FAILURES {
        crate::error!("fps row: off after {MAX_FAILURES} errors, last: {error}");
        crate::vsync::give_up();
    } else {
        crate::warn!("fps row: {error}");
    }
}

/// The rates, then VSync and Dynamic (VRR) while gi-dlss owns the game's V-Sync.
fn entries(rates: &[u32], mode: Option<Sync>, vrr_capable: bool) -> Vec<Entry> {
    let syncs = mode.map_or_else(Vec::new, |current| crate::vsync::entries(vrr_capable, current));
    rates.iter().map(|&fps| Entry::Rate(fps)).chain(syncs.into_iter().map(Entry::Sync)).collect()
}

/// The entry the config names: the sync mode unless it is off, else the target rate.
fn selected(entries: &[Entry], mode: Option<Sync>, target: Option<u32>) -> Option<usize> {
    let wanted = match mode {
        Some(sync) if sync != Sync::Off => Entry::Sync(sync),
        _ => Entry::Rate(target?),
    };
    entries.iter().position(|&entry| entry == wanted)
}

/// Appends our entries after the game's own and shows the configured one.
fn extend(row: Obj) -> Result<(), String> {
    poll_language();
    let dropdown = il2cpp::dropdown(row)?;
    let items = list_items(il2cpp::options(dropdown)?);
    let first = items.first().copied().filter(|o| !o.is_null()).ok_or("the FPS row has no options")?;
    let mut native = Vec::with_capacity(items.len());
    for option in items {
        let text = il2cpp::option_text(option)?;
        native.push(text.trim().parse::<u32>().map_err(|_| format!("FPS option {text:?} is not a number"))?);
    }
    let target = crate::config::get().display.target_fps;
    let rates = crate::fps::options(&native, crate::fps::refresh_rate(), target);
    let mode = crate::vsync::mode();
    // The answer lands on a later present; the next Graphics build offers VRR if it changed.
    crate::gsync::request();
    let entries = entries(&rates, mode, crate::gsync::vrr_capable());
    let labels: Vec<String> = entries[native.len()..].iter().map(|&entry| label(entry)).collect();
    let option_type = il2cpp::get_type(first)?;
    let game_value = il2cpp::value(dropdown).unwrap_or(0);
    // Recorded first: a partial append must still never reach the game's handler.
    *shown() = Shown { entries: entries.clone(), native: native.len(), sync: mode.is_some(), row, game_value };
    append_options(dropdown, option_type, &labels.iter().map(String::as_str).collect::<Vec<_>>())?;
    il2cpp::set_description(row, tr("row_target_fps"))?;
    let Some(index) = selected(&entries, mode, target) else { return Ok(()) };
    OWN_SET.store(true, Ordering::Relaxed);
    let set = il2cpp::set_value(dropdown, index as i32);
    OWN_SET.store(false, Ordering::Relaxed);
    set?;
    il2cpp::refresh_shown_value(dropdown)
}

fn label(entry: Entry) -> String {
    match entry {
        Entry::Rate(0) => tr("opt_fps_unlimited").into(),
        Entry::Rate(fps) => fps.to_string(),
        Entry::Sync(Sync::VSync) => tr("opt_fps_vsync").into(),
        Entry::Sync(_) => tr("opt_fps_vrr").into(),
    }
}

/// The game's value-changed handler for every graphics dropdown.
unsafe extern "C-unwind" fn value_changed(ctx: *mut c_void, index: i32, kind: i32, method: *const c_void) {
    let pass = if kind == offsets().fps_setting_type {
        std::panic::catch_unwind(|| pick(index)).unwrap_or(true)
    } else {
        !std::panic::catch_unwind(|| super::render_row::swallows(kind)).unwrap_or(false)
    };
    if pass {
        unsafe { VALUE_CHANGED.get::<ValueChangedFn>()(ctx, index, kind, method) };
    }
}

/// The config.toml edits for a pick; a rate turns sync off only where VSync was on offer.
fn edits(entry: Entry, sync_offered: bool) -> Vec<(&'static str, &'static str, toml_edit::Value)> {
    match entry {
        Entry::Rate(fps) => {
            let mut edits = vec![("display", "target_fps", toml_edit::Value::from(fps as i64))];
            edits.extend(sync_offered.then(|| ("display", "sync", Sync::Off.key().into())));
            edits
        }
        Entry::Sync(sync) => vec![("display", "sync", sync.key().into())],
    }
}

/// Saves a pick on the FPS row; true passes it on, which only the game's own options may.
fn pick(index: i32) -> bool {
    if OWN_SET.load(Ordering::Relaxed) {
        return false;
    }
    if !crate::fps::is_bound() {
        return true;
    }
    if REBUILDING.load(Ordering::Relaxed) > 0 {
        return false;
    }
    let shown = shown();
    let Some(&entry) = usize::try_from(index).ok().and_then(|i| shown.entries.get(i)) else { return true };
    match (crate::config::save(&edits(entry, shown.sync)), entry) {
        (Ok(()), Entry::Rate(0)) => crate::info!("fps row: target fps unlimited"),
        (Ok(()), Entry::Rate(fps)) => crate::info!("fps row: target fps {fps}"),
        (Ok(()), Entry::Sync(sync)) => crate::info!("fps row: sync {}", sync.key()),
        (Err(error), _) => crate::warn!("fps row: saving [display]: {error}"),
    }
    (index as usize) < shown.native
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATES: [u32; 5] = [30, 60, 120, 144, 0];

    #[test]
    fn sync_entries_follow_the_rates_while_gi_dlss_owns_v_sync() {
        assert_eq!(entries(&RATES, None, true).len(), RATES.len());
        let offered = entries(&RATES, Some(Sync::Off), false);
        assert_eq!(offered[RATES.len()..], [Entry::Sync(Sync::VSync)]);
        let vrr = entries(&RATES, Some(Sync::Off), true);
        assert_eq!(vrr[RATES.len()..], [Entry::Sync(Sync::VSync), Entry::Sync(Sync::Vrr)]);
        // A display that stopped reporting VRR still shows the saved pick.
        let picked = entries(&RATES, Some(Sync::Vrr), false);
        assert_eq!(picked[RATES.len()..], [Entry::Sync(Sync::VSync), Entry::Sync(Sync::Vrr)]);
    }

    #[test]
    fn the_config_picks_the_shown_entry() {
        let shown = entries(&RATES, Some(Sync::Off), true);
        assert_eq!(selected(&shown, Some(Sync::VSync), Some(120)), Some(5));
        assert_eq!(selected(&shown, Some(Sync::Vrr), None), Some(6));
        assert_eq!(selected(&shown, Some(Sync::Off), Some(120)), Some(2));
        assert_eq!(selected(&shown, Some(Sync::Off), None), None);
        let native = entries(&RATES, None, true);
        assert_eq!(selected(&native, None, Some(0)), Some(4));
        assert_eq!(selected(&native, None, Some(75)), None);
    }

    #[test]
    fn picks_write_target_fps_and_sync() {
        let rate = edits(Entry::Rate(144), true);
        assert_eq!(rate.iter().map(|edit| edit.1).collect::<Vec<_>>(), ["target_fps", "sync"]);
        assert_eq!((rate[0].2.as_integer(), rate[1].2.as_str()), (Some(144), Some("off")));
        // DLSS off: the game owns V-Sync, so a rate leaves the saved mode alone.
        assert_eq!(edits(Entry::Rate(60), false).len(), 1);
        let vrr = edits(Entry::Sync(Sync::Vrr), true);
        assert_eq!((vrr.len(), vrr[0].1, vrr[0].2.as_str()), (1, "sync", Some("vrr")));
    }
}
