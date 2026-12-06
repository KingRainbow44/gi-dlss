pub mod signatures;
pub mod versions;

use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcess;

use signatures::{PeHeaders, Region, ResolvedBy, SectionHeader};

/// Entries in `[version.functions]` the settings tab needs, in `SettingsMenuFunctions` order.
pub const SETTINGS_MENU_FUNCTIONS: [&str; 2] = ["settings_update_view", "settings_close_page"];

/// Optional: without it the menu runs, minus the DLSS row in the Graphics tab.
pub const GRAPHICS_BUILD_FUNCTION: &str = "settings_graphics_build";

/// Optional, both or neither: the Graphics tab's FPS row becomes "Target FPS".
pub const FPS_ROW_FUNCTIONS: [&str; 2] = ["settings_dropdown_bind", "settings_value_changed"];

/// Optional, getter and apply or none; without the third the AA check falls back to DLSS activity.
pub const RENDER_SCALE_FUNCTIONS: [&str; 3] = ["render_scale_get", "render_scale_apply", "graphic_setting_get"];

/// Optional: without it gi-dlss never caps the frame rate.
pub const FRAME_RATE_SETTER: &str = "unity_set_target_frame_rate";

/// Optional: without it DLSS leaves the game's Anti-Aliasing row alone.
pub const SETTING_INDEX_FUNCTION: &str = "graphic_setting_index";

/// Optional, both or neither: Target FPS's VSync entries; without them the game keeps its V-Sync row.
pub const VSYNC_FUNCTIONS: [&str; 2] = ["unity_get_vsync_count", "unity_set_vsync_count"];

/// Absolute addresses in the running image.
#[derive(Clone, Copy, Debug)]
pub struct SettingsMenuFunctions {
    pub update_view: usize,
    pub close_page: usize,
    pub graphics_build: Option<usize>,
    pub fps_row: Option<FpsRowFunctions>,
}

#[derive(Clone, Copy, Debug)]
pub struct FpsRowFunctions {
    pub dropdown_bind: usize,
    pub value_changed: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct RenderScaleFunctions {
    pub get: usize,
    pub apply: usize,
    pub setting_get: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
pub struct SettingsMenuBindings {
    pub functions: SettingsMenuFunctions,
    pub offsets: versions::SettingsMenu,
    /// Absolute address of the game's text language (i32).
    pub text_language: Option<usize>,
}

/// Copies a section out of the live image; None if any page of it is unreadable.
fn copy_section(base: usize, headers: &PeHeaders, section: &SectionHeader) -> Option<Vec<u8>> {
    let span_end = headers
        .sections
        .iter()
        .map(|s| s.virtual_address)
        .filter(|&va| va > section.virtual_address)
        .min()
        .unwrap_or(headers.size_of_image);
    let span = span_end.checked_sub(section.virtual_address)? as usize;
    let length = (section.virtual_size.max(section.raw_size) as usize).min(span);
    let mut bytes = vec![0u8; length];
    let mut read = 0usize;
    let source = (base + section.virtual_address as usize) as *const _;
    unsafe { ReadProcessMemory(GetCurrentProcess(), source, bytes.as_mut_ptr() as *mut _, length, Some(&mut read)) }.ok()?;
    bytes.truncate(read);
    Some(bytes)
}

fn image_base() -> Result<usize, String> {
    unsafe { GetModuleHandleW(None) }.map(|module| module.0 as usize).map_err(|error| error.to_string())
}

/// Copies the executable sections of the running image as (rva, bytes), skipping unreadable ones.
fn running_sections() -> Result<Vec<(u32, Vec<u8>)>, String> {
    let base = image_base()?;
    let headers = PeHeaders::parse(unsafe { std::slice::from_raw_parts(base as *const u8, 0x1000) })
        .map_err(|error| format!("game image headers: {error}"))?;
    Ok(headers
        .executable_sections()
        .filter_map(|s| match copy_section(base, &headers, s) {
            Some(bytes) => Some((s.virtual_address, bytes)),
            None => {
                crate::warn!("section {} unreadable; skipped", s.name);
                None
            }
        })
        .collect())
}

fn detect_running(database: &versions::VersionDatabase) -> Option<versions::Detection<'_>> {
    let exe = std::env::current_exe().ok()?;
    let exe_size = std::fs::metadata(&exe).map_or(0, |m| m.len());
    database.detect(exe.parent()?, exe_size)
}

/// Checks the version's signatures against the running image and logs the outcome; nothing is patched.
pub fn verify_running_image() {
    let database = match versions::VersionDatabase::shipped() {
        Ok(database) => database,
        Err(error) => return crate::error!("version database: {error}"),
    };
    let Some(detection) = detect_running(database) else {
        return crate::warn!("game {} is not in versions.toml; see docs/UPDATING.md", crate::profile::game_version());
    };
    let entry = detection.entry;
    if detection.quality == versions::MatchQuality::VersionAndExeSize {
        return crate::info!("signatures known for {}", entry.game_version);
    }
    let sections = match running_sections() {
        Ok(sections) => sections,
        Err(error) => return crate::error!("{error}"),
    };
    let regions: Vec<Region> = sections.iter().map(|(rva, bytes)| Region { rva: *rva, bytes }).collect();
    let mut missing_required = 0;
    for (name, function) in &entry.functions {
        match function.resolve(&regions) {
            Ok(resolved) => crate::info!("signature {name}: rva {:#x} ({:?})", resolved.rva, resolved.by),
            Err(error) => {
                missing_required += function.required as u32;
                crate::warn!("signature {name}: {error}");
            }
        }
    }
    if missing_required > 0 {
        crate::warn!("{missing_required} required signature(s) moved: this client differs from the {} profile", entry.game_version);
    }
}

/// `[version.functions]` names to addresses in the running image.
struct Lookup<'a> {
    entry: &'a versions::VersionEntry,
    exact: bool,
    regions: &'a [Region<'a>],
    base: usize,
}

