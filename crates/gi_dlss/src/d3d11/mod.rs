pub mod describe;
pub mod dxbc;
pub mod state;
pub mod trace;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HRESULT, Interface, w};

use crate::hooks::{Original, install};
use crate::passes::ShaderRole;
use state::{OwnWork, RTV_SLOTS, ShaderInfo, ShaderKind};

type Ptr = *mut c_void;

static CREATE_VS: Original = Original::new();
static CREATE_PS: Original = Original::new();
static CREATE_CS: Original = Original::new();
static VS_SET_SHADER: Original = Original::new();
static PS_SET_SHADER: Original = Original::new();
static CS_SET_SHADER: Original = Original::new();
static VS_SET_CB: Original = Original::new();
static PS_SET_CB: Original = Original::new();
static CS_SET_CB: Original = Original::new();
static PS_SET_SRV: Original = Original::new();
static CS_SET_SRV: Original = Original::new();
static CS_SET_UAV: Original = Original::new();
static OM_SET_RT: Original = Original::new();
static OM_SET_RT_UAV: Original = Original::new();
static RS_SET_VIEWPORTS: Original = Original::new();
static DRAW: Original = Original::new();
static DRAW_INDEXED: Original = Original::new();
static DRAW_INSTANCED: Original = Original::new();
static DRAW_INDEXED_INSTANCED: Original = Original::new();
static DISPATCH: Original = Original::new();
static MAP: Original = Original::new();
static UNMAP: Original = Original::new();
static UPDATE_SUBRESOURCE: Original = Original::new();
static COPY_RESOURCE: Original = Original::new();
static COPY_SUBRESOURCE_REGION: Original = Original::new();
static CLEAR_RTV: Original = Original::new();
static PRESENT: Original = Original::new();
static RESIZE_BUFFERS: Original = Original::new();
static CREATE_SWAP_CHAIN: Original = Original::new();
static CREATE_SWAP_CHAIN_FOR_HWND: Original = Original::new();
static SET_FULLSCREEN_STATE: Original = Original::new();
static GET_FULLSCREEN_STATE: Original = Original::new();
static GET_DESC: Original = Original::new();
static GET_HWND: Original = Original::new();

pub static GAME_DEVICE: AtomicUsize = AtomicUsize::new(0);
static SWAP_CHAIN_SEEN: AtomicBool = AtomicBool::new(false);

