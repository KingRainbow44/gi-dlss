#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, clippy::missing_safety_doc)]

use std::ffi::{CStr, c_char, c_void};
use std::fmt;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use windows::Win32::Foundation::{HLOCAL, HMODULE, LocalFree};
use windows::Win32::Security::Cryptography::{
    CERT_CLOSE_STORE_FORCE_FLAG, CERT_CONTEXT, CERT_FIND_SUBJECT_CERT, CERT_INFO, CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
    CERT_QUERY_FORMAT_FLAG_BINARY, CERT_QUERY_OBJECT_FILE, CERT_STORE_PROV_PKCS7, CERT_STRONG_SIGN_OID_INFO_CHOICE, CERT_STRONG_SIGN_PARA,
    CERT_STRONG_SIGN_PARA_0, CMSG_SIGNER_INFO, CMSG_SIGNER_INFO_PARAM, CNG_RSA_PUBLIC_KEY_BLOB, CRYPT_ATTRIBUTE, CRYPT_ENCODE_ALLOC_FLAG,
    CRYPT_INTEGER_BLOB, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WINTRUST_SIGNATURE_SETTINGS,
    WSS_GET_SECONDARY_SIG_COUNT, WSS_VERIFY_SPECIFIC, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY,
    WTD_UI_NONE,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
use windows::core::{GUID, PCSTR, PCWSTR, PSTR, w};

pub const SL_VERSION_MAJOR: u64 = 2;
pub const SL_VERSION_MINOR: u64 = 14;
pub const SL_VERSION_PATCH: u64 = 16;
pub const kSDKVersionMagic: u64 = 0xfedc;
pub const kSDKVersion: u64 = (SL_VERSION_MAJOR << 48) | (SL_VERSION_MINOR << 32) | (SL_VERSION_PATCH << 16) | kSDKVersionMagic;

pub const INVALID_FLOAT: f32 = f32::MAX;
pub const INVALID_UINT: u32 = 0xffff_ffff;
pub const MAX_FRAMES_IN_FLIGHT: u32 = 6;
pub const kReflexFrameReportCount: usize = 64;

macro_rules! sl_enum {
    ($name:ident($repr:ty) { $($variant:ident = $value:expr),* $(,)? }) => {
        #[repr(transparent)]
        #[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
        pub struct $name(pub $repr);
        impl $name {
            $(pub const $variant: Self = Self($value);)*
            pub const fn name(self) -> Option<&'static str> {
                $(if self.0 == Self::$variant.0 { return Some(stringify!($variant)); })*
                None
            }
        }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self.name() {
                    Some(name) => f.write_str(name),
                    None => write!(f, "{}({:#x})", stringify!($name), self.0),
                }
            }
        }
    };
}

macro_rules! sl_flags {
    ($name:ident) => {
        impl $name {
            pub const fn contains(self, other: Self) -> bool {
                self.0 & other.0 == other.0
            }
        }
        impl std::ops::BitOr for $name {
            type Output = Self;
            fn bitor(self, rhs: Self) -> Self {
                Self(self.0 | rhs.0)
            }
        }
        impl std::ops::BitOrAssign for $name {
            fn bitor_assign(&mut self, rhs: Self) {
                self.0 |= rhs.0;
            }
        }
        impl std::ops::BitAnd for $name {
            type Output = Self;
            fn bitand(self, rhs: Self) -> Self {
                Self(self.0 & rhs.0)
            }
        }
        impl std::ops::Not for $name {
            type Output = Self;
            fn not(self) -> Self {
                Self(!self.0)
            }
        }
    };
}

sl_enum!(Result(i32) {
    eOk = 0,
    eErrorIO = 1,
    eErrorDriverOutOfDate = 2,
    eErrorOSOutOfDate = 3,
    eErrorOSDisabledHWS = 4,
    eErrorDeviceNotCreated = 5,
    eErrorNoSupportedAdapterFound = 6,
    eErrorAdapterNotSupported = 7,
    eErrorNoPlugins = 8,
    eErrorVulkanAPI = 9,
    eErrorDXGIAPI = 10,
    eErrorD3DAPI = 11,
    eErrorNRDAPI = 12,
    eErrorNVAPI = 13,
    eErrorReflexAPI = 14,
    eErrorNGXFailed = 15,
    eErrorJSONParsing = 16,
    eErrorMissingProxy = 17,
    eErrorMissingResourceState = 18,
    eErrorInvalidIntegration = 19,
    eErrorMissingInputParameter = 20,
    eErrorNotInitialized = 21,
    eErrorComputeFailed = 22,
    eErrorInitNotCalled = 23,
    eErrorExceptionHandler = 24,
    eErrorInvalidParameter = 25,
    eErrorMissingConstants = 26,
    eErrorDuplicatedConstants = 27,
    eErrorMissingOrInvalidAPI = 28,
    eErrorCommonConstantsMissing = 29,
    eErrorUnsupportedInterface = 30,
    eErrorFeatureMissing = 31,
    eErrorFeatureNotSupported = 32,
    eErrorFeatureMissingHooks = 33,
    eErrorFeatureFailedToLoad = 34,
    eErrorFeatureWrongPriority = 35,
    eErrorFeatureMissingDependency = 36,
    eErrorFeatureManagerInvalidState = 37,
    eErrorInvalidState = 38,
    eWarnOutOfVRAM = 39,
});

impl Result {
    pub const fn is_ok(self) -> bool {
        self.0 == Self::eOk.0
    }
}

