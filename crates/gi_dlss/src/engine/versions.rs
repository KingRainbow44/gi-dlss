use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::OnceLock;

use serde::Deserialize;

use super::signatures::{Pattern, PatternError, Region, ResolveError, Resolved, resolve_function};

const EMBEDDED: &str = include_str!("../../../../config/versions.toml");

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionDatabase {
    #[serde(rename = "version", default)]
    pub versions: Vec<VersionEntry>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionEntry {
    /// `game_version` from `<game dir>\config.ini`, e.g. "7.2.0".
    pub game_version: String,
    /// Size in bytes of the encrypted `GenshinImpact.exe` on disk.
    pub exe_size: Option<u64>,
    #[serde(default)]
    pub functions: BTreeMap<String, FunctionEntry>,
    pub fsr2_fields: Option<Fsr2Fields>,
    pub settings_menu: Option<SettingsMenu>,
    pub methods: Option<Methods>,
    pub shaders: Option<crate::profile::ShaderProfile>,
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionEntry {
    pub pattern: Option<String>,
    /// Added to the match address to reach the function start.
    #[serde(default)]
    pub offset: i32,
    pub rva: Option<u32>,
    #[serde(default)]
    pub required: bool,
}

/// Field offsets inside `UnityEngine.Rendering.PostProcessing.FFX_FSR2` instances.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fsr2Fields {
    pub jitter_spread: u32,
    pub force_jitter: u32,
    pub downscale_ratio: u32,
    pub jitter: u32,
    pub reset_history: u32,
    pub history_ping_pong: u32,
    pub frame_index: u32,
    pub jitter_phase_count: u32,
    pub render_size: u32,
    pub max_render_size: u32,
    pub display_size: u32,
}

/// Settings UI fields for the in-game DLSS tab.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsMenu {
    pub context_view: u32,
    pub context_selected_tab: u32,
    pub context_navigation_rows: u32,
    pub page_title: u32,
    pub page_tabs: u32,
    pub page_other_list: u32,
    pub page_graphics_list: u32,
    pub tabs_buttons: u32,
    pub list_shown_rows: u32,
    pub group_slider_preprocess: u32,
    pub other_tab_index: u32,
    pub graphics_tab_index: u32,
    /// The game's setting enum value for the FPS row.
    pub fps_setting_type: i32,
    /// Data RVA of the game's text language static; without it the tab stays English.
    #[serde(default)]
    pub text_language: Option<u32>,
    /// The game's setting enum value for the Render Resolution row.
    #[serde(default)]
    pub render_resolution_type: Option<i32>,
    /// The game's setting enum value for the Anti-Aliasing row.
    #[serde(default)]
    pub anti_aliasing_type: Option<i32>,
    /// The stored Anti-Aliasing value that means FSR 2.
    #[serde(default)]
    pub aa_fsr2_value: Option<i32>,
    /// MonoBaseSettingItem's own active flag (bool); false means the game disabled the row.
    #[serde(default)]
    pub setting_active: Option<u32>,
    /// MonoDropdownSetting's description Text, read for the game's own row label.
    #[serde(default)]
    pub setting_description: Option<u32>,
    /// The game's setting enum value for the V-Sync row, hidden while Target FPS owns vSyncCount.
    #[serde(default)]
    pub vsync_setting_type: Option<i32>,
}

