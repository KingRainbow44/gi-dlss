use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock, TryLockError};
use std::time::SystemTime;

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub upscaler: Upscaler,
    pub frame_generation: FrameGeneration,
    pub display: Display,
    pub trace: Trace,
    pub diagnostics: Diagnostics,
    pub paths: Paths,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct General {
    /// Off leaves the game's FSR 2 alone, stops frame generation and hides the DLSS tab.
    pub enabled: bool,
    /// The game's Anti-Aliasing value DLSS replaced with FSR 2, put back when DLSS goes off.
    pub saved_anti_aliasing: Option<i32>,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Upscaler {
    pub enabled: bool,
    /// dlaa/quality/balanced/performance/ultra_performance; also sets render scale under FSR 2.
    pub mode: String,
    /// default, j, k, l, m
    pub preset: String,
    pub auto_exposure: bool,
    /// Skips the SMAA pass the game runs inside FSR 2, so DLSS gets the raw aliased frame.
    pub skip_smaa_prepass: bool,
    /// Subtracts 0.5 px from the game's [0, 1) jitter so DLSS gets the documented [-0.5, 0.5] range.
    pub center_jitter: bool,
    /// Per-axis sign on the jitter; the game shifts geometry by -c28 in y-down pixels.
    pub jitter_sign: [f32; 2],
    /// Resets DLSS history when the camera moves farther than this in one frame (world units).
    pub cut_distance: f32,
    /// Draws NPC names, titles and world markers at display resolution after DLSS.
    pub world_ui_display_res: bool,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct FrameGeneration {
    pub enabled: bool,
    /// Presented frames per rendered frame: 2 is classic frame generation, 3-4 need multi frame generation.
    pub multiplier: u32,
    /// gi-dlss picks the lowest multiplier up to `multiplier` that holds Target FPS or just under refresh.
    pub dynamic: bool,
    /// With `dynamic`: NVIDIA's eDynamic picks the multiplier instead (driver 595.41+), for comparison.
    pub nvidia_dynamic: bool,
    /// off, on, boost
    pub reflex: String,
    /// Redraws the HUD into a UI colour+alpha target for DLSS-G (one extra draw per HUD draw).
    pub ui_buffer: bool,
    /// DLSS-G interpolates scene and HUD separately; needs ui_buffer, a create-time option (restart to be sure).
    pub ui_recomposition: bool,
    pub show_indicator: bool,
    /// Ada only: patches our own NVIDIA DLLs in memory for up to x6 (vendored MFG Unlocker logic).
    pub unlock_mfg: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Display {
    /// Displayed frames per second, 0 = unlimited; None leaves the game's own FPS setting in charge.
    pub target_fps: Option<u32>,
    /// off, vsync, vrr (Target FPS's VSync and Dynamic (VRR)); None until the game's V-Sync is carried over.
    pub sync: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Trace {
    pub enabled: bool,
    pub dump_shaders: bool,
    pub frames: u32,
    pub interesting_names: Vec<String>,
}

/// Kill switches for the frame generation hang hunt; all live except `dred`.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Diagnostics {
    /// False: no prepare pass or FG inputs while the game's own FSR 2 runs, so FG stays off.
    pub fg_with_vanilla_fsr2: bool,
    /// Presents DLSS-G stays eOff after an engage, resize, input or upscaler change; 0 = none.
    pub engage_delay_frames: u32,
    /// always or never: the D3D12 queue wait on DLSS-G's inputs fence.
    pub wait_dlssg_fence: String,
    /// Upscaler off leaves the NGX feature loaded but unevaluated instead of releasing it.
    pub keep_dlss_feature_when_off: bool,
    pub retain_dlssg_resources: bool,
    /// Shared textures also outlive DLSS-G's inputs fence, not only our own two.
    pub defer_free_on_dlssg_fence: bool,
    /// Device removed extended data on the D3D12 bridge device; read when the bridge is created.
    pub dred: bool,
    pub breadcrumbs: bool,
    /// False keeps the debug overlay from drawing even when shown.
    pub overlay: bool,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Paths {
    pub streamline: String,
    pub ngx: String,
    pub logs: String,
}

impl Default for General {
    fn default() -> Self {
        Self { enabled: true, saved_anti_aliasing: None }
    }
}

impl Default for Upscaler {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: "quality".into(),
            preset: "default".into(),
            auto_exposure: false,
            skip_smaa_prepass: true,
            center_jitter: true,
            jitter_sign: [-1.0, -1.0],
            cut_distance: 30.0,
            world_ui_display_res: true,
        }
    }
}

impl Default for FrameGeneration {
    fn default() -> Self {
        Self {
            enabled: true,
            multiplier: 2,
            dynamic: false,
            nvidia_dynamic: false,
            reflex: "on".into(),
            ui_buffer: true,
            ui_recomposition: false,
            show_indicator: false,
            unlock_mfg: false,
        }
    }
}

impl Default for Trace {
    fn default() -> Self {
        Self {
            enabled: false,
            dump_shaders: false,
            frames: 1,
            interesting_names: ["fsr", "motion", "jitter", "depth", "history", "_previousvp", "_nonjitteredvp"]
                .map(String::from)
                .to_vec(),
        }
    }
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self {
            fg_with_vanilla_fsr2: true,
            engage_delay_frames: 8,
            wait_dlssg_fence: "always".into(),
            keep_dlss_feature_when_off: false,
            retain_dlssg_resources: true,
            defer_free_on_dlssg_fence: true,
            dred: true,
            breadcrumbs: true,
            overlay: true,
        }
    }
}

impl Default for Paths {
    fn default() -> Self {
        Self { streamline: "streamline".into(), ngx: "ngx".into(), logs: "logs".into() }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            general: General::default(),
            upscaler: Upscaler::default(),
            frame_generation: FrameGeneration::default(),
            display: Display::default(),
            trace: Trace::default(),
            diagnostics: Diagnostics::default(),
            paths: Paths::default(),
        }
    }
}

