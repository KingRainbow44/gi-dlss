//! Redirects world-space UI draws (names, titles, marks) to a display-size layer composited after DLSS.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{BOOL, Interface};

use super::{DrawAction, StateSwap};
use crate::d3d11::describe;
use crate::d3d11::state::{ContextState, OwnWork};

static VERTEX_SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/world_ui_vs.cso"));
static DEPTH_SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/world_ui_depth.cso"));
static COMPOSITE_SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/world_ui_composite.cso"));

/// Distinct states Unity creates are few; this only bounds a leak if that ever changes.
const MAX_CACHED: usize = 256;
/// Game depth textures we hold a view of; more would pin ones Unity already released.
const DEPTH_SOURCES: usize = 2;
/// Frames in a row with a filled layer nobody composited before redirection pauses.
const ORPHAN_LIMIT: u32 = 3;
const ORPHAN_HOLD: u64 = 600;
/// Frames every world-UI draw stays vanilla after one couldn't be redirected, so order holds.
const FALLBACK_HOLD: u64 = 60;
const MAX_VIEWPORTS: usize = D3D11_VIEWPORT_AND_SCISSORRECT_OBJECT_COUNT_PER_PIPELINE as usize;

#[derive(Clone, Copy)]
struct Upscale {
    render: (u32, u32),
    display: (u32, u32),
    /// Next frame's jitter in render px, predicted from the Halton phase.
    next_jitter: Option<[f32; 2]>,
    /// Whether last frame's prediction matched this frame's jitter.
    trusted: bool,
}

#[derive(Clone, Copy)]
struct Plan {
    upscale: Upscale,
    target: usize,
    jitter: [f32; 2],
    depth_test: bool,
    depth_view: usize,
}

struct Layer {
    size: (u32, u32),
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
    depth: ID3D11DepthStencilView,
}

struct Pass {
    device: ID3D11Device,
    own_state: ID3DDeviceContextState,
    vertex: ID3D11VertexShader,
    depth_pixel: ID3D11PixelShader,
    composite_pixel: ID3D11PixelShader,
    params: ID3D11Buffer,
    depth_write: ID3D11DepthStencilState,
    composite_blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    layer: Option<Layer>,
    layer_failed: Option<(u32, u32)>,
    // Keys are game objects, kept alive here so an address is never reused under us.
    blend: HashMap<usize, (ID3D11BlendState, Result<ID3D11BlendState, String>)>,
    depth_sources: Vec<(usize, ID3D11Resource, Result<ID3D11ShaderResourceView, String>)>,
}

struct State {
    // Colour inputs DLSS read this frame and last, held so their addresses stay unique.
    inputs: HashMap<usize, (ID3D11Resource, Upscale)>,
    previous: HashMap<usize, (ID3D11Resource, Upscale)>,
    plan: Option<Plan>,
    pass: Option<Pass>,
    pass_failed: bool,
    /// The colour texture the filled layer belongs to.
    dirty: Option<usize>,
    /// FSR 2 ran unreplaced on the layer's target, so the final blit gets the layer instead.
    fallback_pending: bool,
    /// The game depth view the display depth was last upsampled from since the layer was cleared.
    depth_ready: Option<usize>,
    orphans: u32,
    lost_this_frame: bool,
    frame: u64,
    hold_until: u64,
    reported: HashSet<String>,
}

unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn lock() -> MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    fn new() -> State {
        State {
            inputs: HashMap::new(),
            previous: HashMap::new(),
            plan: None,
            pass: None,
            pass_failed: false,
            dirty: None,
            fallback_pending: false,
            depth_ready: None,
            orphans: 0,
            lost_this_frame: false,
            frame: 0,
            hold_until: 0,
            reported: HashSet::new(),
        }
    }

    fn report(&mut self, message: String) {
        if self.reported.insert(message.clone()) {
            crate::info!("{message}");
        }
    }

    fn warn(&mut self, message: String) {
        if self.reported.insert(message.clone()) {
            crate::warn!("{message}");
        }
    }

    fn reset_layer(&mut self) {
        self.dirty = None;
        self.fallback_pending = false;
        self.depth_ready = None;
    }

    /// Keeps this and the next frames vanilla, since a layer drawn on top would reorder them.
    fn fall_back(&mut self, reason: String) {
        self.report(format!("world UI: vanilla draw, {reason}"));
        if self.dirty.is_some() {
            self.warn("world UI: vanilla draw after redirected ones, order may differ this frame".into());
        }
        self.hold_until = self.hold_until.max(self.frame + FALLBACK_HOLD);
    }

    fn orphaned(&mut self, message: String) {
        self.warn(message);
        self.lost_this_frame = true;
        self.orphans += 1;
        if self.orphans >= ORPHAN_LIMIT {
            self.orphans = 0;
            self.hold_until = self.hold_until.max(self.frame + ORPHAN_HOLD);
            crate::warn!("world UI: layer keeps getting lost, paused for {ORPHAN_HOLD} frames");
        }
    }

    unsafe fn composite_into(&mut self, context: &ID3D11DeviceContext, view: usize, after: &str) {
        self.reset_layer();
        let _own = OwnWork::begin();
        let result = match self.pass.as_ref() {
            Some(pass) => unsafe { pass.composite(context, view) },
            None => Err("no pass".into()),
        };
        match result {
            Ok(size) => {
                crate::diag::crumb_gpu(context, crate::diag::Pass::WorldUiComposite, size, 0);
                self.report(format!("world UI: composited at {}x{} after {after}", size.0, size.1));
            }
            Err(error) => self.orphaned(format!("world UI: composite skipped, {error}")),
        }
    }

    unsafe fn ensure_pass(&mut self, context: &ID3D11DeviceContext) -> Result<(), String> {
        let device = unsafe { context.GetDevice() }.map_err(|e| e.to_string())?;
        if self.pass.as_ref().is_none_or(|p| p.device != device) {
            self.reset_layer();
            self.pass = Some(unsafe { Pass::create(device) }?);
        }
        Ok(())
    }

    /// Binds the layer for the current draw and returns what the game had bound.
    unsafe fn begin(&mut self, context: &ID3D11DeviceContext, plan: Plan) -> Result<Saved, String> {
        let Upscale { render, display, .. } = plan.upscale;
        if let Err(error) = unsafe { self.ensure_pass(context) } {
            self.pass_failed = true;
            return Err(format!("setup failed ({error}), off until restart"));
        }
        let pass = self.pass.as_mut().unwrap();
        if unsafe { pass.ensure_layer(display) }? {
            self.dirty = None;
            self.fallback_pending = false;
            self.depth_ready = None;
        }
        let saved = unsafe { Saved::capture(context) };
        let game_blend = saved.blend.as_ref().ok_or("blend off")?;
        let blend = unsafe { pass.accumulate_blend(game_blend) }?;
        if plan.depth_test && self.depth_ready != Some(plan.depth_view) {
            unsafe { pass.upsample_depth(context, plan) }?;
            self.depth_ready = Some(plan.depth_view);
        }
        let layer = pass.layer.as_ref().unwrap();
        if self.dirty.is_none() {
            unsafe { context.ClearRenderTargetView(&layer.rtv, &[0.0; 4]) };
            self.dirty = Some(plan.target);
        }
        let scale = [display.0 as f32 / render.0 as f32, display.1 as f32 / render.1 as f32];
        let viewports: Vec<D3D11_VIEWPORT> = saved.viewports.iter().map(|v| scale_viewport(*v, scale)).collect();
        let depth = plan.depth_test.then(|| layer.depth.clone());
        unsafe {
            context.OMSetRenderTargetsAndUnorderedAccessViews(
                Some(&[Some(layer.rtv.clone())]),
                depth.as_ref(),
                0,
                D3D11_KEEP_UNORDERED_ACCESS_VIEWS,
                None,
                None,
            );
            context.RSSetViewports(Some(&viewports));
            if let Some(rects) = saved.scissors.as_ref() {
                let scaled: Vec<RECT> = rects.iter().map(|r| scale_rect(*r, scale)).collect();
                context.RSSetScissorRects(Some(&scaled));
            }
            context.OMSetBlendState(&blend, Some(&saved.blend_factor), saved.sample_mask);
        }
        let depth_test = if plan.depth_test { "on" } else { "off" };
        let jitter = if plan.jitter == [0.0; 2] { "unaligned" } else { "aligned" };
        self.report(format!(
            "world UI: drawing at {}x{} (render {}x{}), depth test {depth_test}, depth jitter {jitter}",
            display.0, display.1, render.0, render.1
        ));
        Ok(saved)
    }
}

/// The game's targets, viewports, scissors and blend, put back exactly when a redirect drops.
struct Saved {
    views: [Option<ID3D11RenderTargetView>; 8],
    depth_view: Option<ID3D11DepthStencilView>,
    viewports: Vec<D3D11_VIEWPORT>,
    scissors: Option<Vec<RECT>>,
    blend: Option<ID3D11BlendState>,
    blend_factor: [f32; 4],
    sample_mask: u32,
}

impl Saved {
    unsafe fn capture(context: &ID3D11DeviceContext) -> Saved {
        let mut saved = Saved {
            views: Default::default(),
            depth_view: None,
            viewports: vec![D3D11_VIEWPORT::default(); MAX_VIEWPORTS],
            scissors: None,
            blend: None,
            blend_factor: [0.0; 4],
            sample_mask: 0,
        };
        unsafe {
            context.OMGetRenderTargets(Some(&mut saved.views), Some(&mut saved.depth_view));
            let mut count = MAX_VIEWPORTS as u32;
            context.RSGetViewports(&mut count, Some(saved.viewports.as_mut_ptr()));
            saved.viewports.truncate(count as usize);
            let scissor = context.RSGetState().ok().is_some_and(|state| {
                let mut desc = D3D11_RASTERIZER_DESC::default();
                state.GetDesc(&mut desc);
                desc.ScissorEnable.as_bool()
            });
            if scissor {
                let mut rects = vec![RECT::default(); MAX_VIEWPORTS];
                let mut count = MAX_VIEWPORTS as u32;
                context.RSGetScissorRects(&mut count, Some(rects.as_mut_ptr()));
                rects.truncate(count as usize);
                saved.scissors = Some(rects);
            }
            context.OMGetBlendState(Some(&mut saved.blend), Some(&mut saved.blend_factor), Some(&mut saved.sample_mask));
        }
        saved
    }
}

