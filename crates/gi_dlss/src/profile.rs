//! Per-version render-path fingerprints: which shaders are which pass, and where their inputs are bound.

use std::sync::OnceLock;

use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct ShaderProfile {
    /// The game's single-pass FSR 2 pixel shader variants (DXBC hashes).
    pub fsr2_pass: Vec<String>,
    pub camera_motion: String,
    /// Context final blit that copies the FSR 2 output into the backbuffer; the UI draws after it.
    pub final_blit: String,
    pub smaa_prepass: Vec<String>,
    /// World-space UI drawn into the upscaler input; empty leaves it at render resolution.
    pub world_ui: Vec<String>,
    pub fsr2_color_slot: usize,
    pub fsr2_depth_slot: usize,
    pub fsr2_motion_slot: usize,
    pub fsr2_previous_history_slot: usize,
    pub fsr2_output_target: usize,
    pub fsr2_constants_slot: usize,
    pub fsr2_render_size_offset: usize,
    pub fsr2_display_size_offset: usize,
    pub fsr2_jitter_offset: usize,
    pub motion_constants_slot: usize,
    pub motion_view_proj_offset: usize,
    pub motion_previous_view_proj_offset: usize,
    pub camera_constants_slot: usize,
    pub camera_position_offset: usize,
    pub camera_projection_params_offset: usize,
}

impl Default for ShaderProfile {
    fn default() -> Self {
        Self {
            fsr2_pass: vec!["31bfa1159f86012c20cd8c7ec4dfaea9".into()],
            camera_motion: "e6798243e1ec2757584f4282620bdf02".into(),
            final_blit: "e9d4f58a5225108069755b3ace932627".into(),
            smaa_prepass: vec![
                "2a2fcb926e1110744c6402b2832af2ab".into(),
                "25d79a0ea44f1391cc18e805cbfaafdc".into(),
                "cb7767490550125da5d96ee82c08e96d".into(),
                "51812eccc671890df28e439f27869c74".into(),
            ],
            world_ui: vec!["056ee58e14889bce590bbb50a8245db4".into()],
            fsr2_color_slot: 0,
            fsr2_depth_slot: 2,
            fsr2_motion_slot: 3,
            fsr2_previous_history_slot: 6,
            fsr2_output_target: 1,
            fsr2_constants_slot: 0,
            fsr2_render_size_offset: 26 * 16,
            fsr2_display_size_offset: 27 * 16,
            fsr2_jitter_offset: 28 * 16,
            motion_constants_slot: 0,
            motion_view_proj_offset: 2 * 16,
            motion_previous_view_proj_offset: 6 * 16,
            camera_constants_slot: 1,
            camera_position_offset: 5 * 16,
            camera_projection_params_offset: 6 * 16,
        }
    }
}

static PROFILE: OnceLock<(String, ShaderProfile)> = OnceLock::new();

pub fn load() {
    let game_version = std::env::current_exe()
        .ok()
        .and_then(|exe| crate::engine::versions::read_game_version(exe.parent()?))
        .unwrap_or_else(|| "unknown".into());
    let database = match crate::engine::versions::VersionDatabase::shipped() {
        Ok(database) => Some(database),
        Err(error) => {
            crate::error!("{error}");
            None
        }
    };
    let profile = match database.as_ref().and_then(|d| d.find(&game_version)).and_then(|e| e.shaders.clone()) {
        Some(profile) => {
            crate::info!("shader profile for game {game_version} from versions.toml");
            profile
        }
        None => {
            crate::warn!("no [version.shaders] for game {game_version}; using the built-in 7.2.0 fingerprints");
            ShaderProfile::default()
        }
    };
    let _ = PROFILE.set((game_version, profile));
}

pub fn get() -> &'static ShaderProfile {
    &PROFILE.get_or_init(|| ("unknown".into(), ShaderProfile::default())).1
}

pub fn game_version() -> &'static str {
    PROFILE.get().map_or("unknown", |p| p.0.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_ui_hashes_parse_and_default() {
        let listed: ShaderProfile = toml::from_str("world_ui = [\"abc\"]").unwrap();
        assert_eq!(listed.world_ui, ["abc"]);
        let empty: ShaderProfile = toml::from_str("world_ui = []").unwrap();
        assert!(empty.world_ui.is_empty());
        let missing: ShaderProfile = toml::from_str("final_blit = \"x\"").unwrap();
        assert_eq!(missing.world_ui, ShaderProfile::default().world_ui);
        assert_eq!(missing.world_ui.len(), 1);
    }
}
