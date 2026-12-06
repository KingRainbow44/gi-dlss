use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use super::dxbc::Reflection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderKind {
    Vertex,
    Pixel,
    Compute,
}

#[derive(Debug)]
pub struct ShaderInfo {
    pub kind: ShaderKind,
    pub reflection: Reflection,
    pub role: super::super::passes::ShaderRole,
}

static SHADERS: Mutex<Option<HashMap<usize, Arc<ShaderInfo>>>> = Mutex::new(None);

pub fn register_shader(pointer: usize, info: ShaderInfo) -> Arc<ShaderInfo> {
    let info = Arc::new(info);
    let mut shaders = SHADERS.lock().unwrap_or_else(|e| e.into_inner());
    shaders.get_or_insert_with(HashMap::new).insert(pointer, info.clone());
    info
}

pub fn lookup_shader(pointer: usize) -> Option<Arc<ShaderInfo>> {
    if pointer == 0 {
        return None;
    }
    let shaders = SHADERS.lock().unwrap_or_else(|e| e.into_inner());
    shaders.as_ref()?.get(&pointer).cloned()
}

pub const SRV_SLOTS: usize = 32;
pub const CB_SLOTS: usize = 14;
pub const RTV_SLOTS: usize = 8;
pub const UAV_SLOTS: usize = 8;

/// What the game has bound on the immediate context, mirrored by the setter hooks.
pub struct ContextState {
    pub vs: Option<Arc<ShaderInfo>>,
    pub ps: Option<Arc<ShaderInfo>>,
    pub cs: Option<Arc<ShaderInfo>>,
    pub vs_cb: [usize; CB_SLOTS],
    pub ps_cb: [usize; CB_SLOTS],
    pub cs_cb: [usize; CB_SLOTS],
    pub ps_srv: [usize; SRV_SLOTS],
    pub cs_srv: [usize; SRV_SLOTS],
    pub cs_uav: [usize; UAV_SLOTS],
    pub rtv: [usize; RTV_SLOTS],
    pub dsv: usize,
    pub viewport: [f32; 4],
    pub shadows: HashMap<usize, Vec<u8>>,
    pub pending_maps: HashMap<usize, (usize, u32)>,
}

impl ContextState {
    fn new() -> Self {
        Self {
            vs: None,
            ps: None,
            cs: None,
            vs_cb: [0; CB_SLOTS],
            ps_cb: [0; CB_SLOTS],
            cs_cb: [0; CB_SLOTS],
            ps_srv: [0; SRV_SLOTS],
            cs_srv: [0; SRV_SLOTS],
            cs_uav: [0; UAV_SLOTS],
            rtv: [0; RTV_SLOTS],
            dsv: 0,
            viewport: [0.0; 4],
            shadows: HashMap::new(),
            pending_maps: HashMap::new(),
        }
    }

    /// Last CPU-written bytes of a constant buffer, if it has been shadowed.
    pub fn shadow(&self, buffer: usize) -> Option<&[u8]> {
        self.shadows.get(&buffer).map(|v| v.as_slice())
    }
}

/// After Unity reallocates: shadows are keyed by address, and a new buffer can land on an old one.
pub fn clear_shadows() {
    if let Some(mut s) = context() {
        s.shadows.clear();
    }
}

static CONTEXT: Mutex<Option<ContextState>> = Mutex::new(None);

thread_local! {
    static INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub struct ContextGuard {
    guard: MutexGuard<'static, Option<ContextState>>,
}

impl std::ops::Deref for ContextGuard {
    type Target = ContextState;
    fn deref(&self) -> &ContextState {
        self.guard.as_ref().unwrap()
    }
}

impl std::ops::DerefMut for ContextGuard {
    fn deref_mut(&mut self) -> &mut ContextState {
        self.guard.as_mut().unwrap()
    }
}

/// Locks the mirrored state, or None while our own D3D work is running on this thread (re-entry from NGX etc).
pub fn context() -> Option<ContextGuard> {
    if INSIDE.with(|inside| inside.get()) {
        return None;
    }
    let mut guard = CONTEXT.try_lock().ok()?;
    if guard.is_none() {
        *guard = Some(ContextState::new());
    }
    Some(ContextGuard { guard })
}

static GAME_CONTEXT: AtomicUsize = AtomicUsize::new(0);

pub fn set_game_context(context: usize) {
    GAME_CONTEXT.store(context, Ordering::Release);
}

/// Like `context`, but None for non-game contexts once the game's immediate one is known.
pub fn game_context(context: *mut c_void) -> Option<ContextGuard> {
    let game = GAME_CONTEXT.load(Ordering::Acquire);
    if game != 0 && game != context as usize {
        return None;
    }
    self::context()
}

/// Marks the current thread as running our own D3D calls so the hooks pass them straight through.
pub struct OwnWork(bool);

impl OwnWork {
    pub fn begin() -> Self {
        OwnWork(INSIDE.with(|inside| inside.replace(true)))
    }
}

impl Drop for OwnWork {
    fn drop(&mut self) {
        INSIDE.with(|inside| inside.set(self.0));
    }
}