static CONFIG: RwLock<Option<Arc<Config>>> = RwLock::new(None);
static MODIFIED: RwLock<Option<SystemTime>> = RwLock::new(None);
static ROOT: OnceLock<PathBuf> = OnceLock::new();
static PATH: OnceLock<PathBuf> = OnceLock::new();
static RUNTIME_ROOT: OnceLock<PathBuf> = OnceLock::new();
/// Held across stat, read and store, so a reload never lands an older file over a save.
static FILE: Mutex<()> = Mutex::new(());
const TEMPLATE: &str = include_str!("../../../config/gi_dlss.toml");
const FILE_NAME: &str = "config.toml";
/// Where the config lived before it moved to AppData, relative to the old data root.
const OLD_FILE_NAME: &str = "gi_dlss.toml";

/// Reads the AppData config; only `seed` (the primary copy) migrates the old one or writes the template.
pub fn load(old_root: &Path, seed: bool) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    let roaming = known_folder(Folder::Roaming);
    if roaming.is_none() {
        notes.push(format!("no %APPDATA% folder found, settings stay in {}", old_root.join(OLD_FILE_NAME).display()));
    }
    let path = PATH.get_or_init(|| match roaming {
        Some(base) => gidlss_dir(Some(&base), old_root).join(FILE_NAME),
        None => old_root.join(OLD_FILE_NAME),
    });
    let mut source = path.clone();
    if seed {
        match prepare(path, old_root) {
            Ok(note) => notes.extend(note),
            Err(error) => {
                source = old_config(old_root).ok_or_else(|| error.clone())?;
                notes.push(format!("{error}; read {} instead, settings changes may not save", source.display()));
            }
        }
    }
    *MODIFIED.write().unwrap_or_else(|e| e.into_inner()) = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let config = match std::fs::read_to_string(&source) {
        Ok(text) => {
            notes.extend(obsolete_keys_note(&text));
            toml::from_str(&text).map_err(|e| format!("{}: {e}", source.display()))?
        }
        Err(_) => Config::default(),
    };
    *CONFIG.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(config));
    Ok(notes)
}