pub struct Redirect {
    context: ID3D11DeviceContext,
    saved: Saved,
    _own: OwnWork,
}

impl Drop for Redirect {
    fn drop(&mut self) {
        let saved = &self.saved;
        let count = saved.views.iter().rposition(Option::is_some).map_or(0, |last| last + 1);
        unsafe {
            self.context.OMSetRenderTargetsAndUnorderedAccessViews(
                Some(&saved.views[..count]),
                saved.depth_view.as_ref(),
                0,
                D3D11_KEEP_UNORDERED_ACCESS_VIEWS,
                None,
                None,
            );
            self.context.RSSetViewports(Some(&saved.viewports));
            if let Some(rects) = saved.scissors.as_ref() {
                self.context.RSSetScissorRects(Some(rects));
            }
            self.context.OMSetBlendState(saved.blend.as_ref(), Some(&saved.blend_factor), saved.sample_mask);
        }
    }
}

/// Decides whether the current world-UI draw can go to the layer; the plan waits for `redirect`.
pub fn classify(context: *mut c_void, s: &ContextState) -> DrawAction {
    let config = crate::config::get();
    let upscaler = &config.upscaler;
    // One layer can't serve a client's several views, so an override keeps the game's world UI.
    if !config.general.enabled || !upscaler.enabled || !upscaler.world_ui_display_res || crate::api::client_override() || !super::is_rendering() || s.rtv[0] == 0 {
        return DrawAction::Run;
    }
    let Some(target) = (unsafe { describe::view_resource(s.rtv[0] as *mut c_void) }) else { return DrawAction::Run };
    let target = target.as_raw() as usize;
    let mut guard = lock();
    let state = guard.get_or_insert_with(State::new);
    state.plan = None;
    // The HUD shares these shaders on the backbuffer, which DLSS never reads.
    let Some(upscale) = state.previous.get(&target).map(|(_, upscale)| *upscale) else { return DrawAction::Run };
    // Already upscaled this frame, so the pool handed it to something else.
    if state.inputs.contains_key(&target) {
        state.report("world UI: vanilla draw, target already upscaled this frame".into());
        return DrawAction::Run;
    }
    if state.pass_failed || state.frame < state.hold_until {
        return DrawAction::Run;
    }
    let (render_w, render_h) = (upscale.render.0 as f32, upscale.render.1 as f32);
    let checked = if s.viewport != [0.0, 0.0, render_w, render_h] {
        Err(format!("viewport {:?} is not the {render_w}x{render_h} render size", s.viewport))
    } else if state.dirty.is_some_and(|filled| filled != target) {
        Err("layer holds another target's draws".into())
    } else {
        unsafe { check_draw(context, s) }
    };
    match checked {
        Ok(depth_test) => {
            let jitter = upscale.next_jitter.filter(|_| upscale.trusted).unwrap_or_default();
            state.plan = Some(Plan { upscale, target, jitter, depth_test, depth_view: s.dsv });
            DrawAction::WorldUi
        }
        Err(reason) => {
            state.fall_back(reason);
            DrawAction::Run
        }
    }
}

/// Whether the draw depth-tests, or why the layer can't reproduce it.
unsafe fn check_draw(context: *mut c_void, s: &ContextState) -> Result<bool, String> {
    if s.rtv[1..].iter().any(|&view| view != 0) {
        return Err("MRT".into());
    }
    if unsafe { describe::rtv_info(s.rtv[0] as *mut c_void) }.is_some_and(|info| is_srgb(info.view_format)) {
        return Err("sRGB target".into());
    }
    let context = unsafe { ID3D11DeviceContext::from_raw_borrowed(&context) }.ok_or("no context")?;
    let (mut blend, mut depth) = (None, None);
    unsafe {
        context.OMGetBlendState(Some(&mut blend), None, None);
        context.OMGetDepthStencilState(Some(&mut depth), None);
    }
    let mut blend_desc = D3D11_BLEND_DESC::default();
    if let Some(blend) = blend.as_ref() {
        unsafe { blend.GetDesc(&mut blend_desc) };
    }
    accumulate_blend_desc(blend_desc.RenderTarget[0])?;
    let depth_desc = match depth.as_ref() {
        Some(depth) => {
            let mut desc = D3D11_DEPTH_STENCIL_DESC::default();
            unsafe { depth.GetDesc(&mut desc) };
            desc
        }
        None => default_depth_desc(),
    };
    if !stencil_is_noop(&depth_desc) {
        return Err("stencil test".into());
    }
    Ok(s.dsv != 0 && depth_desc.DepthEnable.as_bool())
}

