//! Chainloads gi-dlss and other mods when injected by a launcher.

use std::ffi::c_void;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, HINSTANCE};
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::Win32::System::Threading::{CreateThread, THREAD_CREATION_FLAGS};
use windows::core::PCWSTR;

// Manually mapped when injected, so no TLS: never touch thread_local or std::thread here.
#[unsafe(no_mangle)]
extern "system" fn DllMain(_module: HINSTANCE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        if let Some(dir) = gi_dlss_dir().filter(|dir| dir.is_dir()) {
            let _ = std::fs::create_dir_all(dir.join("logs"));
            let _ = std::fs::write(dir.join("logs").join("loader.log"), "");
        }
        unsafe {
            if let Ok(thread) = CreateThread(None, 0, Some(load_listed_dlls), None, THREAD_CREATION_FLAGS(0), None) {
                let _ = CloseHandle(thread);
            }
        }
    }
    1
}

unsafe extern "system" fn load_listed_dlls(_: *mut c_void) -> u32 {
    let Some(dir) = gi_dlss_dir() else { return 1 };
    let mut paths = vec![dir.join("gi_dlss.dll")];
    match std::fs::read_to_string(dir.join("loader.txt")) {
        Ok(text) => {
            // Notepad saves a BOM that trim() keeps.
            let text = text.trim_start_matches('\u{feff}');
            let listed = text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'));
            paths.extend(listed.map(|line| dir.join(line)));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => log(&format!("loader.txt skipped, save it as UTF-8: {error}")),
    }
    for path in paths {
        let outcome = unsafe { LoadLibraryW(PCWSTR(wide(&path).as_ptr())) };
        match outcome {
            Ok(_) => log(&format!("loaded {}", path.display())),
            Err(error) => log(&format!("failed {}: {error}", path.display())),
        }
    }
    0
}

/// `<exe dir>\gi-dlss`; the exe's path works however the injector mapped us.
fn gi_dlss_dir() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join("gi-dlss"))
}

fn log(line: &str) {
    let Some(dir) = gi_dlss_dir() else { return };
    let file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("logs").join("loader.log"));
    if let Ok(mut file) = file {
        let _ = write!(file, "{line}\r\n");
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}
