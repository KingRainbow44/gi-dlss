use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, HWND};
use windows::Win32::Security::{TOKEN_IMPERSONATE, TOKEN_QUERY};
use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
    WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE, WinVerifyTrust,
};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_LocalAppDataLow, FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::{GUID, PCWSTR};

use crate::game;

fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}

fn known_folder(id: &GUID, user: Option<&Token>) -> Option<PathBuf> {
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, user.map(|token| token.0)) }.ok()?;
    let dir = PathBuf::from(OsString::from_wide(unsafe { path.as_wide() }));
    unsafe { CoTaskMemFree(Some(path.0 as *const _)) };
    (!dir.as_os_str().is_empty()).then_some(dir)
}

pub struct Token(HANDLE);

impl Drop for Token {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Explorer's token: UAC with another account's password would otherwise install into that profile.
pub fn desktop_user() -> Result<Option<Token>, String> {
    unsafe {
        let shell = GetShellWindow();
        if shell.is_invalid() {
            return Ok(None);
        }
        let mut pid = 0;
        GetWindowThreadProcessId(shell, Some(&mut pid));
        let refused = |e: windows::core::Error| {
            format!("the installer runs as another Windows account than the signed-in one and cannot reach its folders ({e}); run it from an administrator account that plays the game")
        };
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(refused)?;
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY | TOKEN_IMPERSONATE, &mut token);
        let _ = CloseHandle(process);
        opened.map_err(refused)?;
        Ok(Some(Token(token)))
    }
}

/// Same lookup as gi_dlss.dll, so both agree on the folders.
pub fn local_appdata(user: Option<&Token>) -> Option<PathBuf> {
    known_folder(&FOLDERID_LocalAppData, user).or_else(|| user.is_none().then(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from)).flatten())
}

pub fn roaming_appdata(user: Option<&Token>) -> Option<PathBuf> {
    known_folder(&FOLDERID_RoamingAppData, user).or_else(|| user.is_none().then(|| std::env::var_os("APPDATA").map(PathBuf::from)).flatten())
}

/// Valid Authenticode signature, the check install.ps1 made with Get-AuthenticodeSignature.
pub fn is_signed(path: &Path) -> bool {
    let wide_path = wide(path.as_os_str());
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide_path.as_ptr()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe { WinVerifyTrust(HWND(-1isize as _), &mut action, (&raw mut data).cast()) };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe { WinVerifyTrust(HWND(-1isize as _), &mut action, (&raw mut data).cast()) };
    status == 0
}

struct Key(HKEY);