/// Unity UI always enables stencil for its `Stencil {}` block, even as Comp Always, Pass Keep.
fn stencil_is_noop(desc: &D3D11_DEPTH_STENCIL_DESC) -> bool {
    let keeps = |face: &D3D11_DEPTH_STENCILOP_DESC| {
        let ops = [face.StencilFailOp, face.StencilDepthFailOp, face.StencilPassOp];
        face.StencilFunc == D3D11_COMPARISON_ALWAYS && (desc.StencilWriteMask == 0 || ops.iter().all(|op| *op == D3D11_STENCIL_OP_KEEP))
    };
    !desc.StencilEnable.as_bool() || (keeps(&desc.FrontFace) && keeps(&desc.BackFace))
}

/// Binds the layer for the draw `classify` just accepted; None issues it as the game would.
pub fn redirect(context: *mut c_void) -> Option<Redirect> {
    let context = unsafe { ID3D11DeviceContext::from_raw_borrowed(&context) }?.clone();
    let own = OwnWork::begin();
    let mut guard = lock();
    let state = guard.as_mut()?;
    let plan = state.plan.take()?;
    match unsafe { state.begin(&context, plan) } {
        Ok(saved) => Some(Redirect { context, saved, _own: own }),
        Err(reason) => {
            state.fall_back(reason);
            None
        }
    }
}

/// DLSS just upscaled `color` into `output_view`: blends the layer filled for it, and lets next frame redirect into it.
pub fn on_upscale(context: &ID3D11DeviceContext, color: usize, output_view: usize, render: (u32, u32), display: (u32, u32), jitter: [f32; 2], phases: u32) {
    let Some(resource) = (unsafe { describe::view_resource(color as *mut c_void) }) else { return };
    let key = resource.as_raw() as usize;
    let srgb_output = unsafe { describe::rtv_info(output_view as *mut c_void) }.is_some_and(|info| is_srgb(info.view_format));
    let mut guard = lock();
    let state = guard.get_or_insert_with(State::new);
    if srgb_output {
        state.report("world UI: vanilla draw, sRGB output view".into());
        return;
    }
    let jitter = [jitter[0] * render.0 as f32, jitter[1] * render.1 as f32];
    let predicted = state.previous.get(&key).and_then(|(_, upscale)| upscale.next_jitter);
    let trusted = predicted.is_some_and(|p| jitter_matches(p, jitter));
    if predicted.is_some() {
        if trusted {
            state.report("world UI: jitter prediction matched, depth follows it".into());
        } else {
            state.warn("world UI: jitter prediction missed, depth unaligned next frame".into());
        }
    }
    let next_jitter = next_jitter(jitter, phases);
    state.inputs.insert(key, (resource, Upscale { render, display, next_jitter, trusted }));
    if state.dirty == Some(key) {
        unsafe { state.composite_into(context, output_view, "DLSS") };
    }
}

/// FSR 2 ran itself on `color`; a layer filled for it goes onto the final blit instead.
pub fn on_vanilla_fsr2(color: usize) {
    let Some(resource) = (unsafe { describe::view_resource(color as *mut c_void) }) else { return };
    let mut guard = lock();
    if let Some(state) = guard.as_mut()
        && state.dirty == Some(resource.as_raw() as usize)
    {
        state.fallback_pending = true;
    }
}

/// After the final blit: FSR 2 history never sees the layer, and hudless capture still does.
pub fn on_final_blit(context: &ID3D11DeviceContext, view: usize) {
    let mut guard = lock();
    if let Some(state) = guard.as_mut()
        && state.fallback_pending
    {
        unsafe { state.composite_into(context, view, "FSR 2 and the final blit") };
    }
}

pub fn on_present() {
    let mut guard = lock();
    let Some(state) = guard.as_mut() else { return };
    state.frame += 1;
    state.previous = std::mem::take(&mut state.inputs);
    state.plan = None;
    if state.dirty.is_some() {
        state.reset_layer();
        state.orphaned("world UI: layer never composited, dropping".into());
    }
    if !state.lost_this_frame {
        state.orphans = 0;
    }
    state.lost_this_frame = false;
    let config = crate::config::get();
    if !(config.general.enabled && config.upscaler.enabled) && (state.pass.is_some() || !state.previous.is_empty()) {
        crate::diag::crumb(crate::diag::Pass::WorldUiDrop, (0, 0), state.pass.is_some() as u32);
        state.pass = None;
        state.previous.clear();
        state.reset_layer();
        crate::info!("world UI: layer released, DLSS is off");
    }
}

