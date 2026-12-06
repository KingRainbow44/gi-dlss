pub mod api;
pub mod astrolabe;
pub mod config;
pub mod dev;
pub mod engine;
pub mod d3d11;
pub mod debug;
pub mod diag;
pub mod ffi;
pub mod fg;
pub mod fps;
pub mod gsync;
pub mod hooks;
pub mod il2cpp;
pub mod locale;
pub mod log;
pub mod menu;
pub mod overlay;
pub mod passes;
pub mod platform;
pub mod profile;
pub mod render_scale;
pub mod sr;
pub mod vsync;

#[cfg(test)]
mod repo_guard;

use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HMODULE};
use windows::Win32::System::Environment::{GetEnvironmentVariableW, SetEnvironmentVariableW};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::Win32::System::Threading::{CreateEventW, CreateThread, SetEvent, THREAD_CREATION_FLAGS, WaitForSingleObject};
use windows::core::{PCWSTR, w};

static MODULE: AtomicUsize = AtomicUsize::new(0);
static PRIMARY: AtomicBool = AtomicBool::new(false);
// Set by the primary once its log is open, so it cannot truncate an idle copy's lines.
static LOG_READY: AtomicUsize = AtomicUsize::new(0);
const PRIMARY_VARIABLE: PCWSTR = w!("GI_DLSS_PRIMARY");

#[unsafe(no_mangle)]
extern "system" fn DllMain(module: HINSTANCE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        MODULE.store(module.0 as usize, Ordering::Relaxed);
        astrolabe::detect_proxy();
        PRIMARY.store(claim_process(module.0 as usize), Ordering::Relaxed);
        unsafe {
            if let Ok(thread) = CreateThread(None, 0, Some(start), None, THREAD_CREATION_FLAGS(0), None) {
                let _ = CloseHandle(thread);
            }
        }
    }
    1
}

/// The first gi_dlss image in the process wins and publishes its module for idle copies.
fn claim_process(module: usize) -> bool {
    let pid = std::process::id();
    let name: Vec<u16> = format!("Local\\gi-dlss-{pid}").encode_utf16().chain(Some(0)).collect();
    // The handle is never closed, the name has to live as long as the process.
    let primary = match unsafe { CreateEventW(None, true, false, PCWSTR(name.as_ptr())) } {
        Ok(event) => {
            LOG_READY.store(event.0 as usize, Ordering::Relaxed);
            unsafe { GetLastError() != ERROR_ALREADY_EXISTS }
        }
        // DllMains run one at a time, so the variable alone still decides.
        Err(_) => primary_module().is_none(),
    };
    if primary {
        let value: Vec<u16> = format!("{pid}:{module:x}").encode_utf16().chain(Some(0)).collect();
        let _ = unsafe { SetEnvironmentVariableW(PRIMARY_VARIABLE, PCWSTR(value.as_ptr())) };
    }
    primary
}

pub(crate) fn is_primary() -> bool {
    PRIMARY.load(Ordering::Relaxed)
}

/// The other copy that runs gi-dlss; child processes inherit the variable, hence the pid.
pub(crate) fn primary_module() -> Option<HMODULE> {
    let mut buffer = [0u16; 64];
    let length = unsafe { GetEnvironmentVariableW(PRIMARY_VARIABLE, Some(&mut buffer)) } as usize;
    let value = String::from_utf16(buffer.get(..length)?).ok()?;
    let (pid, module) = value.split_once(':')?;
    let module = usize::from_str_radix(module, 16).ok()?;
    let other = pid.parse() == Ok(std::process::id()) && module != MODULE.load(Ordering::Relaxed);
    other.then_some(HMODULE(module as *mut c_void))
}

fn signal_log_ready() {
    let event = LOG_READY.load(Ordering::Relaxed);
    if event != 0 && is_primary() {
        let _ = unsafe { SetEvent(HANDLE(event as *mut c_void)) };
    }
}

fn wait_log_ready() {
    let event = LOG_READY.load(Ordering::Relaxed);
    if event != 0 {
        let _ = unsafe { WaitForSingleObject(HANDLE(event as *mut c_void), 10_000) };
    }
}

pub(crate) fn module_path() -> PathBuf {
    let mut buffer = [0u16; 1024];
    let module = HMODULE(MODULE.load(Ordering::Relaxed) as *mut c_void);
    let length = unsafe { GetModuleFileNameW(Some(module), &mut buffer) } as usize;
    PathBuf::from(OsString::from_wide(&buffer[..length]))
}

/// The pre-LocalAppData data folder: `<exe dir>\gi-dlss` as the proxy, else the folder holding this DLL.
fn old_root(proxy: bool, exe: &Path, module: &Path) -> PathBuf {
    let root = if proxy { exe.parent().map(|dir| dir.join("gi-dlss")) } else { module.parent().map(Path::to_path_buf) };
    root.unwrap_or_default()
}

/// The older install when only it still holds the Streamline runtime; None keeps it in `local`.
fn runtime_fallback(local: &Path, old: &Path, streamline: &str) -> Option<PathBuf> {
    let has_runtime = |root: &Path| root.join(streamline).join("sl.interposer.dll").is_file();
    (!old.as_os_str().is_empty() && !has_runtime(local) && has_runtime(old)).then(|| old.to_path_buf())
}

/// Unity needs `<exe name>_Data`, so a renamed client passes and helper exes in Plugins\ do not.
fn is_unity_player(exe: &Path) -> bool {
    let (Some(dir), Some(stem)) = (exe.parent(), exe.file_stem()) else { return false };
    let mut data = stem.to_os_string();
    data.push("_Data");
    dir.join(data).is_dir()
}