/// RVAs of the managed methods the settings tab calls; no patterns, so only an exact build uses them.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Methods {
    pub object_get_type: u32,
    pub activator_create_instance: u32,
    pub array_create_instance: u32,
    pub string_fast_allocate: u32,
    pub object_op_implicit: u32,
    pub object_get_name: u32,
    pub object_set_name: u32,
    pub object_destroy: u32,
    pub object_instantiate: u32,
    pub component_get_game_object: u32,
    pub component_get_transform: u32,
    pub component_get_component: u32,
    pub component_get_components_in_children: u32,
    pub game_object_get_active_self: u32,
    pub game_object_get_active_in_hierarchy: u32,
    pub game_object_set_active: u32,
    pub transform_get_parent: u32,
    pub transform_get_child_count: u32,
    pub transform_get_child: u32,
    pub transform_get_sibling_index: u32,
    pub transform_set_sibling_index: u32,
    pub transform_set_as_last_sibling: u32,
    pub transform_find: u32,
    pub selectable_get_interactable: u32,
    pub selectable_set_interactable: u32,
    pub selectable_get_is_pointer_down: u32,
    pub selectable_get_is_pointer_inside: u32,
    pub text_get_text: u32,
    pub text_set_text: u32,
    pub option_data_get_text: u32,
    pub option_data_set_text: u32,
    pub dropdown_get_value: u32,
    pub dropdown_set_value: u32,
    pub dropdown_refresh_shown_value: u32,
    pub dropdown_get_options: u32,
    pub dropdown_clear_options: u32,
    pub dropdown_get_caption_text: u32,
    pub dropdown_get_on_value_changed: u32,
    pub dropdown_extension_has_dropdown_list: u32,
    pub dropdown_extension_hide: u32,
    pub unity_event_remove_all_listeners: u32,
    pub tab_group_update_select: u32,
    pub setting_page_add_other_group: u32,
    pub reusable_list_remove: u32,
    pub setting_group_set_title: u32,
    pub setting_group_clear_all: u32,
    pub setting_group_add_dropdown: u32,
    pub dropdown_setting_get_dropdown: u32,
    pub dropdown_setting_set_description: u32,
    pub setting_item_set_active: u32,
    pub graphic_setting_labels: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchQuality {
    VersionAndExeSize,
    VersionOnly,
    ExeSizeOnly,
}

#[derive(Clone, Copy, Debug)]
pub struct Detection<'a> {
    pub entry: &'a VersionEntry,
    pub quality: MatchQuality,
}

impl VersionDatabase {
    pub fn parse(text: &str) -> Result<Self, String> {
        let database: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        database.validate()?;
        Ok(database)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
        Self::parse(&text).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// The copy built into the DLL; debug builds take `<data root>\versions.toml` instead when present.
    pub fn shipped() -> Result<&'static Self, String> {
        static DATABASE: OnceLock<Result<VersionDatabase, String>> = OnceLock::new();
        let database = DATABASE.get_or_init(|| {
            let external = crate::config::resolve("versions.toml");
            if cfg!(debug_assertions) && external.is_file() {
                crate::info!("versions.toml: {}", external.display());
                return Self::load(&external);
            }
            crate::info!("versions.toml: built in");
            Self::parse(EMBEDDED).map_err(|error| format!("built-in versions.toml: {error}"))
        });
        database.as_ref().map_err(Clone::clone)
    }

    pub fn find(&self, game_version: &str) -> Option<&VersionEntry> {
        self.versions.iter().find(|entry| entry.game_version == game_version)
    }

    /// Matches by `game_version`, falling back to exe size only when config.ini is unreadable.
    pub fn detect(&self, game_dir: &Path, exe_size: u64) -> Option<Detection<'_>> {
        let game_version = read_game_version(game_dir);
        self.detect_from(game_version.as_deref(), exe_size)
    }

    pub fn detect_from(&self, game_version: Option<&str>, exe_size: u64) -> Option<Detection<'_>> {
        let Some(game_version) = game_version else {
            let entry = self.versions.iter().find(|entry| entry.exe_size == Some(exe_size))?;
            return Some(Detection { entry, quality: MatchQuality::ExeSizeOnly });
        };
        let entry = self.find(game_version)?;
        let quality =
            if entry.exe_size == Some(exe_size) { MatchQuality::VersionAndExeSize } else { MatchQuality::VersionOnly };
        Some(Detection { entry, quality })
    }

    fn validate(&self) -> Result<(), String> {
        let mut seen_versions = BTreeSet::new();
        for entry in &self.versions {
            if !seen_versions.insert(entry.game_version.as_str()) {
                return Err(format!("{}: duplicate game_version", entry.game_version));
            }
            for (name, function) in &entry.functions {
                function.parse_pattern().map_err(|error| format!("{} {name}: {error}", entry.game_version))?;
                if function.pattern.is_none() && function.rva.is_none() {
                    return Err(format!("{} {name}: needs a pattern or an rva", entry.game_version));
                }
                if function.pattern.is_none() && function.offset != 0 {
                    return Err(format!("{} {name}: offset needs a pattern", entry.game_version));
                }
            }
        }
        Ok(())
    }
}

