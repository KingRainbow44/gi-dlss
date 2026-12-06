//! The in-game "DLSS" settings tab; it borrows the Other tab's content on the main thread.

mod aa_row;
mod fps_row;
mod graphics;
mod render_row;
mod rows;
mod vsync_row;

use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use crate::engine::versions::SettingsMenu;
use crate::hooks::Original;
use crate::il2cpp::{self, Obj, array_items, game_object, list_items, transform};
use crate::locale::{self, Lang, tr};

const BUTTON_NAME: &str = "BtnDlss";
const LABEL: &str = "DLSS";
const ENTER_TIMEOUT: Duration = Duration::from_millis(250);
const MAX_FAILURES: u32 = 3;
const MAX_DROPS: usize = 5;
const DROP_WINDOW: Duration = Duration::from_secs(10);
// English only: a developer row behind -gidlss-debug, outside the locale catalogue.
const DEBUG_OVERLAY_LABEL: &str = "Debug overlay";
const DEBUG_OVERLAY_OPTIONS: [&str; 2] = ["Off", "On"];

type ContextFn = unsafe extern "C-unwind" fn(*mut c_void, *const c_void);

static UPDATE_VIEW: Original = Original::new();
static CLOSE_PAGE: Original = Original::new();
static OFFSETS: OnceLock<SettingsMenu> = OnceLock::new();
static MENU: Mutex<Option<Menu>> = Mutex::new(None);
/// Dropdown.OptionData's System.Type; il2cpp never frees type objects.
static OPTION_TYPE: AtomicUsize = AtomicUsize::new(0);
static LOGGED_REENTRY: AtomicBool = AtomicBool::new(false);
static LOGGED_NO_VIEW: AtomicBool = AtomicBool::new(false);
static LOGGED_DISABLED: AtomicBool = AtomicBool::new(false);

fn log_once(flag: &AtomicBool, message: std::fmt::Arguments) {
    if !flag.swap(true, Ordering::Relaxed) {
        crate::log::write("info", message);
    }
}

/// Binds the IL2CPP API and hooks the settings context; any failure leaves the menu off.
pub fn install() {
    let bindings = match crate::engine::bind_settings_menu() {
        Ok(bindings) => bindings,
        Err(error) => return crate::warn!("settings menu: off ({error})"),
    };
    let _ = OFFSETS.set(bindings.offsets);
    crate::locale::init(bindings.text_language);
    let functions = bindings.functions;
    unsafe {
        // ClosePage first: a lone ClosePage hook with no tick never has anything to close.
        if !crate::hooks::install(&CLOSE_PAGE, "settings ClosePage", functions.close_page as *const (), close_page as *const ()) {
            return crate::warn!("settings menu: off (ClosePage hook failed)");
        }
        if !crate::hooks::install(&UPDATE_VIEW, "settings UpdateView", functions.update_view as *const (), update_view as *const ()) {
            return crate::warn!("settings menu: off (UpdateView hook failed)");
        }
        // The row's greying and the dropped picks live in those hooks.
        if let Some(dropdown_hooks) = functions.fps_row.filter(|f| fps_row::install(*f)) {
            crate::render_scale::install(&bindings.offsets);
            aa_row::install(dropdown_hooks.value_changed);
            // The V-Sync row is hidden in the same bind hook that offers VSync in Target FPS.
            if bindings.offsets.vsync_setting_type.is_some() {
                crate::vsync::bind();
            }
        } else {
            crate::warn!("render resolution: off (no settings dropdown hooks)");
        }
        if let Some(build) = functions.graphics_build {
            let hooked = crate::hooks::install(&graphics::BUILD, "settings Graphics build", build as *const (), graphics::build as *const ());
            if !hooked {
                crate::warn!("settings menu: no DLSS row in Graphics (hook failed)");
            }
        }
    }
    crate::info!("settings menu: on");
}

/// Every hook polls before building text, since any of them may run first after a change.
fn poll_language() {
    if let Some(lang) = locale::poll() {
        crate::info!("settings menu: text language {}", lang.code());
    }
}

