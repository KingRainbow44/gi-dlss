//! Target FPS's VSync and Dynamic (VRR) entries: Unity's vSyncCount and how gi-dlss presents.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicUsize, Ordering};

use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Threading::GetCurrentProcess;

/// `sub rsp, 28h; call GetQualitySettings`, then the current level's vSyncCount; bytes 5..9 are the call.
const GETTER: [u8; 33] = [
    0x48, 0x83, 0xEC, 0x28, 0xE8, 0, 0, 0, 0, 0x48, 0x63, 0x48, 0x5C, 0x48, 0x8B, 0x40, 0x40, 0x48, 0x69, 0xD1, 0xB0, 0x01, 0x00,
    0x00, 0x8B, 0x44, 0x02, 0x6C, 0x48, 0x83, 0xC4, 0x28, 0xC3,
];
const LEVEL_INDEX: usize = 0x5C;
const LEVELS: usize = 0x40;
const LEVEL_SIZE: usize = 0x1B0;
const VSYNC_COUNT: usize = 0x6C;
/// `push rbx; sub rsp, 20h; mov ebx, ecx; call GetQualitySettings; ...; jmp SetVSyncCount`; 9..13 the call.
const SETTER_CODE: [u8; 24] = [
    0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0xD9, 0xE8, 0, 0, 0, 0, 0x48, 0x8B, 0xC8, 0x8B, 0xD3, 0x48, 0x83, 0xC4, 0x20, 0x5B, 0xE9,
];
/// `mov rcx, rax; mov edx, ebx` at 13..18; 7.3 emits the two moves the other way round.
const SETTER_MOVES: [u8; 5] = [0x48, 0x8B, 0xC8, 0x8B, 0xD3];
const LOGGED_OVERRIDES: u32 = 10;
const DLSSG_UNKNOWN: u8 = 0;
const DLSSG_NO: u8 = 1;
const DLSSG_YES: u8 = 2;
const NO_PENDING: i32 = -1;

type QualitySettingsFn = unsafe extern "C-unwind" fn() -> usize;
type SetFn = unsafe extern "C-unwind" fn(i32);

static QUALITY_SETTINGS: AtomicUsize = AtomicUsize::new(0);
static SETTER: AtomicUsize = AtomicUsize::new(0);
/// A Target FPS row can pick the mode and the game's V-Sync row is hidden while it does.
static PICKABLE: AtomicBool = AtomicBool::new(false);
/// The game's own vSyncCount as last seen, which an absent `[display] sync` carries over.
static GAME: AtomicI32 = AtomicI32::new(0);
/// The game's value, handed back by a plain store the engine has not heard of yet.
static PENDING: AtomicI32 = AtomicI32::new(NO_PENDING);
static CARRIED: AtomicBool = AtomicBool::new(false);
static WARNED_UNKNOWN: AtomicBool = AtomicBool::new(false);
static BRIDGE_GENERATING: AtomicBool = AtomicBool::new(false);
static DLSSG_VSYNC: AtomicU8 = AtomicU8::new(DLSSG_UNKNOWN);
static OVERRIDES: AtomicU32 = AtomicU32::new(0);
static HELD: Mutex<Held> = Mutex::new(Held { stored: None, game: 0, notified: 0 });

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sync {
    /// vSyncCount 0; Target FPS's rate holds the frame rate.
    Off,
    VSync,
    /// Tearing allowed, held just under refresh so G-SYNC never leaves its range.
    Vrr,
}

impl Sync {
    pub fn parse(text: &str) -> Option<Sync> {
        match text.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Sync::Off),
            "vsync" => Some(Sync::VSync),
            "vrr" => Some(Sync::Vrr),
            _ => None,
        }
    }

    /// The value written to `[display] sync`.
    pub fn key(self) -> &'static str {
        match self {
            Sync::Off => "off",
            Sync::VSync => "vsync",
            Sync::Vrr => "vrr",
        }
    }

    pub(crate) fn vsync_count(self) -> i32 {
        if self == Sync::VSync { 1 } else { 0 }
    }
}

