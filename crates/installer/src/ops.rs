use std::path::{Path, PathBuf};
use std::{fmt, fs, io};

use crate::game::Game;
use crate::pe;

pub const PAYLOAD_DLL: &str = "Astrolabe.dll";
pub const RUNTIME_DIRS: [&str; 3] = ["ngx", "streamline", "licenses"];
/// What older installs put in `<game>\gi-dlss`; logs, loader.txt and anything unknown stay.
const OLD_RUNTIME: [&str; 8] =
    ["ngx", "streamline", "licenses", "gi_dlss.dll", "gi_dlss.pdb", "gi_dlss_loader.dll", "versions.toml", "trace_focus.txt"];

pub struct Layout {
    pub game: Game,
    /// %LOCALAPPDATA%\Genshin Impact\gidlss: NVIDIA files and logs.
    pub local: PathBuf,
    /// %APPDATA%\Genshin Impact\gidlss: config.toml, written by gi-dlss itself.
    pub roaming: PathBuf,
}

impl Layout {
    pub fn new(game: Game, local_base: &Path, roaming_base: &Path) -> Self {
        Self { game, local: gidlss_dir(local_base), roaming: gidlss_dir(roaming_base) }
    }

    pub fn proxy(&self) -> PathBuf {
        self.game.plugins.join("Astrolabe.dll")
    }

    /// gi_dlss.dll's own search order; the first present is the original in use.
    fn originals(&self) -> [PathBuf; 3] {
        [
            self.game.plugins.join("Astrolabe.dll.orig"),
            self.game.dir.join("AstrolabeOrig.dll"),
            self.game.dir.join("Astrolabe.dll.orig"),
        ]
    }

    fn current_original(&self) -> Option<PathBuf> {
        self.originals().into_iter().find(|path| path.is_file())
    }

    pub fn config(&self) -> PathBuf {
        self.roaming.join("config.toml")
    }

    pub fn logs(&self) -> PathBuf {
        self.local.join("logs")
    }

    pub fn is_installed(&self) -> bool {
        pe::read(&self.proxy()).is_ok_and(|exports| exports.is_gidlss())
    }
}

pub fn gidlss_dir(base: &Path) -> PathBuf {
    base.join("Genshin Impact").join("gidlss")
}

/// The kind picks the dialog text; the String or `detail` is the technical line for installer.log.
#[derive(Debug)]
pub enum Error {
    IncompletePayload(String),
    UnknownAstrolabe(String),
    GameTooNew(String),
    /// GI DLSS is in place but no original Astrolabe.dll is left to keep.
    NoBackup(String),
    /// `reason` is the Windows message or None; `game` is false for AppData and payload files.
    File { reason: Option<String>, file_name: String, detail: String, game: bool },
    NoAppData,
    /// Elevated as another Windows account, which cannot reach the player's AppData.
    OtherUser(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::IncompletePayload(detail)
            | Error::UnknownAstrolabe(detail)
            | Error::GameTooNew(detail)
            | Error::NoBackup(detail)
            | Error::OtherUser(detail) => f.write_str(detail),
            Error::File { detail, .. } => f.write_str(detail),
            Error::NoAppData => f.write_str("Windows did not name the AppData folders"),
        }
    }
}

/// `shown` is the file the user sees by name; `what` and the full error go to the log.
fn file_error(shown: &Path, what: impl fmt::Display, error: io::Error) -> Error {
    let text = error.to_string();
    // std appends " (os error N)" to the FormatMessage text.
    let reason = error.raw_os_error().map(|code| text.strip_suffix(&format!(" (os error {code})")).unwrap_or(&text).to_string());
    let file_name = shown.file_name().map_or_else(|| shown.display().to_string(), |name| name.to_string_lossy().into_owned());
    Error::File { reason, file_name, detail: format!("{what}: {text}"), game: true }
}

