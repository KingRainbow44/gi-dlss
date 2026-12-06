//! Replays the game's HUD draws into a cleared target that DLSS-G reads as UI colour and alpha.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use windows::Win32::Graphics::Direct3D11::*;
use windows::core::{BOOL, Interface};

use crate::d3d11::state::OwnWork;

/// Distinct states Unity creates are few; this only bounds a leak if that ever changes.
const MAX_CACHED_STATES: usize = 256;

/// The game's backbuffer view while its HUD draws are replayed, 0 the rest of the frame.
static GAME_VIEW: AtomicUsize = AtomicUsize::new(0);
static PASS: Mutex<Option<UiPass>> = Mutex::new(None);
static MIRRORED: AtomicU32 = AtomicU32::new(0);
static REPORTED_FAILURE: AtomicBool = AtomicBool::new(false);

struct UiPass {
    device: ID3D11Device,
    target: ID3D11RenderTargetView,
    // Keys are the game's states (0 = default), kept alive here so an address is never reused under us.
    blend: HashMap<usize, (Option<ID3D11BlendState>, Option<ID3D11BlendState>)>,
    depth: HashMap<usize, (Option<ID3D11DepthStencilState>, Option<ID3D11DepthStencilState>)>,
}

/// Clears `target` and replays draws into `game_view` until the next Present.
pub fn begin(context: &ID3D11DeviceContext, game_view: usize, target: &ID3D11RenderTargetView) {
    let Ok(device) = (unsafe { context.GetDevice() }) else { return };
    unsafe { context.ClearRenderTargetView(target, &[0.0; 4]) };
    let mut pass = PASS.lock().unwrap_or_else(|e| e.into_inner());
    match pass.as_mut() {
        Some(pass) if pass.device == device => pass.target = target.clone(),
        _ => *pass = Some(UiPass { device, target: target.clone(), blend: HashMap::new(), depth: HashMap::new() }),
    }
    MIRRORED.store(0, Ordering::Release);
    GAME_VIEW.store(game_view, Ordering::Release);
}

pub fn end() {
    GAME_VIEW.store(0, Ordering::Release);
}

/// HUD draws replayed since the last `begin`.
pub fn mirrored() -> u32 {
    MIRRORED.load(Ordering::Acquire)
}

