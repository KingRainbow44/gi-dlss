//! The overlay's D3D11 pass, run inside its own device context state so no game binding leaks either way.

use windows::Win32::Graphics::Direct3D::{
    D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D11_SRV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{BOOL, Interface, s};

use super::font::{self, GLYPH_COUNT, GLYPH_SIZE};
use super::layout::Vertex;

static VERTEX_SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/overlay_vs.cso"));
static PIXEL_SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/overlay_ps.cso"));
pub const MAX_VERTICES: usize = 6 * 4096;

pub struct Renderer {
    pub device: ID3D11Device,
    own_state: ID3DDeviceContextState,
    vertex_shader: ID3D11VertexShader,
    pixel_shader: ID3D11PixelShader,
    input_layout: ID3D11InputLayout,
    vertices: ID3D11Buffer,
    vertex_count: u32,
    params: ID3D11Buffer,
    font: ID3D11ShaderResourceView,
    blend: ID3D11BlendState,
    ui_blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
}

unsafe impl Send for Renderer {}

/// Swaps our own context state in; dropping it swaps the game's back, panics included.
struct StateSwap {
    context: ID3D11DeviceContext1,
    game: Option<ID3DDeviceContextState>,
}

impl StateSwap {
    unsafe fn begin(context: &ID3D11DeviceContext, own: &ID3DDeviceContextState) -> Option<StateSwap> {
        let context: ID3D11DeviceContext1 = context.cast().ok()?;
        let mut game = None;
        unsafe { context.SwapDeviceContextState(own, Some(&mut game)) };
        Some(StateSwap { context, game })
    }
}

impl Drop for StateSwap {
    fn drop(&mut self) {
        if let Some(game) = self.game.take() {
            unsafe { self.context.SwapDeviceContextState(&game, None) };
        }
    }
}

/// A view format for the backbuffer; typeless ones get their UNORM or FLOAT twin.
pub fn view_format(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    Some(match format {
        DXGI_FORMAT_R8G8B8A8_TYPELESS => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R8G8B8A8_UNORM
        | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
        | DXGI_FORMAT_B8G8R8A8_UNORM
        | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
        | DXGI_FORMAT_R10G10B10A2_UNORM
        | DXGI_FORMAT_R16G16B16A16_FLOAT => format,
        _ => return None,
    })
}

/// Views that encode on write, so the shader must hand them linear values.
pub fn is_linear(view_format: DXGI_FORMAT) -> bool {
    matches!(view_format, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB | DXGI_FORMAT_R16G16B16A16_FLOAT)
}

fn blend_desc(alpha_source: D3D11_BLEND, alpha_destination: D3D11_BLEND) -> D3D11_BLEND_DESC {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: BOOL(1),
        SrcBlend: D3D11_BLEND_SRC_ALPHA,
        DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: alpha_source,
        DestBlendAlpha: alpha_destination,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    desc
}

impl Renderer {
    pub unsafe fn create(device: &ID3D11Device) -> Result<Renderer, String> {
        unsafe {
            let device1: ID3D11Device1 = device.cast().map_err(|e| format!("ID3D11Device1: {e}"))?;
            let single_threaded = device.GetCreationFlags() & D3D11_CREATE_DEVICE_SINGLETHREADED.0 != 0;
            let flags = if single_threaded { D3D11_1_CREATE_DEVICE_CONTEXT_STATE_SINGLETHREADED.0 as u32 } else { 0 };
            let levels: [D3D_FEATURE_LEVEL; 2] = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let mut own_state = None;
            device1
                .CreateDeviceContextState(flags, &levels, D3D11_SDK_VERSION, &ID3D11Device::IID, None, Some(&mut own_state))
                .map_err(|e| format!("CreateDeviceContextState: {e}"))?;

            let (mut vertex_shader, mut pixel_shader) = (None, None);
            device.CreateVertexShader(VERTEX_SHADER, None, Some(&mut vertex_shader)).map_err(|e| format!("vertex shader: {e}"))?;
            device.CreatePixelShader(PIXEL_SHADER, None, Some(&mut pixel_shader)).map_err(|e| format!("pixel shader: {e}"))?;
            let element = |name, format, offset| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: name,
                SemanticIndex: 0,
                Format: format,
                InputSlot: 0,
                AlignedByteOffset: offset,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            };
            let elements = [
                element(s!("POSITION"), DXGI_FORMAT_R32G32_FLOAT, 0),
                element(s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, 8),
                element(s!("COLOR"), DXGI_FORMAT_R32G32B32A32_FLOAT, 16),
            ];
            let mut input_layout = None;
            device.CreateInputLayout(&elements, VERTEX_SHADER, Some(&mut input_layout)).map_err(|e| format!("input layout: {e}"))?;

            let dynamic = |size: usize, bind: D3D11_BIND_FLAG| D3D11_BUFFER_DESC {
                ByteWidth: size as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: bind.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let (mut vertices, mut params) = (None, None);
            let vertex_bytes = MAX_VERTICES * size_of::<Vertex>();
            device.CreateBuffer(&dynamic(vertex_bytes, D3D11_BIND_VERTEX_BUFFER), None, Some(&mut vertices)).map_err(|e| format!("vertex buffer: {e}"))?;
            device.CreateBuffer(&dynamic(16, D3D11_BIND_CONSTANT_BUFFER), None, Some(&mut params)).map_err(|e| format!("params buffer: {e}"))?;

            let atlas = font::atlas();
            let width = GLYPH_COUNT as u32 * GLYPH_SIZE;
            let texture_desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: GLYPH_SIZE,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_IMMUTABLE,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let initial = D3D11_SUBRESOURCE_DATA { pSysMem: atlas.as_ptr().cast(), SysMemPitch: width, SysMemSlicePitch: 0 };
            let mut texture = None;
            device.CreateTexture2D(&texture_desc, Some(&initial), Some(&mut texture)).map_err(|e| format!("font texture: {e}"))?;
            let texture = texture.ok_or("no font texture")?;
            let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8_UNORM,
                ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 } },
            };
            let mut font = None;
            device.CreateShaderResourceView(&texture, Some(&srv_desc), Some(&mut font)).map_err(|e| format!("font view: {e}"))?;

            // The backbuffer keeps its alpha; the UI buffer's alpha accumulates coverage like the mirrored HUD.
            let (mut blend, mut ui_blend) = (None, None);
            device.CreateBlendState(&blend_desc(D3D11_BLEND_ZERO, D3D11_BLEND_ONE), Some(&mut blend)).map_err(|e| format!("blend state: {e}"))?;
            device
                .CreateBlendState(&blend_desc(D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA), Some(&mut ui_blend))
                .map_err(|e| format!("UI blend state: {e}"))?;
            let raster_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: BOOL(1),
                ..Default::default()
            };
            let mut raster = None;
            device.CreateRasterizerState(&raster_desc, Some(&mut raster)).map_err(|e| format!("rasterizer state: {e}"))?;

            crate::info!("debug overlay ready on device {:p}", device.as_raw());
            Ok(Renderer {
                device: device.clone(),
                own_state: own_state.ok_or("no context state")?,
                vertex_shader: vertex_shader.ok_or("no vertex shader")?,
                pixel_shader: pixel_shader.ok_or("no pixel shader")?,
                input_layout: input_layout.ok_or("no input layout")?,
                vertices: vertices.ok_or("no vertex buffer")?,
                vertex_count: 0,
                params: params.ok_or("no params buffer")?,
                font: font.ok_or("no font view")?,
                blend: blend.ok_or("no blend state")?,
                ui_blend: ui_blend.ok_or("no UI blend state")?,
                raster: raster.ok_or("no rasterizer state")?,
            })
        }
    }

    pub unsafe fn upload(&mut self, context: &ID3D11DeviceContext, vertices: &[Vertex]) -> Result<(), String> {
        let vertices = &vertices[..vertices.len().min(MAX_VERTICES)];
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&self.vertices, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).map_err(|e| format!("vertex Map: {e}"))?;
            std::ptr::copy_nonoverlapping(vertices.as_ptr(), mapped.pData.cast::<Vertex>(), vertices.len());
            context.Unmap(&self.vertices, 0);
        }
        self.vertex_count = vertices.len() as u32;
        Ok(())
    }

    /// Blends the uploaded quads over `backbuffer`, then into `ui` with coverage in alpha when given.
    pub unsafe fn draw(&self, context: &ID3D11DeviceContext, backbuffer: &ID3D11Texture2D, ui: Option<ID3D11RenderTargetView>) -> Result<(), String> {
        if self.vertex_count == 0 {
            return Ok(());
        }
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { backbuffer.GetDesc(&mut desc) };
        let format = view_format(desc.Format).ok_or_else(|| format!("backbuffer format {} has no view we draw into", desc.Format.0))?;
        if desc.SampleDesc.Count != 1 {
            return Err("multisampled backbuffer".into());
        }
        let rtv_desc = D3D11_RENDER_TARGET_VIEW_DESC {
            Format: format,
            ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } },
        };
        let mut view = None;
        unsafe { self.device.CreateRenderTargetView(backbuffer, Some(&rtv_desc), Some(&mut view)) }.map_err(|e| format!("backbuffer view: {e}"))?;
        let mut targets = vec![(view.ok_or("no backbuffer view")?, is_linear(format), &self.blend)];
        if let Some(ui) = ui {
            let mut ui_desc = D3D11_RENDER_TARGET_VIEW_DESC::default();
            unsafe { ui.GetDesc(&mut ui_desc) };
            targets.push((ui, is_linear(ui_desc.Format), &self.ui_blend));
        }
        let size = (desc.Width as f32, desc.Height as f32);
        let viewport = D3D11_VIEWPORT { Width: size.0, Height: size.1, MaxDepth: 1.0, ..Default::default() };
        let stride = size_of::<Vertex>() as u32;
        unsafe {
            let _swap = StateSwap::begin(context, &self.own_state).ok_or("ID3D11DeviceContext1")?;
            context.IASetInputLayout(&self.input_layout);
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.IASetVertexBuffers(0, 1, Some(&Some(self.vertices.clone())), Some(&stride), Some(&0));
            context.VSSetShader(&self.vertex_shader, None);
            context.VSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            context.PSSetShader(&self.pixel_shader, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            context.PSSetShaderResources(0, Some(&[Some(self.font.clone())]));
            context.RSSetState(&self.raster);
            context.RSSetViewports(Some(&[viewport]));
            context.OMSetDepthStencilState(None, 0);
            let mut result = Ok(());
            for (target, linear, blend) in targets {
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                if let Err(error) = context.Map(&self.params, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)) {
                    result = Err(format!("params Map: {error}"));
                    break;
                }
                let values = [1.0 / size.0, 1.0 / size.1, if linear { 1.0 } else { 0.0 }, 0.0];
                std::ptr::copy_nonoverlapping(values.as_ptr(), mapped.pData.cast::<f32>(), values.len());
                context.Unmap(&self.params, 0);
                context.OMSetRenderTargets(Some(&[Some(target)]), None);
                context.OMSetBlendState(blend, None, u32::MAX);
                context.Draw(self.vertex_count, 0);
            }
            // Our state must not keep the backbuffer referenced, or the game's ResizeBuffers fails.
            context.OMSetRenderTargets(None, None);
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typeless_backbuffers_get_a_unorm_or_float_view() {
        assert_eq!(view_format(DXGI_FORMAT_R8G8B8A8_TYPELESS), Some(DXGI_FORMAT_R8G8B8A8_UNORM));
        assert_eq!(view_format(DXGI_FORMAT_R16G16B16A16_TYPELESS), Some(DXGI_FORMAT_R16G16B16A16_FLOAT));
        assert_eq!(view_format(DXGI_FORMAT_B8G8R8A8_UNORM_SRGB), Some(DXGI_FORMAT_B8G8R8A8_UNORM_SRGB));
        assert_eq!(view_format(DXGI_FORMAT_R32_FLOAT), None);
        assert!(is_linear(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB));
        assert!(is_linear(DXGI_FORMAT_R16G16B16A16_FLOAT));
        assert!(!is_linear(DXGI_FORMAT_R8G8B8A8_UNORM));
    }
}