impl Error {
    /// Marks a file error as one of GI DLSS's own files, outside the game folder.
    fn own(mut self) -> Self {
        if let Error::File { game, .. } = &mut self {
            *game = false;
        }
        self
    }
}

/// A game-side DLL that is no PE at all was replaced by something else.
fn read_game_dll(path: &Path) -> Result<pe::Exports, Error> {
    pe::read(path).map_err(|e| match e {
        pe::ReadError::Io(e) => file_error(path, path.display(), e),
        pe::ReadError::NotDll => Error::UnknownAstrolabe(format!("{} is not a readable DLL", path.display())),
    })
}

#[derive(Debug)]
pub struct Report {
    pub lines: Vec<String>,
    /// Uninstall found no original to put back and only removed gi-dlss.
    pub backup_missing: bool,
}

impl Report {
    /// 1 when the game needs a launcher repair, so scripts don't take it as done.
    pub fn exit_code(&self) -> i32 {
        if self.backup_missing { 1 } else { 0 }
    }
}

/// Every check runs before the first write, so a refused install leaves the game as it was.
pub fn install(layout: &Layout, payload: &Path, is_signed: impl Fn(&Path) -> bool) -> Result<Report, Error> {
    let mut report = Vec::new();
    let dll = payload.join(PAYLOAD_DLL);
    let ours = pe::read(&dll).map_err(|e| match e {
        pe::ReadError::Io(e) if e.kind() != io::ErrorKind::NotFound => file_error(&dll, dll.display(), e).own(),
        e => Error::IncompletePayload(format!("{}: {e}", dll.display())),
    })?;
    if !ours.is_gidlss() {
        return Err(Error::IncompletePayload(format!("{} is not gi-dlss", dll.display())));
    }
    for dir in RUNTIME_DIRS {
        if !payload.join(dir).is_dir() {
            return Err(Error::IncompletePayload(format!("no {dir} folder next to the installer")));
        }
    }

    let proxy = layout.proxy();
    let fresh = proxy.is_file() && !read_game_dll(&proxy)?.is_gidlss();
    let original = if fresh {
        // A first install, or a game update put a new original back over the proxy.
        if !is_signed(&proxy) {
            return Err(Error::UnknownAstrolabe(format!("{} is neither gi-dlss nor the game's signed original", proxy.display())));
        }
        proxy.clone()
    } else {
        layout
            .current_original()
            .ok_or_else(|| Error::NoBackup("no original Astrolabe.dll next to the proxy or the game".into()))?
    };
    let wanted = read_game_dll(&original)?;
    if !wanted.has("Astrolabe_Init") {
        return Err(Error::UnknownAstrolabe(format!("{} does not look like Astrolabe.dll", original.display())));
    }
    let missing: Vec<&str> = wanted.names.iter().filter(|name| !ours.has(name)).map(String::as_str).collect();
    if !missing.is_empty() {
        return Err(Error::GameTooNew(format!("this gi-dlss build lacks Astrolabe exports the game has ({})", missing.join(", "))));
    }

    for dir in RUNTIME_DIRS {
        copy_tree(&payload.join(dir), &layout.local.join(dir)).map_err(Error::own)?;
    }
    report.push(format!("NVIDIA files copied to {}", layout.local.display()));
    create_dir(&layout.roaming).map_err(Error::own)?;

    // Staged so a failed copy never leaves the game without an Astrolabe.dll.
    let staged = layout.game.plugins.join("Astrolabe.dll.new");
    let staging = format!("{} -> {}", dll.display(), staged.display());
    fs::copy(&dll, &staged).map(drop).map_err(|e| file_error(&proxy, staging, e))?;
    // Kept in Plugins\: the original looks for crashreport.exe beside itself.
    let kept = &layout.originals()[0];
    let swapped = if fresh { rename(&proxy, kept, &proxy) } else { Ok(()) }.and_then(|()| {
        rename(&staged, &proxy, &proxy).inspect_err(|_| {
            if fresh {
                let _ = fs::rename(kept, &proxy);
            }
        })
    });
    if let Err(error) = swapped {
        let _ = fs::remove_file(&staged);
        return Err(error);
    }
    if fresh {
        report.push(format!("original Astrolabe.dll kept as {}", kept.display()));
    }
    report.push(format!("gi-dlss installed as {}", proxy.display()));
    // Only after the swap: a legacy loader proxy needs the old gi_dlss.dll until then.
    tidy_old_folder(layout, true, &mut report)?;
    if payload.starts_with(&layout.game.dir) {
        report.push(format!("the release files were extracted inside the game folder; delete them from {}", payload.display()));
    }
    report.push(format!("settings: {} (created on the first game start)", layout.config().display()));
    report.push("run the installer again after every game update or file verification".into());
    Ok(Report { lines: report, backup_missing: false })
}

