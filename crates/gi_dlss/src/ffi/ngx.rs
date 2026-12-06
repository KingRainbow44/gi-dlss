#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, clippy::missing_safety_doc)]

use std::ffi::{CStr, c_char, c_void};
use std::fmt;
use std::ptr::null_mut;

pub type wchar_t = u16;

macro_rules! ngx_enum {
    ($name:ident($repr:ty) { $($variant:ident = $value:expr),* $(,)? }) => {
        #[repr(transparent)]
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub struct $name(pub $repr);
        impl $name {
            $(pub const $variant: Self = Self($value);)*
        }
    };
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NVSDK_NGX_Result(pub u32);

pub type NgxResult = NVSDK_NGX_Result;

impl NVSDK_NGX_Result {
    pub const Success: Self = Self(0x1);
    pub const Fail: Self = Self(0xBAD0_0000);
    pub const FAIL_FeatureNotSupported: Self = Self(0xBAD0_0000 | 1);
    pub const FAIL_PlatformError: Self = Self(0xBAD0_0000 | 2);
    pub const FAIL_FeatureAlreadyExists: Self = Self(0xBAD0_0000 | 3);
    pub const FAIL_FeatureNotFound: Self = Self(0xBAD0_0000 | 4);
    pub const FAIL_InvalidParameter: Self = Self(0xBAD0_0000 | 5);
    pub const FAIL_ScratchBufferTooSmall: Self = Self(0xBAD0_0000 | 6);
    pub const FAIL_NotInitialized: Self = Self(0xBAD0_0000 | 7);
    pub const FAIL_UnsupportedInputFormat: Self = Self(0xBAD0_0000 | 8);
    pub const FAIL_RWFlagMissing: Self = Self(0xBAD0_0000 | 9);
    pub const FAIL_MissingInput: Self = Self(0xBAD0_0000 | 10);
    pub const FAIL_UnableToInitializeFeature: Self = Self(0xBAD0_0000 | 11);
    pub const FAIL_OutOfDate: Self = Self(0xBAD0_0000 | 12);
    pub const FAIL_OutOfGPUMemory: Self = Self(0xBAD0_0000 | 13);
    pub const FAIL_UnsupportedFormat: Self = Self(0xBAD0_0000 | 14);
    pub const FAIL_UnableToWriteToAppDataPath: Self = Self(0xBAD0_0000 | 15);
    pub const FAIL_UnsupportedParameter: Self = Self(0xBAD0_0000 | 16);
    pub const FAIL_Denied: Self = Self(0xBAD0_0000 | 17);
    pub const FAIL_NotImplemented: Self = Self(0xBAD0_0000 | 18);

    /// Same test as `NVSDK_NGX_SUCCEED`: anything outside the 0xBAD00000 family counts as success.
    pub const fn is_ok(self) -> bool {
        self.0 & 0xFFF0_0000 != 0xBAD0_0000
    }

    pub const fn is_err(self) -> bool {
        !self.is_ok()
    }

    pub const fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::Success => "Success",
            Self::Fail => "Fail",
            Self::FAIL_FeatureNotSupported => "FAIL_FeatureNotSupported",
            Self::FAIL_PlatformError => "FAIL_PlatformError",
            Self::FAIL_FeatureAlreadyExists => "FAIL_FeatureAlreadyExists",
            Self::FAIL_FeatureNotFound => "FAIL_FeatureNotFound",
            Self::FAIL_InvalidParameter => "FAIL_InvalidParameter",
            Self::FAIL_ScratchBufferTooSmall => "FAIL_ScratchBufferTooSmall",
            Self::FAIL_NotInitialized => "FAIL_NotInitialized",
            Self::FAIL_UnsupportedInputFormat => "FAIL_UnsupportedInputFormat",
            Self::FAIL_RWFlagMissing => "FAIL_RWFlagMissing",
            Self::FAIL_MissingInput => "FAIL_MissingInput",
            Self::FAIL_UnableToInitializeFeature => "FAIL_UnableToInitializeFeature",
            Self::FAIL_OutOfDate => "FAIL_OutOfDate",
            Self::FAIL_OutOfGPUMemory => "FAIL_OutOfGPUMemory",
            Self::FAIL_UnsupportedFormat => "FAIL_UnsupportedFormat",
            Self::FAIL_UnableToWriteToAppDataPath => "FAIL_UnableToWriteToAppDataPath",
            Self::FAIL_UnsupportedParameter => "FAIL_UnsupportedParameter",
            Self::FAIL_Denied => "FAIL_Denied",
            Self::FAIL_NotImplemented => "FAIL_NotImplemented",
            _ => return None,
        })
    }
}

impl fmt::Debug for NVSDK_NGX_Result {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => write!(f, "{name} ({:#x})", self.0),
            None => write!(f, "{:#x}", self.0),
        }
    }
}

