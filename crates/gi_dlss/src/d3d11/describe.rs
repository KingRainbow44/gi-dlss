use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextureInfo {
    pub resource: usize,
    pub width: u32,
    pub height: u32,
    pub format: DXGI_FORMAT,
    pub view_format: DXGI_FORMAT,
    pub bind_flags: u32,
    pub mips: u32,
    pub array: u32,
    pub samples: u32,
}

pub unsafe fn view_resource(view: *mut c_void) -> Option<ID3D11Resource> {
    let view = unsafe { ID3D11View::from_raw_borrowed(&view)? };
    unsafe { view.GetResource() }.ok()
}

pub unsafe fn texture_info(resource: &ID3D11Resource) -> Option<TextureInfo> {
    let texture = resource.cast::<ID3D11Texture2D>().ok()?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    Some(TextureInfo {
        resource: resource.as_raw() as usize,
        width: desc.Width,
        height: desc.Height,
        format: desc.Format,
        view_format: desc.Format,
        bind_flags: desc.BindFlags as u32,
        mips: desc.MipLevels,
        array: desc.ArraySize,
        samples: desc.SampleDesc.Count,
    })
}

pub unsafe fn srv_info(view: *mut c_void) -> Option<TextureInfo> {
    let resource = unsafe { view_resource(view)? };
    let mut info = unsafe { texture_info(&resource)? };
    let srv = unsafe { ID3D11ShaderResourceView::from_raw_borrowed(&view)? };
    let mut desc = D3D11_SHADER_RESOURCE_VIEW_DESC::default();
    unsafe { srv.GetDesc(&mut desc) };
    info.view_format = desc.Format;
    Some(info)
}

pub unsafe fn rtv_info(view: *mut c_void) -> Option<TextureInfo> {
    let resource = unsafe { view_resource(view)? };
    let mut info = unsafe { texture_info(&resource)? };
    let rtv = unsafe { ID3D11RenderTargetView::from_raw_borrowed(&view)? };
    let mut desc = D3D11_RENDER_TARGET_VIEW_DESC::default();
    unsafe { rtv.GetDesc(&mut desc) };
    info.view_format = desc.Format;
    Some(info)
}

pub unsafe fn dsv_info(view: *mut c_void) -> Option<TextureInfo> {
    let resource = unsafe { view_resource(view)? };
    unsafe { texture_info(&resource) }
}

pub unsafe fn uav_info(view: *mut c_void) -> Option<TextureInfo> {
    let resource = unsafe { view_resource(view)? };
    unsafe { texture_info(&resource) }
}

/// (is constant buffer, byte width) for a buffer resource, None for textures.
pub unsafe fn buffer_info(resource: *mut c_void) -> Option<(bool, u32)> {
    let resource = unsafe { ID3D11Resource::from_raw_borrowed(&resource)? };
    let dimension = unsafe { resource.GetType() };
    if dimension != D3D11_RESOURCE_DIMENSION_BUFFER {
        return None;
    }
    let buffer = resource.cast::<ID3D11Buffer>().ok()?;
    let mut desc = D3D11_BUFFER_DESC::default();
    unsafe { buffer.GetDesc(&mut desc) };
    Some((desc.BindFlags & D3D11_BIND_CONSTANT_BUFFER.0 as u32 != 0, desc.ByteWidth))
}

impl std::fmt::Display for TextureInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#x} {}x{} fmt{}", self.resource, self.width, self.height, self.format.0)?;
        if self.view_format != self.format {
            write!(f, "/v{}", self.view_format.0)?;
        }
        if self.mips != 1 {
            write!(f, " mips{}", self.mips)?;
        }
        if self.array != 1 {
            write!(f, " arr{}", self.array)?;
        }
        if self.samples != 1 {
            write!(f, " msaa{}", self.samples)?;
        }
        write!(f, " bind{:#x}", self.bind_flags)
    }
}
