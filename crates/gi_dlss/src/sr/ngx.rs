//! NGX lifetime on the game's D3D11 device: init, capabilities, one DLSS feature per FSR 2 instance.

use std::ffi::{CStr, c_char, c_void};
use std::os::windows::ffi::OsStrExt;

use crate::ffi::ngx::*;

pub struct Runtime {
    capabilities: *mut NVSDK_NGX_Parameter,
    device: *mut c_void,
    _search_path: Vec<u16>,
    _search_list: Box<[*const u16; 1]>,
}

unsafe impl Send for Runtime {}

const PROJECT_ID: &CStr = c"5c4f0f3e-6b8a-4d0e-9a3b-2f6d1c7e8a91";

unsafe extern "C" fn forward_ngx_log(message: *const c_char, _level: NVSDK_NGX_Logging_Level, _feature: NVSDK_NGX_Feature) {
    if message.is_null() {
        return;
    }
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    crate::info!("ngx: {}", text.trim_end());
}

fn wide(path: &std::path::Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

impl Runtime {
    /// Initialises NGX on `device`; Err carries a reason for the log.
    pub unsafe fn initialise(device: *mut c_void) -> Result<Runtime, String> {
        let config = crate::config::get();
        let search_path = wide(&crate::config::resolve_runtime(&config.paths.ngx));
        let search_list = Box::new([search_path.as_ptr()]);
        let data_path = wide(&crate::config::resolve(&config.paths.logs));
        let info = NVSDK_NGX_FeatureCommonInfo {
            PathListInfo: NVSDK_NGX_PathListInfo { Path: search_list.as_ptr() as _, Length: 1 },
            InternalData: std::ptr::null_mut(),
            LoggingInfo: NVSDK_NGX_LoggingInfo {
                LoggingCallback: Some(forward_ngx_log),
                MinimumLoggingLevel: NVSDK_NGX_Logging_Level::ON,
                DisableOtherLoggingSinks: true,
            },
        };
        unsafe {
            let result = NVSDK_NGX_D3D11_Init_with_ProjectID(
                PROJECT_ID.as_ptr(),
                NVSDK_NGX_EngineType::CUSTOM,
                c"1.0".as_ptr(),
                data_path.as_ptr() as _,
                device,
                &info,
                NVSDK_NGX_Version::API,
            );
            if result.is_err() {
                return Err(format!("NVSDK_NGX_D3D11_Init_with_ProjectID: {result}"));
            }
            let mut capabilities = std::ptr::null_mut();
            let result = NVSDK_NGX_D3D11_GetCapabilityParameters(&mut capabilities);
            if result.is_err() || capabilities.is_null() {
                NVSDK_NGX_D3D11_Shutdown1(device);
                return Err(format!("GetCapabilityParameters: {result}"));
            }
            let read = |name: &CStr| {
                let mut value = 0i32;
                NVSDK_NGX_Parameter_GetI(capabilities, name.as_ptr(), &mut value);
                value
            };
            let available = read(NVSDK_NGX_Parameter_SuperSampling_Available);
            let needs_driver = read(NVSDK_NGX_Parameter_SuperSampling_NeedsUpdatedDriver);
            let init_result = read(NVSDK_NGX_Parameter_SuperSampling_FeatureInitResult);
            crate::info!("NGX: SuperSampling.Available={available} NeedsUpdatedDriver={needs_driver} FeatureInitResult={init_result:#x}");
            if available == 0 {
                NVSDK_NGX_D3D11_DestroyParameters(capabilities);
                NVSDK_NGX_D3D11_Shutdown1(device);
                return Err(format!("DLSS unavailable (FeatureInitResult {init_result:#x}, needs newer driver: {needs_driver})"));
            }
            Ok(Runtime { capabilities, device, _search_path: search_path, _search_list: search_list })
        }
    }

    pub unsafe fn optimal_render_size(&self, width: u32, height: u32, quality: NVSDK_NGX_PerfQuality_Value) -> Option<(u32, u32)> {
        let settings = unsafe { get_optimal_settings(self.capabilities, width, height, quality) }.ok()?;
        if settings.render_width == 0 || settings.render_height == 0 {
            return None;
        }
        Some((settings.render_width, settings.render_height))
    }

    /// (min, max) render size NGX accepts for `quality` at this output size.
    pub unsafe fn render_size_range(&self, width: u32, height: u32, quality: NVSDK_NGX_PerfQuality_Value) -> Option<((u32, u32), (u32, u32))> {
        let s = unsafe { get_optimal_settings(self.capabilities, width, height, quality) }.ok()?;
        if s.render_max_width == 0 || s.render_max_height == 0 {
            return None;
        }
        Some(((s.render_min_width, s.render_min_height), (s.render_max_width, s.render_max_height)))
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            NVSDK_NGX_D3D11_DestroyParameters(self.capabilities);
            NVSDK_NGX_D3D11_Shutdown1(self.device);
        }
    }
}