pub fn install_hooks() -> Result<(), String> {
    unsafe {
        let window = create_dummy_window()?;
        let desc = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC { Width: 64, Height: 64, Format: DXGI_FORMAT_R8G8B8A8_UNORM, ..Default::default() },
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 1,
            OutputWindow: window,
            Windowed: true.into(),
            ..Default::default()
        };
        let mut swap_chain = None;
        let mut device = None;
        let mut context = None;
        D3D11CreateDeviceAndSwapChain(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&desc),
            Some(&mut swap_chain),
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .map_err(|e| format!("dummy device: {e}"))?;
        let (Some(swap_chain), Some(device), Some(context)) = (swap_chain, device, context) else {
            return Err("dummy device: missing interfaces".into());
        };
        // Not CreateDXGIFactory1: MFG Unlocker may rewrite our import to return its own wrapper.
        let factory: IDXGIFactory2 = swap_chain.GetParent().map_err(|e| format!("factory: {e}"))?;

        let dv = device.vtable();
        hook(&CREATE_VS, "CreateVertexShader", dv.CreateVertexShader as _, create_vertex_shader as _);
        hook(&CREATE_PS, "CreatePixelShader", dv.CreatePixelShader as _, create_pixel_shader as _);
        hook(&CREATE_CS, "CreateComputeShader", dv.CreateComputeShader as _, create_compute_shader as _);

        let cv = context.vtable();
        hook(&VS_SET_SHADER, "VSSetShader", cv.VSSetShader as _, vs_set_shader as _);
        hook(&PS_SET_SHADER, "PSSetShader", cv.PSSetShader as _, ps_set_shader as _);
        hook(&CS_SET_SHADER, "CSSetShader", cv.CSSetShader as _, cs_set_shader as _);
        hook(&VS_SET_CB, "VSSetConstantBuffers", cv.VSSetConstantBuffers as _, vs_set_cb as _);
        hook(&PS_SET_CB, "PSSetConstantBuffers", cv.PSSetConstantBuffers as _, ps_set_cb as _);
        hook(&CS_SET_CB, "CSSetConstantBuffers", cv.CSSetConstantBuffers as _, cs_set_cb as _);
        hook(&PS_SET_SRV, "PSSetShaderResources", cv.PSSetShaderResources as _, ps_set_srv as _);
        hook(&CS_SET_SRV, "CSSetShaderResources", cv.CSSetShaderResources as _, cs_set_srv as _);
        hook(&CS_SET_UAV, "CSSetUnorderedAccessViews", cv.CSSetUnorderedAccessViews as _, cs_set_uav as _);
        hook(&OM_SET_RT, "OMSetRenderTargets", cv.OMSetRenderTargets as _, om_set_rt as _);
        hook(
            &OM_SET_RT_UAV,
            "OMSetRenderTargetsAndUnorderedAccessViews",
            cv.OMSetRenderTargetsAndUnorderedAccessViews as _,
            om_set_rt_uav as _,
        );
        hook(&RS_SET_VIEWPORTS, "RSSetViewports", cv.RSSetViewports as _, rs_set_viewports as _);
        hook(&DRAW, "Draw", cv.Draw as _, draw as _);
        hook(&DRAW_INDEXED, "DrawIndexed", cv.DrawIndexed as _, draw_indexed as _);
        hook(&DRAW_INSTANCED, "DrawInstanced", cv.DrawInstanced as _, draw_instanced as _);
        hook(&DRAW_INDEXED_INSTANCED, "DrawIndexedInstanced", cv.DrawIndexedInstanced as _, draw_indexed_instanced as _);
        hook(&DISPATCH, "Dispatch", cv.Dispatch as _, dispatch as _);
        hook(&MAP, "Map", cv.Map as _, map as _);
        hook(&UNMAP, "Unmap", cv.Unmap as _, unmap as _);
        hook(&UPDATE_SUBRESOURCE, "UpdateSubresource", cv.UpdateSubresource as _, update_subresource as _);
        hook(&COPY_RESOURCE, "CopyResource", cv.CopyResource as _, copy_resource as _);
        hook(
            &COPY_SUBRESOURCE_REGION,
            "CopySubresourceRegion",
            cv.CopySubresourceRegion as _,
            copy_subresource_region as _,
        );
        hook(&CLEAR_RTV, "ClearRenderTargetView", cv.ClearRenderTargetView as _, clear_rtv as _);

        let sv = swap_chain.vtable();
        hook(&PRESENT, "IDXGISwapChain::Present", sv.Present as _, present as _);
        hook(&RESIZE_BUFFERS, "IDXGISwapChain::ResizeBuffers", sv.ResizeBuffers as _, resize_buffers as _);
        hook(
            &SET_FULLSCREEN_STATE,
            "IDXGISwapChain::SetFullscreenState",
            sv.SetFullscreenState as _,
            set_fullscreen_state as _,
        );
        hook(
            &GET_FULLSCREEN_STATE,
            "IDXGISwapChain::GetFullscreenState",
            sv.GetFullscreenState as _,
            get_fullscreen_state as _,
        );

        hook(&GET_DESC, "IDXGISwapChain::GetDesc", sv.GetDesc as _, get_desc as _);
        if let Ok(swap_chain1) = swap_chain.cast::<IDXGISwapChain1>() {
            hook(&GET_HWND, "IDXGISwapChain1::GetHwnd", swap_chain1.vtable().GetHwnd as _, get_hwnd as _);
        }

        let fv = factory.vtable();
        hook(&CREATE_SWAP_CHAIN, "IDXGIFactory::CreateSwapChain", fv.base__.base__.CreateSwapChain as _, create_swap_chain as _);
        hook(
            &CREATE_SWAP_CHAIN_FOR_HWND,
            "IDXGIFactory2::CreateSwapChainForHwnd",
            fv.CreateSwapChainForHwnd as _,
            create_swap_chain_for_hwnd as _,
        );

        drop(swap_chain);
        drop(context);
        drop(device);
        let _ = DestroyWindow(window);
        Ok(())
    }
}

unsafe fn hook(original: &Original, name: &str, target: *const (), detour: *const ()) {
    unsafe { install(original, name, target, detour) };
}

/// Mirrors the game device's immediate context: first pixel-shader creator, or whoever creates the FSR 2 pass.
fn remember_game_context(device: Ptr) {
    let Some(device) = (unsafe { ID3D11Device::from_raw_borrowed(&device) }) else { return };
    if let Ok(context) = unsafe { device.GetImmediateContext() } {
        crate::info!("game device {:p}, immediate context {:p}", device.as_raw(), context.as_raw());
        state::set_game_context(context.as_raw() as usize);
    }
}