impl fmt::Display for Result {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

pub type Feature = u32;

pub const kFeatureDLSS: Feature = 0;
pub const kFeatureNRD_INVALID: Feature = 1;
pub const kFeatureNIS: Feature = 2;
pub const kFeatureReflex: Feature = 3;
pub const kFeaturePCL: Feature = 4;
pub const kFeatureDeepDVC: Feature = 5;
pub const kFeatureLatewarp: Feature = 6;
pub const kFeatureDLSS_G: Feature = 1000;
pub const kFeatureDLSS_RR: Feature = 1001;
pub const kFeatureNvPerf: Feature = 1002;
pub const kFeatureDirectSR: Feature = 1003;
pub const kFeatureDLSS_NR: Feature = 1004;
pub const kFeatureImGUI: Feature = 9999;
pub const kFeatureCommon: Feature = u32::MAX;

pub type BufferType = u32;

pub const kBufferTypeDepth: BufferType = 0;
pub const kBufferTypeMotionVectors: BufferType = 1;
pub const kBufferTypeHUDLessColor: BufferType = 2;
pub const kBufferTypeScalingInputColor: BufferType = 3;
pub const kBufferTypeScalingOutputColor: BufferType = 4;
pub const kBufferTypeNormals: BufferType = 5;
pub const kBufferTypeRoughness: BufferType = 6;
pub const kBufferTypeAlbedo: BufferType = 7;
pub const kBufferTypeSpecularAlbedo: BufferType = 8;
pub const kBufferTypeIndirectAlbedo: BufferType = 9;
pub const kBufferTypeSpecularMotionVectors: BufferType = 10;
pub const kBufferTypeDisocclusionMask: BufferType = 11;
pub const kBufferTypeEmissive: BufferType = 12;
pub const kBufferTypeExposure: BufferType = 13;
pub const kBufferTypeNormalRoughness: BufferType = 14;
pub const kBufferTypeDiffuseHitNoisy: BufferType = 15;
pub const kBufferTypeDiffuseHitDenoised: BufferType = 16;
pub const kBufferTypeSpecularHitNoisy: BufferType = 17;
pub const kBufferTypeSpecularHitDenoised: BufferType = 18;
pub const kBufferTypeShadowNoisy: BufferType = 19;
pub const kBufferTypeShadowDenoised: BufferType = 20;
pub const kBufferTypeAmbientOcclusionNoisy: BufferType = 21;
pub const kBufferTypeAmbientOcclusionDenoised: BufferType = 22;
pub const kBufferTypeUIColorAndAlpha: BufferType = 23;
pub const kBufferTypeShadowHint: BufferType = 24;
pub const kBufferTypeReflectionHint: BufferType = 25;
pub const kBufferTypeParticleHint: BufferType = 26;
pub const kBufferTypeTransparencyHint: BufferType = 27;
pub const kBufferTypeAnimatedTextureHint: BufferType = 28;
pub const kBufferTypeBiasCurrentColorHint: BufferType = 29;
pub const kBufferTypeRaytracingDistance: BufferType = 30;
pub const kBufferTypeReflectionMotionVectors: BufferType = 31;
pub const kBufferTypePosition: BufferType = 32;
pub const kBufferTypeInvalidDepthMotionHint: BufferType = 33;
pub const kBufferTypeAlpha: BufferType = 34;
pub const kBufferTypeOpaqueColor: BufferType = 35;
pub const kBufferTypeReactiveMaskHint: BufferType = 36;
pub const kBufferTypeTransparencyAndCompositionMaskHint: BufferType = 37;
pub const kBufferTypeReflectedAlbedo: BufferType = 38;
pub const kBufferTypeColorBeforeParticles: BufferType = 39;
pub const kBufferTypeColorBeforeTransparency: BufferType = 40;
pub const kBufferTypeColorBeforeFog: BufferType = 41;
pub const kBufferTypeSpecularHitDistance: BufferType = 42;
pub const kBufferTypeSpecularRayDirectionHitDistance: BufferType = 43;
pub const kBufferTypeSpecularRayDirection: BufferType = 44;
pub const kBufferTypeDiffuseHitDistance: BufferType = 45;
pub const kBufferTypeDiffuseRayDirectionHitDistance: BufferType = 46;
pub const kBufferTypeDiffuseRayDirection: BufferType = 47;
pub const kBufferTypeHiResDepth: BufferType = 48;
pub const kBufferTypeLinearDepth: BufferType = 49;
pub const kBufferTypeBidirectionalDistortionField: BufferType = 50;
pub const kBufferTypeTransparencyLayer: BufferType = 51;
pub const kBufferTypeTransparencyLayerOpacity: BufferType = 52;
pub const kBufferTypeBackbuffer: BufferType = 53;
pub const kBufferTypeNoWarpMask: BufferType = 54;
pub const kBufferTypeColorAfterParticles: BufferType = 55;
pub const kBufferTypeColorAfterTransparency: BufferType = 56;
pub const kBufferTypeColorAfterFog: BufferType = 57;
pub const kBufferTypeScreenSpaceSubsurfaceScatteringGuide: BufferType = 58;
pub const kBufferTypeColorBeforeScreenSpaceSubsurfaceScattering: BufferType = 59;
pub const kBufferTypeColorAfterScreenSpaceSubsurfaceScattering: BufferType = 60;
pub const kBufferTypeScreenSpaceRefractionGuide: BufferType = 61;
pub const kBufferTypeColorBeforeScreenSpaceRefraction: BufferType = 62;
pub const kBufferTypeColorAfterScreenSpaceRefraction: BufferType = 63;
pub const kBufferTypeDepthOfFieldGuide: BufferType = 64;
pub const kBufferTypeColorBeforeDepthOfField: BufferType = 65;
pub const kBufferTypeColorAfterDepthOfField: BufferType = 66;
pub const kBufferTypeScalingOutputAlpha: BufferType = 67;
pub const kBufferTypeResponsivityMask: BufferType = 68;
pub const kBufferTypeUIAlpha: BufferType = 69;
pub const kBufferTypeUpliftInputColor: BufferType = 70;
pub const kBufferTypeUpliftOutputColor: BufferType = 71;
pub const kBufferTypeUpliftControlMask: BufferType = 72;

sl_enum!(LogLevel(u32) {
    eOff = 0,
    eDefault = 1,
    eVerbose = 2,
    eCount = 3,
});

sl_enum!(LogType(u32) {
    eInfo = 0,
    eWarn = 1,
    eError = 2,
    eCount = 3,
});

sl_enum!(ResourceType(i8) {
    eTex2d = 0,
    eBuffer = 1,
    eCommandQueue = 2,
    eCommandBuffer = 3,
    eCommandPool = 4,
    eFence = 5,
    eSwapchain = 6,
    eHostFence = 7,
    eUnknown = 8,
    eCount = 9,
});

sl_enum!(ResourceLifecycle(i32) {
    eOnlyValidNow = 0,
    eValidUntilPresent = 1,
    eValidUntilEvaluate = 2,
});

sl_enum!(PreferenceFlags(u64) {
    eDisableCLStateTracking = 1 << 0,
    eDisableDebugText = 1 << 1,
    eUseManualHooking = 1 << 2,
    eAllowOTA = 1 << 3,
    eBypassOSVersionCheck = 1 << 4,
    eUseDXGIFactoryProxy = 1 << 5,
    eLoadDownloadedPlugins = 1 << 6,
    eUseFrameBasedResourceTagging = 1 << 7,
    eAll = 0xff,
});
sl_flags!(PreferenceFlags);

sl_enum!(EngineType(u32) {
    eCustom = 0,
    eUnreal = 1,
    eUnity = 2,
    eCount = 3,
});

sl_enum!(RenderAPI(u32) {
    eD3D11 = 0,
    eD3D12 = 1,
    eVulkan = 2,
    eCount = 3,
});

sl_enum!(FeatureRequirementFlags(u32) {
    eD3D11Supported = 1 << 0,
    eD3D12Supported = 1 << 1,
    eVulkanSupported = 1 << 2,
    eVSyncOffRequired = 1 << 3,
    eHardwareSchedulingRequired = 1 << 4,
    eAll = 0x1f,
});
sl_flags!(FeatureRequirementFlags);

sl_enum!(Boolean(i8) {
    eFalse = 0,
    eTrue = 1,
    eInvalid = 2,
});

sl_enum!(DLSSGMode(u32) {
    eOff = 0,
    eOn = 1,
    eAuto = 2,
    eDynamic = 3,
    eCount = 4,
});

sl_enum!(DLSSGFlags(u32) {
    eShowOnlyInterpolatedFrame = 1 << 0,
    eDynamicResolutionEnabled = 1 << 1,
    eRequestVRAMEstimate = 1 << 2,
    eRetainResourcesWhenOff = 1 << 3,
    eEnableFullscreenMenuDetection = 1 << 4,
    eAll = 0x1f,
});
sl_flags!(DLSSGFlags);

sl_enum!(DLSSGQueueParallelismMode(u32) {
    eBlockPresentingClientQueue = 0,
    eBlockNoClientQueues = 1,
    eCount = 2,
});

sl_enum!(DLSSGStatus(u32) {
    eOk = 0,
    eFailResolutionTooLow = 1 << 0,
    eFailReflexNotDetectedAtRuntime = 1 << 1,
    eFailHDRFormatNotSupported = 1 << 2,
    eFailCommonConstantsInvalid = 1 << 3,
    eFailGetCurrentBackBufferIndexNotCalled = 1 << 4,
    eReserved5 = 1 << 5,
    eAll = 0x3f,
});
sl_flags!(DLSSGStatus);

sl_enum!(ReflexMode(i32) {
    eOff = 0,
    eLowLatency = 1,
    eLowLatencyWithBoost = 2,
    ReflexMode_eCount = 3,
});

sl_enum!(PCLHotKey(i16) {
    eUsePingMessage = 0,
    eVK_F13 = 0x7C,
    eVK_F14 = 0x7D,
    eVK_F15 = 0x7E,
});

sl_enum!(PCLMarker(u32) {
    eSimulationStart = 0,
    eSimulationEnd = 1,
    eRenderSubmitStart = 2,
    eRenderSubmitEnd = 3,
    ePresentStart = 4,
    ePresentEnd = 5,
    eTriggerFlash = 7,
    ePCLatencyPing = 8,
    eOutOfBandRenderSubmitStart = 9,
    eOutOfBandRenderSubmitEnd = 10,
    eOutOfBandPresentStart = 11,
    eOutOfBandPresentEnd = 12,
    eControllerInputSample = 13,
    eDeltaTCalculation = 14,
    eLateWarpPresentStart = 15,
    eLateWarpPresentEnd = 16,
    eCameraConstructed = 17,
    eLateWarpRenderSubmitStart = 18,
    eLateWarpRenderSubmitEnd = 19,
    eVendorInternalAsyncPresentStart = 20,
    eVendorInternalAsyncPresentEnd = 21,
    eNumPresentsInBatch = 22,
    eMaximum = 23,
});

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StructType {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl StructType {
    pub const fn new(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
        Self { data1, data2, data3, data4 }
    }
}

pub const kStructVersion1: usize = 1;
pub const kStructVersion2: usize = 2;
pub const kStructVersion3: usize = 3;
pub const kStructVersion4: usize = 4;
pub const kStructVersion5: usize = 5;
pub const kStructVersion6: usize = 6;
pub const kStructVersion7: usize = 7;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BaseStructure {
    pub next: *mut BaseStructure,
    pub structType: StructType,
    pub structVersion: usize,
}

impl BaseStructure {
    pub const fn new(structType: StructType, structVersion: usize) -> Self {
        Self { next: null_mut(), structType, structVersion }
    }
}

macro_rules! sl_struct {
    (
        $(#[$meta:meta])*
        $name:ident, $guid:expr, $version:expr,
        { $($(#[$field_meta:meta])* $field:ident : $ty:ty = $default:expr),* $(,)? }
    ) => {
        $(#[$meta])*
        #[repr(C)]
        #[derive(Clone, Copy)]
        pub struct $name {
            pub base: BaseStructure,
            $($(#[$field_meta])* pub $field: $ty,)*
        }

        impl $name {
            pub const STRUCT_TYPE: StructType = $guid;
            pub const STRUCT_VERSION: usize = $version;

            #[cfg(test)]
            fn layout_lines() -> Vec<String> {
                let value = Self::default();
                let name = stringify!($name);
                let mut lines = vec![
                    format!("{name} {} {}", std::mem::size_of::<Self>(), std::mem::align_of::<Self>()),
                    format!("{name}.guid {}", tests::guid_text(&Self::STRUCT_TYPE)),
                    format!("{name}.version {}", Self::STRUCT_VERSION),
                    format!("{name}.base = {}", tests::hex_bytes(&value.base)),
                ];
                $(
                    let field = format!("{name}.{}", stringify!($field).trim_start_matches("r#"));
                    lines.push(format!("{field} {}", std::mem::offset_of!(Self, $field)));
                    if !tests::PADDED_DEFAULTS.contains(&field.as_str()) {
                        lines.push(format!("{field} = {}", tests::hex_bytes(&value.$field)));
                    }
                )*
                lines
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self {
                    base: BaseStructure::new(Self::STRUCT_TYPE, Self::STRUCT_VERSION),
                    $($field: $default,)*
                }
            }
        }
    };
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct uint2 {
    pub x: u32,
    pub y: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct uint3 {
    pub x: u32,
    pub y: u32,
    pub z: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct float2 {
    pub x: f32,
    pub y: f32,
}

impl float2 {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

impl Default for float2 {
    fn default() -> Self {
        Self::new(INVALID_FLOAT, INVALID_FLOAT)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct float3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl float3 {
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
}

impl Default for float3 {
    fn default() -> Self {
        Self::new(INVALID_FLOAT, INVALID_FLOAT, INVALID_FLOAT)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct float4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl float4 {
    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self { x, y, z, w }
    }
}

impl Default for float4 {
    fn default() -> Self {
        Self::new(INVALID_FLOAT, INVALID_FLOAT, INVALID_FLOAT, INVALID_FLOAT)
    }
}

/// Row major, like the C++ type.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct float4x4 {
    pub row: [float4; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extent {
    pub top: u32,
    pub left: u32,
    pub width: u32,
    pub height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union APIError {
    pub hres: i32,
    pub vkRes: i32,
}

pub type PFun_ResourceAllocateCallback = unsafe extern "C" fn(desc: *const ResourceAllocationDesc, device: *mut c_void) -> Resource;
pub type PFun_ResourceReleaseCallback = unsafe extern "C" fn(resource: *mut Resource, device: *mut c_void);
pub type PFun_LogMessageCallback = unsafe extern "C" fn(r#type: LogType, msg: *const c_char);
pub type PFunOnAPIErrorCallback = unsafe extern "C" fn(lastError: *const APIError);

sl_struct!(ResourceAllocationDesc, StructType::new(0xbb57e5, 0x49a2, 0x4c23, [0xa5, 0x19, 0xab, 0x92, 0x86, 0xe7, 0x40, 0x14]), kStructVersion1, {
    r#type: ResourceType = ResourceType::eTex2d,
    desc: *mut c_void = null_mut(),
    state: u32 = 0,
    heap: *mut c_void = null_mut(),
});

sl_struct!(Resource, StructType::new(0x3a9d70cf, 0x2418, 0x4b72, [0x83, 0x91, 0x13, 0xf8, 0x72, 0x1c, 0x72, 0x61]), kStructVersion1, {
    r#type: ResourceType = ResourceType::eTex2d,
    native: *mut c_void = null_mut(),
    memory: *mut c_void = null_mut(),
    view: *mut c_void = null_mut(),
    state: u32 = u32::MAX,
    width: u32 = 0,
    height: u32 = 0,
    nativeFormat: u32 = 0,
    mipLevels: u32 = 0,
    arrayLayers: u32 = 0,
    gpuVirtualAddress: u64 = 0,
    flags: u32 = 0,
    usage: u32 = 0,
    internalFlags: u16 = 0,
    reserved: u16 = 0,
});

impl Resource {
    /// C++ `Resource(type, native, state)`; D3D12 needs the real state, D3D11 uses 0.
    pub fn new(r#type: ResourceType, native: *mut c_void, state: u32) -> Self {
        Self { r#type, native, state, ..Self::default() }
    }
}

sl_struct!(ResourceTag, StructType::new(0x4c6a5aad, 0xb445, 0x496c, [0x87, 0xff, 0x1a, 0xf3, 0x84, 0x5b, 0xe6, 0x53]), kStructVersion1, {
    resource: *mut Resource = null_mut(),
    r#type: BufferType = 0,
    lifecycle: ResourceLifecycle = ResourceLifecycle::eOnlyValidNow,
    extent: Extent = Extent::default(),
});

impl ResourceTag {
    pub fn new(resource: *mut Resource, r#type: BufferType, lifecycle: ResourceLifecycle, extent: Extent) -> Self {
        Self { resource, r#type, lifecycle, extent, ..Self::default() }
    }
}

sl_struct!(Preferences, StructType::new(0x1ca10965, 0xbf8e, 0x432b, [0x8d, 0xa1, 0x67, 0x16, 0xd8, 0x79, 0xfb, 0x14]), kStructVersion1, {
    showConsole: bool = false,
    logLevel: LogLevel = LogLevel::eDefault,
    pathsToPlugins: *const *const u16 = null(),
    numPathsToPlugins: u32 = 0,
    pathToLogsAndData: *const u16 = null(),
    allocateCallback: Option<PFun_ResourceAllocateCallback> = None,
    releaseCallback: Option<PFun_ResourceReleaseCallback> = None,
    logMessageCallback: Option<PFun_LogMessageCallback> = None,
    flags: PreferenceFlags = PreferenceFlags(
        PreferenceFlags::eDisableCLStateTracking.0 | PreferenceFlags::eAllowOTA.0 | PreferenceFlags::eLoadDownloadedPlugins.0
    ),
    featuresToLoad: *const Feature = null(),
    numFeaturesToLoad: u32 = 0,
    applicationId: u32 = 0,
    engine: EngineType = EngineType::eCustom,
    engineVersion: *const c_char = null(),
    projectId: *const c_char = null(),
    renderAPI: RenderAPI = RenderAPI::eD3D12,
});

/// Owned by Streamline; obtain one with `slGetNewFrameToken`.
#[repr(C)]
pub struct FrameToken {
    vtable: *const FrameTokenVtable,
    pub base: BaseStructure,
}

#[repr(C)]
struct FrameTokenVtable {
    index: unsafe extern "C" fn(this: *const FrameToken) -> u32,
}

impl FrameToken {
    pub const STRUCT_TYPE: StructType = StructType::new(0x830a0f35, 0xdb84, 0x4171, [0xa8, 0x4, 0x59, 0xb2, 0x6, 0x49, 0x9b, 0x18]);
    pub const STRUCT_VERSION: usize = kStructVersion1;

    /// The C++ `operator uint32_t`, the token's only virtual.
    pub fn index(&self) -> u32 {
        unsafe { ((*self.vtable).index)(self) }
    }
}

sl_struct!(ViewportHandle, StructType::new(0x171b6435, 0x9b3c, 0x4fc8, [0x99, 0x94, 0xfb, 0xe5, 0x25, 0x69, 0xaa, 0xa4]), kStructVersion1, {
    value: u32 = u32::MAX,
});

impl ViewportHandle {
    pub fn new(value: u32) -> Self {
        Self { value, ..Self::default() }
    }
}

sl_struct!(FeatureRequirements, StructType::new(0x66714097, 0xac6d, 0x4bc6, [0x89, 0x15, 0x1e, 0xf, 0x55, 0xa6, 0xb6, 0x1f]), kStructVersion2, {
    flags: FeatureRequirementFlags = FeatureRequirementFlags(0),
    maxNumCPUThreads: u32 = 0,
    maxNumViewports: u32 = 0,
    numRequiredTags: u32 = 0,
    requiredTags: *const BufferType = null(),
    osVersionDetected: Version = Version::default(),
    osVersionRequired: Version = Version::default(),
    driverVersionDetected: Version = Version::default(),
    driverVersionRequired: Version = Version::default(),
    vkNumComputeQueuesRequired: u32 = 0,
    vkNumGraphicsQueuesRequired: u32 = 0,
    vkNumDeviceExtensions: u32 = 0,
    vkDeviceExtensions: *const *const c_char = null(),
    vkNumInstanceExtensions: u32 = 0,
    vkInstanceExtensions: *const *const c_char = null(),
    vkNumFeatures12: u32 = 0,
    vkFeatures12: *const *const c_char = null(),
    vkNumFeatures13: u32 = 0,
    vkFeatures13: *const *const c_char = null(),
    vkNumOpticalFlowQueuesRequired: u32 = 0,
});

sl_struct!(FeatureVersion, StructType::new(0x6d5b51f0, 0x76b, 0x486d, [0x99, 0x95, 0x5a, 0x56, 0x10, 0x43, 0xf5, 0xc1]), kStructVersion1, {
    versionSL: Version = Version::default(),
    versionNGX: Version = Version::default(),
});

sl_struct!(AdapterInfo, StructType::new(0x677315f, 0xa746, 0x4492, [0x9f, 0x42, 0xcb, 0x61, 0x42, 0xc9, 0xc3, 0xd4]), kStructVersion1, {
    deviceLUID: *mut u8 = null_mut(),
    deviceLUIDSizeInBytes: u32 = 0,
    vkPhysicalDevice: *mut c_void = null_mut(),
});

sl_struct!(Constants, StructType::new(0xdcd35ad7, 0x4e4a, 0x4bad, [0xa9, 0xc, 0xe0, 0xc4, 0x9e, 0xb2, 0x3a, 0xfe]), kStructVersion2, {
    cameraViewToClip: float4x4 = float4x4::default(),
    clipToCameraView: float4x4 = float4x4::default(),
    clipToLensClip: float4x4 = float4x4::default(),
    clipToPrevClip: float4x4 = float4x4::default(),
    prevClipToClip: float4x4 = float4x4::default(),
    jitterOffset: float2 = float2::default(),
    mvecScale: float2 = float2::default(),
    cameraPinholeOffset: float2 = float2::default(),
    cameraPos: float3 = float3::default(),
    cameraUp: float3 = float3::default(),
    cameraRight: float3 = float3::default(),
    cameraFwd: float3 = float3::default(),
    cameraNear: f32 = INVALID_FLOAT,
    cameraFar: f32 = INVALID_FLOAT,
    cameraFOV: f32 = INVALID_FLOAT,
    cameraAspectRatio: f32 = INVALID_FLOAT,
    motionVectorsInvalidValue: f32 = INVALID_FLOAT,
    depthInverted: Boolean = Boolean::eInvalid,
    cameraMotionIncluded: Boolean = Boolean::eInvalid,
    motionVectors3D: Boolean = Boolean::eInvalid,
    reset: Boolean = Boolean::eInvalid,
    orthographicProjection: Boolean = Boolean::eFalse,
    motionVectorsDilated: Boolean = Boolean::eFalse,
    motionVectorsJittered: Boolean = Boolean::eFalse,
    minRelativeLinearDepthObjectSeparation: f32 = 40.0,
});

sl_struct!(DLSSGOptions, StructType::new(0xfac5f1cb, 0x2dfd, 0x4f36, [0xa1, 0xe6, 0x3a, 0x9e, 0x86, 0x52, 0x56, 0xc5]), kStructVersion5, {
    mode: DLSSGMode = DLSSGMode::eOff,
    numFramesToGenerate: u32 = 1,
    flags: DLSSGFlags = DLSSGFlags(0),
    dynamicResWidth: u32 = 0,
    dynamicResHeight: u32 = 0,
    numBackBuffers: u32 = 0,
    mvecDepthWidth: u32 = 0,
    mvecDepthHeight: u32 = 0,
    colorWidth: u32 = 0,
    colorHeight: u32 = 0,
    colorBufferFormat: u32 = 0,
    mvecBufferFormat: u32 = 0,
    depthBufferFormat: u32 = 0,
    hudLessBufferFormat: u32 = 0,
    uiBufferFormat: u32 = 0,
    onErrorCallback: Option<PFunOnAPIErrorCallback> = None,
    bReserved15: Boolean = Boolean::eInvalid,
    queueParallelismMode: DLSSGQueueParallelismMode = DLSSGQueueParallelismMode::eBlockPresentingClientQueue,
    enableUserInterfaceRecomposition: Boolean = Boolean::eFalse,
    dynamicTargetFrameRate: f32 = 0.0,
});

sl_struct!(DLSSGState, StructType::new(0xcc8ac8e1, 0xa179, 0x44f5, [0x97, 0xfa, 0xe7, 0x41, 0x12, 0xf9, 0xbc, 0x61]), kStructVersion4, {
    estimatedVRAMUsageInBytes: u64 = 0,
    status: DLSSGStatus = DLSSGStatus::eOk,
    minWidthOrHeight: u32 = 0,
    numFramesActuallyPresented: u32 = 0,
    numFramesToGenerateMax: u32 = 0,
    bReserved4: Boolean = Boolean::eFalse,
    bIsVsyncSupportAvailable: Boolean = Boolean::eFalse,
    inputsProcessingCompletionFence: *mut c_void = null_mut(),
    lastPresentInputsProcessingCompletionFenceValue: u64 = 0,
    bIsDynamicMFGSupported: Boolean = Boolean::eFalse,
});

sl_struct!(ReflexOptions, StructType::new(0xf03af81a, 0x6d0b, 0x4902, [0xa6, 0x51, 0xc4, 0x96, 0x5e, 0x21, 0x54, 0x34]), kStructVersion1, {
    mode: ReflexMode = ReflexMode::eOff,
    frameLimitUs: u32 = 0,
    useMarkersToOptimize: bool = false,
    virtualKey: u16 = 0,
    idThread: u32 = 0,
});

sl_struct!(ReflexReport, StructType::new(0xd569b37, 0xa1c8, 0x4453, [0xbe, 0x4d, 0x40, 0xf4, 0xde, 0x57, 0x95, 0x2b]), kStructVersion1, {
    frameID: u64 = 0,
    inputSampleTime: u64 = 0,
    simStartTime: u64 = 0,
    simEndTime: u64 = 0,
    renderSubmitStartTime: u64 = 0,
    renderSubmitEndTime: u64 = 0,
    presentStartTime: u64 = 0,
    presentEndTime: u64 = 0,
    driverStartTime: u64 = 0,
    driverEndTime: u64 = 0,
    osRenderQueueStartTime: u64 = 0,
    osRenderQueueEndTime: u64 = 0,
    gpuRenderStartTime: u64 = 0,
    gpuRenderEndTime: u64 = 0,
    gpuActiveRenderTimeUs: u32 = 0,
    gpuFrameTimeUs: u32 = 0,
});

sl_struct!(ReflexReport2, StructType::new(0x68bb0632, 0x5e1c, 0x402b, [0x89, 0x9d, 0xb4, 0x9f, 0x63, 0x3c, 0x56, 0xc2]), kStructVersion1, {
    cameraConstructedTime: u64 = 0,
    crossAdapterCopyTimeUs: u32 = 0,
});

sl_struct!(ReflexState, StructType::new(0xf0bb5985, 0xdaf9, 0x4728, [0xb2, 0xfd, 0xae, 0x80, 0xa2, 0xbd, 0x79, 0x89]), kStructVersion2, {
    lowLatencyAvailable: bool = false,
    latencyReportAvailable: bool = false,
    statsWindowMessage: u32 = 0,
    frameReport: [ReflexReport; kReflexFrameReportCount] = [ReflexReport::default(); kReflexFrameReportCount],
    flashIndicatorDriverControlled: bool = false,
    frameReport2: [ReflexReport2; kReflexFrameReportCount] = [ReflexReport2::default(); kReflexFrameReportCount],
});

sl_struct!(PCLOptions, StructType::new(0xcfa32f9b, 0x023c, 0x420e, [0x90, 0x56, 0x68, 0x32, 0xb7, 0x4f, 0x89, 0xb4]), kStructVersion1, {
    virtualKey: PCLHotKey = PCLHotKey::eUsePingMessage,
    idThread: u32 = 0,
});

sl_struct!(PCLState, StructType::new(0xcfa32f9b, 0x023c, 0x420e, [0x90, 0x56, 0x68, 0x32, 0xb7, 0x4f, 0x89, 0xb5]), kStructVersion1, {
    statsWindowMessage: u32 = 0,
});

pub type PFun_slInit = unsafe extern "C" fn(pref: *const Preferences, sdkVersion: u64) -> Result;
pub type PFun_slShutdown = unsafe extern "C" fn() -> Result;
pub type PFun_slIsFeatureSupported = unsafe extern "C" fn(feature: Feature, adapterInfo: *const AdapterInfo) -> Result;
pub type PFun_slIsFeatureLoaded = unsafe extern "C" fn(feature: Feature, loaded: *mut bool) -> Result;
pub type PFun_slSetFeatureLoaded = unsafe extern "C" fn(feature: Feature, loaded: bool) -> Result;
pub type PFun_slEvaluateFeature = unsafe extern "C" fn(
    feature: Feature,
    frame: *const FrameToken,
    inputs: *const *const BaseStructure,
    numInputs: u32,
    cmdBuffer: *mut c_void,
) -> Result;
pub type PFun_slAllocateResources = unsafe extern "C" fn(cmdBuffer: *mut c_void, feature: Feature, viewport: *const ViewportHandle) -> Result;
pub type PFun_slFreeResources = unsafe extern "C" fn(feature: Feature, viewport: *const ViewportHandle) -> Result;
pub type PFun_slSetTag =
    unsafe extern "C" fn(viewport: *const ViewportHandle, tags: *const ResourceTag, numTags: u32, cmdBuffer: *mut c_void) -> Result;
pub type PFun_slSetTagForFrame = unsafe extern "C" fn(
    frame: *const FrameToken,
    viewport: *const ViewportHandle,
    tags: *const ResourceTag,
    numTags: u32,
    cmdBuffer: *mut c_void,
) -> Result;
pub type PFun_slGetFeatureRequirements = unsafe extern "C" fn(feature: Feature, requirements: *mut FeatureRequirements) -> Result;
pub type PFun_slGetFeatureVersion = unsafe extern "C" fn(feature: Feature, version: *mut FeatureVersion) -> Result;
pub type PFun_slUpgradeInterface = unsafe extern "C" fn(baseInterface: *mut *mut c_void) -> Result;
pub type PFun_slSetConstants =
    unsafe extern "C" fn(values: *const Constants, frame: *const FrameToken, viewport: *const ViewportHandle) -> Result;
pub type PFun_slGetNativeInterface = unsafe extern "C" fn(proxyInterface: *mut c_void, baseInterface: *mut *mut c_void) -> Result;
pub type PFun_slGetFeatureFunction = unsafe extern "C" fn(feature: Feature, functionName: *const c_char, function: *mut *mut c_void) -> Result;
pub type PFun_slGetNewFrameToken = unsafe extern "C" fn(token: *mut *mut FrameToken, frameIndex: *const u32) -> Result;
pub type PFun_slSetD3DDevice = unsafe extern "C" fn(d3dDevice: *mut c_void) -> Result;

pub type PFun_slDLSSGGetState =
    unsafe extern "C" fn(viewport: *const ViewportHandle, state: *mut DLSSGState, options: *const DLSSGOptions) -> Result;
pub type PFun_slDLSSGSetOptions = unsafe extern "C" fn(viewport: *const ViewportHandle, options: *const DLSSGOptions) -> Result;
pub type PFun_slReflexGetState = unsafe extern "C" fn(state: *mut ReflexState) -> Result;
pub type PFun_slReflexSleep = unsafe extern "C" fn(frame: *const FrameToken) -> Result;
pub type PFun_slReflexSetOptions = unsafe extern "C" fn(options: *const ReflexOptions) -> Result;
pub type PFun_slPCLGetState = unsafe extern "C" fn(state: *mut PCLState) -> Result;
pub type PFun_slPCLSetMarker = unsafe extern "C" fn(marker: PCLMarker, frame: *const FrameToken) -> Result;
pub type PFun_slPCLSetOptions = unsafe extern "C" fn(options: *const PCLOptions) -> Result;

/// Exports of `sl.interposer.dll`; C++ references are pointers here.
#[derive(Clone, Copy)]
pub struct SlApi {
    pub slInit: PFun_slInit,
    pub slShutdown: PFun_slShutdown,
    pub slIsFeatureSupported: PFun_slIsFeatureSupported,
    pub slIsFeatureLoaded: PFun_slIsFeatureLoaded,
    pub slSetFeatureLoaded: PFun_slSetFeatureLoaded,
    pub slSetTag: PFun_slSetTag,
    pub slSetTagForFrame: PFun_slSetTagForFrame,
    pub slSetConstants: PFun_slSetConstants,
    pub slGetFeatureRequirements: PFun_slGetFeatureRequirements,
    pub slGetFeatureVersion: PFun_slGetFeatureVersion,
    pub slAllocateResources: PFun_slAllocateResources,
    pub slFreeResources: PFun_slFreeResources,
    pub slEvaluateFeature: PFun_slEvaluateFeature,
    pub slGetFeatureFunction: PFun_slGetFeatureFunction,
    pub slGetNewFrameToken: PFun_slGetNewFrameToken,
    pub slSetD3DDevice: PFun_slSetD3DDevice,
    pub slUpgradeInterface: PFun_slUpgradeInterface,
    pub slGetNativeInterface: PFun_slGetNativeInterface,
}

#[derive(Clone, Copy)]
pub struct DlssgFunctions {
    pub slDLSSGGetState: PFun_slDLSSGGetState,
    pub slDLSSGSetOptions: PFun_slDLSSGSetOptions,
}

#[derive(Clone, Copy)]
pub struct ReflexFunctions {
    pub slReflexGetState: PFun_slReflexGetState,
    pub slReflexSleep: PFun_slReflexSleep,
    pub slReflexSetOptions: PFun_slReflexSetOptions,
}

#[derive(Clone, Copy)]
pub struct PclFunctions {
    pub slPCLGetState: PFun_slPCLGetState,
    pub slPCLSetMarker: PFun_slPCLSetMarker,
    pub slPCLSetOptions: PFun_slPCLSetOptions,
}

/// `name` must be NUL-terminated and `T` a function pointer type.
unsafe fn resolve_export<T: Copy>(module: HMODULE, name: &'static str) -> core::result::Result<T, String> {
    const { assert!(size_of::<T>() == size_of::<usize>()) };
    let address = unsafe { GetProcAddress(module, PCSTR(name.as_ptr())) };
    match address {
        Some(function) => Ok(unsafe { std::mem::transmute_copy(&function) }),
        None => Err(format!("missing export {}", name.trim_end_matches('\0'))),
    }
}

macro_rules! resolve_exports {
    ($module:expr, $api:ident { $($name:ident),* $(,)? }) => {
        $api { $($name: unsafe { resolve_export($module, concat!(stringify!($name), "\0"))? },)* }
    };
}

macro_rules! resolve_feature_functions {
    ($sl:expr, $feature:expr, $functions:ident { $($name:ident),* $(,)? }) => {
        $functions { $($name: $sl.feature_function($feature, concat!(stringify!($name), "\0"))?,)* }
    };
}

impl SlApi {
    /// Loads `dir\sl.interposer.dll` for good (never freed), verifying NVIDIA's signature if asked.
    pub fn load(dir: &Path, verify_signature: bool) -> core::result::Result<SlApi, String> {
        let path = std::path::absolute(dir.join("sl.interposer.dll")).map_err(|e| format!("{}: {e}", dir.display()))?;
        if verify_signature {
            verify_embedded_signature(&path)?;
        }
        let wide_path = to_wide(&path);
        let module = unsafe { LoadLibraryExW(PCWSTR(wide_path.as_ptr()), None, LOAD_WITH_ALTERED_SEARCH_PATH) }
            .map_err(|e| format!("LoadLibraryExW({}): {e}", path.display()))?;
        Ok(resolve_exports!(module, SlApi {
            slInit,
            slShutdown,
            slIsFeatureSupported,
            slIsFeatureLoaded,
            slSetFeatureLoaded,
            slSetTag,
            slSetTagForFrame,
            slSetConstants,
            slGetFeatureRequirements,
            slGetFeatureVersion,
            slAllocateResources,
            slFreeResources,
            slEvaluateFeature,
            slGetFeatureFunction,
            slGetNewFrameToken,
            slSetD3DDevice,
            slUpgradeInterface,
            slGetNativeInterface,
        }))
    }

    /// Needs `slInit` with `kFeatureDLSS_G`, then `slSetD3DDevice`, else eErrorNotInitialized.
    pub fn dlssg_functions(&self) -> core::result::Result<DlssgFunctions, String> {
        Ok(resolve_feature_functions!(self, kFeatureDLSS_G, DlssgFunctions { slDLSSGGetState, slDLSSGSetOptions }))
    }

    /// Needs `slInit` with `kFeatureReflex`, then `slSetD3DDevice`, else eErrorNotInitialized.
    pub fn reflex_functions(&self) -> core::result::Result<ReflexFunctions, String> {
        Ok(resolve_feature_functions!(self, kFeatureReflex, ReflexFunctions { slReflexGetState, slReflexSleep, slReflexSetOptions }))
    }

    /// Needs `slInit` with `kFeaturePCL`, then `slSetD3DDevice`, else eErrorNotInitialized.
    pub fn pcl_functions(&self) -> core::result::Result<PclFunctions, String> {
        Ok(resolve_feature_functions!(self, kFeaturePCL, PclFunctions { slPCLGetState, slPCLSetMarker, slPCLSetOptions }))
    }

    fn feature_function<T: Copy>(&self, feature: Feature, name: &'static str) -> core::result::Result<T, String> {
        const { assert!(size_of::<T>() == size_of::<usize>()) };
        let mut function: *mut c_void = null_mut();
        let result = unsafe { (self.slGetFeatureFunction)(feature, name.as_ptr().cast(), &mut function) };
        if !result.is_ok() || function.is_null() {
            return Err(format!("slGetFeatureFunction({}): {result}", name.trim_end_matches('\0')));
        }
        Ok(unsafe { std::mem::transmute_copy(&function) })
    }
}

fn to_wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

type PfnWinVerifyTrust = unsafe extern "system" fn(hwnd: *mut c_void, action: *mut GUID, data: *mut c_void) -> i32;
type PfnCryptQueryObject = unsafe extern "system" fn(
    object_type: u32,
    object: *const c_void,
    expected_content_types: u32,
    expected_format_types: u32,
    flags: u32,
    encoding: *mut u32,
    content_type: *mut u32,
    format_type: *mut u32,
    store: *mut *mut c_void,
    msg: *mut *mut c_void,
    context: *mut *const c_void,
) -> i32;
type PfnCryptMsgGetParam = unsafe extern "system" fn(msg: *mut c_void, param_type: u32, index: u32, data: *mut c_void, size: *mut u32) -> i32;
type PfnCryptMsgOpenToDecode = unsafe extern "system" fn(
    encoding: u32,
    flags: u32,
    msg_type: u32,
    provider: usize,
    recipient: *mut CERT_INFO,
    stream: *mut c_void,
) -> *mut c_void;
type PfnCryptMsgUpdate = unsafe extern "system" fn(msg: *mut c_void, data: *const u8, size: u32, last: i32) -> i32;
type PfnCryptMsgClose = unsafe extern "system" fn(msg: *mut c_void) -> i32;
type PfnCertOpenStore = unsafe extern "system" fn(provider: PCSTR, encoding: u32, crypt_provider: usize, flags: u32, para: *const c_void) -> *mut c_void;
type PfnCertCloseStore = unsafe extern "system" fn(store: *mut c_void, flags: u32) -> i32;
type PfnCertFindCertificateInStore = unsafe extern "system" fn(
    store: *mut c_void,
    encoding: u32,
    find_flags: u32,
    find_type: u32,
    find_para: *const c_void,
    previous: *const CERT_CONTEXT,
) -> *const CERT_CONTEXT;
type PfnCertFreeCertificateContext = unsafe extern "system" fn(context: *const CERT_CONTEXT) -> i32;
type PfnCertGetNameStringW =
    unsafe extern "system" fn(context: *const CERT_CONTEXT, name_type: u32, flags: u32, type_para: *const c_void, name: *mut u16, len: u32) -> u32;
type PfnCryptDecodeObjectEx = unsafe extern "system" fn(
    encoding: u32,
    struct_type: PCSTR,
    encoded: *const u8,
    encoded_size: u32,
    flags: u32,
    decode_para: *const c_void,
    decoded: *mut c_void,
    decoded_size: *mut u32,
) -> i32;

struct SignatureApi {
    win_verify_trust: PfnWinVerifyTrust,
    crypt_query_object: PfnCryptQueryObject,
    crypt_msg_get_param: PfnCryptMsgGetParam,
    crypt_msg_open_to_decode: PfnCryptMsgOpenToDecode,
    crypt_msg_update: PfnCryptMsgUpdate,
    crypt_msg_close: PfnCryptMsgClose,
    cert_open_store: PfnCertOpenStore,
    cert_close_store: PfnCertCloseStore,
    cert_find_certificate_in_store: PfnCertFindCertificateInStore,
    cert_free_certificate_context: PfnCertFreeCertificateContext,
    cert_get_name_string_w: PfnCertGetNameStringW,
    crypt_decode_object_ex: PfnCryptDecodeObjectEx,
}

fn signature_api() -> core::result::Result<&'static SignatureApi, String> {
    static API: OnceLock<core::result::Result<SignatureApi, String>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        // System32 only, like sl_security.h, so a wintrust.dll planted by the game is ignored.
        let wintrust = LoadLibraryExW(w!("wintrust.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|e| format!("wintrust.dll: {e}"))?;
        let crypt32 = LoadLibraryExW(w!("crypt32.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|e| format!("crypt32.dll: {e}"))?;
        Ok(SignatureApi {
            win_verify_trust: resolve_export(wintrust, "WinVerifyTrust\0")?,
            crypt_query_object: resolve_export(crypt32, "CryptQueryObject\0")?,
            crypt_msg_get_param: resolve_export(crypt32, "CryptMsgGetParam\0")?,
            crypt_msg_open_to_decode: resolve_export(crypt32, "CryptMsgOpenToDecode\0")?,
            crypt_msg_update: resolve_export(crypt32, "CryptMsgUpdate\0")?,
            crypt_msg_close: resolve_export(crypt32, "CryptMsgClose\0")?,
            cert_open_store: resolve_export(crypt32, "CertOpenStore\0")?,
            cert_close_store: resolve_export(crypt32, "CertCloseStore\0")?,
            cert_find_certificate_in_store: resolve_export(crypt32, "CertFindCertificateInStore\0")?,
            cert_free_certificate_context: resolve_export(crypt32, "CertFreeCertificateContext\0")?,
            cert_get_name_string_w: resolve_export(crypt32, "CertGetNameStringW\0")?,
            crypt_decode_object_ex: resolve_export(crypt32, "CryptDecodeObjectEx\0")?,
        })
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// Port of `sl::security::verifyEmbeddedSignature`; `path` must be absolute.
pub fn verify_embedded_signature(path: &Path) -> core::result::Result<(), String> {
    let api = signature_api()?;
    let wide_path = to_wide(path);
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide_path.as_ptr()),
        ..Default::default()
    };
    let mut strong_sign_policy = CERT_STRONG_SIGN_PARA {
        cbSize: size_of::<CERT_STRONG_SIGN_PARA>() as u32,
        dwInfoChoice: CERT_STRONG_SIGN_OID_INFO_CHOICE,
        // windows-rs declares szOID_CERT_STRONG_SIGN_OS_CURRENT as UTF-16, the API wants ANSI.
        Anonymous: CERT_STRONG_SIGN_PARA_0 { pszOID: PSTR(c"1.3.6.1.4.1.311.72.1.1".as_ptr() as *mut u8) },
    };
    let mut signature_settings = WINTRUST_SIGNATURE_SETTINGS {
        cbStruct: size_of::<WINTRUST_SIGNATURE_SETTINGS>() as u32,
        dwIndex: 0,
        dwFlags: WSS_GET_SECONDARY_SIG_COUNT | WSS_VERIFY_SPECIFIC,
        pCryptoPolicy: &raw mut strong_sign_policy,
        ..Default::default()
    };
    let mut trust_data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &raw mut file_info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        pSignatureSettings: &raw mut signature_settings,
        ..Default::default()
    };
    let mut policy = WINTRUST_ACTION_GENERIC_VERIFY_V2;

    let display = path.display();
    let status = unsafe { (api.win_verify_trust)(null_mut(), &mut policy, (&raw mut trust_data).cast()) };
    let verdict = if status != 0 {
        Err(format!("{display} is NOT correctly signed (WinVerifyTrust {status:#x})"))
    } else if unsafe { (*trust_data.pSignatureSettings).cSecondarySigs } != 1 {
        Err(format!("{display} does not have the secondary NVIDIA signature"))
    } else if !unsafe { is_signed_by_nvidia(api, &wide_path) } {
        Err(format!("{display} secondary signature is not NVIDIA's Streamline key"))
    } else {
        Ok(())
    };

    trust_data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe { (api.win_verify_trust)(null_mut(), &mut policy, (&raw mut trust_data).cast()) };
    verdict
}

/// Valid Authenticode signature from NVIDIA Corporation, what NGX accepts for its own providers.
pub fn verify_nvidia_publisher(path: &Path) -> core::result::Result<(), String> {
    let api = signature_api()?;
    let wide_path = to_wide(path);
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide_path.as_ptr()),
        ..Default::default()
    };
    let mut trust_data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &raw mut file_info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        ..Default::default()
    };
    let mut policy = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe { (api.win_verify_trust)(null_mut(), &mut policy, (&raw mut trust_data).cast()) };
    trust_data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe { (api.win_verify_trust)(null_mut(), &mut policy, (&raw mut trust_data).cast()) };
    let display = path.display();
    if status != 0 {
        return Err(format!("{display} is NOT correctly signed (WinVerifyTrust {status:#x})"));
    }
    match unsafe { signer_organization(api, &wide_path) } {
        Some(organization) if organization == "NVIDIA Corporation" => Ok(()),
        organization => Err(format!("{display} is signed by {organization:?}, not NVIDIA Corporation")),
    }
}

/// O= of the primary signer's certificate.
unsafe fn signer_organization(api: &SignatureApi, wide_path: &[u16]) -> Option<String> {
    const CERT_NAME_ATTR_TYPE: u32 = 3;
    let (mut encoding, mut content_type, mut format_type) = (0u32, 0u32, 0u32);
    let mut store: *mut c_void = null_mut();
    let mut msg: *mut c_void = null_mut();
    let queried = unsafe {
        (api.crypt_query_object)(
            CERT_QUERY_OBJECT_FILE.0,
            wide_path.as_ptr().cast(),
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED.0,
            CERT_QUERY_FORMAT_FLAG_BINARY.0,
            0,
            &mut encoding,
            &mut content_type,
            &mut format_type,
            &mut store,
            &mut msg,
            null_mut(),
        )
    };
    if queried == 0 {
        return None;
    }
    let organization = unsafe { signer_info(api, msg) }.and_then(|buffer| {
        let signer = unsafe { &*buffer.as_ptr().cast::<CMSG_SIGNER_INFO>() };
        let subject = CERT_INFO { Issuer: signer.Issuer, SerialNumber: signer.SerialNumber, ..Default::default() };
        let certificate = unsafe {
            (api.cert_find_certificate_in_store)(store, ASN_ENCODING, 0, CERT_FIND_SUBJECT_CERT.0, (&raw const subject).cast(), null())
        };
        if certificate.is_null() {
            return None;
        }
        let mut name = [0u16; 256];
        let oid = c"2.5.4.10";
        let len = unsafe {
            (api.cert_get_name_string_w)(certificate, CERT_NAME_ATTR_TYPE, 0, oid.as_ptr().cast(), name.as_mut_ptr(), name.len() as u32)
        } as usize;
        unsafe { (api.cert_free_certificate_context)(certificate) };
        (len > 1).then(|| String::from_utf16_lossy(&name[..len - 1]))
    });
    unsafe {
        (api.crypt_msg_close)(msg);
        (api.cert_close_store)(store, CERT_CLOSE_STORE_FORCE_FLAG);
    }
    organization
}

const ASN_ENCODING: u32 = X509_ASN_ENCODING.0 | PKCS_7_ASN_ENCODING.0;

const STREAMLINE_PUBLIC_KEY: [u8; 411] = [
    0x52, 0x53, 0x41, 0x31, 0x00, 0x0c, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x80, 0x01, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0xc1, 0x8e, 0x40, 0xc3, 0xf5,
    0xa7, 0x01, 0x9a, 0x37, 0x6b, 0x47, 0xa8, 0x58, 0xe8, 0xbe, 0xe3, 0x55, 0x0a, 0xee, 0x0f, 0x0d,
    0x32, 0xaa, 0x12, 0xf9, 0x56, 0x7f, 0x5d, 0xfd, 0x82, 0x09, 0x33, 0x21, 0x42, 0xf2, 0xe8, 0x74,
    0x98, 0x51, 0xb3, 0x88, 0x74, 0xcd, 0x00, 0x6e, 0xb1, 0x08, 0x10, 0x4b, 0xf1, 0xda, 0xd6, 0x97,
    0x87, 0xd4, 0x9c, 0xb1, 0x13, 0xa8, 0xa2, 0x86, 0x15, 0x0e, 0xc1, 0xa5, 0x9c, 0xe5, 0x90, 0x9b,
    0xbe, 0x69, 0xdc, 0x6a, 0x82, 0xbe, 0xb4, 0x4b, 0x4b, 0xfa, 0x95, 0x8e, 0xc1, 0xfc, 0x2b, 0x61,
    0x95, 0xd1, 0x91, 0xed, 0xeb, 0x87, 0xe7, 0x09, 0x84, 0x05, 0x41, 0x03, 0xb0, 0x2d, 0xd4, 0x39,
    0x7f, 0x62, 0x06, 0x56, 0x33, 0x93, 0x7e, 0x77, 0x54, 0x06, 0x77, 0x2b, 0x75, 0x05, 0xbc, 0xeb,
    0x98, 0xea, 0xc0, 0xa2, 0xca, 0x98, 0x86, 0x0f, 0x10, 0x65, 0xde, 0x19, 0x2c, 0xa6, 0x1e, 0x93,
    0xb0, 0x92, 0x5d, 0x5f, 0x5b, 0x6f, 0x79, 0x6d, 0x2c, 0x76, 0xa6, 0x67, 0x50, 0xaa, 0x8f, 0xc2,
    0x4c, 0xf1, 0x08, 0xf7, 0xc0, 0x27, 0x29, 0xf0, 0x68, 0xf4, 0x64, 0x00, 0x1c, 0xb6, 0x28, 0x1e,
    0x25, 0xb8, 0xf3, 0x8a, 0xd1, 0x6e, 0x65, 0xa3, 0x61, 0x9d, 0xf8, 0xca, 0x4a, 0x41, 0x60, 0x80,
    0x62, 0xdf, 0x41, 0xa4, 0x8b, 0xdc, 0x97, 0xee, 0xeb, 0x64, 0x6f, 0xe4, 0x8f, 0x4b, 0xdf, 0x24,
    0x01, 0x80, 0xd9, 0xb4, 0x0a, 0xec, 0x0d, 0x3e, 0xb7, 0x76, 0xba, 0xe9, 0xe7, 0xde, 0x07, 0xdd,
    0x30, 0xc8, 0x4a, 0x14, 0x79, 0xec, 0x15, 0xed, 0x5c, 0xc6, 0xcc, 0xd4, 0xe6, 0x06, 0x3c, 0x42,
    0x92, 0x10, 0xf7, 0x7c, 0x80, 0x1e, 0x78, 0xd3, 0xb4, 0x9f, 0xc2, 0x3b, 0xa8, 0x7b, 0xa0, 0xe3,
    0x0c, 0xd9, 0xad, 0x2e, 0x09, 0x72, 0xe2, 0x8f, 0x54, 0x28, 0x87, 0x3c, 0xba, 0x7c, 0x97, 0x80,
    0xdc, 0x09, 0xb5, 0x12, 0x34, 0x78, 0x9a, 0x26, 0xd0, 0xa3, 0xa7, 0xa7, 0x1b, 0x25, 0x19, 0xe5,
    0x6e, 0xbe, 0xd7, 0x5a, 0x91, 0x32, 0xc4, 0xa9, 0x2f, 0xcc, 0xd5, 0x82, 0x4b, 0x5b, 0x9f, 0xad,
    0xf3, 0x2f, 0xed, 0x4f, 0x33, 0xe1, 0x50, 0x33, 0xd6, 0x90, 0x79, 0x22, 0xe5, 0x1c, 0xc7, 0x35,
    0xe7, 0x58, 0xe6, 0xb4, 0x8b, 0xc4, 0x28, 0x20, 0xec, 0xca, 0x70, 0xbb, 0x02, 0x1b, 0x48, 0xd8,
    0x84, 0x51, 0x24, 0x33, 0x2a, 0x08, 0xb1, 0x15, 0x4e, 0xbc, 0x88, 0xa5, 0xe1, 0x37, 0x76, 0x70,
    0xe6, 0xdf, 0x3f, 0x73, 0xfd, 0x0d, 0x8a, 0xd9, 0x0d, 0xa5, 0x35, 0xb2, 0xb4, 0x01, 0x42, 0x96,
    0xc4, 0xaa, 0x1c, 0xeb, 0x68, 0x62, 0x36, 0xbf, 0xef, 0x5e, 0x2a, 0x3d, 0x18, 0x91, 0x8b, 0x92,
    0x0a, 0x1e, 0xce, 0x98, 0x5b, 0x7b, 0x64, 0x42, 0x09, 0xb0, 0x1d,
];

/// `CMSG_SIGNER_INFO` blob, kept in a u64 buffer for alignment.
unsafe fn signer_info(api: &SignatureApi, msg: *mut c_void) -> Option<Vec<u64>> {
    let mut size = 0u32;
    unsafe { (api.crypt_msg_get_param)(msg, CMSG_SIGNER_INFO_PARAM, 0, null_mut(), &mut size) };
    if size == 0 {
        return None;
    }
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    let ok = unsafe { (api.crypt_msg_get_param)(msg, CMSG_SIGNER_INFO_PARAM, 0, buffer.as_mut_ptr().cast(), &mut size) };
    (ok != 0).then_some(buffer)
}

unsafe fn is_signed_by_nvidia(api: &SignatureApi, wide_path: &[u16]) -> bool {
    let mut encoding = 0u32;
    let mut content_type = 0u32;
    let mut format_type = 0u32;
    let mut store: *mut c_void = null_mut();
    let mut msg: *mut c_void = null_mut();
    let queried = unsafe {
        (api.crypt_query_object)(
            CERT_QUERY_OBJECT_FILE.0,
            wide_path.as_ptr().cast(),
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED.0,
            CERT_QUERY_FORMAT_FLAG_BINARY.0,
            0,
            &mut encoding,
            &mut content_type,
            &mut format_type,
            &mut store,
            &mut msg,
            null_mut(),
        )
    };
    if queried == 0 {
        return false;
    }

    let valid = unsafe { signer_info(api, msg) }.is_some_and(|buffer| {
        let signer = unsafe { &*buffer.as_ptr().cast::<CMSG_SIGNER_INFO>() };
        let attributes = &signer.UnauthAttrs;
        if attributes.cAttr == 0 || attributes.rgAttr.is_null() {
            return false;
        }
        let attributes = unsafe { std::slice::from_raw_parts(attributes.rgAttr, attributes.cAttr as usize) };
        let nested_oid = c"1.3.6.1.4.1.311.2.4.1";
        attributes
            .iter()
            .find(|attribute| unsafe { CStr::from_ptr(attribute.pszObjId.0 as *const c_char) } == nested_oid)
            .is_some_and(|attribute| unsafe { nested_signature_is_streamline(api, attribute) })
    });

    unsafe {
        (api.crypt_msg_close)(msg);
        (api.cert_close_store)(store, CERT_CLOSE_STORE_FORCE_FLAG);
    }
    valid
}

unsafe fn nested_signature_is_streamline(api: &SignatureApi, attribute: &CRYPT_ATTRIBUTE) -> bool {
    if attribute.cValue == 0 || attribute.rgValue.is_null() {
        return false;
    }
    let value = unsafe { &*attribute.rgValue };
    let msg = unsafe { (api.crypt_msg_open_to_decode)(ASN_ENCODING, 0, 0, 0, null_mut(), null_mut()) };
    if msg.is_null() {
        return false;
    }
    let mut valid = false;
    if unsafe { (api.crypt_msg_update)(msg, value.pbData, value.cbData, 1) } != 0
        && let Some(buffer) = unsafe { signer_info(api, msg) }
    {
        let signer = unsafe { &*buffer.as_ptr().cast::<CMSG_SIGNER_INFO>() };
        let pkcs7 = CRYPT_INTEGER_BLOB { cbData: value.cbData, pbData: value.pbData };
        let store = unsafe { (api.cert_open_store)(CERT_STORE_PROV_PKCS7, ASN_ENCODING, 0, 0, (&raw const pkcs7).cast()) };
        if !store.is_null() {
            let subject = CERT_INFO { Issuer: signer.Issuer, SerialNumber: signer.SerialNumber, ..Default::default() };
            let certificate = unsafe {
                (api.cert_find_certificate_in_store)(store, ASN_ENCODING, 0, CERT_FIND_SUBJECT_CERT.0, (&raw const subject).cast(), null())
            };
            if !certificate.is_null() {
                let public_key = unsafe { &(*(*certificate).pCertInfo).SubjectPublicKeyInfo.PublicKey };
                let mut decoded: *mut c_void = null_mut();
                let mut decoded_size = 0u32;
                let ok = unsafe {
                    (api.crypt_decode_object_ex)(
                        ASN_ENCODING,
                        CNG_RSA_PUBLIC_KEY_BLOB,
                        public_key.pbData,
                        public_key.cbData,
                        CRYPT_ENCODE_ALLOC_FLAG.0,
                        null(),
                        (&raw mut decoded).cast(),
                        &mut decoded_size,
                    )
                };
                if ok != 0 {
                    let key = unsafe { std::slice::from_raw_parts(decoded.cast::<u8>(), decoded_size as usize) };
                    valid = key == STREAMLINE_PUBLIC_KEY;
                    unsafe { LocalFree(Some(HLOCAL(decoded))) };
                }
                unsafe { (api.cert_free_certificate_context)(certificate) };
            }
            unsafe { (api.cert_close_store)(store, CERT_CLOSE_STORE_FORCE_FLAG) };
        }
    }
    unsafe { (api.crypt_msg_close)(msg) };
    valid
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};
    use std::path::PathBuf;

    // ReflexReport2 has 4 bytes of tail padding, so the array's bytes are not all initialised.
    pub(super) const PADDED_DEFAULTS: &[&str] = &["ReflexState.frameReport2"];

    pub(super) fn hex_bytes<T>(value: &T) -> String {
        let bytes = unsafe { std::slice::from_raw_parts((value as *const T).cast::<u8>(), size_of::<T>()) };
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub(super) fn guid_text(guid: &StructType) -> String {
        let tail: String = guid.data4.iter().map(|b| format!("{b:02x}")).collect();
        format!("{:08x}-{:04x}-{:04x}-{tail}", guid.data1, guid.data2, guid.data3)
    }

    macro_rules! plain {
        ($out:ident, $t:ty; $($field:ident),* $(,)?) => {
            $out.push(format!("{} {} {}", stringify!($t), size_of::<$t>(), align_of::<$t>()));
            $($out.push(format!("{}.{} {}", stringify!($t), stringify!($field), offset_of!($t, $field)));)*
        };
    }

    macro_rules! defaults {
        ($out:ident, $t:ty; $($field:ident),* $(,)?) => {
            let value = <$t>::default();
            $($out.push(format!("{}.{} = {}", stringify!($t), stringify!($field), hex_bytes(&value.$field)));)*
        };
    }

    fn streamline_bin() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/streamline/bin")
    }

    #[test]
    fn print_layout() {
        let mut out = Vec::new();
        plain!(out, StructType; data1, data2, data3, data4);
        plain!(out, BaseStructure; next, structType, structVersion);
        plain!(out, uint2; x, y);
        plain!(out, uint3; x, y, z);
        plain!(out, float2; x, y);
        defaults!(out, float2; x, y);
        plain!(out, float3; x, y, z);
        defaults!(out, float3; x, y, z);
        plain!(out, float4; x, y, z, w);
        defaults!(out, float4; x, y, z, w);
        plain!(out, float4x4; row);
        defaults!(out, float4x4; row);
        plain!(out, Extent; top, left, width, height);
        defaults!(out, Extent; top, left, width, height);
        plain!(out, Version; major, minor, build);
        defaults!(out, Version; major, minor, build);
        plain!(out, APIError; hres, vkRes);
        plain!(out, FrameToken; base);
        out.push(format!("FrameToken.guid {}", guid_text(&FrameToken::STRUCT_TYPE)));
        plain!(out, Result;);
        plain!(out, LogLevel;);
        plain!(out, LogType;);
        plain!(out, ResourceType;);
        plain!(out, ResourceLifecycle;);
        plain!(out, PreferenceFlags;);
        plain!(out, EngineType;);
        plain!(out, RenderAPI;);
        plain!(out, FeatureRequirementFlags;);
        plain!(out, Boolean;);
        plain!(out, DLSSGMode;);
        plain!(out, DLSSGFlags;);
        plain!(out, DLSSGQueueParallelismMode;);
        plain!(out, DLSSGStatus;);
        plain!(out, ReflexMode;);
        plain!(out, PCLHotKey;);
        plain!(out, PCLMarker;);
        out.extend(ResourceAllocationDesc::layout_lines());
        out.extend(Resource::layout_lines());
        out.extend(ResourceTag::layout_lines());
        out.extend(Preferences::layout_lines());
        out.extend(ViewportHandle::layout_lines());
        out.extend(FeatureRequirements::layout_lines());
        out.extend(FeatureVersion::layout_lines());
        out.extend(AdapterInfo::layout_lines());
        out.extend(Constants::layout_lines());
        out.extend(DLSSGOptions::layout_lines());
        out.extend(DLSSGState::layout_lines());
        out.extend(ReflexOptions::layout_lines());
        out.extend(ReflexReport::layout_lines());
        out.extend(ReflexReport2::layout_lines());
        out.extend(ReflexState::layout_lines());
        out.extend(PCLOptions::layout_lines());
        out.extend(PCLState::layout_lines());
        out.push(format!("kSDKVersion {:#x}", kSDKVersion));
        for line in out {
            println!("LAYOUT {line}");
        }
    }

    #[test]
    fn interposer_signature_verifies() {
        let path = std::path::absolute(streamline_bin().join("sl.interposer.dll")).unwrap();
        assert!(path.exists(), "{} missing", path.display());
        verify_embedded_signature(&path).unwrap();
    }

    #[test]
    fn provider_publisher_verifies() {
        let path = std::path::absolute(streamline_bin().join("nvngx_dlssg.dll")).unwrap();
        assert!(path.exists(), "{} missing", path.display());
        verify_nvidia_publisher(&path).unwrap();
        assert!(verify_nvidia_publisher(&std::path::absolute(streamline_bin().join("nis.license.txt")).unwrap()).is_err());
    }

    #[test]
    fn unsigned_file_is_rejected() {
        let path = std::path::absolute(streamline_bin().join("nis.license.txt")).unwrap();
        assert!(verify_embedded_signature(&path).is_err());
    }

    #[test]
    fn interposer_exports_resolve() {
        SlApi::load(&streamline_bin(), true).unwrap();
    }
}