/// The field as gi-dlss left it, the value it hands back and the last one the engine setter saw.
struct Held {
    /// Our last store; None while the game owns the field.
    stored: Option<i32>,
    game: i32,
    notified: i32,
}

impl Held {
    /// The game only writes through the setter, so anything not ours is its value, notified.
    fn observe(&mut self, current: i32) {
        if self.stored != Some(current) {
            self.stored = None;
            self.game = current;
            self.notified = current;
        }
    }

    /// The mode's value, else the game's while ours may still be in the field.
    fn target(&self, wanted: Option<i32>) -> Option<i32> {
        wanted.or(self.stored.map(|_| self.game))
    }

    /// Present thread: the value to store directly; the engine hears nothing of it.
    fn present(&mut self, current: i32, wanted: Option<i32>) -> Option<i32> {
        self.observe(current);
        let value = self.target(wanted)?;
        self.stored = Some(value);
        (current != value).then_some(value)
    }

    /// Main thread: the setter's value, and true when the field already holds it.
    fn apply(&mut self, current: i32, wanted: Option<i32>) -> Option<(i32, bool)> {
        self.observe(current);
        let value = self.target(wanted)?;
        let call = current != value || self.notified != value;
        self.stored = wanted.is_some().then_some(value);
        self.notified = value;
        call.then_some((value, current == value))
    }

    /// The game's value while it sits in the field un-notified.
    fn pending(&self, wanted: Option<i32>) -> i32 {
        match (wanted, self.stored) {
            (None, Some(_)) if self.notified != self.game => self.game,
            _ => NO_PENDING,
        }
    }
}

/// Binds the engine's vSyncCount; `[display] sync` is carried over once gi-dlss first takes it.
pub fn bind() {
    let bound = crate::engine::bind_vsync_count().and_then(|(get, set)| Ok((quality_settings(get)?, checked_setter(set)?)));
    let (quality, set) = match bound {
        Ok(functions) => functions,
        Err(error) => return crate::warn!("vsync: off ({error})"),
    };
    QUALITY_SETTINGS.store(quality, Ordering::Release);
    let Some(current) = field().map(|field| field.load(Ordering::Relaxed)) else {
        QUALITY_SETTINGS.store(0, Ordering::Release);
        return crate::warn!("vsync: off (no current quality level)");
    };
    GAME.store(current, Ordering::Relaxed);
    let mut held = lock();
    held.game = current;
    held.notified = current;
    drop(held);
    SETTER.store(set, Ordering::Release);
    PICKABLE.store(true, Ordering::Release);
    crate::info!("vsync: on, the game's vSyncCount is {current}");
}

/// The Target FPS row is off for the session, so the game's own V-Sync row takes over again.
pub fn give_up() {
    if PICKABLE.swap(false, Ordering::AcqRel) {
        crate::warn!("vsync: the game's V-Sync row is back (no Target FPS row)");
    }
}

fn lock() -> std::sync::MutexGuard<'static, Held> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

fn quality_settings(getter: usize) -> Result<usize, String> {
    let mut bytes = [0u8; GETTER.len()];
    let mut read = 0usize;
    unsafe { ReadProcessMemory(GetCurrentProcess(), getter as *const _, bytes.as_mut_ptr() as *mut _, bytes.len(), Some(&mut read)) }
        .map_err(|error| format!("reading the getter: {error}"))?;
    if read != bytes.len() {
        return Err("getter bytes unreadable".into());
    }
    decode_getter(getter, &bytes).ok_or_else(|| format!("unexpected code at the getter {getter:#x}"))
}