/// Older configs may still list extra_dlls; serde skips it, this only says so once per launch.
fn obsolete_keys_note(text: &str) -> Option<String> {
    let table: toml::Table = text.parse().ok()?;
    table.get("frame_generation")?.get("extra_dlls")?;
    Some("[frame_generation] extra_dlls is no longer used and is ignored; MFG unlocking is built in (unlock_mfg)".into())
}

/// `<base>\Genshin Impact\gidlss` for both install methods; `fallback` only when Windows names no base.
pub fn gidlss_dir(base: Option<&Path>, fallback: &Path) -> PathBuf {
    base.map_or_else(|| fallback.to_path_buf(), |dir| dir.join("Genshin Impact").join("gidlss"))
}

#[derive(Clone, Copy)]
pub enum Folder {
    /// %APPDATA%, for config.toml.
    Roaming,
    /// %LOCALAPPDATA%, the data root.
    Local,
}

pub fn known_folder(folder: Folder) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    let (id, variable) = match folder {
        Folder::Roaming => (&FOLDERID_RoamingAppData, "APPDATA"),
        Folder::Local => (&FOLDERID_LocalAppData, "LOCALAPPDATA"),
    };
    if let Ok(path) = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) } {
        let dir = PathBuf::from(std::ffi::OsString::from_wide(unsafe { path.as_wide() }));
        unsafe { CoTaskMemFree(Some(path.0 as *const _)) };
        if !dir.as_os_str().is_empty() {
            return Some(dir);
        }
    }
    std::env::var_os(variable).filter(|dir| !dir.is_empty()).map(PathBuf::from)
}

/// `<old root>\gi_dlss.toml` if present; a manually mapped DLL has no path, so no old root either.
fn old_config(old_root: &Path) -> Option<PathBuf> {
    let old = old_root.join(OLD_FILE_NAME);
    (!old_root.as_os_str().is_empty() && old.is_file()).then_some(old)
}

/// First run only: copies an old `<old root>\gi_dlss.toml` (left in place), else writes the template.
fn prepare(path: &Path, old_root: &Path) -> Result<Option<String>, String> {
    use std::io::Write;
    if path.exists() {
        return Ok(None);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    // Read, not fs::copy: CopyFile carries a read-only attribute over and every save would fail.
    let (text, note) = match old_config(old_root) {
        Some(old) => {
            let text = std::fs::read(&old).map_err(|e| format!("{}: {e}", old.display()))?;
            (text, format!("config migrated from {}", old.display()))
        }
        None => (TEMPLATE.as_bytes().to_vec(), "config written from the template".into()),
    };
    // create_new: a config that already landed is never truncated.
    let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    if let Err(error) = file.write_all(&text) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(format!("{}: {error}", path.display()));
    }
    Ok(Some(note))
}

/// Re-reads config.toml when its timestamp changed; cheap enough to call every few dozen frames.
pub fn reload_if_changed() {
    // A save in progress already stores what it wrote; the render thread doesn't wait for it.
    let _file = match FILE.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    let path = path();
    let Ok(modified) = std::fs::metadata(path).and_then(|m| m.modified()) else { return };
    if *MODIFIED.read().unwrap_or_else(|e| e.into_inner()) == Some(modified) {
        return;
    }
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string());
    // Editors truncate before writing; skip the timestamp so the next poll rereads.
    if text.as_ref().is_ok_and(|t| t.trim().is_empty()) {
        return;
    }
    *MODIFIED.write().unwrap_or_else(|e| e.into_inner()) = Some(modified);
    match text.and_then(|t| toml::from_str::<Config>(&t).map_err(|e| e.to_string())) {
        Ok(config) => {
            *CONFIG.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(config));
            crate::info!("config reloaded");
        }
        Err(error) => crate::warn!("config reload: {error}; keeping the previous settings"),
    }
}