unsafe fn create_dummy_window() -> Result<HWND, String> {
    unsafe {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(dummy_window_procedure),
            lpszClassName: w!("GiDlssDummy"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("GiDlssDummy"),
            w!("gi-dlss"),
            WS_OVERLAPPED,
            0,
            0,
            64,
            64,
            None,
            None,
            None,
            None,
        )
        .map_err(|e| format!("dummy window: {e}"))
    }
}

fn guard<T>(fallback: T, body: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)).unwrap_or_else(|_| {
        crate::error!("panic inside a D3D11 hook");
        fallback
    })
}

unsafe fn slice<'a, T>(pointer: *const T, count: u32) -> &'a [T] {
    if pointer.is_null() || count == 0 { &[] } else { unsafe { std::slice::from_raw_parts(pointer, count as usize) } }
}

fn register(kind: ShaderKind, bytecode: *const c_void, length: usize, shader: Ptr) -> ShaderRole {
    if bytecode.is_null() || shader.is_null() {
        return ShaderRole::None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(bytecode as *const u8, length) };
    let Some(reflection) = dxbc::parse(bytes) else { return ShaderRole::None };
    let role = crate::passes::classify(kind, &reflection);
    trace::on_shader_created(kind, &reflection, role, bytes);
    state::register_shader(shader as usize, ShaderInfo { kind, reflection, role });
    role
}

type CreateShaderFn = unsafe extern "system" fn(Ptr, *const c_void, usize, Ptr, *mut Ptr) -> HRESULT;

unsafe extern "system" fn create_vertex_shader(d: Ptr, code: *const c_void, len: usize, link: Ptr, out: *mut Ptr) -> HRESULT {
    let result = unsafe { CREATE_VS.get::<CreateShaderFn>()(d, code, len, link, out) };
    if result.is_ok() && !out.is_null() {
        guard(ShaderRole::None, || register(ShaderKind::Vertex, code, len, unsafe { *out }));
    }
    result
}

unsafe extern "system" fn create_pixel_shader(d: Ptr, code: *const c_void, len: usize, link: Ptr, out: *mut Ptr) -> HRESULT {
    let result = unsafe { CREATE_PS.get::<CreateShaderFn>()(d, code, len, link, out) };
    if result.is_ok() && !out.is_null() {
        let first = GAME_DEVICE.compare_exchange(0, d as usize, Ordering::AcqRel, Ordering::Relaxed).is_ok();
        let role = guard(ShaderRole::None, || register(ShaderKind::Pixel, code, len, unsafe { *out }));
        // Only Unity creates the FSR 2 pass, so it overrides a guess from another mod's device.
        let repoint = role == ShaderRole::Fsr2 && GAME_DEVICE.swap(d as usize, Ordering::AcqRel) != d as usize;
        if first || repoint {
            guard((), || remember_game_context(d));
        }
    }
    result
}

unsafe extern "system" fn create_compute_shader(d: Ptr, code: *const c_void, len: usize, link: Ptr, out: *mut Ptr) -> HRESULT {
    let result = unsafe { CREATE_CS.get::<CreateShaderFn>()(d, code, len, link, out) };
    if result.is_ok() && !out.is_null() {
        guard(ShaderRole::None, || register(ShaderKind::Compute, code, len, unsafe { *out }));
    }
    result
}

type SetShaderFn = unsafe extern "system" fn(Ptr, Ptr, *const Ptr, u32);

unsafe extern "system" fn vs_set_shader(c: Ptr, shader: Ptr, classes: *const Ptr, n: u32) {
    if let Some(mut s) = state::game_context(c) {
        s.vs = state::lookup_shader(shader as usize);
    }
    unsafe { VS_SET_SHADER.get::<SetShaderFn>()(c, shader, classes, n) }
}

unsafe extern "system" fn ps_set_shader(c: Ptr, shader: Ptr, classes: *const Ptr, n: u32) {
    if let Some(mut s) = state::game_context(c) {
        s.ps = state::lookup_shader(shader as usize);
    }
    unsafe { PS_SET_SHADER.get::<SetShaderFn>()(c, shader, classes, n) }
}

unsafe extern "system" fn cs_set_shader(c: Ptr, shader: Ptr, classes: *const Ptr, n: u32) {
    if let Some(mut s) = state::game_context(c) {
        s.cs = state::lookup_shader(shader as usize);
    }
    unsafe { CS_SET_SHADER.get::<SetShaderFn>()(c, shader, classes, n) }
}

type SetSlotsFn = unsafe extern "system" fn(Ptr, u32, u32, *const Ptr);