/// With no original left, gi-dlss still goes; the launcher's repair brings the game's DLL back.
pub fn uninstall(layout: &Layout) -> Result<Report, Error> {
    let mut report = Vec::new();
    let mut backup_missing = false;
    let proxy = layout.proxy();
    // A missing proxy means an install died between moving the original and placing gi-dlss.
    if !proxy.is_file() || read_game_dll(&proxy)?.is_gidlss() {
        match layout.current_original() {
            Some(original) => {
                rename(&original, &proxy, &proxy)?;
                report.push(format!("restored the game's Astrolabe.dll from {}", original.display()));
            }
            None => {
                remove(&proxy)?;
                backup_missing = true;
                report.push(format!("no original Astrolabe.dll to restore; removed {}; repair the game files in the launcher", proxy.display()));
            }
        }
    } else {
        report.push(format!("{} is already the game's own Astrolabe.dll", proxy.display()));
    }
    let staged = layout.game.plugins.join("Astrolabe.dll.new");
    if staged.is_file() {
        remove(&staged)?;
    }
    for dir in RUNTIME_DIRS {
        remove(&layout.local.join(dir)).map_err(Error::own)?;
    }
    report.push(format!("NVIDIA files removed from {}", layout.local.display()));
    tidy_old_folder(layout, false, &mut report)?;
    report.push(format!("logs kept in {}", layout.logs().display()));
    report.push(format!("settings kept in {}; delete that folder to remove them", layout.roaming.display()));
    Ok(Report { lines: report, backup_missing })
}

/// Clears what older installs left in `<game>\gi-dlss`; a dev junction there is left alone.
fn tidy_old_folder(layout: &Layout, migrate: bool, report: &mut Vec<String>) -> Result<(), Error> {
    let old = layout.game.dir.join("gi-dlss");
    let Ok(meta) = fs::symlink_metadata(&old) else { return Ok(()) };
    if meta.file_type().is_symlink() {
        report.push(format!("{} is a link, left as it is", old.display()));
        return Ok(());
    }
    if !meta.is_dir() {
        return Ok(());
    }
    let settings = old.join("gi_dlss.toml");
    if migrate && settings.is_file() && !layout.config().exists() {
        move_file(&settings, &layout.config())?;
        report.push(format!("settings moved from {} to {}", settings.display(), layout.config().display()));
    }
    for name in OLD_RUNTIME {
        remove(&old.join(name))?;
    }
    if old.join("logs").is_dir() {
        report.push(format!("older logs left in {}", old.join("logs").display()));
    }
    if fs::read_dir(&old).is_ok_and(|mut entries| entries.next().is_none()) {
        fs::remove_dir(&old).map_err(|e| file_error(&old, old.display(), e))?;
    }
    Ok(())
}

/// Overwrites same-named files and keeps everything else in `to`.
fn copy_tree(from: &Path, to: &Path) -> Result<(), Error> {
    create_dir(to)?;
    for entry in fs::read_dir(from).map_err(|e| file_error(from, from.display(), e))? {
        let entry = entry.map_err(|e| file_error(from, from.display(), e))?;
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            copy(&entry.path(), &target)?;
        }
    }
    Ok(())
}