impl Pass {
    unsafe fn create(device: ID3D11Device) -> Result<Pass, String> {
        unsafe {
            let device1: ID3D11Device1 = device.cast().map_err(|e| format!("ID3D11Device1: {e}"))?;
            let single_threaded = device.GetCreationFlags() & D3D11_CREATE_DEVICE_SINGLETHREADED.0 as u32 != 0;
            let flags = if single_threaded { D3D11_1_CREATE_DEVICE_CONTEXT_STATE_SINGLETHREADED.0 as u32 } else { 0 };
            let levels: [D3D_FEATURE_LEVEL; 2] = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let mut own_state = None;
            device1
                .CreateDeviceContextState(flags, &levels, D3D11_SDK_VERSION, &ID3D11Device::IID, None, Some(&mut own_state))
                .map_err(|e| format!("CreateDeviceContextState: {e}"))?;

            let mut vertex = None;
            device.CreateVertexShader(VERTEX_SHADER, None, Some(&mut vertex)).map_err(|e| format!("vertex shader: {e}"))?;
            let (mut depth_pixel, mut composite_pixel) = (None, None);
            device.CreatePixelShader(DEPTH_SHADER, None, Some(&mut depth_pixel)).map_err(|e| format!("depth shader: {e}"))?;
            device.CreatePixelShader(COMPOSITE_SHADER, None, Some(&mut composite_pixel)).map_err(|e| format!("composite shader: {e}"))?;

            let params_desc = D3D11_BUFFER_DESC {
                ByteWidth: 16,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut params = None;
            device.CreateBuffer(&params_desc, None, Some(&mut params)).map_err(|e| format!("params buffer: {e}"))?;

            let depth_desc = D3D11_DEPTH_STENCIL_DESC { DepthFunc: D3D11_COMPARISON_ALWAYS, ..default_depth_desc() };
            let mut depth_write = None;
            device.CreateDepthStencilState(&depth_desc, Some(&mut depth_write)).map_err(|e| format!("depth state: {e}"))?;

            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: BOOL(1),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ZERO,
                DestBlendAlpha: D3D11_BLEND_ONE,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut composite_blend = None;
            device.CreateBlendState(&blend_desc, Some(&mut composite_blend)).map_err(|e| format!("blend state: {e}"))?;

            let raster_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: BOOL(1),
                ..Default::default()
            };
            let mut raster = None;
            device.CreateRasterizerState(&raster_desc, Some(&mut raster)).map_err(|e| format!("rasterizer state: {e}"))?;

            crate::info!("world UI pass ready on device {:p}", device.as_raw());
            Ok(Pass {
                device,
                own_state: own_state.ok_or("no context state")?,
                vertex: vertex.ok_or("no vertex shader")?,
                depth_pixel: depth_pixel.ok_or("no depth shader")?,
                composite_pixel: composite_pixel.ok_or("no composite shader")?,
                params: params.ok_or("no params buffer")?,
                depth_write: depth_write.ok_or("no depth state")?,
                composite_blend: composite_blend.ok_or("no blend state")?,
                raster: raster.ok_or("no rasterizer state")?,
                layer: None,
                layer_failed: None,
                blend: HashMap::new(),
                depth_sources: Vec::new(),
            })
        }
    }

    /// True when the layer was (re)created, so whatever it held is gone.
    unsafe fn ensure_layer(&mut self, size: (u32, u32)) -> Result<bool, String> {
        if self.layer.as_ref().is_some_and(|layer| layer.size == size) {
            return Ok(false);
        }
        if self.layer_failed == Some(size) {
            return Err(format!("no {}x{} layer", size.0, size.1));
        }
        self.layer = None;
        let created = unsafe { self.create_layer(size) };
        self.layer_failed = created.is_err().then_some(size);
        created.map(|()| true)
    }