fn store_slots(target: &mut [usize], start: u32, items: &[Ptr], count: u32) {
    for index in 0..count as usize {
        let slot = start as usize + index;
        if slot < target.len() {
            target[slot] = items.get(index).map_or(0, |p| *p as usize);
        }
    }
}

unsafe extern "system" fn vs_set_cb(c: Ptr, start: u32, n: u32, items: *const Ptr) {
    if let Some(mut s) = state::game_context(c) {
        store_slots(&mut s.vs_cb, start, unsafe { slice(items, n) }, n);
    }
    unsafe { VS_SET_CB.get::<SetSlotsFn>()(c, start, n, items) }
}

unsafe extern "system" fn ps_set_cb(c: Ptr, start: u32, n: u32, items: *const Ptr) {
    if let Some(mut s) = state::game_context(c) {
        store_slots(&mut s.ps_cb, start, unsafe { slice(items, n) }, n);
    }
    unsafe { PS_SET_CB.get::<SetSlotsFn>()(c, start, n, items) }
}

unsafe extern "system" fn cs_set_cb(c: Ptr, start: u32, n: u32, items: *const Ptr) {
    if let Some(mut s) = state::game_context(c) {
        store_slots(&mut s.cs_cb, start, unsafe { slice(items, n) }, n);
    }
    unsafe { CS_SET_CB.get::<SetSlotsFn>()(c, start, n, items) }
}

unsafe extern "system" fn ps_set_srv(c: Ptr, start: u32, n: u32, items: *const Ptr) {
    if let Some(mut s) = state::game_context(c) {
        store_slots(&mut s.ps_srv, start, unsafe { slice(items, n) }, n);
    }
    unsafe { PS_SET_SRV.get::<SetSlotsFn>()(c, start, n, items) }
}

unsafe extern "system" fn cs_set_srv(c: Ptr, start: u32, n: u32, items: *const Ptr) {
    if let Some(mut s) = state::game_context(c) {
        store_slots(&mut s.cs_srv, start, unsafe { slice(items, n) }, n);
    }
    unsafe { CS_SET_SRV.get::<SetSlotsFn>()(c, start, n, items) }
}

type SetUavFn = unsafe extern "system" fn(Ptr, u32, u32, *const Ptr, *const u32);

unsafe extern "system" fn cs_set_uav(c: Ptr, start: u32, n: u32, items: *const Ptr, counts: *const u32) {
    if let Some(mut s) = state::game_context(c) {
        store_slots(&mut s.cs_uav, start, unsafe { slice(items, n) }, n);
    }
    unsafe { CS_SET_UAV.get::<SetUavFn>()(c, start, n, items, counts) }
}

type SetRtFn = unsafe extern "system" fn(Ptr, u32, *const Ptr, Ptr);

fn store_render_targets(s: &mut state::ContextState, count: u32, views: *const Ptr, depth: Ptr) {
    let views = unsafe { slice(views, count) };
    for slot in 0..RTV_SLOTS {
        s.rtv[slot] = views.get(slot).map_or(0, |p| *p as usize);
    }
    s.dsv = depth as usize;
}

unsafe extern "system" fn om_set_rt(c: Ptr, n: u32, views: *const Ptr, depth: Ptr) {
    if let Some(mut s) = state::game_context(c) {
        store_render_targets(&mut s, n, views, depth);
    }
    unsafe { OM_SET_RT.get::<SetRtFn>()(c, n, views, depth) }
}

type SetRtUavFn = unsafe extern "system" fn(Ptr, u32, *const Ptr, Ptr, u32, u32, *const Ptr, *const u32);

unsafe extern "system" fn om_set_rt_uav(
    c: Ptr,
    n: u32,
    views: *const Ptr,
    depth: Ptr,
    uav_start: u32,
    uav_count: u32,
    uavs: *const Ptr,
    counts: *const u32,
) {
    if n != D3D11_KEEP_RENDER_TARGETS_AND_DEPTH_STENCIL {
        if let Some(mut s) = state::game_context(c) {
            store_render_targets(&mut s, n, views, depth);
        }
    }
    unsafe { OM_SET_RT_UAV.get::<SetRtUavFn>()(c, n, views, depth, uav_start, uav_count, uavs, counts) }
}

type SetViewportsFn = unsafe extern "system" fn(Ptr, u32, *const D3D11_VIEWPORT);