unsafe extern "C-unwind" fn update_view(ctx: *mut c_void, method: *const c_void) {
    unsafe { UPDATE_VIEW.get::<ContextFn>()(ctx, method) };
    poll_language();
    shielded(|menu| menu.tick(Obj(ctx)));
    graphics::tick(Obj(ctx));
    // Before render_row: the AA read it refreshes decides the managed scale in the same tick.
    aa_row::tick(Obj(ctx));
    render_row::tick();
    fps_row::tick();
    vsync_row::tick();
    let _ = std::panic::catch_unwind(crate::vsync::apply);
}

unsafe extern "C-unwind" fn close_page(ctx: *mut c_void, method: *const c_void) {
    shielded(|menu| menu.close(Obj(ctx)));
    graphics::close(Obj(ctx));
    render_row::release();
    vsync_row::release();
    aa_row::release();
    unsafe { CLOSE_PAGE.get::<ContextFn>()(ctx, method) };
    let _ = std::panic::catch_unwind(crate::render_scale::after_close);
    let _ = std::panic::catch_unwind(crate::vsync::apply);
}

fn shielded(body: impl FnOnce(&mut Menu) -> Result<(), String>) {
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
        // try_lock: UpdateSelect and friends can re-enter UpdateView on this thread.
        let mut guard = match MENU.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                return log_once(&LOGGED_REENTRY, format_args!("settings menu: UpdateView re-entered mid-tick; the inner tick is skipped"));
            }
        };
        let menu = guard.get_or_insert_with(Menu::default);
        if menu.off {
            return;
        }
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| body(menu))).unwrap_or_else(|_| Err("panic".into()));
        if let Err(error) = result {
            menu.fail(error);
        }
    }));
}

fn offsets() -> &'static SettingsMenu {
    OFFSETS.get().expect("settings menu offsets are set before the hooks")
}

fn read<T: Copy + Default>(o: Obj, offset: u32) -> T {
    unsafe { il2cpp::field(o, offset) }
}

/// Selects a tab so it builds even when it is already selected.
fn select(page: &Page, index: u32) -> Result<(), String> {
    // UpdateSelect throws on a null button, and nothing here can catch it.
    if !page.buttons.get(index as usize).is_some_and(|b| il2cpp::alive(*b)) {
        return Err(format!("tab button {index} is missing"));
    }
    unsafe { il2cpp::set_field(page.ctx, offsets().context_selected_tab, -1i32) };
    il2cpp::update_select(page.tabs, index as i32)
}

/// What the tab needs from the settings page, read fresh every tick.
struct Page {
    ctx: Obj,
    view: Obj,
    tabs: Obj,
    graphics_button: Obj,
    other_button: Obj,
    other: Obj,
    column: Obj,
    buttons: Vec<Obj>,
}

impl Page {
    fn read(ctx: Obj, view: Obj) -> Result<Page, String> {
        let o = offsets();
        let tabs: Obj = read(view, o.page_tabs);
        let buttons = list_items(read(tabs, o.tabs_buttons));
        let button = |index: u32| buttons.get(index as usize).copied().filter(|b| !b.is_null());
        let graphics_button = button(o.graphics_tab_index).ok_or("no Graphics tab button")?;
        let other_button = button(o.other_tab_index).ok_or("no Other tab button")?;
        let other: Obj = read(view, o.page_other_list);
        if other.is_null() {
            return Err("no Other tab list".into());
        }
        let column = il2cpp::parent(transform(other_button)?)?;
        Ok(Page { ctx, view, tabs, graphics_button, other_button, other, column, buttons })
    }