/// Drops the target and device so a shut-down bridge's shared texture is not kept alive.
pub fn release() {
    end();
    *PASS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The UI target while the HUD is mirrored; not counted, so it never arms a frame the HUD missed.
pub fn overlay_target() -> Option<ID3D11RenderTargetView> {
    if GAME_VIEW.load(Ordering::Acquire) == 0 {
        return None;
    }
    Some(PASS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.target.clone())
}

pub fn wants(views: &[usize]) -> bool {
    let game_view = GAME_VIEW.load(Ordering::Acquire);
    game_view != 0 && views.first() == Some(&game_view) && views[1..].iter().all(|&v| v == 0)
}

/// Puts the game's targets, blend and depth-stencil state back when dropped.
pub struct Redirect {
    context: ID3D11DeviceContext,
    game_view: usize,
    depth_view: usize,
    blend: Option<ID3D11BlendState>,
    blend_factor: [f32; 4],
    sample_mask: u32,
    depth: Option<ID3D11DepthStencilState>,
    stencil_ref: u32,
    _own: OwnWork,
}

impl Drop for Redirect {
    fn drop(&mut self) {
        let game_view = self.game_view as *mut c_void;
        let game = unsafe { ID3D11RenderTargetView::from_raw_borrowed(&game_view) }.cloned();
        unsafe {
            bind_targets(&self.context, game, self.depth_view);
            self.context.OMSetBlendState(self.blend.as_ref(), Some(&self.blend_factor), self.sample_mask);
            self.context.OMSetDepthStencilState(self.depth.as_ref(), self.stencil_ref);
        }
    }
}

/// Binds the UI target with alpha that accumulates coverage and no depth or stencil writes.
pub fn redirect(context: *mut c_void, depth_view: usize) -> Option<Redirect> {
    let game_view = GAME_VIEW.load(Ordering::Acquire);
    if game_view == 0 {
        return None;
    }
    let context = unsafe { ID3D11DeviceContext::from_raw_borrowed(&context) }?.clone();
    let own = OwnWork::begin();
    let mut guard = PASS.lock().unwrap_or_else(|e| e.into_inner());
    let pass = guard.as_mut()?;
    let (mut blend, mut blend_factor, mut sample_mask) = (None, [0.0f32; 4], 0u32);
    let (mut depth, mut stencil_ref) = (None, 0u32);
    unsafe {
        context.OMGetBlendState(Some(&mut blend), Some(&mut blend_factor), Some(&mut sample_mask));
        context.OMGetDepthStencilState(Some(&mut depth), Some(&mut stencil_ref));
    }
    let ui_blend = pass.ui_blend(blend.as_ref())?;
    let ui_depth = pass.ui_depth(depth.as_ref())?;
    // Opaque draws take their coverage from the factor's alpha; colour only reads its rgb.
    let ui_factor = [blend_factor[0], blend_factor[1], blend_factor[2], 1.0];
    unsafe {
        bind_targets(&context, Some(pass.target.clone()), depth_view);
        context.OMSetBlendState(&ui_blend, Some(&ui_factor), sample_mask);
        context.OMSetDepthStencilState(&ui_depth, stencil_ref);
    }
    if MIRRORED.fetch_add(1, Ordering::AcqRel) == 0 {
        crate::diag::crumb(crate::diag::Pass::UiReplay, (0, 0), 0);
    }
    Some(Redirect { context, game_view, depth_view, blend, blend_factor, sample_mask, depth, stencil_ref, _own: own })
}

/// Leaves any pixel-shader UAVs the game bound where they are.
unsafe fn bind_targets(context: &ID3D11DeviceContext, view: Option<ID3D11RenderTargetView>, depth_view: usize) {
    let depth_view = depth_view as *mut c_void;
    let depth = unsafe { ID3D11DepthStencilView::from_raw_borrowed(&depth_view) };
    unsafe { context.OMSetRenderTargetsAndUnorderedAccessViews(Some(&[view]), depth, 0, D3D11_KEEP_UNORDERED_ACCESS_VIEWS, None, None) };
}

impl UiPass {
    /// None skips the replay: no colour written, or a blend whose coverage can't be read back.
    fn ui_blend(&mut self, game: Option<&ID3D11BlendState>) -> Option<ID3D11BlendState> {
        let key = game.map_or(0, |g| g.as_raw() as usize);
        if let Some((_, ui)) = self.blend.get(&key) {
            return ui.clone();
        }
        let mut desc = default_blend_desc();
        if let Some(game) = game {
            unsafe { game.GetDesc(&mut desc) };
        }
        let ui = match ui_blend_desc(desc.RenderTarget[0]) {
            Some(target) => {
                desc.RenderTarget[0] = target;
                let mut ui = None;
                unsafe { self.device.CreateBlendState(&desc, Some(&mut ui)) }.map_err(report_failure).ok()?;
                Some(ui?)
            }
            None => None,
        };
        if self.blend.len() >= MAX_CACHED_STATES {
            self.blend.clear();
        }
        self.blend.insert(key, (game.cloned(), ui.clone()));
        ui
    }

    fn ui_depth(&mut self, game: Option<&ID3D11DepthStencilState>) -> Option<ID3D11DepthStencilState> {
        let key = game.map_or(0, |g| g.as_raw() as usize);
        if let Some((_, ui)) = self.depth.get(&key) {
            return ui.clone();
        }
        let mut desc = match game {
            Some(game) => {
                let mut desc = D3D11_DEPTH_STENCIL_DESC::default();
                unsafe { game.GetDesc(&mut desc) };
                desc
            }
            None => default_depth_stencil_desc(),
        };
        desc.DepthWriteMask = D3D11_DEPTH_WRITE_MASK_ZERO;
        desc.StencilWriteMask = 0;
        let mut ui = None;
        unsafe { self.device.CreateDepthStencilState(&desc, Some(&mut ui)) }.map_err(report_failure).ok()?;
        let ui = ui?;
        if self.depth.len() >= MAX_CACHED_STATES {
            self.depth.clear();
        }
        self.depth.insert(key, (game.cloned(), Some(ui.clone())));
        Some(ui)
    }
}

/// Failures stay out of the caches, so a transient one only costs that draw's replay.
fn report_failure(error: windows::core::Error) {
    if !REPORTED_FAILURE.swap(true, Ordering::Relaxed) {
        crate::warn!("fg: UI buffer state creation failed, those HUD draws are skipped: {error}");
    }
}

/// Colour blends as the game's does onto black; alpha becomes 1 - the backdrop's remaining weight.
fn ui_blend_desc(mut target: D3D11_RENDER_TARGET_BLEND_DESC) -> Option<D3D11_RENDER_TARGET_BLEND_DESC> {
    let colour = (D3D11_COLOR_WRITE_ENABLE_RED.0 | D3D11_COLOR_WRITE_ENABLE_GREEN.0 | D3D11_COLOR_WRITE_ENABLE_BLUE.0) as u8;
    if target.RenderTargetWriteMask & colour == 0 {
        return None;
    }
    target.RenderTargetWriteMask |= D3D11_COLOR_WRITE_ENABLE_ALPHA.0 as u8;
    if !target.BlendEnable.as_bool() {
        target.BlendEnable = BOOL(1);
        target.SrcBlend = D3D11_BLEND_ONE;
        target.DestBlend = D3D11_BLEND_ZERO;
        target.BlendOp = D3D11_BLEND_OP_ADD;
    }
    let reads_backdrop = matches!(
        target.SrcBlend,
        D3D11_BLEND_DEST_COLOR | D3D11_BLEND_INV_DEST_COLOR | D3D11_BLEND_DEST_ALPHA | D3D11_BLEND_INV_DEST_ALPHA | D3D11_BLEND_SRC_ALPHA_SAT
    );
    if target.BlendOp != D3D11_BLEND_OP_ADD || reads_backdrop {
        return None;
    }
    // Opaque writes take alpha 1 from the blend factor the redirect binds.
    let (source, destination) = match target.DestBlend {
        D3D11_BLEND_INV_SRC_ALPHA => (D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA),
        D3D11_BLEND_ONE => (D3D11_BLEND_ZERO, D3D11_BLEND_ONE),
        D3D11_BLEND_ZERO => (D3D11_BLEND_BLEND_FACTOR, D3D11_BLEND_ZERO),
        _ => return None,
    };
    target.SrcBlendAlpha = source;
    target.DestBlendAlpha = destination;
    target.BlendOpAlpha = D3D11_BLEND_OP_ADD;
    Some(target)
}

fn default_blend_desc() -> D3D11_BLEND_DESC {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: BOOL(0),
        SrcBlend: D3D11_BLEND_ONE,
        DestBlend: D3D11_BLEND_ZERO,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ONE,
        DestBlendAlpha: D3D11_BLEND_ZERO,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    desc
}

fn default_depth_stencil_desc() -> D3D11_DEPTH_STENCIL_DESC {
    let face = D3D11_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D11_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D11_STENCIL_OP_KEEP,
        StencilPassOp: D3D11_STENCIL_OP_KEEP,
        StencilFunc: D3D11_COMPARISON_ALWAYS,
    };
    D3D11_DEPTH_STENCIL_DESC {
        DepthEnable: BOOL(1),
        DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ALL,
        DepthFunc: D3D11_COMPARISON_LESS,
        StencilEnable: BOOL(0),
        StencilReadMask: 0xff,
        StencilWriteMask: 0xff,
        FrontFace: face,
        BackFace: face,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blend(source: D3D11_BLEND, destination: D3D11_BLEND, mask: u8) -> D3D11_RENDER_TARGET_BLEND_DESC {
        D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: BOOL(1),
            SrcBlend: source,
            DestBlend: destination,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_SRC_ALPHA,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: mask,
        }
    }

    #[test]
    fn alpha_tracks_how_much_backdrop_survives() {
        let over = ui_blend_desc(blend(D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA, 0x7)).unwrap();
        assert_eq!((over.SrcBlendAlpha, over.DestBlendAlpha), (D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA));
        assert_eq!(over.RenderTargetWriteMask, 0xf);
        let additive = ui_blend_desc(blend(D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_ONE, 0xf)).unwrap();
        assert_eq!((additive.SrcBlendAlpha, additive.DestBlendAlpha), (D3D11_BLEND_ZERO, D3D11_BLEND_ONE));
        assert!(ui_blend_desc(blend(D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA, 0)).is_none());
        assert!(ui_blend_desc(blend(D3D11_BLEND_ZERO, D3D11_BLEND_SRC_COLOR, 0xf)).is_none());
        assert!(ui_blend_desc(blend(D3D11_BLEND_DEST_COLOR, D3D11_BLEND_ZERO, 0xf)).is_none());
    }

    #[test]
    fn opaque_draws_cover_fully() {
        let opaque = ui_blend_desc(default_blend_desc().RenderTarget[0]).unwrap();
        assert!(opaque.BlendEnable.as_bool());
        assert_eq!((opaque.SrcBlend, opaque.DestBlend), (D3D11_BLEND_ONE, D3D11_BLEND_ZERO));
        assert_eq!((opaque.SrcBlendAlpha, opaque.DestBlendAlpha), (D3D11_BLEND_BLEND_FACTOR, D3D11_BLEND_ZERO));
        let replace = ui_blend_desc(blend(D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_ZERO, 0xf)).unwrap();
        assert_eq!(replace.SrcBlendAlpha, D3D11_BLEND_BLEND_FACTOR);
    }

    #[test]
    fn only_a_lone_game_view_is_mirrored() {
        GAME_VIEW.store(0x1000, Ordering::Release);
        assert!(wants(&[0x1000, 0]));
        assert!(!wants(&[0x1000, 0x2000]));
        assert!(!wants(&[0x2000]));
        end();
        assert!(!wants(&[0x1000]));
    }
}