    unsafe fn create_layer(&mut self, size: (u32, u32)) -> Result<(), String> {
        let texture = |format: DXGI_FORMAT, bind: D3D11_BIND_FLAG| {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: bind.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut texture = None;
            unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
                .map_err(|e| format!("texture {}x{}: {e}", size.0, size.1))?;
            texture.ok_or_else(|| "no texture".to_string())
        };
        // UNORM clamps like the game's target; 16 bits so faint premultiplied edges don't band.
        let colour = texture(DXGI_FORMAT_R16G16B16A16_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
        let depth = texture(DXGI_FORMAT_D32_FLOAT, D3D11_BIND_DEPTH_STENCIL)?;
        let (mut rtv, mut srv, mut dsv) = (None, None, None);
        unsafe {
            self.device.CreateRenderTargetView(&colour, None, Some(&mut rtv)).map_err(|e| format!("layer view: {e}"))?;
            self.device.CreateShaderResourceView(&colour, None, Some(&mut srv)).map_err(|e| format!("layer view: {e}"))?;
            self.device.CreateDepthStencilView(&depth, None, Some(&mut dsv)).map_err(|e| format!("depth view: {e}"))?;
        }
        self.layer = Some(Layer {
            size,
            rtv: rtv.ok_or("no layer view")?,
            srv: srv.ok_or("no layer view")?,
            depth: dsv.ok_or("no depth view")?,
        });
        crate::info!("world UI layer {}x{}", size.0, size.1);
        Ok(())
    }

    unsafe fn accumulate_blend(&mut self, game: &ID3D11BlendState) -> Result<ID3D11BlendState, String> {
        let key = game.as_raw() as usize;
        if let Some((_, derived)) = self.blend.get(&key) {
            return derived.clone();
        }
        let mut desc = D3D11_BLEND_DESC::default();
        unsafe { game.GetDesc(&mut desc) };
        let derived = accumulate_blend_desc(desc.RenderTarget[0]).and_then(|target| {
            desc.RenderTarget[0] = target;
            let mut state = None;
            unsafe { self.device.CreateBlendState(&desc, Some(&mut state)) }.map_err(|e| format!("blend state: {e}"))?;
            state.ok_or_else(|| "no blend state".to_string())
        });
        if self.blend.len() >= MAX_CACHED {
            self.blend.clear();
        }
        self.blend.insert(key, (game.clone(), derived.clone()));
        derived
    }

    unsafe fn depth_source(&mut self, depth_view: usize) -> Result<ID3D11ShaderResourceView, String> {
        let pointer = depth_view as *mut c_void;
        let view = unsafe { ID3D11DepthStencilView::from_raw_borrowed(&pointer) }.ok_or("no depth view")?;
        let resource = unsafe { view.GetResource() }.map_err(|e| e.to_string())?;
        let key = resource.as_raw() as usize;
        if let Some(index) = self.depth_sources.iter().position(|(cached, _, _)| *cached == key) {
            let entry = self.depth_sources.remove(index);
            let srv = entry.2.clone();
            self.depth_sources.insert(0, entry);
            return srv;
        }
        let mut desc = D3D11_DEPTH_STENCIL_VIEW_DESC::default();
        unsafe { view.GetDesc(&mut desc) };
        let srv = unsafe { self.create_depth_srv(&resource, &desc) };
        self.depth_sources.truncate(DEPTH_SOURCES - 1);
        self.depth_sources.insert(0, (key, resource, srv.clone()));
        srv
    }

    unsafe fn create_depth_srv(&self, resource: &ID3D11Resource, desc: &D3D11_DEPTH_STENCIL_VIEW_DESC) -> Result<ID3D11ShaderResourceView, String> {
        if desc.ViewDimension != D3D11_DSV_DIMENSION_TEXTURE2D {
            return Err(format!("depth SRV: view dimension {}", desc.ViewDimension.0));
        }
        let format = depth_srv_format(desc.Format).ok_or_else(|| format!("depth SRV: fmt{}", desc.Format.0))?;
        let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: unsafe { desc.Anonymous.Texture2D.MipSlice }, MipLevels: 1 },
            },
        };
        let mut srv = None;
        unsafe { self.device.CreateShaderResourceView(resource, Some(&srv_desc), Some(&mut srv)) }.map_err(|e| format!("depth SRV {e}"))?;
        srv.ok_or_else(|| "depth SRV: none".to_string())
    }

    /// Point-samples the game's depth into the display-size depth, inside our own context state.
    unsafe fn upsample_depth(&mut self, context: &ID3D11DeviceContext, plan: Plan) -> Result<(), String> {
        let source = unsafe { self.depth_source(plan.depth_view) }?;
        let Upscale { render, display, .. } = plan.upscale;
        let layer = self.layer.as_ref().ok_or("no layer")?;
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&self.params, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).map_err(|e| format!("params: {e}"))?;
            let values = [render.0 as f32 / display.0 as f32, render.1 as f32 / display.1 as f32, plan.jitter[0], plan.jitter[1]];
            std::ptr::copy_nonoverlapping(values.as_ptr(), mapped.pData as *mut f32, values.len());
            context.Unmap(&self.params, 0);

            let _swap = StateSwap::begin(context, &self.own_state).ok_or("ID3D11DeviceContext1")?;
            context.OMSetRenderTargets(None, &layer.depth);
            context.OMSetDepthStencilState(&self.depth_write, 0);
            context.OMSetBlendState(None, None, u32::MAX);
            self.draw_fullscreen(context, layer.size, &self.depth_pixel, source);
            context.OMSetRenderTargets(None, None);
        }
        Ok(())
    }

    unsafe fn composite(&self, context: &ID3D11DeviceContext, view: usize) -> Result<(u32, u32), String> {
        let layer = self.layer.as_ref().ok_or("no layer")?;
        let pointer = view as *mut c_void;
        let target = unsafe { describe::view_resource(pointer) }.ok_or("no output")?;
        let info = unsafe { describe::texture_info(&target) }.ok_or("output is not a 2D texture")?;
        if (info.width, info.height) != layer.size {
            return Err(format!("output {}x{} is not the layer's {}x{}", info.width, info.height, layer.size.0, layer.size.1));
        }
        let rtv = unsafe { ID3D11RenderTargetView::from_raw_borrowed(&pointer) }.cloned();
        unsafe {
            let _swap = StateSwap::begin(context, &self.own_state).ok_or("ID3D11DeviceContext1")?;
            context.OMSetRenderTargets(Some(&[rtv]), None);
            context.OMSetDepthStencilState(None, 0);
            context.OMSetBlendState(&self.composite_blend, None, u32::MAX);
            self.draw_fullscreen(context, layer.size, &self.composite_pixel, layer.srv.clone());
            context.OMSetRenderTargets(None, None);
        }
        Ok(layer.size)
    }

    /// Leaves t0 unbound so our state never holds a view the game later writes.
    unsafe fn draw_fullscreen(&self, context: &ID3D11DeviceContext, size: (u32, u32), pixel: &ID3D11PixelShader, source: ID3D11ShaderResourceView) {
        let viewport = D3D11_VIEWPORT { Width: size.0 as f32, Height: size.1 as f32, MaxDepth: 1.0, ..Default::default() };
        unsafe {
            context.RSSetState(&self.raster);
            context.RSSetViewports(Some(&[viewport]));
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(pixel, None);
            context.PSSetShaderResources(0, Some(&[Some(source)]));
            context.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            context.Draw(3, 0);
            context.PSSetShaderResources(0, Some(&[None]));
        }
    }
}