/// Writes (table, key, value) edits into config.toml, comments kept, and applies them now.
pub fn save(edits: &[(&str, &str, toml_edit::Value)]) -> Result<(), String> {
    rewrite(|text| apply_edits(text, edits))
}

/// Deletes one key from config.toml, comments kept, and applies that now.
pub fn remove(table: &str, key: &str) -> Result<(), String> {
    rewrite(|text| remove_key(text, table, key))
}

fn rewrite(change: impl FnOnce(&str) -> Result<String, String>) -> Result<(), String> {
    let _file = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let path = path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let text = change(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let config: Config = toml::from_str(&text).map_err(|e| e.to_string())?;
    let temporary = path.with_extension("toml.tmp");
    std::fs::write(&temporary, &text).map_err(|e| format!("{}: {e}", temporary.display()))?;
    std::fs::rename(&temporary, &path).map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        format!("{}: {e}", path.display())
    })?;
    // Our own write must not look like an outside edit to reload_if_changed.
    *MODIFIED.write().unwrap_or_else(|e| e.into_inner()) = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    *CONFIG.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(config));
    Ok(())
}

/// Sets keys in place so the comment above a key and after its value survive.
fn apply_edits(text: &str, edits: &[(&str, &str, toml_edit::Value)]) -> Result<String, String> {
    let mut document: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
    for (table, key, value) in edits {
        let table = document
            .entry(table)
            .or_insert(toml_edit::table())
            .as_table_like_mut()
            .ok_or_else(|| format!("[{table}] is not a table"))?;
        match table.get_mut(key) {
            Some(toml_edit::Item::Value(old)) => {
                let decor = old.decor().clone();
                *old = value.clone();
                *old.decor_mut() = decor;
            }
            _ => {
                table.insert(key, toml_edit::Item::Value(value.clone()));
            }
        }
    }
    Ok(document.to_string())
}

fn remove_key(text: &str, table: &str, key: &str) -> Result<String, String> {
    let mut document: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
    if let Some(table) = document.get_mut(table).and_then(toml_edit::Item::as_table_like_mut) {
        table.remove(key);
    }
    Ok(document.to_string())
}

pub fn get() -> Arc<Config> {
    if let Some(config) = CONFIG.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return config.clone();
    }
    Arc::new(Config::default())
}

/// Set once at startup, before anything resolves a path.
pub fn set_root(root: PathBuf) {
    let _ = ROOT.set(root);
}

/// Only when an older install still holds the NVIDIA runtime that root() lacks.
pub fn set_runtime_root(root: PathBuf) {
    let _ = RUNTIME_ROOT.set(root);
}

/// The data folder, normally `%LOCALAPPDATA%\Genshin Impact\gidlss`; relative paths resolve against it.
pub fn root() -> &'static Path {
    ROOT.get().map(|p| p.as_path()).unwrap_or(Path::new("."))
}

/// config.toml in AppData, not in root(): the config's own relative paths still use root().
pub fn path() -> &'static Path {
    PATH.get().map(|p| p.as_path()).unwrap_or(Path::new(FILE_NAME))
}

pub fn resolve(relative: &str) -> PathBuf {
    root().join(relative)
}