fn lists_dlls(loader_txt: &Path) -> bool {
    let text = std::fs::read_to_string(loader_txt).unwrap_or_default();
    text.trim_start_matches('\u{feff}').lines().map(str::trim).any(|line| !line.is_empty() && !line.starts_with('#'))
}

unsafe extern "system" fn start(_: *mut c_void) -> u32 {
    let exe = std::env::current_exe().unwrap_or_default();
    let proxy = astrolabe::is_proxy();
    // The game's helper exes load Astrolabe.dll too: forward only, write nothing.
    if proxy && !is_unity_player(&exe) {
        signal_log_ready();
        return 0;
    }
    let old = old_root(proxy, &exe, &module_path());
    let local_base = config::known_folder(config::Folder::Local);
    let local = config::gidlss_dir(local_base.as_deref(), &old);
    let result = std::panic::catch_unwind(|| {
        // An idle copy must not seed config.toml: it would race the primary's migration.
        let loaded = config::load(&old, is_primary());
        config::set_root(local.clone());
        let fallback = runtime_fallback(&local, &old, &config::get().paths.streamline);
        if let Some(runtime) = &fallback {
            config::set_runtime_root(runtime.clone());
        }
        let log_path = config::resolve(&config::get().paths.logs).join("gi_dlss.log");
        let mode = if proxy { "proxy" } else { "injected" };
        if !is_primary() {
            wait_log_ready();
            log::append(&log_path);
            warn!("second gi-dlss copy (mode {mode}) at {} stays idle; the first one runs", module_path().display());
            return;
        }
        log::open(&log_path);
        signal_log_ready();
        info!("gi-dlss {} loaded from {} (mode {mode}), data in {}", env!("CARGO_PKG_VERSION"), module_path().display(), local.display());
        info!("config: {}", config::path().display());
        if local_base.is_none() {
            warn!("no %LOCALAPPDATA% folder found, data stays in {}", local.display());
        }
        if let Some(runtime) = &fallback {
            warn!("no NVIDIA runtime in {}, loading it from the older install in {}; re-run the installer", local.display(), runtime.display());
        }
        match loaded {
            Ok(notes) => notes.iter().for_each(|note| info!("{note}")),
            Err(error) => error!("config: {error}; using defaults"),
        }
        info!("process: {}", exe.display());
        platform::log();
        if !is_unity_player(&exe) {
            info!("not the game's process, hooks skipped");
            return;
        }
        if proxy && lists_dlls(&old.join("loader.txt")) {
            warn!("loader.txt is only read when injecting gi_dlss_loader.dll; the Astrolabe.dll proxy ignores it");
        }
        profile::load();
        match d3d11::install_hooks() {
            Ok(()) => info!("D3D11 hooks installed"),
            Err(error) => error!("D3D11 hooks: {error}"),
        }
    });
    if result.is_err() {
        if !log::is_open() {
            log::append(&local.join("logs").join("gi_dlss.log"));
        }
        error!("panic during startup");
    }
    signal_log_ready();
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_root_follows_the_install_method() {
        let exe = Path::new(r"C:\Game\GenshinImpact.exe");
        let proxy = Path::new(r"C:\Game\GenshinImpact_Data\Plugins\Astrolabe.dll");
        assert_eq!(old_root(true, exe, proxy), Path::new(r"C:\Game\gi-dlss"));
        assert_eq!(old_root(false, exe, Path::new(r"D:\Mods\gi-dlss\gi_dlss.dll")), Path::new(r"D:\Mods\gi-dlss"));
    }

    #[test]
    fn runtime_falls_back_only_to_an_older_install_that_has_it() {
        let temp = std::env::temp_dir().join(format!("gi-dlss-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let local = config::gidlss_dir(Some(&temp.join("Local")), &temp);
        let old = temp.join("game").join("gi-dlss");
        let runtime = |root: &Path| {
            std::fs::create_dir_all(root.join("streamline")).unwrap();
            std::fs::write(root.join("streamline").join("sl.interposer.dll"), "").unwrap();
        };
        assert_eq!(runtime_fallback(&local, &old, "streamline"), None);
        runtime(&old);
        assert_eq!(runtime_fallback(&local, &old, "streamline"), Some(old.clone()));
        assert_eq!(runtime_fallback(&local, Path::new(""), "streamline"), None);
        runtime(&local);
        assert_eq!(runtime_fallback(&local, &old, "streamline"), None);
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn only_a_unity_player_counts_as_the_game() {
        let dir = std::env::temp_dir().join(format!("gi-dlss-unity-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Renamed_Data").join("Plugins")).unwrap();
        assert!(is_unity_player(&dir.join("Renamed.exe")));
        assert!(!is_unity_player(&dir.join("Renamed_Data").join("Plugins").join("ZFGameBrowser.exe")));
        assert!(!is_unity_player(&dir.join("runner.exe")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_claim_wins_and_the_rest_find_it() {
        assert!(claim_process(0x1234));
        assert!(!claim_process(0x5678));
        assert_eq!(primary_module(), Some(HMODULE(0x1234 as *mut c_void)));
        let _ = unsafe { SetEnvironmentVariableW(PRIMARY_VARIABLE, PCWSTR::null()) };
    }

    #[test]
    fn loader_txt_counts_only_real_entries() {
        let path = std::env::temp_dir().join(format!("gi-dlss-loader-{}.txt", std::process::id()));
        std::fs::write(&path, "\u{feff}# extra DLLs\r\n\r\n").unwrap();
        assert!(!lists_dlls(&path));
        std::fs::write(&path, "# extra DLLs\r\nMFGUnlocker.dll\r\n").unwrap();
        assert!(lists_dlls(&path));
        let _ = std::fs::remove_file(&path);
    }
}
