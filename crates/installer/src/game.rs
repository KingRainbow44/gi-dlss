use std::path::{Path, PathBuf};

pub const EXE_NAMES: [&str; 2] = ["GenshinImpact.exe", "YuanShen.exe"];

/// Where the launchers put the client below their own folder.
const SUBFOLDERS: [&str; 2] = ["Genshin Impact game", r"games\Genshin Impact game"];

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub dir: PathBuf,
    pub exe: PathBuf,
    pub plugins: PathBuf,
}

/// `dir` itself when it holds the client: the exe plus Unity's `<exe name>_Data`.
pub fn at(dir: &Path) -> Option<Game> {
    EXE_NAMES.iter().find_map(|name| {
        let exe = dir.join(name);
        let data = dir.join(format!("{}_Data", name.trim_end_matches(".exe")));
        (exe.is_file() && data.is_dir()).then(|| Game { dir: dir.to_path_buf(), exe, plugins: data.join("Plugins") })
    })
}

/// `dir` or the launcher's game folder below it, so picking the launcher folder works too.
pub fn resolve(dir: &Path) -> Option<Game> {
    at(dir).or_else(|| SUBFOLDERS.iter().find_map(|sub| at(&dir.join(sub))))
}

pub fn first(candidates: impl IntoIterator<Item = PathBuf>) -> Option<Game> {
    candidates.into_iter().find_map(|dir| resolve(&dir))
}

/// `game_install_path=` from a launcher config.ini (the old launcher and Collapse write it).
pub fn ini_install_path(text: &str) -> Option<PathBuf> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        let value = clean(value);
        (key.trim().eq_ignore_ascii_case("game_install_path") && !value.is_empty()).then(|| launcher_path(value))
    })
}

/// Launchers write forward slashes; the menu shows the path, so make it look like Windows.
pub fn launcher_path(value: &str) -> PathBuf {
    PathBuf::from(value.replace('/', "\\"))
}

/// Registry and ini values come with stray quotes, NULs and trailing spaces.
pub fn clean(value: &str) -> &str {
    value.trim_matches(|c: char| c == '\0' || c == '"' || c.is_whitespace())
}

/// Default launcher folders on each drive, HoYoPlay first; resolve() finds the game below them.
pub fn default_locations(drives: &[char]) -> Vec<PathBuf> {
    const FOLDERS: [&str; 5] = [
        r"Program Files\HoYoPlay",
        r"Program Files\Genshin Impact",
        r"Program Files\miHoYo Launcher",
        r"Program Files\Epic Games\GenshinImpact",
        r"Genshin Impact",
    ];
    FOLDERS.iter().flat_map(|folder| drives.iter().map(move |drive| PathBuf::from(format!(r"{drive}:\{folder}")))).collect()
}

/// Windows refuses write access to a running exe; opening without truncating changes nothing.
pub fn is_running(exe: &Path) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    // Not append(true): FILE_APPEND_DATA alone opens fine while the exe runs.
    match std::fs::OpenOptions::new().write(true).open(exe) {
        Ok(_) => false,
        Err(e) => e.raw_os_error() == Some(ERROR_SHARING_VIOLATION),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::TempDir;

    fn make_game(dir: &Path, exe: &str) {
        std::fs::create_dir_all(dir.join(format!("{}_Data", exe.trim_end_matches(".exe"))).join("Plugins")).unwrap();
        std::fs::write(dir.join(exe), b"MZ").unwrap();
    }

    #[test]
    fn finds_either_client() {
        let temp = TempDir::new("game-either");
        let global = temp.path().join("global");
        let cn = temp.path().join("cn");
        make_game(&global, "GenshinImpact.exe");
        make_game(&cn, "YuanShen.exe");
        assert_eq!(at(&global).unwrap().plugins, global.join(r"GenshinImpact_Data\Plugins"));
        assert_eq!(at(&cn).unwrap().exe, cn.join("YuanShen.exe"));
    }

    #[test]
    fn needs_the_data_folder_next_to_the_exe() {
        let temp = TempDir::new("game-nodata");
        std::fs::write(temp.path().join("GenshinImpact.exe"), b"MZ").unwrap();
        assert!(at(temp.path()).is_none());
    }

    #[test]
    fn resolves_a_launcher_folder_to_its_game() {
        let temp = TempDir::new("game-launcher");
        let game = temp.path().join(r"games\Genshin Impact game");
        make_game(&game, "GenshinImpact.exe");
        assert_eq!(resolve(temp.path()).unwrap().dir, game);
        assert_eq!(first([temp.path().join("missing"), temp.path().to_path_buf()]).unwrap().dir, game);
    }

    #[test]
    fn reads_launcher_ini() {
        let ini = "[launcher]\r\ngame_install_path=C:/Program Files/Genshin Impact/Genshin Impact game\r\nother=1\r\n";
        assert_eq!(ini_install_path(ini), Some(PathBuf::from(r"C:\Program Files\Genshin Impact\Genshin Impact game")));
        assert_eq!(ini_install_path("game_install_path=\r\n"), None);
        assert_eq!(ini_install_path("[x]\nfoo=bar"), None);
    }

    #[test]
    fn default_locations_cover_every_drive() {
        let all = default_locations(&['C', 'D']);
        assert_eq!(all[0], PathBuf::from(r"C:\Program Files\HoYoPlay"));
        assert_eq!(all[1], PathBuf::from(r"D:\Program Files\HoYoPlay"));
    }

    #[test]
    fn a_closed_exe_is_not_running() {
        let temp = TempDir::new("game-running");
        make_game(temp.path(), "GenshinImpact.exe");
        assert!(!is_running(&temp.path().join("GenshinImpact.exe")));
        assert!(!is_running(&temp.path().join("missing.exe")));
    }

    #[test]
    fn a_started_exe_is_running() {
        let temp = TempDir::new("game-started");
        let exe = temp.path().join("GenshinImpact.exe");
        std::fs::copy(r"C:\Windows\System32\PING.EXE", &exe).unwrap();
        let mut child = std::process::Command::new(&exe).args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let running = is_running(&exe);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(running);
    }
}