unsafe extern "system" fn rs_set_viewports(c: Ptr, n: u32, viewports: *const D3D11_VIEWPORT) {
    if let Some(mut s) = state::game_context(c) {
        if let Some(v) = unsafe { slice(viewports, n) }.first() {
            s.viewport = [v.TopLeftX, v.TopLeftY, v.Width, v.Height];
        }
    }
    unsafe { RS_SET_VIEWPORTS.get::<SetViewportsFn>()(c, n, viewports) }
}

/// Runs before every draw: what to do with it, plus the depth view to replay a HUD draw with.
fn before_draw(context: Ptr, call: &str) -> (crate::sr::DrawAction, Option<usize>) {
    let Some(mut s) = state::game_context(context) else { return (crate::sr::DrawAction::Run, None) };
    guard((crate::sr::DrawAction::Run, None), || {
        trace::on_draw(&s, call);
        let action = crate::sr::on_draw(context, &mut s);
        let ui = (matches!(action, crate::sr::DrawAction::Run) && crate::fg::mirrors_ui(&s.rtv)).then_some(s.dsv);
        (action, ui)
    })
}

fn after_draw(context: Ptr) {
    if let Some(s) = state::game_context(context) {
        guard((), || crate::sr::after_draw(context, &s));
    }
}

macro_rules! issue_draw {
    ($context:expr, $call:expr, $issue:expr) => {{
        let (action, ui_depth) = before_draw($context, $call);
        // Replayed first, so it sees the depth and stencil the game's own draw will.
        if let Some(depth) = ui_depth
            && let Some(_redirect) = crate::fg::redirect_ui($context, depth)
        {
            $issue;
        }
        match action {
            crate::sr::DrawAction::Skip => {}
            crate::sr::DrawAction::Run => $issue,
            crate::sr::DrawAction::RunThenNotify => {
                $issue;
                after_draw($context);
            }
            crate::sr::DrawAction::WorldUi => {
                let _redirect = guard(None, || crate::sr::world_ui::redirect($context));
                $issue;
            }
        }
    }};
}

unsafe extern "system" fn draw(c: Ptr, vertices: u32, start: u32) {
    issue_draw!(c, "Draw", unsafe { DRAW.get::<unsafe extern "system" fn(Ptr, u32, u32)>()(c, vertices, start) })
}

unsafe extern "system" fn draw_indexed(c: Ptr, indices: u32, start: u32, base: i32) {
    issue_draw!(c, "DrawIndexed", unsafe { DRAW_INDEXED.get::<unsafe extern "system" fn(Ptr, u32, u32, i32)>()(c, indices, start, base) })
}

unsafe extern "system" fn draw_instanced(c: Ptr, vertices: u32, instances: u32, start: u32, start_instance: u32) {
    issue_draw!(c, "DrawInstanced", unsafe {
        DRAW_INSTANCED.get::<unsafe extern "system" fn(Ptr, u32, u32, u32, u32)>()(c, vertices, instances, start, start_instance)
    })
}

unsafe extern "system" fn draw_indexed_instanced(c: Ptr, indices: u32, instances: u32, start: u32, base: i32, start_instance: u32) {
    issue_draw!(c, "DrawIndexedInstanced", unsafe {
        DRAW_INDEXED_INSTANCED.get::<unsafe extern "system" fn(Ptr, u32, u32, u32, i32, u32)>()(c, indices, instances, start, base, start_instance)
    })
}

unsafe extern "system" fn dispatch(c: Ptr, x: u32, y: u32, z: u32) {
    if let Some(s) = state::game_context(c) {
        guard((), || trace::on_dispatch(&s, x, y, z));
    }
    unsafe { DISPATCH.get::<unsafe extern "system" fn(Ptr, u32, u32, u32)>()(c, x, y, z) }
}

type MapFn = unsafe extern "system" fn(Ptr, Ptr, u32, i32, u32, *mut D3D11_MAPPED_SUBRESOURCE) -> HRESULT;

unsafe extern "system" fn map(c: Ptr, resource: Ptr, sub: u32, kind: i32, flags: u32, out: *mut D3D11_MAPPED_SUBRESOURCE) -> HRESULT {
    let result = unsafe { MAP.get::<MapFn>()(c, resource, sub, kind, flags, out) };
    if result.is_ok() && !out.is_null() {
        let writes = kind == D3D11_MAP_WRITE_DISCARD.0 || kind == D3D11_MAP_WRITE.0;
        if writes {
            if let Some(mut s) = state::game_context(c) {
                if let Some((true, width)) = unsafe { describe::buffer_info(resource) } {
                    if crate::sr::wants_shadow(width) {
                        let data = unsafe { (*out).pData } as usize;
                        s.pending_maps.insert(resource as usize, (data, width));
                    }
                }
            }
        }
    }
    result
}