impl FunctionEntry {
    pub fn parse_pattern(&self) -> Result<Option<Pattern>, PatternError> {
        self.pattern.as_deref().map(Pattern::parse).transpose()
    }

    pub fn resolve(&self, regions: &[Region]) -> Result<Resolved, ResolveError> {
        let pattern = self.parse_pattern().map_err(ResolveError::InvalidPattern)?;
        resolve_function(pattern.as_ref(), self.offset, self.rva, regions)
    }
}

/// Reads `game_version` from the `[General]` section of `<game dir>\config.ini`.
pub fn read_game_version(game_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(game_dir.join("config.ini")).ok()?;
    parse_game_version(&text)
}

pub fn parse_game_version(ini: &str) -> Option<String> {
    let mut in_general = false;
    for line in ini.trim_start_matches('\u{FEFF}').lines().map(str::trim) {
        if let Some(section) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            in_general = section.trim().eq_ignore_ascii_case("General");
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !in_general || !key.trim().eq_ignore_ascii_case("game_version") {
            continue;
        }
        let value = value.trim();
        let value = value.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')).unwrap_or(value).trim();
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATABASE: &str = r#"
        [[version]]
        game_version = "7.2.0"
        exe_size = 451130280

        [version.functions.render]
        pattern = "41 57 41 56 ?? 55"
        rva = 0x6F224E0
        required = true

        [version.functions.rva_only]
        rva = 0x1000

        [version.fsr2_fields]
        jitter_spread = 0x10
        force_jitter = 0x14
        downscale_ratio = 0x20
        jitter = 0x24
        reset_history = 0x48
        history_ping_pong = 0x4C
        frame_index = 0x50
        jitter_phase_count = 0x54
        render_size = 0x58
        max_render_size = 0x60
        display_size = 0x68

        [version.settings_menu]
        context_view = 0x2E8
        context_selected_tab = 0x54C
        context_navigation_rows = 0x4A8
        page_title = 0x50
        page_tabs = 0x58
        page_other_list = 0xA0
        page_graphics_list = 0x78
        tabs_buttons = 0x18
        list_shown_rows = 0x40
        group_slider_preprocess = 0xA0
        other_tab_index = 8
        graphics_tab_index = 2
        fps_setting_type = 1
        text_language = 0x5870BE0
        render_resolution_type = 2
        anti_aliasing_type = 8
        aa_fsr2_value = 1

        [version.notes]
        source = "test"

        [[version]]
        game_version = "7.3.0"
        exe_size = 1
    "#;

    #[test]
    fn parses_versions_toml_shape() {
        let database = VersionDatabase::parse(DATABASE).unwrap();
        let entry = database.find("7.2.0").unwrap();
        let render = &entry.functions["render"];
        assert_eq!((render.rva, render.offset, render.required), (Some(0x6F224E0), 0, true));
        assert_eq!(render.parse_pattern().unwrap().unwrap().len(), 6);
        assert!(!entry.functions["rva_only"].required);
        assert_eq!(entry.fsr2_fields.unwrap().display_size, 0x68);
        assert_eq!(entry.notes["source"], "test");
        assert!(database.find("7.3.0").unwrap().fsr2_fields.is_none());
        let menu = entry.settings_menu.unwrap();
        assert_eq!((menu.context_view, menu.other_tab_index), (0x2E8, 8));
        assert_eq!(menu.text_language, Some(0x5870BE0));
        assert_eq!((menu.render_resolution_type, menu.anti_aliasing_type, menu.aa_fsr2_value), (Some(2), Some(8), Some(1)));
        let without = DATABASE.replace("text_language = 0x5870BE0", "");
        let without = VersionDatabase::parse(&without).unwrap();
        assert_eq!(without.find("7.2.0").unwrap().settings_menu.unwrap().text_language, None);
        assert!(database.find("7.3.0").unwrap().settings_menu.is_none());
    }

    #[test]
    fn rejects_incomplete_or_unknown_settings_menu_fields() {
        let missing = "[[version]]\ngame_version = \"1\"\n[version.settings_menu]\ncontext_view = 1\n";
        assert!(VersionDatabase::parse(missing).is_err());
        let unknown = DATABASE.replace("other_tab_index = 8", "other_tab_index = 8\nbogus_field = 0x58");
        assert!(VersionDatabase::parse(&unknown).is_err());
    }

    #[test]
    fn rejects_bad_patterns_and_empty_functions() {
        let bad_pattern = "[[version]]\ngame_version = \"1\"\n[version.functions.f]\npattern = \"4\"\n";
        assert!(VersionDatabase::parse(bad_pattern).is_err());
        let empty = "[[version]]\ngame_version = \"1\"\n[version.functions.f]\nrequired = true\n";
        assert!(VersionDatabase::parse(empty).is_err());
        let unknown_key = "[[version]]\ngame_version = \"1\"\nexe_sha = \"x\"\n";
        assert!(VersionDatabase::parse(unknown_key).is_err());
    }

    #[test]
    fn detects_by_version_then_size() {
        let database = VersionDatabase::parse(DATABASE).unwrap();
        let exact = database.detect_from(Some("7.2.0"), 451130280).unwrap();
        assert_eq!((exact.entry.game_version.as_str(), exact.quality), ("7.2.0", MatchQuality::VersionAndExeSize));
        assert_eq!(database.detect_from(Some("7.2.0"), 5).unwrap().quality, MatchQuality::VersionOnly);
        let by_size = database.detect_from(None, 1).unwrap();
        assert_eq!((by_size.entry.game_version.as_str(), by_size.quality), ("7.3.0", MatchQuality::ExeSizeOnly));
        assert!(database.detect_from(Some("9.9.9"), 2).is_none());
    }

    #[test]
    fn ignores_exe_size_when_the_read_version_is_unknown() {
        let database = VersionDatabase::parse(DATABASE).unwrap();
        assert!(database.detect_from(Some("9.9.9"), 1).is_none());
    }

    #[test]
    fn rejects_duplicate_versions_and_offset_without_pattern() {
        let duplicate = "[[version]]\ngame_version = \"1\"\n[[version]]\ngame_version = \"1\"\n";
        assert!(VersionDatabase::parse(duplicate).is_err());
        let offset_only = "[[version]]\ngame_version = \"1\"\n[version.functions.f]\nrva = 0x10\noffset = -4\n";
        assert!(VersionDatabase::parse(offset_only).is_err());
    }

    #[test]
    fn reads_game_version_from_config_ini() {
        let ini = "\u{FEFF}[General]\r\nchannel=1\r\ngame_version=7.2.0\r\nwpf_version=7.2.0.49085326\r\n";
        assert_eq!(parse_game_version(ini).as_deref(), Some("7.2.0"));
        assert_eq!(parse_game_version("[General]\ngame_version=\n"), None);
    }

    #[test]
    fn reads_game_version_only_from_general_section() {
        assert_eq!(parse_game_version("game_version=1.0\n[Other]\ngame_version=2.0\n"), None);
        let ini = "[Other]\ngame_version=2.0\n[ general ]\nGame_Version = \"7.2.0\"\n";
        assert_eq!(parse_game_version(ini).as_deref(), Some("7.2.0"));
    }

    #[test]
    fn shipped_versions_toml_parses() {
        let database = VersionDatabase::parse(EMBEDDED).unwrap();
        let entry = database.find("7.2.0").unwrap();
        assert!(entry.fsr2_fields.is_some());
        assert!(entry.functions.values().all(|function| function.pattern.is_some() && function.rva.is_some()));
        assert!(entry.settings_menu.is_some_and(|menu| menu.text_language.is_some() && menu.aa_fsr2_value.is_some()));
        assert_eq!(entry.settings_menu.unwrap().vsync_setting_type, Some(7));
        assert!(entry.methods.is_some());
        let optional = [crate::engine::GRAPHICS_BUILD_FUNCTION, crate::engine::FRAME_RATE_SETTER, crate::engine::SETTING_INDEX_FUNCTION];
        let names = crate::engine::SETTINGS_MENU_FUNCTIONS
            .iter()
            .chain(&crate::engine::FPS_ROW_FUNCTIONS)
            .chain(&crate::engine::RENDER_SCALE_FUNCTIONS)
            .chain(&crate::engine::VSYNC_FUNCTIONS)
            .chain(&optional);
        for name in names {
            assert!(!entry.functions[*name].required, "{name}");
        }
    }
}