impl Lookup<'_> {
    fn address(&self, name: &str) -> Result<usize, String> {
        self.resolve(name, false)
    }

    /// On a drifted client, only the configured RVA: the pattern also fits a twin.
    fn pinned(&self, name: &str) -> Result<usize, String> {
        self.resolve(name, true)
    }

    fn resolve(&self, name: &str, pinned: bool) -> Result<usize, String> {
        let function = self.entry.functions.get(name).ok_or_else(|| format!("{name} not in versions.toml"))?;
        let rva = match (self.exact, function.rva) {
            (true, Some(rva)) => rva,
            _ => {
                let resolved = function.resolve(self.regions).map_err(|error| format!("{name}: {error}"))?;
                let configured = resolved.by != ResolvedBy::FallbackOnly && function.rva == Some(resolved.rva);
                if pinned && !configured {
                    return Err(format!("{name}: {:?} at {:#x}, only the configured rva is trusted", resolved.by, resolved.rva));
                }
                resolved.rva
            }
        };
        Ok(self.base + rva as usize)
    }
}

fn with_functions<R>(body: impl FnOnce(&Lookup) -> Result<R, String>) -> Result<R, String> {
    let database = versions::VersionDatabase::shipped()?;
    let detection = detect_running(database).ok_or("game version not in versions.toml")?;
    let exact = detection.quality == versions::MatchQuality::VersionAndExeSize;
    let sections = if exact { Vec::new() } else { running_sections()? };
    let regions: Vec<Region> = sections.iter().map(|(rva, bytes)| Region { rva: *rva, bytes }).collect();
    body(&Lookup { entry: detection.entry, exact, regions: &regions, base: image_base()? })
}

/// Resolves the settings tab's functions, offsets and method RVAs for this build.
pub fn bind_settings_menu() -> Result<SettingsMenuBindings, String> {
    with_functions(|lookup| {
        let offsets = lookup.entry.settings_menu.ok_or("no [version.settings_menu]")?;
        let methods = lookup.entry.methods.ok_or("no [version.methods]")?;
        if !lookup.exact {
            return Err("[version.methods] RVAs only hold for the exact build in versions.toml".into());
        }
        let mut addresses = [0usize; SETTINGS_MENU_FUNCTIONS.len()];
        for (slot, name) in addresses.iter_mut().zip(SETTINGS_MENU_FUNCTIONS) {
            *slot = lookup.address(name)?;
        }
        let graphics_build = lookup
            .address(GRAPHICS_BUILD_FUNCTION)
            .inspect_err(|error| crate::warn!("settings menu: no DLSS row in Graphics ({error})"))
            .ok();
        let [dropdown_bind, value_changed] = FPS_ROW_FUNCTIONS.map(|name| lookup.pinned(name));
        let fps_row = match (dropdown_bind, value_changed) {
            (Ok(dropdown_bind), Ok(value_changed)) => Some(FpsRowFunctions { dropdown_bind, value_changed }),
            (Err(error), _) | (_, Err(error)) => {
                crate::warn!("fps row: off ({error})");
                None
            }
        };
        let [update_view, close_page] = addresses;
        crate::il2cpp::init(lookup.base, methods);
        Ok(SettingsMenuBindings {
            functions: SettingsMenuFunctions {
                update_view,
                close_page,
                graphics_build,
                fps_row,
            },
            offsets,
            text_language: offsets.text_language.map(|rva| lookup.base + rva as usize),
        })
    })
}

/// Address of the engine's Application.targetFrameRate setter.
pub fn bind_frame_rate_setter() -> Result<usize, String> {
    with_functions(|lookup| lookup.address(FRAME_RATE_SETTER))
}

/// The game's stored-value-to-dropdown-index map for graphics settings, pinned like its getter.
pub fn bind_setting_index() -> Result<usize, String> {
    with_functions(|lookup| lookup.pinned(SETTING_INDEX_FUNCTION))
}

/// QualitySettings vSyncCount getter and setter, pinned: dozens of engine setters share this shape.
pub fn bind_vsync_count() -> Result<(usize, usize), String> {
    let [get, set] = VSYNC_FUNCTIONS;
    with_functions(|lookup| Ok((lookup.pinned(get)?, lookup.pinned(set)?)))
}

/// The Render Resolution getter, its apply and the settings getter; pinned like the FPS hooks.
pub fn bind_render_scale() -> Result<RenderScaleFunctions, String> {
    let [get, apply, setting_get] = RENDER_SCALE_FUNCTIONS;
    with_functions(|lookup| {
        Ok(RenderScaleFunctions {
            get: lookup.pinned(get)?,
            apply: lookup.pinned(apply)?,
            setting_get: lookup.pinned(setting_get).inspect_err(|error| crate::warn!("render resolution: no AA check ({error})")).ok(),
        })
    })
}