unsafe extern "system" fn unmap(c: Ptr, resource: Ptr, sub: u32) {
    if let Some(mut s) = state::game_context(c) {
        if let Some((data, width)) = s.pending_maps.remove(&(resource as usize)) {
            let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, width as usize) };
            let shadow = s.shadows.entry(resource as usize).or_default();
            shadow.clear();
            shadow.extend_from_slice(bytes);
        }
    }
    unsafe { UNMAP.get::<unsafe extern "system" fn(Ptr, Ptr, u32)>()(c, resource, sub) }
}

type UpdateSubresourceFn = unsafe extern "system" fn(Ptr, Ptr, u32, *const D3D11_BOX, *const c_void, u32, u32);

unsafe extern "system" fn update_subresource(
    c: Ptr,
    resource: Ptr,
    sub: u32,
    region: *const D3D11_BOX,
    data: *const c_void,
    row: u32,
    depth: u32,
) {
    if region.is_null() && !data.is_null() {
        if let Some(mut s) = state::game_context(c) {
            if let Some((true, width)) = unsafe { describe::buffer_info(resource) } {
                if crate::sr::wants_shadow(width) {
                    let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, width as usize) };
                    let shadow = s.shadows.entry(resource as usize).or_default();
                    shadow.clear();
                    shadow.extend_from_slice(bytes);
                }
            }
        }
    }
    unsafe { UPDATE_SUBRESOURCE.get::<UpdateSubresourceFn>()(c, resource, sub, region, data, row, depth) }
}

unsafe extern "system" fn copy_resource(c: Ptr, dst: Ptr, src: Ptr) {
    if let Some(s) = state::game_context(c) {
        guard((), || trace::on_copy(&s, "CopyResource", dst, src));
    }
    unsafe { COPY_RESOURCE.get::<unsafe extern "system" fn(Ptr, Ptr, Ptr)>()(c, dst, src) }
}

type CopyRegionFn = unsafe extern "system" fn(Ptr, Ptr, u32, u32, u32, u32, Ptr, u32, *const D3D11_BOX);

unsafe extern "system" fn copy_subresource_region(
    c: Ptr,
    dst: Ptr,
    dst_sub: u32,
    x: u32,
    y: u32,
    z: u32,
    src: Ptr,
    src_sub: u32,
    region: *const D3D11_BOX,
) {
    if let Some(s) = state::game_context(c) {
        guard((), || trace::on_copy(&s, "CopySubresourceRegion", dst, src));
    }
    unsafe { COPY_SUBRESOURCE_REGION.get::<CopyRegionFn>()(c, dst, dst_sub, x, y, z, src, src_sub, region) }
}

unsafe extern "system" fn clear_rtv(c: Ptr, view: Ptr, color: *const f32) {
    if let Some(s) = state::game_context(c) {
        guard((), || trace::on_clear(&s, view));
    }
    unsafe { CLEAR_RTV.get::<unsafe extern "system" fn(Ptr, Ptr, *const f32)>()(c, view, color) }
}

pub type PresentFn = unsafe extern "system" fn(Ptr, u32, u32) -> HRESULT;

unsafe extern "system" fn present(swap_chain: Ptr, sync: u32, flags: u32) -> HRESULT {
    if guard(false, || crate::fg::is_foreign_swap_chain(swap_chain)) {
        return unsafe { PRESENT.get::<PresentFn>()(swap_chain, sync, flags) };
    }
    if !SWAP_CHAIN_SEEN.swap(true, Ordering::Relaxed) {
        crate::warn!("attached after the game created its swap chain: frame generation unavailable this session");
    }
    if state::context().is_some() {
        guard((), || {
            trace::on_present(swap_chain);
            crate::dev::on_present();
            crate::fps::on_present();
            crate::vsync::on_present();
            crate::sr::on_present(swap_chain);
            crate::gsync::on_present(swap_chain);
        });
    }
    if flags & DXGI_PRESENT_TEST.0 == 0 {
        guard((), || crate::overlay::on_present(swap_chain));
    }
    // The redirected chain must reach fg even under mirror-lock contention, or its frame is lost.
    if let Some(result) = guard(None, || crate::fg::on_present(swap_chain, sync, flags)) {
        return result;
    }
    // Unity's own interval lags until the main thread runs the vSyncCount setter.
    let sync = if state::context().is_some() { guard(sync, || crate::vsync::game_interval(sync)) } else { sync };
    unsafe { PRESENT.get::<PresentFn>()(swap_chain, sync, flags) }
}