fn create_dir(dir: &Path) -> Result<(), Error> {
    fs::create_dir_all(dir).map_err(|e| file_error(dir, dir.display(), e))
}

fn copy(from: &Path, to: &Path) -> Result<(), Error> {
    fs::copy(from, to).map(drop).map_err(|e| file_error(to, format!("{} -> {}", from.display(), to.display()), e))
}

/// `shown` names the file in the dialog, so the user sees Astrolabe.dll and not a staging name.
fn rename(from: &Path, to: &Path, shown: &Path) -> Result<(), Error> {
    fs::rename(from, to).map_err(|e| file_error(shown, format!("{} -> {}", from.display(), to.display()), e))
}

/// Falls back to copy and delete: the game and AppData are often on different drives.
fn move_file(from: &Path, to: &Path) -> Result<(), Error> {
    if fs::rename(from, to).is_err() {
        copy(from, to).map_err(Error::own)?;
        remove(from)?;
    }
    // A read-only config makes every later settings save from the game fail.
    let mut permissions = fs::metadata(to).map_err(|e| file_error(to, to.display(), e).own())?.permissions();
    if permissions.readonly() {
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(to, permissions).map_err(|e| file_error(to, to.display(), e).own())?;
    }
    Ok(())
}

fn remove(path: &Path) -> Result<(), Error> {
    let result = match fs::symlink_metadata(path) {
        Err(_) => return Ok(()),
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    };
    result.map_err(|e| file_error(path, path.display(), e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pe::fake_dll;
    use crate::tests::TempDir;

    const GAME_EXPORTS: [&str; 2] = ["Astrolabe_Init", "Astrolabe_Report"];

    struct Fixture {
        _temp: TempDir,
        layout: Layout,
        payload: PathBuf,
    }

    fn fixture(name: &str) -> Fixture {
        let temp = TempDir::new(name);
        let dir = temp.path().join("game");
        fs::create_dir_all(dir.join(r"GenshinImpact_Data\Plugins")).unwrap();
        fs::write(dir.join("GenshinImpact.exe"), b"MZ").unwrap();
        fs::write(dir.join(r"GenshinImpact_Data\Plugins\Astrolabe.dll"), fake_dll("Astrolabe.dll", &GAME_EXPORTS)).unwrap();
        let payload = temp.path().join("payload");
        for dir in RUNTIME_DIRS {
            fs::create_dir_all(payload.join(dir)).unwrap();
        }
        fs::write(payload.join(r"streamline\sl.interposer.dll"), b"new").unwrap();
        fs::write(payload.join(r"ngx\nvngx_dlss.dll"), b"new").unwrap();
        fs::write(payload.join(r"licenses\MFG-Unlocker.LICENSE"), b"mit").unwrap();
        fs::write(payload.join(PAYLOAD_DLL), fake_dll("gi_dlss.dll", &["Astrolabe_Init", "Astrolabe_Report", "Extra"])).unwrap();
        let game = crate::game::at(&dir).unwrap();
        let layout = Layout::new(game, &temp.path().join("local"), &temp.path().join("roaming"));
        Fixture { layout, payload, _temp: temp }
    }

    fn module(path: &Path) -> String {
        pe::read(path).unwrap().module
    }

    #[test]
    fn install_keeps_the_original_and_places_the_proxy() {
        let f = fixture("ops-install");
        let report = install(&f.layout, &f.payload, |_| true).unwrap();
        assert_eq!(module(&f.layout.proxy()), "gi_dlss.dll");
        assert_eq!(module(&f.layout.game.plugins.join("Astrolabe.dll.orig")), "Astrolabe.dll");
        assert!(f.layout.local.join(r"streamline\sl.interposer.dll").is_file());
        assert!(f.layout.local.join(r"licenses\MFG-Unlocker.LICENSE").is_file());
        assert!(f.layout.roaming.is_dir());
        assert!(!f.layout.config().exists());
        assert!(!f.layout.game.plugins.join("Astrolabe.dll.new").exists());
        assert!(report.lines.iter().any(|line| line.contains("kept as")));
        assert!(!report.backup_missing);
    }

    #[test]
    fn install_refuses_an_unsigned_foreign_dll() {
        let f = fixture("ops-unsigned");
        let error = install(&f.layout, &f.payload, |_| false).unwrap_err();
        assert!(matches!(&error, Error::UnknownAstrolabe(detail) if detail.contains("signed original")), "{error}");
        assert_eq!(module(&f.layout.proxy()), "Astrolabe.dll");
        assert!(!f.layout.local.exists());
    }

    #[test]
    fn install_refuses_an_original_that_is_not_astrolabe() {
        let f = fixture("ops-notastrolabe");
        fs::write(f.layout.proxy(), fake_dll("Astrolabe.dll", &["Other"])).unwrap();
        assert!(matches!(install(&f.layout, &f.payload, |_| true), Err(Error::UnknownAstrolabe(_))));
        fs::write(f.layout.proxy(), b"not a dll").unwrap();
        assert!(matches!(install(&f.layout, &f.payload, |_| true), Err(Error::UnknownAstrolabe(_))));
    }

    #[test]
    fn install_refuses_when_the_game_has_exports_we_lack() {
        let f = fixture("ops-exports");
        fs::write(f.layout.proxy(), fake_dll("Astrolabe.dll", &["Astrolabe_Init", "Astrolabe_New"])).unwrap();
        let error = install(&f.layout, &f.payload, |_| true).unwrap_err();
        assert!(matches!(&error, Error::GameTooNew(detail) if detail.contains("Astrolabe_New")), "{error}");
        assert!(!f.layout.game.plugins.join("Astrolabe.dll.orig").exists());
    }

    #[test]
    fn install_refuses_a_payload_that_is_not_gidlss() {
        let f = fixture("ops-payload");
        fs::write(f.payload.join(PAYLOAD_DLL), fake_dll("Astrolabe.dll", &GAME_EXPORTS)).unwrap();
        assert!(matches!(install(&f.layout, &f.payload, |_| true), Err(Error::IncompletePayload(d)) if d.contains("is not gi-dlss")));
        fs::remove_dir_all(f.payload.join("ngx")).unwrap();
        fs::write(f.payload.join(PAYLOAD_DLL), fake_dll("gi_dlss.dll", &GAME_EXPORTS)).unwrap();
        assert!(matches!(install(&f.layout, &f.payload, |_| true), Err(Error::IncompletePayload(d)) if d.contains("no ngx folder")));
        fs::remove_file(f.payload.join(PAYLOAD_DLL)).unwrap();
        assert!(matches!(install(&f.layout, &f.payload, |_| true), Err(Error::IncompletePayload(_))));
    }

    #[test]
    fn a_locked_game_file_is_a_file_error_with_only_its_name() {
        use std::os::windows::fs::OpenOptionsExt;
        let f = fixture("ops-locked");
        let _lock = fs::OpenOptions::new().read(true).share_mode(0).open(f.layout.proxy()).unwrap();
        let error = install(&f.layout, &f.payload, |_| true).unwrap_err();
        let Error::File { reason, file_name, detail, game } = &error else { panic!("{error:?}") };
        assert_eq!(file_name, "Astrolabe.dll");
        assert!(game);
        let reason = reason.as_deref().unwrap();
        assert!(!reason.is_empty() && !reason.contains("os error"), "{reason}");
        assert!(detail.contains(&f.layout.proxy().display().to_string()) && detail.contains("os error 32"), "{detail}");
    }

    #[test]
    fn a_locked_payload_is_a_file_error_not_a_missing_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let f = fixture("ops-payload-locked");
        let _lock = fs::OpenOptions::new().read(true).share_mode(0).open(f.payload.join(PAYLOAD_DLL)).unwrap();
        let error = install(&f.layout, &f.payload, |_| true).unwrap_err();
        assert!(matches!(&error, Error::File { file_name, game: false, .. } if file_name == PAYLOAD_DLL), "{error:?}");
    }

    #[test]
    fn a_locked_appdata_file_is_not_a_game_file_error() {
        use std::os::windows::fs::OpenOptionsExt;
        let f = fixture("ops-appdata-locked");
        let target = f.layout.local.join(r"streamline\sl.interposer.dll");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, b"old").unwrap();
        let _lock = fs::OpenOptions::new().read(true).share_mode(0).open(&target).unwrap();
        let error = install(&f.layout, &f.payload, |_| true).unwrap_err();
        assert!(matches!(&error, Error::File { file_name, game: false, .. } if file_name == "sl.interposer.dll"), "{error:?}");
        assert_eq!(module(&f.layout.proxy()), "Astrolabe.dll");
    }

    #[test]
    fn install_over_gidlss_without_a_backup_is_refused() {
        let f = fixture("ops-nobackup");
        install(&f.layout, &f.payload, |_| true).unwrap();
        fs::remove_file(f.layout.game.plugins.join("Astrolabe.dll.orig")).unwrap();
        assert!(matches!(install(&f.layout, &f.payload, |_| true), Err(Error::NoBackup(_))));
        assert_eq!(module(&f.layout.proxy()), "gi_dlss.dll");
    }

    #[test]
    fn a_failed_staging_copy_or_swap_names_astrolabe() {
        let f = fixture("ops-swap");
        let staged = f.layout.game.plugins.join("Astrolabe.dll.new");
        // Non-empty folders in the way fail the staging copy, then only the final rename.
        fs::create_dir_all(staged.join("x")).unwrap();
        let error = install(&f.layout, &f.payload, |_| true).unwrap_err();
        assert!(matches!(&error, Error::File { file_name, game: true, .. } if file_name == "Astrolabe.dll"), "{error:?}");
        assert_eq!(module(&f.layout.proxy()), "Astrolabe.dll");
        fs::remove_dir_all(&staged).unwrap();
        fs::rename(f.layout.proxy(), f.layout.game.plugins.join("Astrolabe.dll.orig")).unwrap();
        fs::create_dir_all(f.layout.proxy().join("x")).unwrap();
        let error = install(&f.layout, &f.payload, |_| true).unwrap_err();
        assert!(matches!(&error, Error::File { file_name, game: true, detail, .. } if file_name == "Astrolabe.dll" && detail.contains(".new")), "{error:?}");
        assert!(!staged.exists());
    }

    #[test]
    fn a_failed_move_of_the_original_leaves_it_in_place() {
        let f = fixture("ops-keep");
        let kept = f.layout.game.plugins.join("Astrolabe.dll.orig");
        fs::create_dir_all(kept.join("x")).unwrap();
        let error = install(&f.layout, &f.payload, |_| true).unwrap_err();
        assert!(matches!(&error, Error::File { file_name, game: true, detail, .. } if file_name == "Astrolabe.dll" && detail.contains(".orig")), "{error:?}");
        assert_eq!(module(&f.layout.proxy()), "Astrolabe.dll");
        assert!(!f.layout.game.plugins.join("Astrolabe.dll.new").exists());
    }

    #[test]
    fn reinstall_keeps_the_saved_original() {
        let f = fixture("ops-reinstall");
        install(&f.layout, &f.payload, |_| true).unwrap();
        install(&f.layout, &f.payload, |_| panic!("only a foreign proxy needs a signature check")).unwrap();
        assert_eq!(module(&f.layout.game.plugins.join("Astrolabe.dll.orig")), "Astrolabe.dll");
        assert_eq!(module(&f.layout.proxy()), "gi_dlss.dll");
    }

    #[test]
    fn install_after_a_game_update_takes_the_new_original() {
        let f = fixture("ops-update");
        install(&f.layout, &f.payload, |_| true).unwrap();
        fs::write(f.layout.proxy(), fake_dll("Astrolabe.dll", &["Astrolabe_Init"])).unwrap();
        install(&f.layout, &f.payload, |_| true).unwrap();
        assert_eq!(pe::read(&f.layout.game.plugins.join("Astrolabe.dll.orig")).unwrap().names, ["Astrolabe_Init"]);
        assert_eq!(module(&f.layout.proxy()), "gi_dlss.dll");
    }

    #[test]
    fn install_keeps_user_files_in_local_appdata() {
        let f = fixture("ops-userfiles");
        fs::create_dir_all(f.layout.local.join("streamline")).unwrap();
        fs::write(f.layout.local.join(r"streamline\sl.interposer.dll"), b"old").unwrap();
        fs::write(f.layout.local.join(r"streamline\mine.txt"), b"mine").unwrap();
        install(&f.layout, &f.payload, |_| true).unwrap();
        assert_eq!(fs::read(f.layout.local.join(r"streamline\sl.interposer.dll")).unwrap(), b"new");
        assert!(f.layout.local.join(r"streamline\mine.txt").is_file());
    }

    #[test]
    fn install_migrates_and_tidies_an_old_game_folder() {
        let f = fixture("ops-old");
        let old = f.layout.game.dir.join("gi-dlss");
        fs::create_dir_all(old.join("streamline")).unwrap();
        fs::create_dir_all(old.join("logs")).unwrap();
        fs::write(old.join("gi_dlss.dll"), b"x").unwrap();
        fs::write(old.join("versions.toml"), b"x").unwrap();
        fs::write(old.join("gi_dlss_loader.dll"), b"x").unwrap();
        fs::write(old.join("gi_dlss.toml"), b"[upscaler]").unwrap();
        let mut permissions = fs::metadata(old.join("gi_dlss.toml")).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(old.join("gi_dlss.toml"), permissions).unwrap();
        fs::write(old.join("loader.txt"), b"# mine").unwrap();
        let report = install(&f.layout, &f.payload, |_| true).unwrap();
        assert_eq!(fs::read(f.layout.config()).unwrap(), b"[upscaler]");
        assert!(!fs::metadata(f.layout.config()).unwrap().permissions().readonly());
        assert!(!old.join("gi_dlss.toml").exists() && !old.join("gi_dlss.dll").exists() && !old.join("streamline").exists());
        assert!(!old.join("gi_dlss_loader.dll").exists());
        assert!(old.join("logs").is_dir() && old.join("loader.txt").is_file());
        assert!(report.lines.iter().any(|line| line.contains("older logs left")));
    }

    #[test]
    fn install_never_overwrites_an_existing_config() {
        let f = fixture("ops-config");
        let old = f.layout.game.dir.join("gi-dlss");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("gi_dlss.toml"), b"old").unwrap();
        fs::create_dir_all(&f.layout.roaming).unwrap();
        fs::write(f.layout.config(), b"current").unwrap();
        install(&f.layout, &f.payload, |_| true).unwrap();
        assert_eq!(fs::read(f.layout.config()).unwrap(), b"current");
        assert!(old.join("gi_dlss.toml").is_file());
    }

    #[test]
    fn install_removes_an_emptied_old_folder() {
        let f = fixture("ops-empty");
        let old = f.layout.game.dir.join("gi-dlss");
        fs::create_dir_all(old.join("ngx")).unwrap();
        install(&f.layout, &f.payload, |_| true).unwrap();
        assert!(!old.exists());
    }

    #[test]
    fn uninstall_restores_and_keeps_settings_and_logs() {
        let f = fixture("ops-uninstall");
        install(&f.layout, &f.payload, |_| true).unwrap();
        fs::create_dir_all(f.layout.logs()).unwrap();
        fs::write(f.layout.logs().join("gi_dlss.log"), b"log").unwrap();
        fs::write(f.layout.config(), b"cfg").unwrap();
        assert!(!uninstall(&f.layout).unwrap().backup_missing);
        assert_eq!(module(&f.layout.proxy()), "Astrolabe.dll");
        assert!(!f.layout.game.plugins.join("Astrolabe.dll.orig").exists());
        assert!(RUNTIME_DIRS.iter().all(|dir| !f.layout.local.join(dir).exists()));
        assert!(f.layout.logs().join("gi_dlss.log").is_file());
        assert!(f.layout.config().is_file());
    }

    #[test]
    fn uninstall_after_a_game_update_leaves_the_new_original() {
        let f = fixture("ops-uninstall-updated");
        install(&f.layout, &f.payload, |_| true).unwrap();
        fs::write(f.layout.proxy(), fake_dll("Astrolabe.dll", &["Astrolabe_Init"])).unwrap();
        let report = uninstall(&f.layout).unwrap();
        assert!(report.lines[0].contains("already the game's own"));
        assert_eq!(pe::read(&f.layout.proxy()).unwrap().names, ["Astrolabe_Init"]);
    }

    #[test]
    fn uninstall_restores_a_missing_proxy_and_legacy_originals() {
        let f = fixture("ops-legacy");
        fs::rename(f.layout.proxy(), f.layout.game.dir.join("AstrolabeOrig.dll")).unwrap();
        uninstall(&f.layout).unwrap();
        assert_eq!(module(&f.layout.proxy()), "Astrolabe.dll");
    }

    #[test]
    fn uninstall_without_any_original_still_removes_gidlss() {
        let f = fixture("ops-noorig");
        install(&f.layout, &f.payload, |_| true).unwrap();
        fs::remove_file(f.layout.game.plugins.join("Astrolabe.dll.orig")).unwrap();
        fs::create_dir_all(&f.layout.roaming).unwrap();
        fs::write(f.layout.config(), b"cfg").unwrap();
        let report = uninstall(&f.layout).unwrap();
        assert!(report.backup_missing);
        assert_eq!(report.exit_code(), 1);
        assert!(!f.layout.proxy().exists());
        assert!(RUNTIME_DIRS.iter().all(|dir| !f.layout.local.join(dir).exists()));
        assert!(f.layout.config().is_file());
    }

    #[test]
    fn uninstall_with_neither_proxy_nor_original_reports_the_missing_backup() {
        let f = fixture("ops-nothing");
        install(&f.layout, &f.payload, |_| true).unwrap();
        fs::remove_file(f.layout.game.plugins.join("Astrolabe.dll.orig")).unwrap();
        fs::remove_file(f.layout.proxy()).unwrap();
        let report = uninstall(&f.layout).unwrap();
        assert!(report.backup_missing);
        assert!(RUNTIME_DIRS.iter().all(|dir| !f.layout.local.join(dir).exists()));
    }

    #[test]
    fn a_locked_proxy_during_uninstall_is_a_file_error() {
        use std::os::windows::fs::OpenOptionsExt;
        let f = fixture("ops-uninstall-locked");
        install(&f.layout, &f.payload, |_| true).unwrap();
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(f.layout.proxy()).unwrap();
        let error = uninstall(&f.layout).unwrap_err();
        drop(lock);
        let Error::File { reason, file_name, .. } = &error else { panic!("{error:?}") };
        assert_eq!(file_name, "Astrolabe.dll");
        assert!(reason.is_some());
        assert_eq!(module(&f.layout.proxy()), "gi_dlss.dll");
    }

    #[test]
    fn a_completed_report_exits_zero() {
        let f = fixture("ops-exit");
        assert_eq!(install(&f.layout, &f.payload, |_| true).unwrap().exit_code(), 0);
        assert_eq!(uninstall(&f.layout).unwrap().exit_code(), 0);
    }
}