/// For `[paths] streamline` and `ngx`, which may still come from an older install.
pub fn resolve_runtime(relative: &str) -> PathBuf {
    RUNTIME_ROOT.get().map_or_else(root, |p| p.as_path()).join(relative)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gidlss_dir_ignores_the_install_method() {
        let appdata = Path::new(r"C:\Users\me\AppData\Roaming");
        let wanted = Path::new(r"C:\Users\me\AppData\Roaming\Genshin Impact\gidlss");
        assert_eq!(gidlss_dir(Some(appdata), Path::new(r"C:\Game\gi-dlss")), wanted);
        assert_eq!(gidlss_dir(Some(appdata), Path::new(r"D:\Mods\gi-dlss")), wanted);
        assert_eq!(gidlss_dir(None, Path::new(r"D:\Mods\gi-dlss")), Path::new(r"D:\Mods\gi-dlss"));
        let roaming = known_folder(Folder::Roaming).unwrap();
        let local = known_folder(Folder::Local).unwrap();
        assert!(roaming.is_absolute() && local.is_absolute() && roaming != local);
    }

    #[test]
    fn first_run_migrates_the_old_config_or_writes_the_template() {
        let temp = std::env::temp_dir().join(format!("gi-dlss-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let root = temp.join("game").join("gi-dlss");
        let path = gidlss_dir(Some(&temp.join("Roaming")), &root).join(FILE_NAME);
        std::fs::create_dir_all(&root).unwrap();

        let old = "[frame_generation]\nunlock_mfg = true\nextra_dlls = ['C:\\Mods\\x.dll']\n";
        std::fs::write(root.join(OLD_FILE_NAME), old).unwrap();
        assert!(prepare(&path, &root).unwrap().unwrap().starts_with("config migrated from "));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        assert_eq!(std::fs::read_to_string(root.join(OLD_FILE_NAME)).unwrap(), old);
        assert!(path.ends_with(r"Roaming\Genshin Impact\gidlss\config.toml"));

        std::fs::write(&path, "# edited\n").unwrap();
        assert_eq!(prepare(&path, &root).unwrap(), None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# edited\n");

        std::fs::remove_file(&path).unwrap();
        let mut readonly = std::fs::metadata(root.join(OLD_FILE_NAME)).unwrap().permissions();
        readonly.set_readonly(true);
        std::fs::set_permissions(root.join(OLD_FILE_NAME), readonly.clone()).unwrap();
        assert!(prepare(&path, &root).unwrap().is_some());
        assert!(!std::fs::metadata(&path).unwrap().permissions().readonly());
        readonly.set_readonly(false);
        std::fs::set_permissions(root.join(OLD_FILE_NAME), readonly).unwrap();

        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(root.join(OLD_FILE_NAME)).unwrap();
        assert_eq!(prepare(&path, &root).unwrap().as_deref(), Some("config written from the template"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), TEMPLATE);
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn the_template_parses() {
        let config: Config = toml::from_str(TEMPLATE).unwrap();
        assert!(config.general.enabled);
        assert_eq!(obsolete_keys_note(TEMPLATE), None);
    }

    #[test]
    fn old_extra_dlls_still_parse_and_get_noted() {
        let old = "[frame_generation]\nunlock_mfg = true\nextra_dlls = ['C:\\Mods\\x.dll']\n";
        let config: Config = toml::from_str(old).unwrap();
        assert!(config.frame_generation.unlock_mfg);
        assert!(obsolete_keys_note(old).is_some_and(|note| note.contains("extra_dlls")));
        assert_eq!(obsolete_keys_note("[frame_generation]\nunlock_mfg = true\n"), None);
    }

    #[test]
    fn edits_keep_comments_and_add_missing_keys() {
        let text = "# top\n[upscaler]\n# the mode\nmode = \"quality\" # inline\nenabled = true\n";
        let edits = [
            ("upscaler", "mode", toml_edit::Value::from("dlaa")),
            ("upscaler", "auto_exposure", toml_edit::Value::from(true)),
            ("frame_generation", "multiplier", toml_edit::Value::from(3i64)),
        ];
        let edited = apply_edits(text, &edits).unwrap();
        assert!(edited.starts_with("# top\n[upscaler]\n# the mode\nmode = \"dlaa\" # inline\nenabled = true\n"), "{edited}");
        let config: Config = toml::from_str(&edited).unwrap();
        assert!(config.upscaler.auto_exposure);
        assert_eq!(config.frame_generation.multiplier, 3);
    }

    #[test]
    fn target_fps_is_absent_unless_set() {
        assert_eq!(Config::default().display.target_fps, None);
        let edited = apply_edits("[general]
enabled = true
", &[("display", "target_fps", toml_edit::Value::from(0i64))]).unwrap();
        let config: Config = toml::from_str(&edited).unwrap();
        assert_eq!(config.display.target_fps, Some(0));
        let config: Config = toml::from_str("[display]
target_fps = 144
").unwrap();
        assert_eq!(config.display.target_fps, Some(144));
    }

    #[test]
    fn sync_is_absent_in_old_configs_and_saves_beside_target_fps() {
        let old: Config = toml::from_str("[display]\ntarget_fps = 120\n").unwrap();
        assert_eq!((old.display.target_fps, old.display.sync.as_deref()), (Some(120), None));
        let edited = apply_edits("[display]\ntarget_fps = 120\n", &[("display", "sync", toml_edit::Value::from("vrr"))]).unwrap();
        let config: Config = toml::from_str(&edited).unwrap();
        assert_eq!((config.display.target_fps, config.display.sync.as_deref()), (Some(120), Some("vrr")));
        let unknown: Config = toml::from_str("[display]\nsync = \"sometimes\"\n").unwrap();
        assert_eq!(crate::vsync::configured(unknown.display.sync.as_deref(), 1), crate::vsync::Sync::Off);
    }

    #[test]
    fn saved_anti_aliasing_comes_and_goes_without_touching_the_rest() {
        assert_eq!(Config::default().general.saved_anti_aliasing, None);
        let text = "[general]\n# master\nenabled = true\n";
        let saved = apply_edits(text, &[("general", "saved_anti_aliasing", toml_edit::Value::from(2i64))]).unwrap();
        assert_eq!(toml::from_str::<Config>(&saved).unwrap().general.saved_anti_aliasing, Some(2));
        let removed = remove_key(&saved, "general", "saved_anti_aliasing").unwrap();
        assert_eq!(removed, text);
        assert_eq!(remove_key("", "general", "saved_anti_aliasing").unwrap(), "");
    }

    #[test]
    fn diagnostics_default_on_and_parse_partially() {
        let defaults = Config::default().diagnostics;
        assert!(defaults.fg_with_vanilla_fsr2 && defaults.retain_dlssg_resources && defaults.defer_free_on_dlssg_fence);
        assert_eq!((defaults.engage_delay_frames, defaults.wait_dlssg_fence.as_str()), (8, "always"));
        assert!(!defaults.keep_dlss_feature_when_off);
        let config: Config = toml::from_str("[diagnostics]\nengage_delay_frames = 0\nwait_dlssg_fence = \"never\"\n").unwrap();
        assert_eq!((config.diagnostics.engage_delay_frames, config.diagnostics.wait_dlssg_fence.as_str()), (0, "never"));
        assert!(config.diagnostics.dred && config.diagnostics.breadcrumbs && config.diagnostics.overlay);
        let template: Config = toml::from_str(TEMPLATE).unwrap();
        assert_eq!(template.diagnostics.engage_delay_frames, 8);
        assert_eq!(template.diagnostics.wait_dlssg_fence, "always");
        assert!(!template.diagnostics.keep_dlss_feature_when_off);
    }

    #[test]
    fn dynamic_frame_generation_is_opt_in_beside_the_multiplier() {
        assert!(!Config::default().frame_generation.dynamic);
        let config: Config = toml::from_str("[frame_generation]\nmultiplier = 4\n").unwrap();
        assert!(!config.frame_generation.dynamic);
        assert_eq!(config.frame_generation.multiplier, 4);
        let config: Config = toml::from_str("[frame_generation]\nmultiplier = 3\ndynamic = true\n").unwrap();
        assert!(config.frame_generation.dynamic);
        assert_eq!(config.frame_generation.multiplier, 3);
        assert!(!config.frame_generation.nvidia_dynamic);
    }
}