pub unsafe fn call_original_present(swap_chain: Ptr, sync: u32, flags: u32) -> HRESULT {
    let _own = OwnWork::begin();
    unsafe { PRESENT.get::<PresentFn>()(swap_chain, sync, flags) }
}

type ResizeBuffersFn = unsafe extern "system" fn(Ptr, u32, u32, u32, DXGI_FORMAT, u32) -> HRESULT;

unsafe extern "system" fn resize_buffers(swap_chain: Ptr, count: u32, width: u32, height: u32, format: DXGI_FORMAT, flags: u32) -> HRESULT {
    crate::info!("ResizeBuffers({count}, {width}x{height}, fmt{}, {flags:#x}) on {swap_chain:p}", format.0);
    let (width, height) = guard((width, height), || crate::fg::before_resize(swap_chain, width, height));
    let result = unsafe { RESIZE_BUFFERS.get::<ResizeBuffersFn>()(swap_chain, count, width, height, format, flags) };
    guard((), || crate::fg::after_resize(swap_chain, result.is_ok()));
    if result.is_ok() {
        state::clear_shadows();
    }
    result
}

type SetFullscreenFn = unsafe extern "system" fn(Ptr, i32, Ptr) -> HRESULT;

unsafe extern "system" fn set_fullscreen_state(swap_chain: Ptr, fullscreen: i32, output: Ptr) -> HRESULT {
    crate::info!("SetFullscreenState({fullscreen}) on {swap_chain:p}");
    if let Some(result) = guard(None, || crate::fg::on_set_fullscreen(swap_chain, fullscreen != 0)) {
        return result;
    }
    unsafe { SET_FULLSCREEN_STATE.get::<SetFullscreenFn>()(swap_chain, fullscreen, output) }
}

type GetFullscreenFn = unsafe extern "system" fn(Ptr, *mut i32, *mut Ptr) -> HRESULT;

unsafe extern "system" fn get_fullscreen_state(swap_chain: Ptr, fullscreen: *mut i32, output: *mut Ptr) -> HRESULT {
    let result = unsafe { GET_FULLSCREEN_STATE.get::<GetFullscreenFn>()(swap_chain, fullscreen, output) };
    if result.is_err() {
        return result;
    }
    let Some((faked, faked_output)) = guard(None, || crate::fg::faked_fullscreen(swap_chain, !output.is_null())) else { return result };
    if !fullscreen.is_null() {
        unsafe { *fullscreen = faked as i32 };
    }
    if faked && !output.is_null() {
        let replacement = faked_output.map_or(std::ptr::null_mut(), |o| o.into_raw());
        let previous = unsafe { std::mem::replace(&mut *output, replacement) };
        if !previous.is_null() {
            drop(unsafe { windows::core::IUnknown::from_raw(previous) });
        }
    }
    result
}

type CreateSwapChainFn = unsafe extern "system" fn(Ptr, Ptr, *mut DXGI_SWAP_CHAIN_DESC, *mut Ptr) -> HRESULT;

unsafe extern "system" fn create_swap_chain(factory: Ptr, device: Ptr, desc: *mut DXGI_SWAP_CHAIN_DESC, out: *mut Ptr) -> HRESULT {
    SWAP_CHAIN_SEEN.store(true, Ordering::Relaxed);
    let original = CREATE_SWAP_CHAIN.get::<CreateSwapChainFn>();
    if desc.is_null() {
        return unsafe { original(factory, device, desc, out) };
    }
    let requested = unsafe { *desc };
    let redirect = guard(None, || unsafe {
        let mode = &requested.BufferDesc;
        crate::fg::redirect_window(device, requested.OutputWindow, mode.Width, mode.Height, mode.Format, requested.SampleDesc.Count)
    });
    let mut redirected = requested;
    if let Some(target) = &redirect {
        redirected.OutputWindow = target.window;
        redirected.BufferDesc.Width = target.width;
        redirected.BufferDesc.Height = target.height;
        redirected.Windowed = true.into();
    }
    let used = if redirect.is_some() { &mut redirected as *mut _ } else { desc };
    let mut result = unsafe { original(factory, device, used, out) };
    crate::info!(
        "CreateSwapChain {:?} {}x{} fmt{} buffers{} effect{} flags{:#x} windowed{} -> {:?}",
        redirected.OutputWindow,
        redirected.BufferDesc.Width,
        redirected.BufferDesc.Height,
        requested.BufferDesc.Format.0,
        requested.BufferCount,
        requested.SwapEffect.0,
        requested.Flags,
        requested.Windowed.as_bool(),
        result
    );
    if let Some(target) = redirect {
        if result.is_ok() && !out.is_null() {
            guard((), || unsafe { crate::fg::adopt_swap_chain(*out, target, !requested.Windowed.as_bool()) });
        } else {
            guard((), || crate::fg::abandon_redirect(target));
            result = unsafe { original(factory, device, desc, out) };
        }
    }
    result
}