impl fmt::Display for NVSDK_NGX_Result {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

pub const NVSDK_NGX_VERSION_API_MACRO: i32 = 0x0000015;
pub const NVSDK_NGX_DLSS_DEBUG_OVERLAY_VALUE_UNSET: i32 = -1;

ngx_enum!(NVSDK_NGX_Version(i32) {
    API = NVSDK_NGX_VERSION_API_MACRO,
});

ngx_enum!(NVSDK_NGX_DLSS_Hint_Render_Preset(i32) {
    Default = 0,
    E = 5,
    F = 6,
    G = 7,
    H_Reserved = 8,
    I_Reserved = 9,
    J = 10,
    K = 11,
    L = 12,
    M = 13,
    N = 14,
    O = 15,
});

ngx_enum!(NVSDK_NGX_Feature(i32) {
    Reserved0 = 0,
    SuperSampling = 1,
    InPainting = 2,
    ImageSuperResolution = 3,
    SlowMotion = 4,
    VideoSuperResolution = 5,
    Reserved1 = 6,
    Reserved2 = 7,
    Reserved3 = 8,
    ImageSignalProcessing = 9,
    DeepResolve = 10,
    FrameGeneration = 11,
    DeepDVC = 12,
    RayReconstruction = 13,
    Reserved14 = 14,
    Reserved15 = 15,
    Reserved16 = 16,
    Reserved17 = 17,
    Reserved18 = 18,
    Count = 19,
    Reserved_SDK = 32764,
    Reserved_Core = 32765,
    Reserved_Unknown = 32766,
});

ngx_enum!(NVSDK_NGX_PerfQuality_Value(i32) {
    MaxPerf = 0,
    Balanced = 1,
    MaxQuality = 2,
    UltraPerformance = 3,
    UltraQuality = 4,
    DLAA = 5,
});

ngx_enum!(NVSDK_NGX_DLSS_Feature_Flags(i32) {
    IsInvalid = 1 << 31,
    None = 0,
    IsHDR = 1 << 0,
    MVLowRes = 1 << 1,
    MVJittered = 1 << 2,
    DepthInverted = 1 << 3,
    Reserved_0 = 1 << 4,
    DoSharpening = 1 << 5,
    AutoExposure = 1 << 6,
    AlphaUpscaling = 1 << 7,
    Reserved_8 = 1 << 8,
});

impl std::ops::BitOr for NVSDK_NGX_DLSS_Feature_Flags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for NVSDK_NGX_DLSS_Feature_Flags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

ngx_enum!(NVSDK_NGX_ToneMapperType(i32) {
    STRING = 0,
    REINHARD = 1,
    ONEOVERLUMA = 2,
    ACES = 3,
    NUM = 4,
});

ngx_enum!(NVSDK_NGX_GBufferType(i32) {
    ALBEDO = 0,
    ROUGHNESS = 1,
    METALLIC = 2,
    SPECULAR = 3,
    SUBSURFACE = 4,
    NORMALS = 5,
    SHADINGMODELID = 6,
    MATERIALID = 7,
    SPECULAR_ALBEDO = 8,
    INDIRECT_ALBEDO = 9,
    SPECULAR_MVEC = 10,
    DISOCCL_MASK = 11,
    EMISSIVE = 12,
    RESPONSIVITY_MASK = 13,
});

pub const NVSDK_NGX_GBUFFERTYPE_NUM: usize = 17;

ngx_enum!(NVSDK_NGX_Logging_Level(i32) {
    OFF = 0,
    ON = 1,
    VERBOSE = 2,
    NUM = 3,
});

ngx_enum!(NVSDK_NGX_Opt_Level(i32) {
    UNDEFINED = 0,
    DEBUG = 20,
    DEVELOP = 30,
    RELEASE = 40,
});

ngx_enum!(NVSDK_NGX_EngineType(i32) {
    CUSTOM = 0,
    UNREAL = 1,
    UNITY = 2,
    OMNIVERSE = 3,
    COUNT = 4,
});

ngx_enum!(NVSDK_NGX_Feature_Support_Result(i32) {
    Supported = 0,
    CheckNotPresent = 1,
    DriverVersionUnsupported = 2,
    AdapterUnsupported = 4,
    OSVersionBelowMinimumSupported = 8,
    NotImplemented = 16,
});

ngx_enum!(NVSDK_NGX_Application_Identifier_Type(i32) {
    Application_Id = 0,
    Project_Id = 1,
});

#[repr(C)]
pub struct NVSDK_NGX_Handle {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct NVSDK_NGX_Parameter {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct NVSDK_NGX_FeatureCommonInfo_Internal {
    _opaque: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NVSDK_NGX_Coordinates {
    pub X: u32,
    pub Y: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NVSDK_NGX_Dimensions {
    pub Width: u32,
    pub Height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NVSDK_NGX_PathListInfo {
    pub Path: *const *const wchar_t,
    pub Length: u32,
}

impl Default for NVSDK_NGX_PathListInfo {
    fn default() -> Self {
        Self { Path: std::ptr::null(), Length: 0 }
    }
}

/// Called from any thread, concurrently; `message` is only valid during the call.
pub type NVSDK_NGX_AppLogCallback =
    Option<unsafe extern "C" fn(message: *const c_char, loggingLevel: NVSDK_NGX_Logging_Level, sourceComponent: NVSDK_NGX_Feature)>;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NVSDK_NGX_LoggingInfo {
    pub LoggingCallback: NVSDK_NGX_AppLogCallback,
    pub MinimumLoggingLevel: NVSDK_NGX_Logging_Level,
    pub DisableOtherLoggingSinks: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NVSDK_NGX_FeatureCommonInfo {
    pub PathListInfo: NVSDK_NGX_PathListInfo,
    pub InternalData: *mut NVSDK_NGX_FeatureCommonInfo_Internal,
    pub LoggingInfo: NVSDK_NGX_LoggingInfo,
}

impl Default for NVSDK_NGX_FeatureCommonInfo {
    fn default() -> Self {
        Self { PathListInfo: Default::default(), InternalData: null_mut(), LoggingInfo: Default::default() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NVSDK_NGX_ProjectIdDescription {
    pub ProjectId: *const c_char,
    pub EngineType: NVSDK_NGX_EngineType,
    pub EngineVersion: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union NVSDK_NGX_Application_Identifier_v {
    pub ProjectDesc: NVSDK_NGX_ProjectIdDescription,
    pub ApplicationId: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NVSDK_NGX_Application_Identifier {
    pub IdentifierType: NVSDK_NGX_Application_Identifier_Type,
    pub v: NVSDK_NGX_Application_Identifier_v,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NVSDK_NGX_FeatureDiscoveryInfo {
    pub SDKVersion: NVSDK_NGX_Version,
    pub FeatureID: NVSDK_NGX_Feature,
    pub Identifier: NVSDK_NGX_Application_Identifier,
    pub ApplicationDataPath: *const wchar_t,
    pub FeatureInfo: *const NVSDK_NGX_FeatureCommonInfo,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NVSDK_NGX_FeatureRequirement {
    pub FeatureSupported: NVSDK_NGX_Feature_Support_Result,
    pub MinHWArchitecture: u32,
    pub MinOSVersion: [c_char; 255],
}

impl Default for NVSDK_NGX_FeatureRequirement {
    fn default() -> Self {
        Self { FeatureSupported: Default::default(), MinHWArchitecture: 0, MinOSVersion: [0; 255] }
    }
}

pub type PFN_NVSDK_NGX_DLSS_GetStatsCallback = Option<unsafe extern "C" fn(InParams: *mut NVSDK_NGX_Parameter) -> NVSDK_NGX_Result>;
pub type PFN_NVSDK_NGX_DLSS_GetOptimalSettingsCallback =
    Option<unsafe extern "C" fn(InParams: *mut NVSDK_NGX_Parameter) -> NVSDK_NGX_Result>;
pub type PFN_NVSDK_NGX_ProgressCallback_C = Option<unsafe extern "C" fn(InCurrentProgress: f32, OutShouldCancel: *mut bool)>;

// D3D objects are raw COM pointers (ID3D11Device, ID3D11DeviceContext, ...).
unsafe extern "C" {
    pub fn NVSDK_NGX_D3D11_Init_with_ProjectID(
        InProjectId: *const c_char,
        InEngineType: NVSDK_NGX_EngineType,
        InEngineVersion: *const c_char,
        InApplicationDataPath: *const wchar_t,
        InDevice: *mut c_void,
        InFeatureInfo: *const NVSDK_NGX_FeatureCommonInfo,
        InSDKVersion: NVSDK_NGX_Version,
    ) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_D3D11_Shutdown1(InDevice: *mut c_void) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_D3D11_GetCapabilityParameters(OutParameters: *mut *mut NVSDK_NGX_Parameter) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_D3D11_AllocateParameters(OutParameters: *mut *mut NVSDK_NGX_Parameter) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_D3D11_DestroyParameters(InParameters: *mut NVSDK_NGX_Parameter) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_D3D11_CreateFeature(
        InDevCtx: *mut c_void,
        InFeatureID: NVSDK_NGX_Feature,
        InParameters: *mut NVSDK_NGX_Parameter,
        OutHandle: *mut *mut NVSDK_NGX_Handle,
    ) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_D3D11_ReleaseFeature(InHandle: *mut NVSDK_NGX_Handle) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_D3D11_EvaluateFeature_C(
        InDevCtx: *mut c_void,
        InFeatureHandle: *const NVSDK_NGX_Handle,
        InParameters: *const NVSDK_NGX_Parameter,
        InCallback: PFN_NVSDK_NGX_ProgressCallback_C,
    ) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_D3D11_GetFeatureRequirements(
        Adapter: *mut c_void,
        FeatureDiscoveryInfo: *const NVSDK_NGX_FeatureDiscoveryInfo,
        OutSupported: *mut NVSDK_NGX_FeatureRequirement,
    ) -> NVSDK_NGX_Result;

    pub fn NVSDK_NGX_Parameter_SetULL(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, InValue: u64);
    pub fn NVSDK_NGX_Parameter_SetF(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, InValue: f32);
    pub fn NVSDK_NGX_Parameter_SetD(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, InValue: f64);
    pub fn NVSDK_NGX_Parameter_SetUI(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, InValue: u32);
    pub fn NVSDK_NGX_Parameter_SetI(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, InValue: i32);
    pub fn NVSDK_NGX_Parameter_SetD3d11Resource(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, InValue: *mut c_void);
    pub fn NVSDK_NGX_Parameter_SetD3d12Resource(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, InValue: *mut c_void);
    pub fn NVSDK_NGX_Parameter_SetVoidPointer(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, InValue: *mut c_void);
    pub fn NVSDK_NGX_Parameter_GetULL(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, OutValue: *mut u64) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_Parameter_GetF(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, OutValue: *mut f32) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_Parameter_GetD(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, OutValue: *mut f64) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_Parameter_GetUI(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, OutValue: *mut u32) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_Parameter_GetI(InParameter: *mut NVSDK_NGX_Parameter, InName: *const c_char, OutValue: *mut i32) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_Parameter_GetD3d11Resource(
        InParameter: *mut NVSDK_NGX_Parameter,
        InName: *const c_char,
        OutValue: *mut *mut c_void,
    ) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_Parameter_GetD3d12Resource(
        InParameter: *mut NVSDK_NGX_Parameter,
        InName: *const c_char,
        OutValue: *mut *mut c_void,
    ) -> NVSDK_NGX_Result;
    pub fn NVSDK_NGX_Parameter_GetVoidPointer(
        InParameter: *mut NVSDK_NGX_Parameter,
        InName: *const c_char,
        OutValue: *mut *mut c_void,
    ) -> NVSDK_NGX_Result;
}

pub const NVSDK_NGX_EParameter_Reserved00: &CStr = c"#";
pub const NVSDK_NGX_EParameter_SuperSampling_Available: &CStr = c"#\x01";
pub const NVSDK_NGX_EParameter_InPainting_Available: &CStr = c"#\x02";
pub const NVSDK_NGX_EParameter_ImageSuperResolution_Available: &CStr = c"#\x03";
pub const NVSDK_NGX_EParameter_SlowMotion_Available: &CStr = c"#\x04";
pub const NVSDK_NGX_EParameter_VideoSuperResolution_Available: &CStr = c"#\x05";
pub const NVSDK_NGX_EParameter_Reserved06: &CStr = c"#\x06";
pub const NVSDK_NGX_EParameter_Reserved07: &CStr = c"#\x07";
pub const NVSDK_NGX_EParameter_Reserved08: &CStr = c"#\x08";
pub const NVSDK_NGX_EParameter_ImageSignalProcessing_Available: &CStr = c"#\x09";
pub const NVSDK_NGX_EParameter_ImageSuperResolution_ScaleFactor_2_1: &CStr = c"#\x0a";
pub const NVSDK_NGX_EParameter_ImageSuperResolution_ScaleFactor_3_1: &CStr = c"#\x0b";
pub const NVSDK_NGX_EParameter_ImageSuperResolution_ScaleFactor_3_2: &CStr = c"#\x0c";
pub const NVSDK_NGX_EParameter_ImageSuperResolution_ScaleFactor_4_3: &CStr = c"#\x0d";
pub const NVSDK_NGX_EParameter_NumFrames: &CStr = c"#\x0e";
pub const NVSDK_NGX_EParameter_Scale: &CStr = c"#\x0f";
pub const NVSDK_NGX_EParameter_Width: &CStr = c"#\x10";
pub const NVSDK_NGX_EParameter_Height: &CStr = c"#\x11";
pub const NVSDK_NGX_EParameter_OutWidth: &CStr = c"#\x12";
pub const NVSDK_NGX_EParameter_OutHeight: &CStr = c"#\x13";
pub const NVSDK_NGX_EParameter_Sharpness: &CStr = c"#\x14";
pub const NVSDK_NGX_EParameter_Scratch: &CStr = c"#\x15";
pub const NVSDK_NGX_EParameter_Scratch_SizeInBytes: &CStr = c"#\x16";
pub const NVSDK_NGX_EParameter_EvaluationNode: &CStr = c"#\x17";
pub const NVSDK_NGX_EParameter_Input1: &CStr = c"#\x18";
pub const NVSDK_NGX_EParameter_Input1_Format: &CStr = c"#\x19";
pub const NVSDK_NGX_EParameter_Input1_SizeInBytes: &CStr = c"#\x1a";
pub const NVSDK_NGX_EParameter_Input2: &CStr = c"#\x1b";
pub const NVSDK_NGX_EParameter_Input2_Format: &CStr = c"#\x1c";
pub const NVSDK_NGX_EParameter_Input2_SizeInBytes: &CStr = c"#\x1d";
pub const NVSDK_NGX_EParameter_Color: &CStr = c"#\x1e";
pub const NVSDK_NGX_EParameter_Color_Format: &CStr = c"#\x1f";
pub const NVSDK_NGX_EParameter_Color_SizeInBytes: &CStr = c"#\x20";
pub const NVSDK_NGX_EParameter_Albedo: &CStr = c"#\x21";
pub const NVSDK_NGX_EParameter_Output: &CStr = c"#\x22";
pub const NVSDK_NGX_EParameter_Output_Format: &CStr = c"#\x23";
pub const NVSDK_NGX_EParameter_Output_SizeInBytes: &CStr = c"#\x24";
pub const NVSDK_NGX_EParameter_Reset: &CStr = c"#\x25";
pub const NVSDK_NGX_EParameter_BlendFactor: &CStr = c"#\x26";
pub const NVSDK_NGX_EParameter_MotionVectors: &CStr = c"#\x27";
pub const NVSDK_NGX_EParameter_Rect_X: &CStr = c"#\x28";
pub const NVSDK_NGX_EParameter_Rect_Y: &CStr = c"#\x29";
pub const NVSDK_NGX_EParameter_Rect_W: &CStr = c"#\x2a";
pub const NVSDK_NGX_EParameter_Rect_H: &CStr = c"#\x2b";
pub const NVSDK_NGX_EParameter_MV_Scale_X: &CStr = c"#\x2c";
pub const NVSDK_NGX_EParameter_MV_Scale_Y: &CStr = c"#\x2d";
pub const NVSDK_NGX_EParameter_Model: &CStr = c"#\x2e";
pub const NVSDK_NGX_EParameter_Format: &CStr = c"#\x2f";
pub const NVSDK_NGX_EParameter_SizeInBytes: &CStr = c"#\x30";
pub const NVSDK_NGX_EParameter_ResourceAllocCallback: &CStr = c"#\x31";
pub const NVSDK_NGX_EParameter_BufferAllocCallback: &CStr = c"#\x32";
pub const NVSDK_NGX_EParameter_Tex2DAllocCallback: &CStr = c"#\x33";
pub const NVSDK_NGX_EParameter_ResourceReleaseCallback: &CStr = c"#\x34";
pub const NVSDK_NGX_EParameter_CreationNodeMask: &CStr = c"#\x35";
pub const NVSDK_NGX_EParameter_VisibilityNodeMask: &CStr = c"#\x36";
pub const NVSDK_NGX_EParameter_PreviousOutput: &CStr = c"#\x37";
pub const NVSDK_NGX_EParameter_MV_Offset_X: &CStr = c"#\x38";
pub const NVSDK_NGX_EParameter_MV_Offset_Y: &CStr = c"#\x39";
pub const NVSDK_NGX_EParameter_Hint_UseFireflySwatter: &CStr = c"#\x3a";
pub const NVSDK_NGX_EParameter_Resource_Width: &CStr = c"#\x3b";
pub const NVSDK_NGX_EParameter_Resource_Height: &CStr = c"#\x3c";
pub const NVSDK_NGX_EParameter_Depth: &CStr = c"#\x3d";
pub const NVSDK_NGX_EParameter_DLSSOptimalSettingsCallback: &CStr = c"#\x3e";
pub const NVSDK_NGX_EParameter_PerfQualityValue: &CStr = c"#\x3f";
pub const NVSDK_NGX_EParameter_RTXValue: &CStr = c"#\x40";
pub const NVSDK_NGX_EParameter_DLSSMode: &CStr = c"#\x41";
pub const NVSDK_NGX_EParameter_DeepResolve_Available: &CStr = c"#\x42";
pub const NVSDK_NGX_EParameter_Deprecated_43: &CStr = c"#\x43";
pub const NVSDK_NGX_EParameter_OptLevel: &CStr = c"#\x44";
pub const NVSDK_NGX_EParameter_IsDevSnippetBranch: &CStr = c"#\x45";
pub const NVSDK_NGX_EParameter_DeepDVC_Available: &CStr = c"#\x46";
pub const NVSDK_NGX_EParameter_Graphics_API: &CStr = c"#\x47";
pub const NVSDK_NGX_EParameter_Reserved_48: &CStr = c"#\x48";
pub const NVSDK_NGX_EParameter_Reserved_49: &CStr = c"#\x49";
pub const NVSDK_NGX_Parameter_OptLevel: &CStr = c"Snippet.OptLevel";
pub const NVSDK_NGX_Parameter_IsDevSnippetBranch: &CStr = c"Snippet.IsDevBranch";
pub const NVSDK_NGX_Parameter_SuperSampling_ScaleFactor: &CStr = c"SuperSampling.ScaleFactor";
pub const NVSDK_NGX_Parameter_ImageSignalProcessing_ScaleFactor: &CStr = c"ImageSignalProcessing.ScaleFactor";
pub const NVSDK_NGX_Parameter_SuperSampling_Available: &CStr = c"SuperSampling.Available";
pub const NVSDK_NGX_Parameter_InPainting_Available: &CStr = c"InPainting.Available";
pub const NVSDK_NGX_Parameter_ImageSuperResolution_Available: &CStr = c"ImageSuperResolution.Available";
pub const NVSDK_NGX_Parameter_SlowMotion_Available: &CStr = c"SlowMotion.Available";
pub const NVSDK_NGX_Parameter_VideoSuperResolution_Available: &CStr = c"VideoSuperResolution.Available";
pub const NVSDK_NGX_Parameter_ImageSignalProcessing_Available: &CStr = c"ImageSignalProcessing.Available";
pub const NVSDK_NGX_Parameter_DeepResolve_Available: &CStr = c"DeepResolve.Available";
pub const NVSDK_NGX_Parameter_SuperSampling_NeedsUpdatedDriver: &CStr = c"SuperSampling.NeedsUpdatedDriver";
pub const NVSDK_NGX_Parameter_InPainting_NeedsUpdatedDriver: &CStr = c"InPainting.NeedsUpdatedDriver";
pub const NVSDK_NGX_Parameter_ImageSuperResolution_NeedsUpdatedDriver: &CStr = c"ImageSuperResolution.NeedsUpdatedDriver";
pub const NVSDK_NGX_Parameter_SlowMotion_NeedsUpdatedDriver: &CStr = c"SlowMotion.NeedsUpdatedDriver";
pub const NVSDK_NGX_Parameter_VideoSuperResolution_NeedsUpdatedDriver: &CStr = c"VideoSuperResolution.NeedsUpdatedDriver";
pub const NVSDK_NGX_Parameter_ImageSignalProcessing_NeedsUpdatedDriver: &CStr = c"ImageSignalProcessing.NeedsUpdatedDriver";
pub const NVSDK_NGX_Parameter_DeepResolve_NeedsUpdatedDriver: &CStr = c"DeepResolve.NeedsUpdatedDriver";
pub const NVSDK_NGX_Parameter_FrameInterpolation_NeedsUpdatedDriver: &CStr = c"FrameInterpolation.NeedsUpdatedDriver";
pub const NVSDK_NGX_Parameter_SuperSampling_MinDriverVersionMajor: &CStr = c"SuperSampling.MinDriverVersionMajor";
pub const NVSDK_NGX_Parameter_InPainting_MinDriverVersionMajor: &CStr = c"InPainting.MinDriverVersionMajor";
pub const NVSDK_NGX_Parameter_ImageSuperResolution_MinDriverVersionMajor: &CStr = c"ImageSuperResolution.MinDriverVersionMajor";
pub const NVSDK_NGX_Parameter_SlowMotion_MinDriverVersionMajor: &CStr = c"SlowMotion.MinDriverVersionMajor";
pub const NVSDK_NGX_Parameter_VideoSuperResolution_MinDriverVersionMajor: &CStr = c"VideoSuperResolution.MinDriverVersionMajor";
pub const NVSDK_NGX_Parameter_ImageSignalProcessing_MinDriverVersionMajor: &CStr = c"ImageSignalProcessing.MinDriverVersionMajor";
pub const NVSDK_NGX_Parameter_DeepResolve_MinDriverVersionMajor: &CStr = c"DeepResolve.MinDriverVersionMajor";
pub const NVSDK_NGX_Parameter_FrameInterpolation_MinDriverVersionMajor: &CStr = c"FrameInterpolation.MinDriverVersionMajor";
pub const NVSDK_NGX_Parameter_SuperSampling_MinDriverVersionMinor: &CStr = c"SuperSampling.MinDriverVersionMinor";
pub const NVSDK_NGX_Parameter_InPainting_MinDriverVersionMinor: &CStr = c"InPainting.MinDriverVersionMinor";
pub const NVSDK_NGX_Parameter_ImageSuperResolution_MinDriverVersionMinor: &CStr = c"ImageSuperResolution.MinDriverVersionMinor";
pub const NVSDK_NGX_Parameter_SlowMotion_MinDriverVersionMinor: &CStr = c"SlowMotion.MinDriverVersionMinor";
pub const NVSDK_NGX_Parameter_VideoSuperResolution_MinDriverVersionMinor: &CStr = c"VideoSuperResolution.MinDriverVersionMinor";
pub const NVSDK_NGX_Parameter_ImageSignalProcessing_MinDriverVersionMinor: &CStr = c"ImageSignalProcessing.MinDriverVersionMinor";
pub const NVSDK_NGX_Parameter_DeepResolve_MinDriverVersionMinor: &CStr = c"DeepResolve.MinDriverVersionMinor";
pub const NVSDK_NGX_Parameter_SuperSampling_FeatureInitResult: &CStr = c"SuperSampling.FeatureInitResult";
pub const NVSDK_NGX_Parameter_InPainting_FeatureInitResult: &CStr = c"InPainting.FeatureInitResult";
pub const NVSDK_NGX_Parameter_ImageSuperResolution_FeatureInitResult: &CStr = c"ImageSuperResolution.FeatureInitResult";
pub const NVSDK_NGX_Parameter_SlowMotion_FeatureInitResult: &CStr = c"SlowMotion.FeatureInitResult";
pub const NVSDK_NGX_Parameter_VideoSuperResolution_FeatureInitResult: &CStr = c"VideoSuperResolution.FeatureInitResult";
pub const NVSDK_NGX_Parameter_ImageSignalProcessing_FeatureInitResult: &CStr = c"ImageSignalProcessing.FeatureInitResult";
pub const NVSDK_NGX_Parameter_DeepResolve_FeatureInitResult: &CStr = c"DeepResolve.FeatureInitResult";
pub const NVSDK_NGX_Parameter_FrameInterpolation_FeatureInitResult: &CStr = c"FrameInterpolation.FeatureInitResult";
pub const NVSDK_NGX_Parameter_ImageSuperResolution_ScaleFactor_2_1: &CStr = c"ImageSuperResolution.ScaleFactor.2.1";
pub const NVSDK_NGX_Parameter_ImageSuperResolution_ScaleFactor_3_1: &CStr = c"ImageSuperResolution.ScaleFactor.3.1";
pub const NVSDK_NGX_Parameter_ImageSuperResolution_ScaleFactor_3_2: &CStr = c"ImageSuperResolution.ScaleFactor.3.2";
pub const NVSDK_NGX_Parameter_ImageSuperResolution_ScaleFactor_4_3: &CStr = c"ImageSuperResolution.ScaleFactor.4.3";
pub const NVSDK_NGX_Parameter_NumFrames: &CStr = c"NumFrames";
pub const NVSDK_NGX_Parameter_Scale: &CStr = c"Scale";
pub const NVSDK_NGX_Parameter_Width: &CStr = c"Width";
pub const NVSDK_NGX_Parameter_Height: &CStr = c"Height";
pub const NVSDK_NGX_Parameter_OutWidth: &CStr = c"OutWidth";
pub const NVSDK_NGX_Parameter_OutHeight: &CStr = c"OutHeight";
pub const NVSDK_NGX_Parameter_Sharpness: &CStr = c"Sharpness";
pub const NVSDK_NGX_Parameter_Scratch: &CStr = c"Scratch";
pub const NVSDK_NGX_Parameter_Scratch_SizeInBytes: &CStr = c"Scratch.SizeInBytes";
pub const NVSDK_NGX_Parameter_Input1: &CStr = c"Input1";
pub const NVSDK_NGX_Parameter_Input1_Format: &CStr = c"Input1.Format";
pub const NVSDK_NGX_Parameter_Input1_SizeInBytes: &CStr = c"Input1.SizeInBytes";
pub const NVSDK_NGX_Parameter_Input2: &CStr = c"Input2";
pub const NVSDK_NGX_Parameter_Input2_Format: &CStr = c"Input2.Format";
pub const NVSDK_NGX_Parameter_Input2_SizeInBytes: &CStr = c"Input2.SizeInBytes";
pub const NVSDK_NGX_Parameter_Color: &CStr = c"Color";
pub const NVSDK_NGX_Parameter_Color_Format: &CStr = c"Color.Format";
pub const NVSDK_NGX_Parameter_Color_SizeInBytes: &CStr = c"Color.SizeInBytes";
pub const NVSDK_NGX_Parameter_FI_Color1: &CStr = c"Color1";
pub const NVSDK_NGX_Parameter_FI_Color2: &CStr = c"Color2";
pub const NVSDK_NGX_Parameter_Albedo: &CStr = c"Albedo";
pub const NVSDK_NGX_Parameter_Output: &CStr = c"Output";
pub const NVSDK_NGX_Parameter_Output_Format: &CStr = c"Output.Format";
pub const NVSDK_NGX_Parameter_Output_SizeInBytes: &CStr = c"Output.SizeInBytes";
pub const NVSDK_NGX_Parameter_FI_Output1: &CStr = c"Output1";
pub const NVSDK_NGX_Parameter_FI_Output2: &CStr = c"Output2";
pub const NVSDK_NGX_Parameter_FI_Output3: &CStr = c"Output3";
pub const NVSDK_NGX_Parameter_Reset: &CStr = c"Reset";
pub const NVSDK_NGX_Parameter_BlendFactor: &CStr = c"BlendFactor";
pub const NVSDK_NGX_Parameter_MotionVectors: &CStr = c"MotionVectors";
pub const NVSDK_NGX_Parameter_FI_MotionVectors1: &CStr = c"MotionVectors1";
pub const NVSDK_NGX_Parameter_FI_MotionVectors2: &CStr = c"MotionVectors2";
pub const NVSDK_NGX_Parameter_Rect_X: &CStr = c"Rect.X";
pub const NVSDK_NGX_Parameter_Rect_Y: &CStr = c"Rect.Y";
pub const NVSDK_NGX_Parameter_Rect_W: &CStr = c"Rect.W";
pub const NVSDK_NGX_Parameter_Rect_H: &CStr = c"Rect.H";
pub const NVSDK_NGX_Parameter_OutRect_X: &CStr = c"OutRect.X";
pub const NVSDK_NGX_Parameter_OutRect_Y: &CStr = c"OutRect.Y";
pub const NVSDK_NGX_Parameter_OutRect_W: &CStr = c"OutRect.W";
pub const NVSDK_NGX_Parameter_OutRect_H: &CStr = c"OutRect.H";
pub const NVSDK_NGX_Parameter_MV_Scale_X: &CStr = c"MV.Scale.X";
pub const NVSDK_NGX_Parameter_MV_Scale_Y: &CStr = c"MV.Scale.Y";
pub const NVSDK_NGX_Parameter_Model: &CStr = c"Model";
pub const NVSDK_NGX_Parameter_Format: &CStr = c"Format";
pub const NVSDK_NGX_Parameter_SizeInBytes: &CStr = c"SizeInBytes";
pub const NVSDK_NGX_Parameter_ResourceAllocCallback: &CStr = c"ResourceAllocCallback";
pub const NVSDK_NGX_Parameter_BufferAllocCallback: &CStr = c"BufferAllocCallback";
pub const NVSDK_NGX_Parameter_Tex2DAllocCallback: &CStr = c"Tex2DAllocCallback";
pub const NVSDK_NGX_Parameter_ResourceReleaseCallback: &CStr = c"ResourceReleaseCallback";
pub const NVSDK_NGX_Parameter_CreationNodeMask: &CStr = c"CreationNodeMask";
pub const NVSDK_NGX_Parameter_VisibilityNodeMask: &CStr = c"VisibilityNodeMask";
pub const NVSDK_NGX_Parameter_MV_Offset_X: &CStr = c"MV.Offset.X";
pub const NVSDK_NGX_Parameter_MV_Offset_Y: &CStr = c"MV.Offset.Y";
pub const NVSDK_NGX_Parameter_Hint_UseFireflySwatter: &CStr = c"Hint.UseFireflySwatter";
pub const NVSDK_NGX_Parameter_Resource_Width: &CStr = c"ResourceWidth";
pub const NVSDK_NGX_Parameter_Resource_Height: &CStr = c"ResourceHeight";
pub const NVSDK_NGX_Parameter_Resource_OutWidth: &CStr = c"ResourceOutWidth";
pub const NVSDK_NGX_Parameter_Resource_OutHeight: &CStr = c"ResourceOutHeight";
pub const NVSDK_NGX_Parameter_Depth: &CStr = c"Depth";
pub const NVSDK_NGX_Parameter_FI_Depth1: &CStr = c"Depth1";
pub const NVSDK_NGX_Parameter_FI_Depth2: &CStr = c"Depth2";
pub const NVSDK_NGX_Parameter_DLSSOptimalSettingsCallback: &CStr = c"DLSSOptimalSettingsCallback";
pub const NVSDK_NGX_Parameter_DLSSGetStatsCallback: &CStr = c"DLSSGetStatsCallback";
pub const NVSDK_NGX_Parameter_PerfQualityValue: &CStr = c"PerfQualityValue";
pub const NVSDK_NGX_Parameter_RTXValue: &CStr = c"RTXValue";
pub const NVSDK_NGX_Parameter_DLSSMode: &CStr = c"DLSSMode";
pub const NVSDK_NGX_Parameter_FI_Mode: &CStr = c"FIMode";
pub const NVSDK_NGX_Parameter_FI_OF_Preset: &CStr = c"FIOFPreset";
pub const NVSDK_NGX_Parameter_FI_OF_GridSize: &CStr = c"FIOFGridSize";
pub const NVSDK_NGX_Parameter_Jitter_Offset_X: &CStr = c"Jitter.Offset.X";
pub const NVSDK_NGX_Parameter_Jitter_Offset_Y: &CStr = c"Jitter.Offset.Y";
pub const NVSDK_NGX_Parameter_Denoise: &CStr = c"Denoise";
pub const NVSDK_NGX_Parameter_TransparencyMask: &CStr = c"TransparencyMask";
pub const NVSDK_NGX_Parameter_ExposureTexture: &CStr = c"ExposureTexture";
pub const NVSDK_NGX_Parameter_DLSS_Feature_Create_Flags: &CStr = c"DLSS.Feature.Create.Flags";
pub const NVSDK_NGX_Parameter_DLSS_Checkerboard_Jitter_Hack: &CStr = c"DLSS.Checkerboard.Jitter.Hack";
pub const NVSDK_NGX_Parameter_GBuffer_Normals: &CStr = c"GBuffer.Normals";
pub const NVSDK_NGX_Parameter_GBuffer_Albedo: &CStr = c"GBuffer.Albedo";
pub const NVSDK_NGX_Parameter_GBuffer_Roughness: &CStr = c"GBuffer.Roughness";
pub const NVSDK_NGX_Parameter_GBuffer_DiffuseAlbedo: &CStr = c"GBuffer.DiffuseAlbedo";
pub const NVSDK_NGX_Parameter_GBuffer_SpecularAlbedo: &CStr = c"GBuffer.SpecularAlbedo";
pub const NVSDK_NGX_Parameter_GBuffer_IndirectAlbedo: &CStr = c"GBuffer.IndirectAlbedo";
pub const NVSDK_NGX_Parameter_GBuffer_SpecularMvec: &CStr = c"GBuffer.SpecularMvec";
pub const NVSDK_NGX_Parameter_GBuffer_DisocclusionMask: &CStr = c"GBuffer.DisocclusionMask";
pub const NVSDK_NGX_Parameter_GBuffer_Metallic: &CStr = c"GBuffer.Metallic";
pub const NVSDK_NGX_Parameter_GBuffer_Specular: &CStr = c"GBuffer.Specular";
pub const NVSDK_NGX_Parameter_GBuffer_Subsurface: &CStr = c"GBuffer.Subsurface";
pub const NVSDK_NGX_Parameter_GBuffer_ShadingModelId: &CStr = c"GBuffer.ShadingModelId";
pub const NVSDK_NGX_Parameter_GBuffer_MaterialId: &CStr = c"GBuffer.MaterialId";
pub const NVSDK_NGX_Parameter_GBuffer_Atrrib_8: &CStr = c"GBuffer.Attrib.8";
pub const NVSDK_NGX_Parameter_GBuffer_Atrrib_9: &CStr = c"GBuffer.Attrib.9";
pub const NVSDK_NGX_Parameter_GBuffer_Atrrib_10: &CStr = c"GBuffer.Attrib.10";
pub const NVSDK_NGX_Parameter_GBuffer_Atrrib_11: &CStr = c"GBuffer.Attrib.11";
pub const NVSDK_NGX_Parameter_GBuffer_Atrrib_12: &CStr = c"GBuffer.Attrib.12";
pub const NVSDK_NGX_Parameter_GBuffer_Atrrib_13: &CStr = c"GBuffer.Attrib.13";
pub const NVSDK_NGX_Parameter_GBuffer_Atrrib_14: &CStr = c"GBuffer.Attrib.14";
pub const NVSDK_NGX_Parameter_GBuffer_Atrrib_15: &CStr = c"GBuffer.Attrib.15";
pub const NVSDK_NGX_Parameter_TonemapperType: &CStr = c"TonemapperType";
pub const NVSDK_NGX_Parameter_FreeMemOnReleaseFeature: &CStr = c"FreeMemOnReleaseFeature";
pub const NVSDK_NGX_Parameter_MotionVectors3D: &CStr = c"MotionVectors3D";
pub const NVSDK_NGX_Parameter_IsParticleMask: &CStr = c"IsParticleMask";
pub const NVSDK_NGX_Parameter_AnimatedTextureMask: &CStr = c"AnimatedTextureMask";
pub const NVSDK_NGX_Parameter_DepthHighRes: &CStr = c"DepthHighRes";
pub const NVSDK_NGX_Parameter_Position_ViewSpace: &CStr = c"Position.ViewSpace";
pub const NVSDK_NGX_Parameter_FrameTimeDeltaInMsec: &CStr = c"FrameTimeDeltaInMsec";
pub const NVSDK_NGX_Parameter_RayTracingHitDistance: &CStr = c"RayTracingHitDistance";
pub const NVSDK_NGX_Parameter_MotionVectorsReflection: &CStr = c"MotionVectorsReflection";
pub const NVSDK_NGX_Parameter_DLSS_Enable_Output_Subrects: &CStr = c"DLSS.Enable.Output.Subrects";
pub const NVSDK_NGX_Parameter_DLSS_Input_Color_Subrect_Base_X: &CStr = c"DLSS.Input.Color.Subrect.Base.X";
pub const NVSDK_NGX_Parameter_DLSS_Input_Color_Subrect_Base_Y: &CStr = c"DLSS.Input.Color.Subrect.Base.Y";
pub const NVSDK_NGX_Parameter_DLSS_Input_Depth_Subrect_Base_X: &CStr = c"DLSS.Input.Depth.Subrect.Base.X";
pub const NVSDK_NGX_Parameter_DLSS_Input_Depth_Subrect_Base_Y: &CStr = c"DLSS.Input.Depth.Subrect.Base.Y";
pub const NVSDK_NGX_Parameter_DLSS_Input_MV_SubrectBase_X: &CStr = c"DLSS.Input.MV.Subrect.Base.X";
pub const NVSDK_NGX_Parameter_DLSS_Input_MV_SubrectBase_Y: &CStr = c"DLSS.Input.MV.Subrect.Base.Y";
pub const NVSDK_NGX_Parameter_DLSS_Input_Translucency_SubrectBase_X: &CStr = c"DLSS.Input.Translucency.Subrect.Base.X";
pub const NVSDK_NGX_Parameter_DLSS_Input_Translucency_SubrectBase_Y: &CStr = c"DLSS.Input.Translucency.Subrect.Base.Y";
pub const NVSDK_NGX_Parameter_DLSS_Output_Subrect_Base_X: &CStr = c"DLSS.Output.Subrect.Base.X";
pub const NVSDK_NGX_Parameter_DLSS_Output_Subrect_Base_Y: &CStr = c"DLSS.Output.Subrect.Base.Y";
pub const NVSDK_NGX_Parameter_DLSS_Render_Subrect_Dimensions_Width: &CStr = c"DLSS.Render.Subrect.Dimensions.Width";
pub const NVSDK_NGX_Parameter_DLSS_Render_Subrect_Dimensions_Height: &CStr = c"DLSS.Render.Subrect.Dimensions.Height";
pub const NVSDK_NGX_Parameter_DLSS_Pre_Exposure: &CStr = c"DLSS.Pre.Exposure";
pub const NVSDK_NGX_Parameter_DLSS_Exposure_Scale: &CStr = c"DLSS.Exposure.Scale";
pub const NVSDK_NGX_Parameter_DLSS_Input_Bias_Current_Color_Mask: &CStr = c"DLSS.Input.Bias.Current.Color.Mask";
pub const NVSDK_NGX_Parameter_DLSS_Input_Bias_Current_Color_SubrectBase_X: &CStr = c"DLSS.Input.Bias.Current.Color.Subrect.Base.X";
pub const NVSDK_NGX_Parameter_DLSS_Input_Bias_Current_Color_SubrectBase_Y: &CStr = c"DLSS.Input.Bias.Current.Color.Subrect.Base.Y";
pub const NVSDK_NGX_Parameter_DLSS_Indicator_Invert_Y_Axis: &CStr = c"DLSS.Indicator.Invert.Y.Axis";
pub const NVSDK_NGX_Parameter_DLSS_Indicator_Invert_X_Axis: &CStr = c"DLSS.Indicator.Invert.X.Axis";
pub const NVSDK_NGX_Parameter_DLSS_Overlay_Debug_Layer: &CStr = c"DLSS.Overlay.Debug.Layer";
pub const NVSDK_NGX_Parameter_DLSS_Overlay_Full_Screen: &CStr = c"DLSS.Overlay.Full.Screen";
pub const NVSDK_NGX_Parameter_DLSS_Overlay_Show_Nans: &CStr = c"DLSS.Overlay.Show.Nans";
pub const NVSDK_NGX_Parameter_DLSS_Overlay_Jitter_Debug: &CStr = c"DLSS.Overlay.Jitter.Debug";
pub const NVSDK_NGX_Parameter_DLSS_INV_VIEW_PROJECTION_MATRIX: &CStr = c"InvViewProjectionMatrix";
pub const NVSDK_NGX_Parameter_DLSS_CLIP_TO_PREV_CLIP_MATRIX: &CStr = c"ClipToPrevClipMatrix";
pub const NVSDK_NGX_Parameter_DLSS_TransparencyLayer: &CStr = c"DLSS.TransparencyLayer";
pub const NVSDK_NGX_Parameter_DLSS_TransparencyLayer_Subrect_Base_X: &CStr = c"DLSS.TransparencyLayer.Subrect.Base.X";
pub const NVSDK_NGX_Parameter_DLSS_TransparencyLayer_Subrect_Base_Y: &CStr = c"DLSS.TransparencyLayer.Subrect.Base.Y";
pub const NVSDK_NGX_Parameter_DLSS_TransparencyLayerOpacity: &CStr = c"DLSS.TransparencyLayerOpacity";
pub const NVSDK_NGX_Parameter_DLSS_TransparencyLayerOpacity_Subrect_Base_X: &CStr = c"DLSS.TransparencyLayerOpacity.Subrect.Base.X";
pub const NVSDK_NGX_Parameter_DLSS_TransparencyLayerOpacity_Subrect_Base_Y: &CStr = c"DLSS.TransparencyLayerOpacity.Subrect.Base.Y";
pub const NVSDK_NGX_Parameter_DLSS_TransparencyLayerMvecs: &CStr = c"DLSS.TransparencyLayerMvecs";
pub const NVSDK_NGX_Parameter_DLSS_TransparencyLayerMvecs_Subrect_Base_X: &CStr = c"DLSS.TransparencyLayerMvecs.Subrect.Base.X";
pub const NVSDK_NGX_Parameter_DLSS_TransparencyLayerMvecs_Subrect_Base_Y: &CStr = c"DLSS.TransparencyLayerMvecs.Subrect.Base.Y";
pub const NVSDK_NGX_Parameter_DLSS_DisocclusionMask: &CStr = c"DLSS.DisocclusionMask";
pub const NVSDK_NGX_Parameter_DLSS_DisocclusionMask_Subrect_Base_X: &CStr = c"DLSS.DisocclusionMask.Subrect.Base.X";
pub const NVSDK_NGX_Parameter_DLSS_DisocclusionMask_Subrect_Base_Y: &CStr = c"DLSS.DisocclusionMask.Subrect.Base.Y";
pub const NVSDK_NGX_Parameter_DLSS_ResponsivityMask: &CStr = c"DLSS.ResponsivityMask";
pub const NVSDK_NGX_Parameter_DLSS_ResponsivityMask_Subrect_Base_X: &CStr = c"DLSS.ResponsivityMask.Subrect.Base.X";
pub const NVSDK_NGX_Parameter_DLSS_ResponsivityMask_Subrect_Base_Y: &CStr = c"DLSS.ResponsivityMask.Subrect.Base.Y";
pub const NVSDK_NGX_Parameter_DLSS_Get_Dynamic_Max_Render_Width: &CStr = c"DLSS.Get.Dynamic.Max.Render.Width";
pub const NVSDK_NGX_Parameter_DLSS_Get_Dynamic_Max_Render_Height: &CStr = c"DLSS.Get.Dynamic.Max.Render.Height";
pub const NVSDK_NGX_Parameter_DLSS_Get_Dynamic_Min_Render_Width: &CStr = c"DLSS.Get.Dynamic.Min.Render.Width";
pub const NVSDK_NGX_Parameter_DLSS_Get_Dynamic_Min_Render_Height: &CStr = c"DLSS.Get.Dynamic.Min.Render.Height";
pub const NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_DLAA: &CStr = c"DLSS.Hint.Render.Preset.DLAA";
pub const NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_Quality: &CStr = c"DLSS.Hint.Render.Preset.Quality";
pub const NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_Balanced: &CStr = c"DLSS.Hint.Render.Preset.Balanced";
pub const NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_Performance: &CStr = c"DLSS.Hint.Render.Preset.Performance";
pub const NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_UltraPerformance: &CStr = c"DLSS.Hint.Render.Preset.UltraPerformance";
pub const NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_UltraQuality: &CStr = c"DLSS.Hint.Render.Preset.UltraQuality";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OptimalSettings {
    pub render_width: u32,
    pub render_height: u32,
    pub render_max_width: u32,
    pub render_max_height: u32,
    pub render_min_width: u32,
    pub render_min_height: u32,
    pub sharpness: f32,
}

/// `NGX_DLSS_GET_OPTIMAL_SETTINGS`; `params` must come from `GetCapabilityParameters`.
pub unsafe fn get_optimal_settings(
    params: *mut NVSDK_NGX_Parameter,
    display_width: u32,
    display_height: u32,
    quality: NVSDK_NGX_PerfQuality_Value,
) -> Result<OptimalSettings, NgxResult> {
    unsafe {
        let mut callback: *mut c_void = null_mut();
        NVSDK_NGX_Parameter_GetVoidPointer(params, NVSDK_NGX_Parameter_DLSSOptimalSettingsCallback.as_ptr(), &mut callback);
        if callback.is_null() {
            return Err(NVSDK_NGX_Result::FAIL_OutOfDate);
        }
        NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_Parameter_Width.as_ptr(), display_width);
        NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_Parameter_Height.as_ptr(), display_height);
        NVSDK_NGX_Parameter_SetI(params, NVSDK_NGX_Parameter_PerfQualityValue.as_ptr(), quality.0);
        NVSDK_NGX_Parameter_SetI(params, NVSDK_NGX_Parameter_RTXValue.as_ptr(), 0);

        let callback: unsafe extern "C" fn(*mut NVSDK_NGX_Parameter) -> NVSDK_NGX_Result = std::mem::transmute(callback);
        let result = callback(params);
        if result.is_err() {
            return Err(result);
        }

        let mut settings = OptimalSettings::default();
        NVSDK_NGX_Parameter_GetUI(params, NVSDK_NGX_Parameter_OutWidth.as_ptr(), &mut settings.render_width);
        NVSDK_NGX_Parameter_GetUI(params, NVSDK_NGX_Parameter_OutHeight.as_ptr(), &mut settings.render_height);
        // Older DLSS DLLs leave the dynamic range unset, so it defaults to the optimal size.
        settings.render_max_width = settings.render_width;
        settings.render_max_height = settings.render_height;
        settings.render_min_width = settings.render_width;
        settings.render_min_height = settings.render_height;
        NVSDK_NGX_Parameter_GetUI(params, NVSDK_NGX_Parameter_DLSS_Get_Dynamic_Max_Render_Width.as_ptr(), &mut settings.render_max_width);
        NVSDK_NGX_Parameter_GetUI(params, NVSDK_NGX_Parameter_DLSS_Get_Dynamic_Max_Render_Height.as_ptr(), &mut settings.render_max_height);
        NVSDK_NGX_Parameter_GetUI(params, NVSDK_NGX_Parameter_DLSS_Get_Dynamic_Min_Render_Width.as_ptr(), &mut settings.render_min_width);
        NVSDK_NGX_Parameter_GetUI(params, NVSDK_NGX_Parameter_DLSS_Get_Dynamic_Min_Render_Height.as_ptr(), &mut settings.render_min_height);
        NVSDK_NGX_Parameter_GetF(params, NVSDK_NGX_Parameter_Sharpness.as_ptr(), &mut settings.sharpness);
        Ok(settings)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DlssStats {
    pub vram_allocated_bytes: u64,
    pub opt_level: u32,
    pub is_dev_snippet_branch: u32,
}

/// `NGX_DLSS_GET_STATS_2`; `params` must come from `GetCapabilityParameters`.
pub unsafe fn get_stats(params: *mut NVSDK_NGX_Parameter) -> Result<DlssStats, NgxResult> {
    unsafe {
        let mut callback: *mut c_void = null_mut();
        NVSDK_NGX_Parameter_GetVoidPointer(params, NVSDK_NGX_Parameter_DLSSGetStatsCallback.as_ptr(), &mut callback);
        if callback.is_null() {
            return Err(NVSDK_NGX_Result::FAIL_OutOfDate);
        }
        let callback: unsafe extern "C" fn(*mut NVSDK_NGX_Parameter) -> NVSDK_NGX_Result = std::mem::transmute(callback);
        let result = callback(params);
        if result.is_err() {
            return Err(result);
        }

        let mut stats = DlssStats::default();
        NVSDK_NGX_Parameter_GetULL(params, NVSDK_NGX_Parameter_SizeInBytes.as_ptr(), &mut stats.vram_allocated_bytes);
        NVSDK_NGX_Parameter_GetUI(params, NVSDK_NGX_EParameter_OptLevel.as_ptr(), &mut stats.opt_level);
        NVSDK_NGX_Parameter_GetUI(params, NVSDK_NGX_EParameter_IsDevSnippetBranch.as_ptr(), &mut stats.is_dev_snippet_branch);
        Ok(stats)
    }
}

/// `NVSDK_NGX_DLSS_Create_Params` plus a render preset hint per quality slot.
#[derive(Clone, Copy, Debug, Default)]
pub struct DlssCreateParams {
    pub width: u32,
    pub height: u32,
    pub target_width: u32,
    pub target_height: u32,
    pub perf_quality: NVSDK_NGX_PerfQuality_Value,
    pub feature_create_flags: NVSDK_NGX_DLSS_Feature_Flags,
    pub enable_output_subrects: bool,
    pub preset_dlaa: NVSDK_NGX_DLSS_Hint_Render_Preset,
    pub preset_quality: NVSDK_NGX_DLSS_Hint_Render_Preset,
    pub preset_balanced: NVSDK_NGX_DLSS_Hint_Render_Preset,
    pub preset_performance: NVSDK_NGX_DLSS_Hint_Render_Preset,
    pub preset_ultra_performance: NVSDK_NGX_DLSS_Hint_Render_Preset,
    pub preset_ultra_quality: NVSDK_NGX_DLSS_Hint_Render_Preset,
}

/// `NGX_D3D11_CREATE_DLSS_EXT` plus preset hints and `FreeMemOnReleaseFeature = 1`.
pub unsafe fn create_dlss_ext(
    context: *mut c_void,
    params: *mut NVSDK_NGX_Parameter,
    create: &DlssCreateParams,
) -> Result<*mut NVSDK_NGX_Handle, NgxResult> {
    unsafe {
        NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_Parameter_Width.as_ptr(), create.width);
        NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_Parameter_Height.as_ptr(), create.height);
        NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_Parameter_OutWidth.as_ptr(), create.target_width);
        NVSDK_NGX_Parameter_SetUI(params, NVSDK_NGX_Parameter_OutHeight.as_ptr(), create.target_height);
        NVSDK_NGX_Parameter_SetI(params, NVSDK_NGX_Parameter_PerfQualityValue.as_ptr(), create.perf_quality.0);
        NVSDK_NGX_Parameter_SetI(params, NVSDK_NGX_Parameter_DLSS_Feature_Create_Flags.as_ptr(), create.feature_create_flags.0);
        NVSDK_NGX_Parameter_SetI(params, NVSDK_NGX_Parameter_DLSS_Enable_Output_Subrects.as_ptr(), create.enable_output_subrects as i32);
        let presets = [
            (NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_DLAA, create.preset_dlaa),
            (NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_Quality, create.preset_quality),
            (NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_Balanced, create.preset_balanced),
            (NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_Performance, create.preset_performance),
            (NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_UltraPerformance, create.preset_ultra_performance),
            (NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_UltraQuality, create.preset_ultra_quality),
        ];
        for (name, preset) in presets {
            NVSDK_NGX_Parameter_SetUI(params, name.as_ptr(), preset.0 as u32);
        }
        NVSDK_NGX_Parameter_SetI(params, NVSDK_NGX_Parameter_FreeMemOnReleaseFeature.as_ptr(), 1);

        let mut handle: *mut NVSDK_NGX_Handle = null_mut();
        let result = NVSDK_NGX_D3D11_CreateFeature(context, NVSDK_NGX_Feature::SuperSampling, params, &mut handle);
        if result.is_ok() { Ok(handle) } else { Err(result) }
    }
}

/// `NVSDK_NGX_D3D11_DLSS_Eval_Params` with `Feature` flattened; resources are `ID3D11Resource*`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DlssEvalParams {
    pub color: *mut c_void,
    pub output: *mut c_void,
    pub sharpness: f32,
    pub depth: *mut c_void,
    pub motion_vectors: *mut c_void,
    pub jitter_offset_x: f32,
    pub jitter_offset_y: f32,
    pub render_subrect_dimensions: NVSDK_NGX_Dimensions,
    pub reset: i32,
    pub mv_scale_x: f32,
    pub mv_scale_y: f32,
    pub transparency_mask: *mut c_void,
    pub exposure_texture: *mut c_void,
    pub bias_current_color_mask: *mut c_void,
    pub color_subrect_base: NVSDK_NGX_Coordinates,
    pub depth_subrect_base: NVSDK_NGX_Coordinates,
    pub mv_subrect_base: NVSDK_NGX_Coordinates,
    pub translucency_subrect_base: NVSDK_NGX_Coordinates,
    pub bias_current_color_subrect_base: NVSDK_NGX_Coordinates,
    pub output_subrect_base: NVSDK_NGX_Coordinates,
    pub pre_exposure: f32,
    pub exposure_scale: f32,
    pub indicator_invert_x_axis: i32,
    pub indicator_invert_y_axis: i32,
    pub gbuffer: [*mut c_void; NVSDK_NGX_GBUFFERTYPE_NUM],
    pub tone_mapper_type: NVSDK_NGX_ToneMapperType,
    pub motion_vectors_3d: *mut c_void,
    pub is_particle_mask: *mut c_void,
    pub animated_texture_mask: *mut c_void,
    pub depth_high_res: *mut c_void,
    pub position_view_space: *mut c_void,
    pub frame_time_delta_in_msec: f32,
    pub ray_tracing_hit_distance: *mut c_void,
    pub motion_vectors_reflections: *mut c_void,
}

impl Default for DlssEvalParams {
    fn default() -> Self {
        // SAFETY: every field is a raw pointer, integer, float or integer newtype.
        unsafe { std::mem::zeroed() }
    }
}

/// `NGX_D3D11_EVALUATE_DLSS_EXT`: writes every key the C helper does, nulls and zeros included.
pub unsafe fn evaluate_dlss_ext(
    context: *mut c_void,
    handle: *mut NVSDK_NGX_Handle,
    params: *mut NVSDK_NGX_Parameter,
    eval: &DlssEvalParams,
) -> NgxResult {
    let one_if_zero = |value: f32| if value == 0.0 { 1.0 } else { value };
    unsafe {
        let set_resource = |name: &CStr, value: *mut c_void| NVSDK_NGX_Parameter_SetD3d11Resource(params, name.as_ptr(), value);
        let set_f = |name: &CStr, value: f32| NVSDK_NGX_Parameter_SetF(params, name.as_ptr(), value);
        let set_i = |name: &CStr, value: i32| NVSDK_NGX_Parameter_SetI(params, name.as_ptr(), value);
        let set_ui = |name: &CStr, value: u32| NVSDK_NGX_Parameter_SetUI(params, name.as_ptr(), value);

        set_resource(NVSDK_NGX_Parameter_Color, eval.color);
        set_resource(NVSDK_NGX_Parameter_Output, eval.output);
        set_resource(NVSDK_NGX_Parameter_Depth, eval.depth);
        set_resource(NVSDK_NGX_Parameter_MotionVectors, eval.motion_vectors);
        set_f(NVSDK_NGX_Parameter_Jitter_Offset_X, eval.jitter_offset_x);
        set_f(NVSDK_NGX_Parameter_Jitter_Offset_Y, eval.jitter_offset_y);
        set_f(NVSDK_NGX_Parameter_Sharpness, eval.sharpness);
        set_i(NVSDK_NGX_Parameter_Reset, eval.reset);
        set_f(NVSDK_NGX_Parameter_MV_Scale_X, one_if_zero(eval.mv_scale_x));
        set_f(NVSDK_NGX_Parameter_MV_Scale_Y, one_if_zero(eval.mv_scale_y));
        set_resource(NVSDK_NGX_Parameter_TransparencyMask, eval.transparency_mask);
        set_resource(NVSDK_NGX_Parameter_ExposureTexture, eval.exposure_texture);
        set_resource(NVSDK_NGX_Parameter_DLSS_Input_Bias_Current_Color_Mask, eval.bias_current_color_mask);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Albedo, eval.gbuffer[NVSDK_NGX_GBufferType::ALBEDO.0 as usize]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Roughness, eval.gbuffer[NVSDK_NGX_GBufferType::ROUGHNESS.0 as usize]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Metallic, eval.gbuffer[NVSDK_NGX_GBufferType::METALLIC.0 as usize]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Specular, eval.gbuffer[NVSDK_NGX_GBufferType::SPECULAR.0 as usize]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Subsurface, eval.gbuffer[NVSDK_NGX_GBufferType::SUBSURFACE.0 as usize]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Normals, eval.gbuffer[NVSDK_NGX_GBufferType::NORMALS.0 as usize]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_ShadingModelId, eval.gbuffer[NVSDK_NGX_GBufferType::SHADINGMODELID.0 as usize]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_MaterialId, eval.gbuffer[NVSDK_NGX_GBufferType::MATERIALID.0 as usize]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Atrrib_8, eval.gbuffer[8]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Atrrib_9, eval.gbuffer[9]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Atrrib_10, eval.gbuffer[10]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Atrrib_11, eval.gbuffer[11]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Atrrib_12, eval.gbuffer[12]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Atrrib_13, eval.gbuffer[13]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Atrrib_14, eval.gbuffer[14]);
        set_resource(NVSDK_NGX_Parameter_GBuffer_Atrrib_15, eval.gbuffer[15]);
        set_ui(NVSDK_NGX_Parameter_TonemapperType, eval.tone_mapper_type.0 as u32);
        set_resource(NVSDK_NGX_Parameter_MotionVectors3D, eval.motion_vectors_3d);
        set_resource(NVSDK_NGX_Parameter_IsParticleMask, eval.is_particle_mask);
        set_resource(NVSDK_NGX_Parameter_AnimatedTextureMask, eval.animated_texture_mask);
        set_resource(NVSDK_NGX_Parameter_DepthHighRes, eval.depth_high_res);
        set_resource(NVSDK_NGX_Parameter_Position_ViewSpace, eval.position_view_space);
        set_f(NVSDK_NGX_Parameter_FrameTimeDeltaInMsec, eval.frame_time_delta_in_msec);
        set_resource(NVSDK_NGX_Parameter_RayTracingHitDistance, eval.ray_tracing_hit_distance);
        set_resource(NVSDK_NGX_Parameter_MotionVectorsReflection, eval.motion_vectors_reflections);
        set_ui(NVSDK_NGX_Parameter_DLSS_Input_Color_Subrect_Base_X, eval.color_subrect_base.X);
        set_ui(NVSDK_NGX_Parameter_DLSS_Input_Color_Subrect_Base_Y, eval.color_subrect_base.Y);
        set_ui(NVSDK_NGX_Parameter_DLSS_Input_Depth_Subrect_Base_X, eval.depth_subrect_base.X);
        set_ui(NVSDK_NGX_Parameter_DLSS_Input_Depth_Subrect_Base_Y, eval.depth_subrect_base.Y);
        set_ui(NVSDK_NGX_Parameter_DLSS_Input_MV_SubrectBase_X, eval.mv_subrect_base.X);
        set_ui(NVSDK_NGX_Parameter_DLSS_Input_MV_SubrectBase_Y, eval.mv_subrect_base.Y);
        set_ui(NVSDK_NGX_Parameter_DLSS_Input_Translucency_SubrectBase_X, eval.translucency_subrect_base.X);
        set_ui(NVSDK_NGX_Parameter_DLSS_Input_Translucency_SubrectBase_Y, eval.translucency_subrect_base.Y);
        set_ui(NVSDK_NGX_Parameter_DLSS_Input_Bias_Current_Color_SubrectBase_X, eval.bias_current_color_subrect_base.X);
        set_ui(NVSDK_NGX_Parameter_DLSS_Input_Bias_Current_Color_SubrectBase_Y, eval.bias_current_color_subrect_base.Y);
        set_ui(NVSDK_NGX_Parameter_DLSS_Output_Subrect_Base_X, eval.output_subrect_base.X);
        set_ui(NVSDK_NGX_Parameter_DLSS_Output_Subrect_Base_Y, eval.output_subrect_base.Y);
        set_ui(NVSDK_NGX_Parameter_DLSS_Render_Subrect_Dimensions_Width, eval.render_subrect_dimensions.Width);
        set_ui(NVSDK_NGX_Parameter_DLSS_Render_Subrect_Dimensions_Height, eval.render_subrect_dimensions.Height);
        set_f(NVSDK_NGX_Parameter_DLSS_Pre_Exposure, one_if_zero(eval.pre_exposure));
        set_f(NVSDK_NGX_Parameter_DLSS_Exposure_Scale, one_if_zero(eval.exposure_scale));
        set_i(NVSDK_NGX_Parameter_DLSS_Indicator_Invert_X_Axis, eval.indicator_invert_x_axis);
        set_i(NVSDK_NGX_Parameter_DLSS_Indicator_Invert_Y_Axis, eval.indicator_invert_y_axis);

        NVSDK_NGX_D3D11_EvaluateFeature_C(context, handle, params, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    macro_rules! layout {
        ($out:ident, $t:ty; $($field:ident),* $(,)?) => {
            $out.push(format!("{} {} {}", stringify!($t), size_of::<$t>(), align_of::<$t>()));
            $($out.push(format!("{}.{} {}", stringify!($t), stringify!($field), offset_of!($t, $field)));)*
        };
    }

    macro_rules! mirror {
        ($out:ident, $t:ty as $c:literal; $($field:ident as $cfield:literal),* $(,)?) => {
            $out.push(format!("{} {} {}", $c, size_of::<$t>(), align_of::<$t>()));
            $($out.push(format!("{}.{} {}", $c, $cfield, offset_of!($t, $field)));)*
        };
    }

    #[test]
    fn print_layout() {
        let mut out = Vec::new();
        layout!(out, NVSDK_NGX_Coordinates; X, Y);
        layout!(out, NVSDK_NGX_Dimensions; Width, Height);
        layout!(out, NVSDK_NGX_PathListInfo; Path, Length);
        layout!(out, NVSDK_NGX_LoggingInfo; LoggingCallback, MinimumLoggingLevel, DisableOtherLoggingSinks);
        layout!(out, NVSDK_NGX_FeatureCommonInfo; PathListInfo, InternalData, LoggingInfo);
        layout!(out, NVSDK_NGX_ProjectIdDescription; ProjectId, EngineType, EngineVersion);
        layout!(out, NVSDK_NGX_Application_Identifier; IdentifierType, v);
        layout!(out, NVSDK_NGX_FeatureDiscoveryInfo; SDKVersion, FeatureID, Identifier, ApplicationDataPath, FeatureInfo);
        layout!(out, NVSDK_NGX_FeatureRequirement; FeatureSupported, MinHWArchitecture, MinOSVersion);
        layout!(out, NVSDK_NGX_Result;);
        layout!(out, NVSDK_NGX_Feature;);
        layout!(out, NVSDK_NGX_PerfQuality_Value;);
        layout!(out, NVSDK_NGX_EngineType;);
        layout!(out, NVSDK_NGX_Logging_Level;);
        mirror!(out, DlssEvalParams as "NVSDK_NGX_D3D11_DLSS_Eval_Params";
            color as "Feature.pInColor",
            output as "Feature.pInOutput",
            sharpness as "Feature.InSharpness",
            depth as "pInDepth",
            motion_vectors as "pInMotionVectors",
            jitter_offset_x as "InJitterOffsetX",
            jitter_offset_y as "InJitterOffsetY",
            render_subrect_dimensions as "InRenderSubrectDimensions",
            reset as "InReset",
            mv_scale_x as "InMVScaleX",
            mv_scale_y as "InMVScaleY",
            transparency_mask as "pInTransparencyMask",
            exposure_texture as "pInExposureTexture",
            bias_current_color_mask as "pInBiasCurrentColorMask",
            color_subrect_base as "InColorSubrectBase",
            depth_subrect_base as "InDepthSubrectBase",
            mv_subrect_base as "InMVSubrectBase",
            translucency_subrect_base as "InTranslucencySubrectBase",
            bias_current_color_subrect_base as "InBiasCurrentColorSubrectBase",
            output_subrect_base as "InOutputSubrectBase",
            pre_exposure as "InPreExposure",
            exposure_scale as "InExposureScale",
            indicator_invert_x_axis as "InIndicatorInvertXAxis",
            indicator_invert_y_axis as "InIndicatorInvertYAxis",
            gbuffer as "GBufferSurface",
            tone_mapper_type as "InToneMapperType",
            motion_vectors_3d as "pInMotionVectors3D",
            is_particle_mask as "pInIsParticleMask",
            animated_texture_mask as "pInAnimatedTextureMask",
            depth_high_res as "pInDepthHighRes",
            position_view_space as "pInPositionViewSpace",
            frame_time_delta_in_msec as "InFrameTimeDeltaInMsec",
            ray_tracing_hit_distance as "pInRayTracingHitDistance",
            motion_vectors_reflections as "pInMotionVectorsReflections",
        );
        for line in out {
            println!("LAYOUT {line}");
        }
    }

    #[test]
    fn result_matches_succeed_macro() {
        assert!(NVSDK_NGX_Result::Success.is_ok());
        assert!(NVSDK_NGX_Result(0).is_ok());
        assert!(NVSDK_NGX_Result::Fail.is_err());
        assert!(NVSDK_NGX_Result::FAIL_NotImplemented.is_err());
        assert!(NVSDK_NGX_Result(0xBADF_FFFF).is_err());
        assert!(NVSDK_NGX_Result(0xBAE0_0000).is_ok());
    }

    #[test]
    fn ngx_functions_link() {
        let functions: [*const c_void; 25] = [
            NVSDK_NGX_D3D11_Init_with_ProjectID as *const c_void,
            NVSDK_NGX_D3D11_Shutdown1 as *const c_void,
            NVSDK_NGX_D3D11_GetCapabilityParameters as *const c_void,
            NVSDK_NGX_D3D11_AllocateParameters as *const c_void,
            NVSDK_NGX_D3D11_DestroyParameters as *const c_void,
            NVSDK_NGX_D3D11_CreateFeature as *const c_void,
            NVSDK_NGX_D3D11_ReleaseFeature as *const c_void,
            NVSDK_NGX_D3D11_EvaluateFeature_C as *const c_void,
            NVSDK_NGX_D3D11_GetFeatureRequirements as *const c_void,
            NVSDK_NGX_Parameter_SetULL as *const c_void,
            NVSDK_NGX_Parameter_SetF as *const c_void,
            NVSDK_NGX_Parameter_SetD as *const c_void,
            NVSDK_NGX_Parameter_SetUI as *const c_void,
            NVSDK_NGX_Parameter_SetI as *const c_void,
            NVSDK_NGX_Parameter_SetD3d11Resource as *const c_void,
            NVSDK_NGX_Parameter_SetD3d12Resource as *const c_void,
            NVSDK_NGX_Parameter_SetVoidPointer as *const c_void,
            NVSDK_NGX_Parameter_GetULL as *const c_void,
            NVSDK_NGX_Parameter_GetF as *const c_void,
            NVSDK_NGX_Parameter_GetD as *const c_void,
            NVSDK_NGX_Parameter_GetUI as *const c_void,
            NVSDK_NGX_Parameter_GetI as *const c_void,
            NVSDK_NGX_Parameter_GetD3d11Resource as *const c_void,
            NVSDK_NGX_Parameter_GetD3d12Resource as *const c_void,
            NVSDK_NGX_Parameter_GetVoidPointer as *const c_void,
        ];
        assert!(functions.iter().all(|f| !f.is_null()));
    }

    #[test]
    fn parameter_names_match_header() {
        assert_eq!(NVSDK_NGX_EParameter_OptLevel.to_bytes(), b"#\x44");
        assert_eq!(NVSDK_NGX_Parameter_DLSS_Hint_Render_Preset_UltraQuality.to_bytes(), b"DLSS.Hint.Render.Preset.UltraQuality");
    }
}
