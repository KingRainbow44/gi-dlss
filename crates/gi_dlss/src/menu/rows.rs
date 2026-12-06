//! What the DLSS tab shows: the setting rows.

use crate::config::Config;
use crate::locale::tr;

use Label::{Raw, Tr};

/// A string id from locale/strings.toml, or text that stays the same in every language.
#[derive(Clone, Copy, Debug)]
pub enum Label {
    Tr(&'static str),
    Raw(&'static str),
}

impl Label {
    pub fn text(self) -> &'static str {
        match self {
            Tr(id) => tr(id),
            Raw(text) => text,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Row {
    pub label: Label,
    pub table: &'static str,
    pub key: &'static str,
    /// (label, value as written to config.toml)
    pub options: &'static [(Label, &'static str)],
    pub current: fn(&Config) -> String,
    /// How many leading options this machine supports.
    pub offered: fn() -> usize,
    /// A last entry that turns a bool key on instead; picking any option turns it off.
    pub switch: Option<Switch>,
}

/// Dynamic beside x2..x6: its own key, so the fixed multiplier stays as the fallback.
#[derive(Clone, Copy)]
pub struct Switch {
    pub label: Label,
    pub key: &'static str,
    pub offered: fn() -> bool,
    pub on: fn(&Config) -> bool,
}

const ALL: fn() -> usize = || usize::MAX;

/// The On/Off row the Graphics tab gets; Off hides the DLSS tab.
pub const ENABLED: Row = Row {
    label: Raw("DLSS"),
    table: "general",
    key: "enabled",
    options: &[(Tr("opt_dlss_off"), "false"), (Tr("opt_dlss_on"), "true")],
    current: |c| c.general.enabled.to_string(),
    offered: ALL,
    switch: None,
};

pub const ROWS: [Row; 7] = [
    Row {
        label: Tr("row_upscaler"),
        table: "upscaler",
        key: "enabled",
        options: &[(Raw("DLSS"), "true"), (Tr("opt_upscaler_off"), "false")],
        current: |c| c.upscaler.enabled.to_string(),
        offered: ALL,
        switch: None,
    },
    Row {
        label: Tr("row_mode"),
        table: "upscaler",
        key: "mode",
        options: &[
            (Raw("DLAA"), "dlaa"),
            (Tr("opt_mode_quality"), "quality"),
            (Tr("opt_mode_balanced"), "balanced"),
            (Tr("opt_mode_performance"), "performance"),
            (Tr("opt_mode_ultra_performance"), "ultra_performance"),
        ],
        current: |c| mode_or_quality(&c.upscaler.mode),
        offered: ALL,
        switch: None,
    },
    Row {
        label: Tr("row_preset"),
        table: "upscaler",
        key: "preset",
        options: &[(Tr("opt_preset_default"), "default"), (Raw("J"), "j"), (Raw("K"), "k"), (Raw("L"), "l"), (Raw("M"), "m")],
        current: |c| c.upscaler.preset.to_ascii_lowercase(),
        offered: ALL,
        switch: None,
    },
    Row {
        label: Tr("row_auto_exposure"),
        table: "upscaler",
        key: "auto_exposure",
        options: &[(Tr("opt_exposure_off"), "false"), (Tr("opt_exposure_on"), "true")],
        current: |c| c.upscaler.auto_exposure.to_string(),
        offered: ALL,
        switch: None,
    },
    Row {
        label: Tr("row_frame_generation"),
        table: "frame_generation",
        key: "enabled",
        options: &[(Tr("opt_fg_on"), "true"), (Tr("opt_fg_off"), "false")],
        current: |c| c.frame_generation.enabled.to_string(),
        offered: ALL,
        switch: None,
    },
    Row {
        label: Tr("row_generated_frames"),
        table: "frame_generation",
        key: "multiplier",
        options: &[(Raw("x2"), "2"), (Raw("x3"), "3"), (Raw("x4"), "4"), (Raw("x5"), "5"), (Raw("x6"), "6")],
        current: |c| c.frame_generation.multiplier.to_string(),
        // x5 and x6 exist only through unlock_mfg.
        offered: || match crate::fg::status().max_multiplier {
            0 if crate::config::get().frame_generation.unlock_mfg => usize::MAX,
            0 => 3,
            max => max.saturating_sub(1) as usize,
        },
        switch: Some(Switch {
            label: Tr("opt_fg_dynamic"),
            key: "dynamic",
            offered: || crate::fg::status().dynamic_available,
            on: |c| c.frame_generation.dynamic,
        }),
    },
    Row {
        label: Tr("row_reflex"),
        table: "frame_generation",
        key: "reflex",
        options: &[(Tr("opt_reflex_off"), "off"), (Tr("opt_reflex_on"), "on"), (Tr("opt_reflex_boost"), "boost")],
        current: |c| c.frame_generation.reflex.to_ascii_lowercase(),
        offered: ALL,
        switch: None,
    },
];

/// A legacy "auto"/"game" or unknown mode runs as Quality, so the row shows it.
fn mode_or_quality(mode: &str) -> String {
    let mode = mode.to_ascii_lowercase();
    let known = ["dlaa", "quality", "balanced", "performance", "ultra_performance"].contains(&mode.as_str());
    if known { mode } else { "quality".into() }
}

/// What a dropdown was built with; picks map against this, not the live offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    options: usize,
    switch: bool,
}

impl Row {
    /// The leading options this machine supports, then the switch when offered.
    pub fn offer(&self) -> Offer {
        Offer {
            options: (self.offered)().clamp(1, self.options.len()),
            switch: self.switch.is_some_and(|switch| (switch.offered)()),
        }
    }