/// An exact version match trusts the RVA alone, so the setter's code is checked here.
fn checked_setter(setter: usize) -> Result<usize, String> {
    let mut bytes = [0u8; SETTER_CODE.len()];
    let mut read = 0usize;
    unsafe { ReadProcessMemory(GetCurrentProcess(), setter as *const _, bytes.as_mut_ptr() as *mut _, bytes.len(), Some(&mut read)) }
        .map_err(|error| format!("reading the setter: {error}"))?;
    if read != bytes.len() || !setter_matches(&bytes) {
        return Err(format!("unexpected code at the setter {setter:#x}"));
    }
    Ok(setter)
}

fn setter_matches(bytes: &[u8; SETTER_CODE.len()]) -> bool {
    let moves = &bytes[13..18];
    bytes.iter().zip(SETTER_CODE).enumerate().all(|(i, (&byte, expected))| (9..18).contains(&i) || byte == expected)
        && (moves == SETTER_MOVES || (moves[..2] == SETTER_MOVES[3..] && moves[2..] == SETTER_MOVES[..3]))
}

/// GetQualitySettings, from the call in a getter that reads the offsets this module assumes.
fn decode_getter(getter: usize, bytes: &[u8; GETTER.len()]) -> Option<usize> {
    if bytes.iter().zip(GETTER).enumerate().any(|(i, (&byte, expected))| !(5..9).contains(&i) && byte != expected) {
        return None;
    }
    let displacement = i32::from_le_bytes(bytes[5..9].try_into().ok()?);
    (getter + 9).checked_add_signed(displacement as isize)
}

/// The current quality level's vSyncCount; reading it is all the engine getter does too.
fn field() -> Option<&'static AtomicI32> {
    let function = QUALITY_SETTINGS.load(Ordering::Acquire);
    if function == 0 {
        return None;
    }
    let settings = unsafe { std::mem::transmute::<usize, QualitySettingsFn>(function)() };
    if settings == 0 {
        return None;
    }
    let index = unsafe { *((settings + LEVEL_INDEX) as *const i32) };
    let levels = unsafe { *((settings + LEVELS) as *const usize) };
    if index < 0 || levels == 0 {
        return None;
    }
    Some(unsafe { &*((levels + index as usize * LEVEL_SIZE + VSYNC_COUNT) as *const AtomicI32) })
}

fn carried(game: i32) -> Sync {
    if game > 0 { Sync::VSync } else { Sync::Off }
}

/// `[display] sync`; absent means the game's V-Sync as gi-dlss first saw it, unknown text means off.
pub fn configured(sync: Option<&str>, game: i32) -> Sync {
    match sync {
        Some(text) => Sync::parse(text).unwrap_or(Sync::Off),
        None => carried(game),
    }
}

/// Saves the game's V-Sync as `[display] sync` the first time gi-dlss takes it, not before.
fn carry_over(mode: Option<Sync>) {
    let Some(sync) = mode else { return };
    if crate::config::get().display.sync.is_some() || CARRIED.swap(true, Ordering::Relaxed) {
        return;
    }
    match crate::config::save(&[("display", "sync", sync.key().into())]) {
        Ok(()) => crate::info!("vsync: display.sync = \"{}\" from the game's V-Sync", sync.key()),
        Err(error) => crate::warn!("vsync: saving display.sync: {error}"),
    }
}

/// The mode gi-dlss enforces; None leaves V-Sync to the game: DLSS off, client override, or no Target FPS row.
pub fn mode() -> Option<Sync> {
    if SETTER.load(Ordering::Acquire) == 0 || !PICKABLE.load(Ordering::Acquire) || !crate::fps::is_bound() || crate::api::client_override() {
        return None;
    }
    let config = crate::config::get();
    if !config.general.enabled {
        return None;
    }
    let sync = config.display.sync.as_deref();
    if let Some(text) = sync.filter(|text| Sync::parse(text).is_none())
        && !WARNED_UNKNOWN.swap(true, Ordering::Relaxed)
    {
        crate::warn!("vsync: unknown display.sync {text:?}, using \"off\"");
    }
    Some(configured(sync, GAME.load(Ordering::Relaxed)))
}