impl Key {
    fn open(root: HKEY, path: &str) -> Option<Key> {
        let mut key = HKEY::default();
        let path = wide(path.as_ref());
        let status = unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), None, KEY_READ, &mut key) };
        (status == ERROR_SUCCESS).then_some(Key(key))
    }

    fn subkeys(&self) -> Vec<String> {
        let mut names = Vec::new();
        for index in 0.. {
            let mut buffer = [0u16; 256];
            let mut len = buffer.len() as u32;
            let status = unsafe { RegEnumKeyExW(self.0, index, Some(windows::core::PWSTR(buffer.as_mut_ptr())), &mut len, None, None, None, None) };
            if status != ERROR_SUCCESS {
                break;
            }
            names.push(String::from_utf16_lossy(&buffer[..len as usize]));
        }
        names
    }

    fn string(&self, subkey: &str, name: &str) -> Option<String> {
        let (subkey, name) = (wide(subkey.as_ref()), wide(name.as_ref()));
        let mut buffer = vec![0u16; 1024];
        let mut bytes = (buffer.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(self.0, PCWSTR(subkey.as_ptr()), PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&mut bytes))
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let value = String::from_utf16_lossy(&buffer[..bytes as usize / 2]);
        let value = game::clean(&value);
        (!value.is_empty()).then(|| value.to_owned())
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

/// Folders the launchers say they installed the game to; resolve() still has to accept each.
pub fn launcher_locations() -> Vec<PathBuf> {
    let mut found = Vec::new();
    // HoYoPlay: Software\Cognosphere\HYP\1_0\hk4e_global, value GameInstallPath (miHoYo for hk4e_cn).
    for root in [r"Software\Cognosphere\HYP", r"Software\miHoYo\HYP"] {
        let Some(hyp) = Key::open(HKEY_CURRENT_USER, root) else { continue };
        for version in hyp.subkeys() {
            let Some(games) = Key::open(HKEY_CURRENT_USER, &format!(r"{root}\{version}")) else { continue };
            for game in games.subkeys().into_iter().filter(|name| name.starts_with("hk4e")) {
                found.extend(games.string(&game, "GameInstallPath").as_deref().map(game::launcher_path));
            }
        }
    }
    // The pre-HoYoPlay launcher and HoYoPlay register an uninstaller; its folder holds config.ini.
    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    const WOW_UNINSTALL: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
    for (root, path) in [(HKEY_LOCAL_MACHINE, UNINSTALL), (HKEY_LOCAL_MACHINE, WOW_UNINSTALL), (HKEY_CURRENT_USER, UNINSTALL)] {
        let Some(entries) = Key::open(root, path) else { continue };
        for entry in entries.subkeys() {
            let name = entries.string(&entry, "DisplayName").unwrap_or_default();
            if !["Genshin", "原神", "HoYoPlay", "米哈游"].iter().any(|word| name.contains(word)) {
                continue;
            }
            for value in ["InstallPath", "InstallLocation"] {
                if let Some(dir) = entries.string(&entry, value).map(PathBuf::from) {
                    found.extend(ini_location(&dir.join("config.ini")));
                    found.push(dir);
                }
            }
        }
    }
    // Collapse Launcher: GameFolder in its config.ini, then one config.ini per region below it.
    if let Some(low) = known_folder(&FOLDERID_LocalAppDataLow, None) {
        let collapse = low.join("CollapseLauncher");
        let text = std::fs::read_to_string(collapse.join("config.ini")).unwrap_or_default();
        let folder = text.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            key.trim().eq_ignore_ascii_case("GameFolder").then(|| game::launcher_path(game::clean(value)))
        });
        let regions = std::fs::read_dir(folder.unwrap_or_else(|| collapse.join("GameFolder"))).into_iter().flatten().flatten();
        for region in regions.filter(|entry| entry.file_name().to_string_lossy().starts_with("GI")) {
            found.extend(ini_location(&region.path().join("config.ini")));
        }
    }
    found
}

fn ini_location(ini: &Path) -> Option<PathBuf> {
    game::ini_install_path(&std::fs::read_to_string(ini).ok()?)
}

/// Fixed drives only: probing an empty card reader or a network share can hang.
pub fn fixed_drives() -> Vec<char> {
    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|bit| mask & (1 << bit) != 0)
        .map(|bit| (b'A' + bit) as char)
        .filter(|letter| {
            let root = wide(format!(r"{letter}:\").as_ref());
            unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appdata_folders_resolve() {
        assert!(local_appdata(None).is_some_and(|dir| dir.is_dir()));
        let user = desktop_user().unwrap();
        assert_eq!(roaming_appdata(user.as_ref()), roaming_appdata(None));
    }

    #[test]
    fn signature_check_tells_signed_from_unsigned() {
        // Embedded signature; most System32 files are catalog-signed, which WTD_CHOICE_FILE does not see.
        let nvidia = Path::new(env!("CARGO_MANIFEST_DIR")).join(r"..\..\third_party\streamline\bin\sl.interposer.dll");
        if nvidia.is_file() {
            assert!(is_signed(&nvidia));
        }
        let temp = crate::tests::TempDir::new("sys-unsigned");
        let file = temp.path().join("unsigned.dll");
        std::fs::write(&file, crate::pe::fake_dll("x.dll", &[])).unwrap();
        assert!(!is_signed(&file));
    }

    /// Read-only look at this machine: `cargo test -p gidlss_installer -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn print_detected_locations() {
        for dir in launcher_locations() {
            println!("launcher: {} -> {:?}", dir.display(), game::resolve(&dir).map(|g| g.dir));
        }
        println!("fixed drives: {:?}", fixed_drives());
    }
}