    fn switch_in(&self, offer: Offer) -> Option<Switch> {
        self.switch.filter(|_| offer.switch)
    }

    pub fn labels(&self, offer: Offer) -> Vec<&'static str> {
        let options = self.options[..offer.options].iter().map(|&(label, _)| label);
        options.chain(self.switch_in(offer).map(|switch| switch.label)).map(Label::text).collect()
    }

    /// The entry matching the config, the last offered option past support, None if unknown.
    pub fn index(&self, config: &Config, offer: Offer) -> Option<usize> {
        if self.switch_in(offer).is_some_and(|switch| (switch.on)(config)) {
            return Some(offer.options);
        }
        let current = (self.current)(config);
        let index = self.options.iter().position(|(_, value)| *value == current)?;
        Some(index.min(offer.options - 1))
    }

    pub fn value(&self, index: usize) -> Option<toml_edit::Value> {
        let (_, text) = self.options.get(index)?;
        Some(match *text {
            "true" => true.into(),
            "false" => false.into(),
            text => text.parse::<i64>().map_or_else(|_| text.into(), Into::into),
        })
    }

    /// The config.toml edits for dropdown entry `index`; None past the entries `offer` shows.
    pub fn edits(&self, index: usize, offer: Offer) -> Option<Vec<(&'static str, &'static str, toml_edit::Value)>> {
        if index == offer.options {
            return Some(vec![(self.table, self.switch_in(offer)?.key, true.into())]);
        }
        if index > offer.options {
            return None;
        }
        let mut edits = vec![(self.table, self.key, self.value(index)?)];
        edits.extend(self.switch_in(offer).map(|switch| (self.table, switch.key, false.into())));
        Some(edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_maps_to_an_option() {
        let config = Config::default();
        for row in &ROWS {
            assert!(row.index(&config, row.offer()).is_some(), "{:?}", row.label);
        }
    }

    /// Ids named in the menu sources; the needles are built so this test never matches itself.
    fn ids_in_menu_sources() -> std::collections::BTreeSet<&'static str> {
        let sources = [
            include_str!("mod.rs"),
            include_str!("rows.rs"),
            include_str!("graphics.rs"),
            include_str!("fps_row.rs"),
            include_str!("render_row.rs"),
            include_str!("vsync_row.rs"),
        ];
        let mut ids = std::collections::BTreeSet::new();
        for needle in ["tr", "fmt", "Tr"].map(|call| format!("{call}(\"")) {
            for source in sources {
                for (at, _) in source.match_indices(&needle) {
                    let before = source[..at].chars().next_back().unwrap_or(' ');
                    if before.is_alphanumeric() || before == '_' {
                        continue;
                    }
                    let rest = &source[at + needle.len()..];
                    ids.insert(&rest[..rest.find('"').unwrap()]);
                }
            }
        }
        ids
    }

    #[test]
    fn menu_code_uses_exactly_the_catalogue() {
        assert_eq!(ids_in_menu_sources(), crate::locale::english_ids());
        let sources =
            [include_str!("mod.rs"), include_str!("graphics.rs"), include_str!("fps_row.rs"), include_str!("render_row.rs"), include_str!("vsync_row.rs")];
        for source in sources {
            for setter in ["set_text(", "set_description(", "set_group_title("] {
                for (at, _) in source.match_indices(setter) {
                    let call = &source[at..at + source[at..].find(')').unwrap()];
                    assert!(!call.contains(", \""), "a string literal reaches the game untranslated: {call}");
                }
            }
        }
    }

    #[test]
    fn values_keep_their_toml_type() {
        assert_eq!(ROWS[0].value(1).unwrap().as_bool(), Some(false));
        assert_eq!(ROWS[1].value(4).unwrap().as_str(), Some("ultra_performance"));
        assert_eq!(ROWS[5].value(4).unwrap().as_integer(), Some(6));
        assert!(ROWS[5].value(5).is_none());
    }

    #[test]
    fn unsupported_values_show_the_last_offered_option() {
        let mut row = ROWS[5];
        row.offered = || 1;
        row.switch = row.switch.map(|switch| Switch { offered: || false, ..switch });
        let offer = row.offer();
        let mut config = Config::default();
        config.frame_generation.multiplier = 4;
        assert_eq!(row.index(&config, offer), Some(0));
        assert_eq!(row.labels(offer), ["x2"]);
        config.frame_generation.multiplier = 9;
        assert_eq!(row.index(&config, offer), None);
    }

    #[test]
    fn unlocked_multipliers_have_their_own_options() {
        let mut row = ROWS[5];
        row.offered = || 5;
        row.switch = row.switch.map(|switch| Switch { offered: || false, ..switch });
        let offer = row.offer();
        let mut config = Config::default();
        config.frame_generation.multiplier = 6;
        assert_eq!(row.index(&config, offer), Some(4));
        assert_eq!(row.labels(offer), ["x2", "x3", "x4", "x5", "x6"]);
    }

    #[test]
    fn picks_map_to_the_entries_the_dropdown_was_built_with() {
        let mut row = ROWS[5];
        row.offered = || 5;
        row.switch = row.switch.map(|switch| Switch { offered: || true, ..switch });
        let built = row.offer();
        // The cap dropped to x2 while Settings was open: x3 is still x3, not Dynamic.
        row.offered = || 1;
        let pick = row.edits(1, built).unwrap();
        assert_eq!((pick[0].1, pick[0].2.as_integer()), ("multiplier", Some(3)));
        let mut config = Config::default();
        config.frame_generation.dynamic = true;
        row.switch = row.switch.map(|switch| Switch { offered: || false, ..switch });
        let without = row.offer();
        row.switch = row.switch.map(|switch| Switch { offered: || true, ..switch });
        // Support arrived after the list was built: one entry, and Dynamic stays saved.
        assert_eq!(row.labels(without).len(), 1);
        assert_eq!(row.index(&config, without), Some(0));
        assert!(row.edits(1, without).is_none());
    }

    #[test]
    fn dynamic_is_offered_after_the_supported_multipliers() {
        let mut row = ROWS[5];
        row.offered = || 2;
        row.switch = row.switch.map(|switch| Switch { offered: || true, ..switch });
        let offer = row.offer();
        let mut config = Config::default();
        config.frame_generation.multiplier = 3;
        assert_eq!(row.labels(offer), ["x2", "x3", "Dynamic"]);
        assert_eq!(row.index(&config, offer), Some(1));
        config.frame_generation.dynamic = true;
        assert_eq!(row.index(&config, offer), Some(2));
        let dynamic = row.edits(2, offer).unwrap();
        assert_eq!(dynamic.len(), 1);
        assert_eq!((dynamic[0].0, dynamic[0].1, dynamic[0].2.as_bool()), ("frame_generation", "dynamic", Some(true)));
        let fixed = row.edits(1, offer).unwrap();
        assert_eq!(fixed.iter().map(|edit| edit.1).collect::<Vec<_>>(), ["multiplier", "dynamic"]);
        assert_eq!((fixed[0].2.as_integer(), fixed[1].2.as_bool()), (Some(3), Some(false)));
        assert!(row.edits(3, offer).is_none());
    }

    #[test]
    fn dynamic_stays_hidden_without_support() {
        let mut row = ROWS[5];
        row.offered = || 5;
        row.switch = row.switch.map(|switch| Switch { offered: || false, ..switch });
        let offer = row.offer();
        let mut config = Config::default();
        config.frame_generation.multiplier = 4;
        config.frame_generation.dynamic = true;
        assert_eq!(row.labels(offer), ["x2", "x3", "x4", "x5", "x6"]);
        assert_eq!(row.index(&config, offer), Some(2));
        assert!(row.edits(5, offer).is_none());
        assert_eq!(row.edits(1, offer).unwrap().len(), 1);
        assert_eq!(ROWS[4].edits(1, ROWS[4].offer()).unwrap().len(), 1);
    }

    #[test]
    fn unknown_or_legacy_mode_shows_quality() {
        let mut config = Config::default();
        for mode in ["game", "auto", "Quality"] {
            config.upscaler.mode = mode.into();
            assert_eq!(ROWS[1].index(&config, ROWS[1].offer()), Some(1), "{mode}");
        }
    }
}
