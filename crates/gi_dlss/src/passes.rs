//! Recognises the game's passes by DXBC hash (Unity strips VS/PS reflection) from the version profile.

use crate::d3d11::dxbc::Reflection;
use crate::d3d11::state::ShaderKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderRole {
    None,
    Fsr2,
    CameraMotion,
    FinalBlit,
    SmaaPrepass,
    WorldUi,
}

pub fn classify(kind: ShaderKind, reflection: &Reflection) -> ShaderRole {
    if kind != ShaderKind::Pixel {
        return ShaderRole::None;
    }
    let profile = crate::profile::get();
    let hash = reflection.hash_hex();
    if profile.fsr2_pass.iter().any(|h| *h == hash) {
        ShaderRole::Fsr2
    } else if hash == profile.camera_motion {
        ShaderRole::CameraMotion
    } else if hash == profile.final_blit {
        ShaderRole::FinalBlit
    } else if profile.smaa_prepass.iter().any(|h| *h == hash) {
        ShaderRole::SmaaPrepass
    } else if profile.world_ui.iter().any(|h| *h == hash) {
        ShaderRole::WorldUi
    } else {
        ShaderRole::None
    }
}

pub fn is_interesting(reflection: &Reflection) -> bool {
    let config = crate::config::get();
    let needles = &config.trace.interesting_names;
    let matches = |name: &str| needles.iter().any(|needle| name.to_ascii_lowercase().contains(needle.as_str()));
    reflection.bindings.iter().any(|b| matches(&b.name))
        || reflection.constant_buffers.iter().any(|c| matches(&c.name) || c.variables.iter().any(|v| matches(&v.name)))
}
