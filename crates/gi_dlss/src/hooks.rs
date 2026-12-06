use std::sync::Mutex;

use detour::RawDetour;

static INSTALLED: Mutex<Vec<RawDetour>> = Mutex::new(Vec::new());

/// Inline-hooks `target`, storing the trampoline in `original` before the detour goes live.
pub unsafe fn install(original: &Original, name: &str, target: *const (), detour: *const ()) -> bool {
    let hook = match unsafe { RawDetour::new(target, detour) } {
        Ok(hook) => hook,
        Err(error) => {
            crate::error!("hook {name} at {target:p}: {error}");
            return false;
        }
    };
    original.set(hook.trampoline());
    if let Err(error) = unsafe { hook.enable() } {
        original.set(std::ptr::null());
        crate::error!("enable {name} at {target:p}: {error}");
        return false;
    }
    INSTALLED.lock().unwrap_or_else(|e| e.into_inner()).push(hook);
    crate::info!("hooked {name} at {target:p}");
    true
}

/// Stores a trampoline so a detour can call through it; zero until the hook is installed.
pub struct Original(std::sync::atomic::AtomicUsize);

impl Original {
    pub const fn new() -> Self {
        Self(std::sync::atomic::AtomicUsize::new(0))
    }

    pub fn set(&self, trampoline: *const ()) {
        self.0.store(trampoline as usize, std::sync::atomic::Ordering::Release);
    }

    pub fn get<F: Copy>(&self) -> F {
        let address = self.0.load(std::sync::atomic::Ordering::Acquire);
        assert_eq!(size_of::<F>(), size_of::<usize>());
        unsafe { std::mem::transmute_copy(&address) }
    }
}