pub struct Feature {
    pub handle: *mut NVSDK_NGX_Handle,
    pub parameters: *mut NVSDK_NGX_Parameter,
}

unsafe impl Send for Feature {}

impl Feature {
    pub unsafe fn create(context: *mut c_void, create: &DlssCreateParams) -> Result<Feature, String> {
        unsafe {
            let mut parameters = std::ptr::null_mut();
            let result = NVSDK_NGX_D3D11_AllocateParameters(&mut parameters);
            if result.is_err() {
                return Err(format!("AllocateParameters: {result}"));
            }
            match create_dlss_ext(context, parameters, create) {
                Ok(handle) => Ok(Feature { handle, parameters }),
                Err(result) => {
                    NVSDK_NGX_D3D11_DestroyParameters(parameters);
                    Err(format!("CreateFeature(DLSS {}x{} -> {}x{}): {result}", create.width, create.height, create.target_width, create.target_height))
                }
            }
        }
    }

    pub unsafe fn evaluate(&self, context: *mut c_void, eval: &DlssEvalParams) -> NgxResult {
        unsafe { evaluate_dlss_ext(context, self.handle, self.parameters, eval) }
    }
}

impl Drop for Feature {
    fn drop(&mut self) {
        unsafe {
            NVSDK_NGX_D3D11_ReleaseFeature(self.handle);
            NVSDK_NGX_D3D11_DestroyParameters(self.parameters);
        }
    }
}

/// DLSS quality for a render/display ratio; the game's Render Resolution setting picks it.
pub fn quality_for_ratio(ratio: f32) -> NVSDK_NGX_PerfQuality_Value {
    if ratio >= 0.95 {
        NVSDK_NGX_PerfQuality_Value::DLAA
    } else if ratio >= 0.62 {
        NVSDK_NGX_PerfQuality_Value::MaxQuality
    } else if ratio >= 0.55 {
        NVSDK_NGX_PerfQuality_Value::Balanced
    } else if ratio >= 0.42 {
        NVSDK_NGX_PerfQuality_Value::MaxPerf
    } else {
        NVSDK_NGX_PerfQuality_Value::UltraPerformance
    }
}

pub fn quality_from_index(index: i32) -> Option<NVSDK_NGX_PerfQuality_Value> {
    Some(match index {
        0 => NVSDK_NGX_PerfQuality_Value::DLAA,
        1 => NVSDK_NGX_PerfQuality_Value::MaxQuality,
        2 => NVSDK_NGX_PerfQuality_Value::Balanced,
        3 => NVSDK_NGX_PerfQuality_Value::MaxPerf,
        4 => NVSDK_NGX_PerfQuality_Value::UltraPerformance,
        _ => return None,
    })
}

pub fn quality_index(quality: NVSDK_NGX_PerfQuality_Value) -> i32 {
    (0..=4).find(|&index| quality_from_index(index) == Some(quality)).unwrap_or(1)
}

pub fn quality_from_name(name: &str) -> Option<NVSDK_NGX_PerfQuality_Value> {
    Some(match name.to_ascii_lowercase().as_str() {
        "dlaa" => NVSDK_NGX_PerfQuality_Value::DLAA,
        "quality" => NVSDK_NGX_PerfQuality_Value::MaxQuality,
        "balanced" => NVSDK_NGX_PerfQuality_Value::Balanced,
        "performance" => NVSDK_NGX_PerfQuality_Value::MaxPerf,
        "ultra_performance" => NVSDK_NGX_PerfQuality_Value::UltraPerformance,
        _ => return None,
    })
}

pub fn preset_from_name(name: &str) -> NVSDK_NGX_DLSS_Hint_Render_Preset {
    match name.to_ascii_lowercase().as_str() {
        "j" => NVSDK_NGX_DLSS_Hint_Render_Preset::J,
        "k" => NVSDK_NGX_DLSS_Hint_Render_Preset::K,
        "l" => NVSDK_NGX_DLSS_Hint_Render_Preset::L,
        "m" => NVSDK_NGX_DLSS_Hint_Render_Preset::M,
        _ => NVSDK_NGX_DLSS_Hint_Render_Preset::Default,
    }
}