type CreateSwapChainForHwndFn =
    unsafe extern "system" fn(Ptr, Ptr, HWND, *const DXGI_SWAP_CHAIN_DESC1, *const DXGI_SWAP_CHAIN_FULLSCREEN_DESC, Ptr, *mut Ptr) -> HRESULT;

unsafe extern "system" fn create_swap_chain_for_hwnd(
    factory: Ptr,
    device: Ptr,
    window: HWND,
    desc: *const DXGI_SWAP_CHAIN_DESC1,
    fullscreen: *const DXGI_SWAP_CHAIN_FULLSCREEN_DESC,
    output: Ptr,
    out: *mut Ptr,
) -> HRESULT {
    SWAP_CHAIN_SEEN.store(true, Ordering::Relaxed);
    let original = CREATE_SWAP_CHAIN_FOR_HWND.get::<CreateSwapChainForHwndFn>();
    if desc.is_null() {
        return unsafe { original(factory, device, window, desc, fullscreen, output, out) };
    }
    let requested = unsafe { *desc };
    let redirect = guard(None, || unsafe {
        crate::fg::redirect_window(device, window, requested.Width, requested.Height, requested.Format, requested.SampleDesc.Count)
    });
    let Some(target) = redirect else {
        let result = unsafe { original(factory, device, window, desc, fullscreen, output, out) };
        if state::context().is_some() {
            crate::info!(
                "CreateSwapChainForHwnd {:?} {}x{} fmt{} buffers{} effect{} flags{:#x} -> {:?}",
                window,
                requested.Width,
                requested.Height,
                requested.Format.0,
                requested.BufferCount,
                requested.SwapEffect.0,
                requested.Flags,
                result
            );
        }
        return result;
    };
    let redirected = DXGI_SWAP_CHAIN_DESC1 { Width: target.width, Height: target.height, ..requested };
    let windowed = DXGI_SWAP_CHAIN_FULLSCREEN_DESC {
        Windowed: true.into(),
        ..if fullscreen.is_null() { Default::default() } else { unsafe { *fullscreen } }
    };
    let result = unsafe { original(factory, device, target.window, &redirected, &windowed, output, out) };
    crate::info!(
        "CreateSwapChainForHwnd {:?} redirected to {:?} {}x{} fmt{} buffers{} effect{} flags{:#x} -> {:?}",
        window,
        target.window,
        target.width,
        target.height,
        requested.Format.0,
        requested.BufferCount,
        requested.SwapEffect.0,
        requested.Flags,
        result
    );
    if result.is_ok() && !out.is_null() {
        let exclusive = !fullscreen.is_null() && unsafe { !(*fullscreen).Windowed.as_bool() };
        guard((), || unsafe { crate::fg::adopt_swap_chain(*out, target, exclusive) });
        return result;
    }
    guard((), || crate::fg::abandon_redirect(target));
    unsafe { original(factory, device, window, desc, fullscreen, output, out) }
}

unsafe extern "system" fn dummy_window_procedure(
    window: HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

unsafe extern "system" fn get_desc(swap_chain: Ptr, desc: *mut DXGI_SWAP_CHAIN_DESC) -> HRESULT {
    let result = unsafe { GET_DESC.get::<unsafe extern "system" fn(Ptr, *mut DXGI_SWAP_CHAIN_DESC) -> HRESULT>()(swap_chain, desc) };
    if result.is_ok() && !desc.is_null() {
        if let Some(window) = crate::fg::real_window_of(swap_chain) {
            unsafe { (*desc).OutputWindow = window };
        }
    }
    result
}

unsafe extern "system" fn get_hwnd(swap_chain: Ptr, window: *mut HWND) -> HRESULT {
    let result = unsafe { GET_HWND.get::<unsafe extern "system" fn(Ptr, *mut HWND) -> HRESULT>()(swap_chain, window) };
    if result.is_ok() && !window.is_null() {
        if let Some(real) = crate::fg::real_window_of(swap_chain) {
            unsafe { *window = real };
        }
    }
    result
}