    /// Another mod's tab owns Other's content while its active button, outside the game's list, reads not interactable.
    fn foreign_tab_shown(&self) -> Result<bool, String> {
        let button_type = il2cpp::get_type(self.other_button)?;
        let count = il2cpp::child_count(self.column)?;
        for index in 0..count.max(0) {
            let child = il2cpp::child(self.column, index)?;
            if child.is_null() || !il2cpp::active_self(game_object(child)?)? {
                continue;
            }
            let button = il2cpp::component(child, button_type)?;
            if button.is_null() || self.buttons.contains(&button) || il2cpp::interactable(button)? {
                continue;
            }
            if il2cpp::name(child)? != BUTTON_NAME {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn other_shown(&self) -> Result<bool, String> {
        il2cpp::active_in_hierarchy(game_object(self.other)?)
    }

    fn shown_rows(&self) -> Vec<Obj> {
        list_items(read(self.other, offsets().list_shown_rows))
    }
}

struct SettingRow {
    row: &'static rows::Row,
    dropdown: Obj,
    shown: usize,
    offer: rows::Offer,
}

impl SettingRow {
    /// Saves a pick; otherwise follows the config when config.toml changed underneath.
    fn sync(&mut self, config: &crate::config::Config) -> Result<(), String> {
        let value = il2cpp::value(self.dropdown)?.max(0) as usize;
        let row = self.row;
        if value != self.shown {
            // A failed save is not retried; the config's value goes back on the next ticks.
            self.shown = value;
            // Mapped against the list as built, since the GPU's offer can change while it shows.
            if let Some(edits) = row.edits(value, self.offer) {
                if let Err(error) = crate::config::save(&edits) {
                    crate::warn!("settings menu: saving {}.{}: {error}", row.table, row.key);
                }
            }
            return Ok(());
        }
        let wanted = row.index(config, self.offer).unwrap_or(0);
        if wanted != self.shown && !il2cpp::has_dropdown_list(self.dropdown)? {
            il2cpp::set_value(self.dropdown, wanted as i32)?;
            il2cpp::refresh_shown_value(self.dropdown)?;
            self.shown = wanted;
        }
        Ok(())
    }
}

/// Everything changed while the tab shows, so Leave can put it back.
#[derive(Default)]
struct Shown {
    groups: Vec<Obj>,
    settings: Vec<SettingRow>,
    /// The Debug overlay dropdown and the index it showed last; memory only, never saved.
    debug_overlay: Option<(Obj, usize)>,
    hidden: Vec<Obj>,
    navigation: Vec<Obj>,
    title: String,
    lang: Lang,
}

enum Tab {
    Idle,
    Entering(Instant),
    Bouncing,
    Shown,
}

enum Exit {
    Stay,
    /// Another mod's tab took Other's content over: our groups and the title are its business now.
    Forget,
    Leave { reselect_other: bool },
    Rebuild,
}

impl Exit {
    fn name(&self) -> &'static str {
        match self {
            Exit::Stay => "stay",
            Exit::Forget => "another tab took Other over",
            Exit::Leave { reselect_other: true } => "leave (Other clicked)",
            Exit::Leave { reselect_other: false } => "leave (Other hidden)",
            Exit::Rebuild => "rebuild (our groups left the list)",
        }
    }
}

struct Menu {
    ctx: Obj,
    view: Obj,
    button: Obj,
    labels: Vec<Obj>,
    tab: Tab,
    shown: Option<Shown>,
    was_down: bool,
    drops: Vec<Instant>,
    failures: u32,
    off: bool,
}

impl Default for Menu {
    fn default() -> Self {
        Menu {
            ctx: Obj::default(),
            view: Obj::default(),
            button: Obj::default(),
            labels: Vec::new(),
            tab: Tab::Idle,
            shown: None,
            was_down: false,
            drops: Vec::new(),
            failures: 0,
            off: false,
        }
    }
}

impl Menu {
    /// Drops every object of the old context without touching it; it may be destroyed.
    fn forget(&mut self) {
        self.button = Obj::default();
        self.labels.clear();
        self.tab = Tab::Idle;
        self.shown = None;
        self.was_down = false;
        self.drops.clear();
    }

    fn tick(&mut self, ctx: Obj) -> Result<(), String> {
        let view: Obj = read(ctx, offsets().context_view);
        if ctx != self.ctx || view != self.view {
            self.forget();
            self.ctx = ctx;
            self.view = view;
        }
        if view.is_null() {
            log_once(&LOGGED_NO_VIEW, format_args!("settings menu: the settings context has no view yet; tick skipped"));
            return Ok(());
        }
        let page = Page::read(ctx, view)?;
        if self.button.is_null() {
            self.create_button(&page)?;
        }
        let enabled = crate::config::get().general.enabled;
        let object = game_object(self.button)?;
        if il2cpp::active_self(object)? != enabled {
            il2cpp::set_active(object, enabled)?;
        }
        if !enabled {
            log_once(&LOGGED_DISABLED, format_args!("settings menu: DLSS tab hidden while [general] enabled is off"));
            return self.hide(&page);
        }
        if il2cpp::text(self.labels[0])? != LABEL {
            for label in &self.labels {
                il2cpp::set_text(*label, LABEL)?;
            }
        }
        self.place(&page)?;
        let down = il2cpp::pointer_down(self.button)?;
        let released = self.was_down && !down;
        self.was_down = down;
        match self.tab {
            Tab::Idle => {
                if released && il2cpp::pointer_inside(self.button)? && il2cpp::interactable(self.button)? {
                    il2cpp::set_interactable(self.button, false)?;
                    self.tab = Tab::Entering(Instant::now() + ENTER_TIMEOUT);
                }
            }
            Tab::Entering(deadline) => {
                if !page.foreign_tab_shown()? {
                    self.enter(&page)?;
                } else if Instant::now() >= deadline {
                    // A foreign tab that never yields to ours only leaves once Other is hidden.
                    select(&page, 0)?;
                    self.tab = Tab::Bouncing;
                }
            }
            Tab::Bouncing => self.enter(&page)?,
            Tab::Shown => self.tick_shown(&page)?,
        }
        Ok(())
    }

    fn create_button(&mut self, page: &Page) -> Result<(), String> {
        let stale = il2cpp::find(page.column, BUTTON_NAME)?;
        if !stale.is_null() {
            il2cpp::destroy(game_object(stale)?)?;
        }
        let button = il2cpp::instantiate(page.other_button, page.column)?;
        if button.is_null() {
            return Err("Instantiate returned no button".into());
        }
        match dress_button(page, button) {
            Ok(labels) => {
                self.button = button;
                self.labels = labels;
                Ok(())
            }
            Err(error) => {
                let _ = game_object(button).and_then(il2cpp::destroy);
                Err(error)
            }
        }
    }

    /// Keeps the button right below Graphics; the column's VerticalLayoutGroup lays it out.
    fn place(&self, page: &Page) -> Result<(), String> {
        let own = transform(self.button)?;
        let index = il2cpp::sibling_index(transform(page.graphics_button)?)? + 1;
        if il2cpp::sibling_index(own)? != index {
            il2cpp::set_sibling_index(own, index)?;
        }
        Ok(())
    }

    /// DLSS was switched off: a showing or pending DLSS tab hands over to Graphics.
    fn hide(&mut self, page: &Page) -> Result<(), String> {
        self.was_down = false;
        match std::mem::replace(&mut self.tab, Tab::Idle) {
            Tab::Idle => return Ok(()),
            Tab::Shown => {
                if let Some(shown) = self.shown.take() {
                    leave(page, &shown)?;
                }
                select(page, offsets().graphics_tab_index)?;
            }
            Tab::Entering(_) | Tab::Bouncing => {}
        }
        il2cpp::set_interactable(self.button, true)
    }

    fn enter(&mut self, page: &Page) -> Result<(), String> {
        self.tab = Tab::Idle;
        select(page, offsets().other_tab_index)?;
        if !page.other_shown()? {
            // The page kept its tab, most likely for an unsaved-change prompt.
            return il2cpp::set_interactable(self.button, true);
        }
        let shown = show(page, None)?;
        self.shown = Some(shown);
        self.tab = Tab::Shown;
        il2cpp::set_interactable(page.other_button, true)?;
        il2cpp::set_interactable(self.button, false)
    }

    fn tick_shown(&mut self, page: &Page) -> Result<(), String> {
        let Some(shown) = self.shown.as_mut() else { return Err("shown tab without a record".into()) };
        let exit = check(page, shown)?;
        if !matches!(exit, Exit::Stay) {
            crate::info!("settings menu: DLSS tab check: {}", exit.name());
        }
        if let Exit::Rebuild = exit {
            let now = Instant::now();
            self.drops.retain(|t| now.duration_since(*t) < DROP_WINDOW);
            self.drops.push(now);
            if self.drops.len() <= MAX_DROPS {
                let title = std::mem::take(&mut shown.title);
                self.shown = None;
                self.shown = Some(show(page, Some(title))?);
                return Ok(());
            }
            crate::warn!("settings menu: the Other tab keeps rebuilding under the DLSS tab; leaving it");
        }
        match exit {
            Exit::Stay if shown.lang != locale::current() && !any_list_open(shown)? => {
                crate::info!("settings menu: DLSS tab rebuilt for a new text language");
                // The old title is "Other" in the old language; the game's next select sets it.
                let mut old = self.shown.take().expect("checked above");
                old.title.clear();
                leave(page, &old)?;
                self.shown = Some(show(page, None)?);
                return Ok(());
            }
            Exit::Stay => {
                let config = crate::config::get();
                for setting in &mut shown.settings {
                    setting.sync(&config)?;
                }
                if let Some((dropdown, shown_index)) = shown.debug_overlay.as_mut() {
                    let value = il2cpp::value(*dropdown)?.max(0) as usize;
                    if value != *shown_index {
                        *shown_index = value;
                        crate::overlay::set_visible(value == 1);
                    }
                }
                return Ok(());
            }
            // Another mod owns the groups now.
            Exit::Forget => self.shown = None,
            // Too many drops: the game owns the groups again, so only the title is put back.
            Exit::Rebuild => {
                let shown = self.shown.take();
                restore_page_title(page, shown.as_ref().map_or("", |s| &s.title))?;
            }
            Exit::Leave { reselect_other } => {
                if let Some(shown) = self.shown.take() {
                    leave(page, &shown)?;
                }
                if reselect_other {
                    select(page, offsets().other_tab_index)?;
                }
            }
        }
        self.tab = Tab::Idle;
        il2cpp::set_interactable(self.button, true)
    }

    fn close(&mut self, ctx: Obj) -> Result<(), String> {
        if ctx != self.ctx || matches!(self.tab, Tab::Idle) {
            return Ok(());
        }
        self.tab = Tab::Idle;
        if let Some(shown) = self.shown.take() {
            leave(&Page::read(ctx, self.view)?, &shown)?;
        }
        il2cpp::set_interactable(self.button, true)
    }

    fn fail(&mut self, error: String) {
        if let Some(shown) = self.shown.take() {
            if let Ok(page) = Page::read(self.ctx, self.view) {
                let _ = leave(&page, &shown);
            }
        }
        self.tab = Tab::Idle;
        self.failures += 1;
        if self.failures < MAX_FAILURES {
            if !self.button.is_null() {
                let _ = il2cpp::set_interactable(self.button, true);
            }
            return crate::warn!("settings menu: {error}");
        }
        if !self.button.is_null() {
            let _ = game_object(self.button).and_then(il2cpp::destroy);
        }
        self.forget();
        self.off = true;
        crate::error!("settings menu: off after {MAX_FAILURES} errors, last: {error}");
    }
}

/// Names and labels a fresh copy of the Other button; returns its label Texts.
fn dress_button(page: &Page, button: Obj) -> Result<Vec<Obj>, String> {
    il2cpp::set_name(button, BUTTON_NAME)?;
    il2cpp::set_interactable(button, true)?;
    let title: Obj = read(page.view, offsets().page_title);
    let text_type = il2cpp::get_type(title)?;
    let labels = array_items(il2cpp::components_in_children(button, text_type, true)?);
    if labels.is_empty() {
        return Err("the copied Other button has no label".into());
    }
    for label in &labels {
        il2cpp::set_text(*label, LABEL)?;
    }
    Ok(labels)
}

fn check(page: &Page, shown: &Shown) -> Result<Exit, String> {
    if page.foreign_tab_shown()? {
        return Ok(Exit::Forget);
    }
    let other_clicked = !il2cpp::interactable(page.other_button)?;
    if other_clicked || !page.other_shown()? {
        return Ok(Exit::Leave { reselect_other: other_clicked });
    }
    let listed = page.shown_rows();
    for group in &shown.groups {
        if !listed.contains(group) || !il2cpp::alive(*group) {
            return Ok(Exit::Rebuild);
        }
    }
    Ok(Exit::Stay)
}

/// Hides the game's Other groups and adds ours; a partial build is put back on error.
fn show(page: &Page, title: Option<String>) -> Result<Shown, String> {
    let mut shown = Shown::default();
    match fill(page, &mut shown, title) {
        Ok(()) => Ok(shown),
        Err(error) => {
            let _ = leave(page, &shown);
            Err(error)
        }
    }
}

fn fill(page: &Page, shown: &mut Shown, title: Option<String>) -> Result<(), String> {
    let o = offsets();
    let title_text: Obj = read(page.view, o.page_title);
    shown.lang = locale::current();
    shown.title = match title {
        Some(title) => title,
        // Still ours after a language rebuild, unless the game localized it again meanwhile.
        None => Some(il2cpp::text(title_text)?).filter(|text| text != LABEL).unwrap_or_default(),
    };
    for item in page.shown_rows() {
        let object = game_object(item)?;
        if il2cpp::active_self(object)? {
            il2cpp::set_active(object, false)?;
            shown.hidden.push(item);
        }
    }
    let navigation: Obj = read(page.ctx, o.context_navigation_rows);
    shown.navigation = list_items(navigation);
    il2cpp::list_clear(navigation)?;

    let config = crate::config::get();
    let settings = add_group(page, shown, tr("group_settings"))?;
    for row in &rows::ROWS {
        let offer = row.offer();
        let shown_index = row.index(&config, offer).unwrap_or(0);
        let (_, dropdown) = add_dropdown(page.view, settings, row.label.text(), &row.labels(offer), shown_index)?;
        shown.settings.push(SettingRow { row, dropdown, shown: shown_index, offer });
    }
    // Rows sit in add order, so this one stays last.
    if crate::debug::enabled() {
        let shown_index = crate::overlay::is_visible() as usize;
        let (_, dropdown) = add_dropdown(page.view, settings, DEBUG_OVERLAY_LABEL, &DEBUG_OVERLAY_OPTIONS, shown_index)?;
        shown.debug_overlay = Some((dropdown, shown_index));
    }

    il2cpp::set_text(title_text, LABEL)
}

fn add_group(page: &Page, shown: &mut Shown, title: &str) -> Result<Obj, String> {
    let group = il2cpp::add_other_setting_group(page.view)?;
    if group.is_null() {
        return Err("AddOtherSettingGroup returned no group".into());
    }
    if read::<usize>(group, offsets().group_slider_preprocess) != 0 {
        il2cpp::remove_item(page.other, group)?;
        return Err("the Other tab handed out a group with a slider preprocess".into());
    }
    shown.groups.push(group);
    il2cpp::set_group_title(group, title)?;
    Ok(group)
}

fn add_dropdown(view: Obj, group: Obj, description: &str, labels: &[&str], value: usize) -> Result<(Obj, Obj), String> {
    let setting = il2cpp::add_dropdown_setting(group)?;
    if setting.is_null() {
        return Err("AddDropdownSetting returned no row".into());
    }
    let dropdown = il2cpp::dropdown(setting)?;
    if dropdown.is_null() {
        return Err("AddDropdownSetting returned no dropdown".into());
    }
    let mut option_type = Obj(OPTION_TYPE.load(Ordering::Relaxed) as *mut c_void);
    if option_type.is_null() {
        option_type = find_option_type(view, dropdown)?;
        OPTION_TYPE.store(option_type.0 as usize, Ordering::Relaxed);
    }
    // The game's own registration clears runtime listeners first, so a pooled row recovers.
    il2cpp::remove_all_listeners(dropdown)?;
    il2cpp::set_setting_active(setting, true)?;
    il2cpp::set_interactable(dropdown, true)?;
    il2cpp::clear_options(dropdown)?;
    append_options(dropdown, option_type, labels)?;
    il2cpp::set_value(dropdown, value as i32)?;
    il2cpp::refresh_shown_value(dropdown)?;
    il2cpp::set_description(setting, description)?;
    Ok((setting, dropdown))
}

fn append_options(dropdown: Obj, option_type: Obj, labels: &[&str]) -> Result<(), String> {
    let options = il2cpp::options(dropdown)?;
    il2cpp::list_reserve(options, option_type, labels.len())?;
    // Store each option before making the next: the GC doesn't scan the Rust heap.
    for label in labels {
        il2cpp::list_push(options, il2cpp::new_option(option_type, label)?)?;
    }
    Ok(())
}

/// Type.GetType is obfuscated in Genshin's corlib, so take the type from a live option.
fn find_option_type(view: Obj, dropdown: Obj) -> Result<Obj, String> {
    let dropdown_type = il2cpp::get_type(dropdown)?;
    let dropdowns = il2cpp::components_in_children(view, dropdown_type, true)?;
    for candidate in array_items(dropdowns) {
        let first = list_items(il2cpp::options(candidate)?).into_iter().find(|o| !o.is_null());
        if let Some(option) = first {
            return il2cpp::get_type(option);
        }
    }
    Err("no dropdown option to take Dropdown.OptionData from".into())
}

fn any_list_open(shown: &Shown) -> Result<bool, String> {
    for dropdown in shown.settings.iter().map(|s| s.dropdown).chain(shown.debug_overlay.map(|d| d.0)) {
        if il2cpp::has_dropdown_list(dropdown)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn restore_page_title(page: &Page, title: &str) -> Result<(), String> {
    let title_text: Obj = read(page.view, offsets().page_title);
    if !title.is_empty() && il2cpp::text(title_text)? == LABEL {
        il2cpp::set_text(title_text, title)?;
    }
    Ok(())
}

/// Puts Other back as the game built it; every step runs even if an earlier one failed.
fn leave(page: &Page, shown: &Shown) -> Result<(), String> {
    let mut result = Ok(());
    let mut note = |step: Result<(), String>| {
        if result.is_ok() {
            result = step;
        }
    };
    let dropdowns = shown.settings.iter().map(|s| s.dropdown).chain(shown.debug_overlay.map(|d| d.0));
    for dropdown in dropdowns {
        note(il2cpp::has_dropdown_list(dropdown).and_then(|open| if open { il2cpp::hide(dropdown) } else { Ok(()) }));
    }
    let listed = page.shown_rows();
    for group in shown.groups.iter().filter(|g| listed.contains(g)) {
        note(il2cpp::clear_group(*group));
        note(il2cpp::remove_item(page.other, *group));
    }
    let listed = page.shown_rows();
    for item in shown.hidden.iter().filter(|i| listed.contains(i)) {
        note(game_object(*item).and_then(|object| il2cpp::set_active(object, true)));
    }
    // Another tab refills the list when it builds; only an empty one is still ours.
    let navigation: Obj = read(page.ctx, offsets().context_navigation_rows);
    if !shown.navigation.is_empty() && list_items(navigation).is_empty() {
        for row in &shown.navigation {
            note(il2cpp::list_push(navigation, *row));
        }
    }
    note(restore_page_title(page, &shown.title));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_exit_but_stay_has_a_log_name() {
        let exits = [Exit::Forget, Exit::Leave { reselect_other: true }, Exit::Leave { reselect_other: false }, Exit::Rebuild];
        assert!(exits.iter().all(|exit| exit.name() != Exit::Stay.name()));
    }
}