/// Target FPS's entries after the rates: VSync always, Dynamic (VRR) on a VRR display or while picked.
pub fn entries(vrr_capable: bool, current: Sync) -> Vec<Sync> {
    let vrr = vrr_capable || current == Sync::Vrr;
    [Sync::VSync].into_iter().chain(vrr.then_some(Sync::Vrr)).collect()
}

/// Present thread: keeps vSyncCount at the mode's value, or stores the game's back once unmanaged.
pub fn on_present() {
    let Some(field) = field() else { return };
    let mode = mode();
    carry_over(mode);
    let wanted = mode.map(Sync::vsync_count);
    // Never waits: the main thread may hold it around the engine setter.
    let Ok(mut held) = HELD.try_lock() else { return };
    let before = held.stored;
    let current = field.load(Ordering::Relaxed);
    let write = held.present(current, wanted);
    GAME.store(held.game, Ordering::Relaxed);
    PENDING.store(held.pending(wanted), Ordering::Relaxed);
    let Some(write) = write else { return };
    // The engine setter's own aligned store minus its device notify; Present takes our interval instead.
    field.store(write, Ordering::Relaxed);
    match mode {
        Some(sync) if before != Some(write) => crate::info!("vsync: vSyncCount {write} for {}", sync.key()),
        Some(_) if OVERRIDES.fetch_add(1, Ordering::Relaxed) < LOGGED_OVERRIDES => {
            crate::info!("vsync: kept vSyncCount {write} over the game's {current}")
        }
        Some(_) => {}
        None => crate::info!("vsync: vSyncCount back to the game's {write}, engine told on the next Settings visit"),
    }
}

/// Main thread only: the engine setter, so the device hears of it, and the game's value once unmanaged.
pub fn apply() {
    let setter = SETTER.load(Ordering::Acquire);
    let Some(field) = field().filter(|_| setter != 0) else { return };
    let mode = mode();
    let wanted = mode.map(Sync::vsync_count);
    let mut held = lock();
    let current = field.load(Ordering::Relaxed);
    let Some((value, already)) = held.apply(current, wanted) else { return };
    if already {
        // The setter returns early on an equal value, so it would never notify.
        field.store(if value == 0 { 1 } else { 0 }, Ordering::Relaxed);
    }
    // Held across the call so the present thread can't record the old value as the game's.
    unsafe { std::mem::transmute::<usize, SetFn>(setter)(value) };
    GAME.store(held.game, Ordering::Relaxed);
    PENDING.store(held.pending(wanted), Ordering::Relaxed);
    drop(held);
    match mode {
        Some(sync) => crate::info!("vsync: vSyncCount {value} for {}, engine told", sync.key()),
        None => crate::info!("vsync: vSyncCount back to the game's {value}, engine told"),
    }
}

/// Present thread: DLSS-G's bIsVsyncSupportAvailable, read with its state every frame.
pub fn note_dlssg_vsync(supported: bool) {
    let value = if supported { DLSSG_YES } else { DLSSG_NO };
    if DLSSG_VSYNC.swap(value, Ordering::Relaxed) != value {
        crate::info!("vsync: DLSS-G VSync supported: {supported}");
    }
}

pub fn dlssg_vsync() -> bool {
    DLSSG_VSYNC.load(Ordering::Relaxed) == DLSSG_YES
}

/// Sync interval for a Present gi-dlss passes on to the game's own swap chain.
pub fn game_interval(sync: u32) -> u32 {
    match mode() {
        Some(Sync::VSync) => 1,
        Some(Sync::Off | Sync::Vrr) => 0,
        None => unmanaged_interval(sync),
    }
}

