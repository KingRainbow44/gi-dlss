//! The DLSS On/Off row at the end of the Graphics tab's first group.

use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, TryLockError};

use super::{ContextFn, SettingRow, aa_row, add_dropdown, fps_row, offsets, poll_language, read, render_row, rows, vsync_row};
use crate::hooks::Original;
use crate::il2cpp::{self, Obj, game_object, list_items, transform};

const MAX_FAILURES: u32 = 3;

pub(super) static BUILD: Original = Original::new();
static BUILDS: AtomicU64 = AtomicU64::new(0);
static FAILURES: AtomicU32 = AtomicU32::new(0);
static ROW: Mutex<Option<Row>> = Mutex::new(None);

struct Row {
    ctx: Obj,
    view: Obj,
    /// Each build hands the previous row back to the game's pool.
    build: u64,
    /// The MonoDropdownSetting component, not its GameObject: `transform` needs a Component.
    setting_row: Obj,
    /// Sibling index before ours moved it; a pooled row keeps its slot when the game reuses it.
    home: i32,
    setting: SettingRow,
}

impl Row {
    /// Checked before touching `setting_row`, which dies with the page.
    fn current(&self, ctx: Obj) -> bool {
        self.ctx == ctx
            && read::<Obj>(ctx, offsets().context_view) == self.view
            && self.build == BUILDS.load(Ordering::Relaxed)
            && il2cpp::alive(self.setting_row)
    }

    fn send_home(&self) -> Result<(), String> {
        il2cpp::set_sibling_index(transform(self.setting_row)?, self.home)
    }
}

/// Runs after the game's Graphics tab build (tab switch, OnEnable, OnNotify).
pub(super) unsafe extern "C-unwind" fn build(ctx: *mut c_void, method: *const c_void) {
    close(Obj(ctx));
    render_row::release();
    vsync_row::release();
    aa_row::release();
    let build = BUILDS.fetch_add(1, Ordering::Relaxed) + 1;
    {
        // Covers the FPS row's fill and anything later in the build that re-fires its value.
        let _rebuilding = fps_row::Rebuilding::begin();
        unsafe { BUILD.get::<ContextFn>()(ctx, method) };
    }
    poll_language();
    shielded(|row| {
        *row = Some(add(Obj(ctx), build)?);
        Ok(())
    });
}

/// Called every UpdateView: saves a pick and follows outside edits of config.toml.
pub(super) fn tick(ctx: Obj) {
    shielded(|slot| {
        let Some(row) = slot.as_mut() else { return Ok(()) };
        if !row.current(ctx) {
            *slot = None;
            return Ok(());
        }
        row.setting.sync(&crate::config::get())
    });
}

/// Puts the row back in its slot and drops it, before the game reuses or destroys it.
pub(super) fn close(ctx: Obj) {
    shielded(|slot| match slot.take() {
        Some(row) if row.current(ctx) => row.send_home(),
        _ => Ok(()),
    });
}

fn shielded(body: impl FnOnce(&mut Option<Row>) -> Result<(), String>) {
    if FAILURES.load(Ordering::Relaxed) >= MAX_FAILURES {
        return;
    }
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let mut guard = match ROW.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| body(&mut guard))).unwrap_or_else(|_| Err("panic".into()));
        let Err(error) = result else { return };
        *guard = None;
        let failures = FAILURES.fetch_add(1, Ordering::Relaxed) + 1;
        if failures >= MAX_FAILURES {
            crate::error!("settings menu: Graphics DLSS row off after {MAX_FAILURES} errors, last: {error}");
        } else {
            crate::warn!("settings menu: Graphics DLSS row: {error}");
        }
    }));
}

/// Mouse only: a pooled row keeps its last owner's joypad region and callback.
fn add(ctx: Obj, build: u64) -> Result<Row, String> {
    let o = offsets();
    let view: Obj = read(ctx, o.context_view);
    let list: Obj = read(view, o.page_graphics_list);
    let group = list_items(read(list, o.list_shown_rows)).into_iter().find(|g| !g.is_null()).ok_or("the Graphics tab has no group")?;
    let row = &rows::ENABLED;
    let offer = row.offer();
    let shown = row.index(&crate::config::get(), offer).unwrap_or(1);
    let (setting, dropdown) = add_dropdown(view, group, row.label.text(), &row.labels(offer), shown)?;
    let place = transform(setting)?;
    let home = il2cpp::sibling_index(place)?;
    if let Err(error) = il2cpp::set_as_last_sibling(place) {
        let _ = game_object(setting).and_then(|o| il2cpp::set_active(o, false));
        return Err(error);
    }
    Ok(Row { ctx, view, build, setting_row: setting, home, setting: SettingRow { row, dropdown, shown, offer } })
}