fn default_depth_desc() -> D3D11_DEPTH_STENCIL_DESC {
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

fn is_srgb(format: DXGI_FORMAT) -> bool {
    matches!(format, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8X8_UNORM_SRGB)
}

fn scale_viewport(viewport: D3D11_VIEWPORT, scale: [f32; 2]) -> D3D11_VIEWPORT {
    D3D11_VIEWPORT {
        TopLeftX: viewport.TopLeftX * scale[0],
        TopLeftY: viewport.TopLeftY * scale[1],
        Width: viewport.Width * scale[0],
        Height: viewport.Height * scale[1],
        ..viewport
    }
}

/// Grows outward so a scaled clip never eats an edge pixel the viewport kept.
fn scale_rect(rect: RECT, scale: [f32; 2]) -> RECT {
    RECT {
        left: (rect.left as f32 * scale[0]).floor() as i32,
        top: (rect.top as f32 * scale[1]).floor() as i32,
        right: (rect.right as f32 * scale[0]).ceil() as i32,
        bottom: (rect.bottom as f32 * scale[1]).ceil() as i32,
    }
}

/// Colour blends as the game's onto a cleared layer; alpha tracks how much backdrop survives.
fn accumulate_blend_desc(mut target: D3D11_RENDER_TARGET_BLEND_DESC) -> Result<D3D11_RENDER_TARGET_BLEND_DESC, String> {
    let unsupported = || format!("unsupported blend {}/{}/{}", target.SrcBlend.0, target.DestBlend.0, target.BlendOp.0);
    // Off would need the layer's alpha forced to 1, which no blend factor can express.
    if !target.BlendEnable.as_bool() || target.BlendOp != D3D11_BLEND_OP_ADD {
        return Err(unsupported());
    }
    let reads_destination = matches!(
        target.SrcBlend,
        D3D11_BLEND_DEST_ALPHA | D3D11_BLEND_INV_DEST_ALPHA | D3D11_BLEND_DEST_COLOR | D3D11_BLEND_INV_DEST_COLOR | D3D11_BLEND_SRC_ALPHA_SAT
    );
    let (source, destination) = match target.DestBlend {
        D3D11_BLEND_INV_SRC_ALPHA => (D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA),
        D3D11_BLEND_ONE => (D3D11_BLEND_ZERO, D3D11_BLEND_ONE),
        _ => return Err(unsupported()),
    };
    let colour = (D3D11_COLOR_WRITE_ENABLE_RED.0 | D3D11_COLOR_WRITE_ENABLE_GREEN.0 | D3D11_COLOR_WRITE_ENABLE_BLUE.0) as u8;
    if reads_destination || target.RenderTargetWriteMask & colour != colour {
        return Err(unsupported());
    }
    target.SrcBlendAlpha = source;
    target.DestBlendAlpha = destination;
    target.BlendOpAlpha = D3D11_BLEND_OP_ADD;
    target.RenderTargetWriteMask |= D3D11_COLOR_WRITE_ENABLE_ALPHA.0 as u8;
    Ok(target)
}

fn halton(mut index: u32, base: u32) -> f32 {
    let (mut fraction, mut result) = (1.0, 0.0);
    while index > 0 {
        fraction /= base as f32;
        result += fraction * (index % base) as f32;
        index /= base;
    }
    result
}

fn jitter_matches(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
}

/// FSR 2's jitter walks Halton(2,3) at indices 1..=phases, uncentred, in render px.
fn next_jitter(current: [f32; 2], phases: u32) -> Option<[f32; 2]> {
    if !(1..=1024).contains(&phases) {
        return None;
    }
    let at = |index: u32| [halton(index, 2), halton(index, 3)];
    let index = (1..=phases).find(|&index| jitter_matches(at(index), current))?;
    Some(at(index % phases + 1))
}

fn depth_srv_format(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    match format {
        DXGI_FORMAT_D32_FLOAT_S8X24_UINT => Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS),
        DXGI_FORMAT_D32_FLOAT => Some(DXGI_FORMAT_R32_FLOAT),
        DXGI_FORMAT_D24_UNORM_S8_UINT => Some(DXGI_FORMAT_R24_UNORM_X8_TYPELESS),
        DXGI_FORMAT_D16_UNORM => Some(DXGI_FORMAT_R16_UNORM),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blend(source: D3D11_BLEND, destination: D3D11_BLEND, op: D3D11_BLEND_OP, mask: u8) -> D3D11_RENDER_TARGET_BLEND_DESC {
        D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: BOOL(1),
            SrcBlend: source,
            DestBlend: destination,
            BlendOp: op,
            SrcBlendAlpha: D3D11_BLEND_SRC_ALPHA,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: mask,
        }
    }

    #[test]
    fn viewport_scales_offset_and_size_but_not_depth_range() {
        let viewport = D3D11_VIEWPORT { TopLeftX: 1024.0, TopLeftY: 0.0, Width: 1024.0, Height: 1152.0, MinDepth: 0.25, MaxDepth: 1.0 };
        let scaled = scale_viewport(viewport, [1.25, 1.25]);
        assert_eq!((scaled.TopLeftX, scaled.TopLeftY, scaled.Width, scaled.Height), (1280.0, 0.0, 1280.0, 1440.0));
        assert_eq!((scaled.MinDepth, scaled.MaxDepth), (0.25, 1.0));
        let rect = scale_rect(RECT { left: 1, top: 1, right: 3, bottom: 3 }, [1.5, 1.5]);
        assert_eq!((rect.left, rect.top, rect.right, rect.bottom), (1, 1, 5, 5));
    }

    #[test]
    fn blend_maps_over_and_additive_and_rejects_the_rest() {
        let over = accumulate_blend_desc(blend(D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_OP_ADD, 0x7)).unwrap();
        assert_eq!((over.SrcBlend, over.DestBlend), (D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA));
        assert_eq!((over.SrcBlendAlpha, over.DestBlendAlpha), (D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA));
        assert_eq!(over.RenderTargetWriteMask, 0xf);
        let premultiplied = accumulate_blend_desc(blend(D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_OP_ADD, 0xf)).unwrap();
        assert_eq!(premultiplied.SrcBlend, D3D11_BLEND_ONE);
        let additive = accumulate_blend_desc(blend(D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, 0xf)).unwrap();
        assert_eq!((additive.SrcBlendAlpha, additive.DestBlendAlpha), (D3D11_BLEND_ZERO, D3D11_BLEND_ONE));

        let mut off = blend(D3D11_BLEND_ONE, D3D11_BLEND_ZERO, D3D11_BLEND_OP_ADD, 0xf);
        off.BlendEnable = BOOL(0);
        assert!(accumulate_blend_desc(off).is_err());
        assert!(accumulate_blend_desc(blend(D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_OP_SUBTRACT, 0xf)).is_err());
        assert!(accumulate_blend_desc(blend(D3D11_BLEND_DEST_COLOR, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, 0xf)).is_err());
        assert!(accumulate_blend_desc(blend(D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_SRC_COLOR, D3D11_BLEND_OP_ADD, 0xf)).is_err());
        assert!(accumulate_blend_desc(blend(D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_OP_ADD, 0x8)).is_err());
        let reason = accumulate_blend_desc(blend(D3D11_BLEND_ONE, D3D11_BLEND_ZERO, D3D11_BLEND_OP_ADD, 0xf)).unwrap_err();
        assert_eq!(reason, "unsupported blend 2/1/1");
    }

    #[test]
    fn stencil_that_only_passes_is_accepted() {
        let unity = D3D11_DEPTH_STENCIL_DESC { StencilEnable: BOOL(1), ..default_depth_desc() };
        assert!(stencil_is_noop(&unity));
        let mut tested = unity;
        tested.FrontFace.StencilFunc = D3D11_COMPARISON_EQUAL;
        assert!(!stencil_is_noop(&tested));
        let mut writes = unity;
        writes.BackFace.StencilPassOp = D3D11_STENCIL_OP_REPLACE;
        assert!(!stencil_is_noop(&writes));
        writes.StencilWriteMask = 0;
        assert!(stencil_is_noop(&writes));
    }

    #[test]
    fn jitter_prediction_follows_halton_and_wraps() {
        // Trace-2 measured index 1 as (0.5, 0.333) px.
        assert_eq!(next_jitter([0.5, 1.0 / 3.0], 8), Some([0.25, 2.0 / 3.0]));
        assert_eq!(next_jitter([halton(8, 2), halton(8, 3)], 8), Some([0.5, 1.0 / 3.0]));
        assert_eq!(next_jitter([0.1, 0.1], 8), None);
        assert_eq!(next_jitter([0.5, 1.0 / 3.0], 0), None);
    }

    #[test]
    fn depth_views_map_to_readable_formats() {
        assert_eq!(depth_srv_format(DXGI_FORMAT_D32_FLOAT_S8X24_UINT), Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS));
        assert_eq!(depth_srv_format(DXGI_FORMAT_D32_FLOAT), Some(DXGI_FORMAT_R32_FLOAT));
        assert_eq!(depth_srv_format(DXGI_FORMAT_D24_UNORM_S8_UINT), Some(DXGI_FORMAT_R24_UNORM_X8_TYPELESS));
        assert_eq!(depth_srv_format(DXGI_FORMAT_R8G8B8A8_UNORM), None);
    }
}