/// Unity's interval lags a handed-back value until the engine setter runs.
fn unmanaged_interval(sync: u32) -> u32 {
    match PENDING.load(Ordering::Relaxed) {
        NO_PENDING => sync,
        game => game.clamp(0, 4) as u32,
    }
}

/// The D3D12 bridge's sync interval and whether it may tear.
pub fn bridge_present(generating: bool, game_sync: u32, tearing: bool) -> (u32, bool) {
    BRIDGE_GENERATING.store(generating, Ordering::Relaxed);
    present(mode(), generating, unmanaged_interval(game_sync), tearing, dlssg_vsync())
}

/// Whether the bridge's last Present was a generating one, so fps caps the same frames.
pub fn generating() -> bool {
    crate::fg::presented_per_rendered() != 0 && BRIDGE_GENERATING.load(Ordering::Relaxed)
}

/// DLSS-G guide 22.2: VSync is SyncInterval 1, only where bIsVsyncSupportAvailable says so.
pub(crate) fn present(mode: Option<Sync>, generating: bool, game_sync: u32, tearing: bool, dlssg_vsync: bool) -> (u32, bool) {
    let sync = match mode {
        Some(Sync::VSync) if !generating || dlssg_vsync => return (1, false),
        // Still tear-free; fps caps it at refresh since DLSS-G won't wait for vblank.
        Some(Sync::VSync) => return (0, false),
        Some(Sync::Off | Sync::Vrr) => 0,
        // DLSS-G paces its own frames; vsync on a composed window just queues them behind DWM.
        None if generating => 0,
        None => game_sync.min(1),
    };
    (sync, sync == 0 && tearing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_parse_and_carry_the_game_over() {
        assert_eq!(Sync::parse(" VSync "), Some(Sync::VSync));
        assert_eq!(Sync::parse("vrr"), Some(Sync::Vrr));
        assert_eq!(Sync::parse("on"), None);
        for sync in [Sync::Off, Sync::VSync, Sync::Vrr] {
            assert_eq!(Sync::parse(sync.key()), Some(sync));
        }
        assert_eq!(configured(None, 1), Sync::VSync);
        assert_eq!(configured(None, 0), Sync::Off);
        assert_eq!(configured(Some("off"), 1), Sync::Off);
        assert_eq!(configured(Some("garbage"), 1), Sync::Off);
        assert_eq!(configured(Some("vrr"), 0), Sync::Vrr);
    }

    #[test]
    fn vrr_is_offered_on_a_vrr_display_or_while_picked() {
        assert_eq!(entries(false, Sync::Off), [Sync::VSync]);
        assert_eq!(entries(true, Sync::Off), [Sync::VSync, Sync::Vrr]);
        assert_eq!(entries(false, Sync::Vrr), [Sync::VSync, Sync::Vrr]);
        assert_eq!(entries(false, Sync::VSync), [Sync::VSync]);
    }

    /// The field and what the engine heard, with the native setter's early return on an equal value.
    struct Engine {
        field: i32,
        notified: i32,
    }

    impl Engine {
        fn set(&mut self, value: i32) {
            if self.field != value {
                self.field = value;
                self.notified = value;
            }
        }

        fn present(&mut self, held: &mut Held, wanted: Option<i32>) {
            if let Some(value) = held.present(self.field, wanted) {
                self.field = value;
            }
        }

        fn apply(&mut self, held: &mut Held, wanted: Option<i32>) {
            if let Some((value, already)) = held.apply(self.field, wanted) {
                if already {
                    self.field = if value == 0 { 1 } else { 0 };
                }
                self.set(value);
            }
        }
    }

    fn bound(game: i32) -> (Engine, Held) {
        (Engine { field: game, notified: game }, Held { stored: None, game, notified: game })
    }

    #[test]
    fn held_value_follows_the_mode_and_goes_back_to_the_game() {
        let (mut engine, mut held) = bound(1);
        engine.present(&mut held, Some(0));
        assert_eq!((engine.field, engine.notified), (0, 1));
        // The game's own apply wrote 1 again through the setter; it stays the value to hand back.
        engine.set(1);
        engine.present(&mut held, Some(0));
        assert_eq!((engine.field, held.game), (0, 1));
        engine.present(&mut held, None);
        assert_eq!((engine.field, held.pending(None)), (1, NO_PENDING));
        engine.present(&mut held, None);
        assert_eq!(held.present(1, None), None);
        // Unmanaged, the game changed it after our last write: nothing to restore.
        let (mut engine, mut held) = bound(0);
        engine.present(&mut held, Some(1));
        engine.set(0);
        engine.present(&mut held, None);
        assert_eq!((engine.field, held.stored), (0, None));
    }

    #[test]
    fn the_engine_hears_the_value_a_direct_store_put_in_first() {
        let (mut engine, mut held) = bound(1);
        engine.present(&mut held, Some(0));
        engine.apply(&mut held, Some(0));
        assert_eq!((engine.field, engine.notified), (0, 0));
        engine.apply(&mut held, Some(0));
        assert_eq!(held.apply(0, Some(0)), None);
        // Client override or DLSS off outside Settings: the present thread stores 1 back, the engine still has 0.
        engine.present(&mut held, None);
        assert_eq!((engine.field, engine.notified, held.pending(None)), (1, 0, 1));
        engine.apply(&mut held, None);
        assert_eq!((engine.field, engine.notified, held.pending(None), held.stored), (1, 1, NO_PENDING, None));
        assert_eq!(held.apply(1, None), None);
        // Never touched: nothing to hand back or notify.
        let (mut engine, mut held) = bound(1);
        engine.apply(&mut held, None);
        assert_eq!((engine.field, engine.notified, held.stored), (1, 1, None));
    }

    #[test]
    fn checks_the_setter() {
        let mut bytes = SETTER_CODE;
        bytes[9..13].copy_from_slice(&0x00E3_0557i32.to_le_bytes());
        assert!(setter_matches(&bytes));
        bytes[13..18].copy_from_slice(&[0x8B, 0xD3, 0x48, 0x8B, 0xC8]);
        assert!(setter_matches(&bytes));
        bytes[13..18].copy_from_slice(&[0x8B, 0xD3, 0x8B, 0xD3, 0xC8]);
        assert!(!setter_matches(&bytes));
        bytes[13..18].copy_from_slice(&SETTER_MOVES);
        bytes[7] = 0xDA;
        assert!(!setter_matches(&bytes));
    }

    #[test]
    fn presents_follow_the_mode() {
        let off = |generating, game| present(None, generating, game, true, true);
        assert_eq!(off(true, 1), (0, true));
        assert_eq!(off(false, 1), (1, false));
        assert_eq!(off(false, 0), (0, true));
        assert_eq!(present(None, false, 0, false, true), (0, false));
        for generating in [false, true] {
            assert_eq!(present(Some(Sync::Off), generating, 1, true, true), (0, true));
            assert_eq!(present(Some(Sync::Vrr), generating, 1, true, false), (0, true));
            assert_eq!(present(Some(Sync::VSync), generating, 0, true, true), (1, false));
        }
        assert_eq!(present(Some(Sync::VSync), false, 0, true, false), (1, false));
        assert_eq!(present(Some(Sync::VSync), true, 0, true, false), (0, false));
        assert_eq!([Sync::Off, Sync::VSync, Sync::Vrr].map(Sync::vsync_count), [0, 1, 0]);
    }

    #[test]
    fn decodes_the_getter() {
        let getter = 0x98AB80usize;
        let mut bytes = GETTER;
        bytes[5..9].copy_from_slice(&0x00E3_0557i32.to_le_bytes());
        assert_eq!(decode_getter(getter, &bytes), Some(0x17BB0E0));
        bytes[27] = 0x68;
        assert_eq!(decode_getter(getter, &bytes), None);
    }
}
