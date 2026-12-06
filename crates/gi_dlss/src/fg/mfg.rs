//! Ada multi frame generation unlock, vendored from MFG Unlocker 1.7.3 (MIT, third_party/licenses).

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};

use memchr::memmem;
use windows::Win32::Foundation::{FreeLibrary, HMODULE, LUID};
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows::Win32::System::Diagnostics::Debug::{FlushInstructionCache, RtlLookupFunctionEntry};
use windows::Win32::System::LibraryLoader::{
    FindResourceW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
    GetModuleHandleExW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW, LoadResource,
    LockResource, SizeofResource,
};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_PROTECTION_FLAGS, PAGE_READONLY,
    PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect, VirtualQuery,
};
use windows::Win32::System::ProcessStatus::K32EnumProcessModules;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::{PCSTR, PCWSTR, s, w};

const SCN_EXECUTE: u32 = 0x2000_0000;
const SCN_READ: u32 = 0x4000_0000;
const SCN_WRITE: u32 = 0x8000_0000;

/// `mov edx,1|3|5; cmp ecx,edx; cmovb edx,ecx`: the wrapper's min(NGX maximum, compiled maximum).
const CLAMP_LEN: usize = 10;
const CLAMP_PATCH_AT: usize = 7;
const CLAMP_ORIGINAL: [u8; 3] = [0x0F, 0x42, 0xD1];
const CLAMP_PATCHED: [u8; 3] = [0x90, 0x90, 0x90];

/// `test dl,dl; je single_frame; mov esi,5`: the provider's count/index gate.
const GATE_LEN: usize = 13;
const GATE_PATCH_AT: usize = 2;
const GATE_ORIGINAL: [u8; 2] = [0x0F, 0x84];
const GATE_PATCHED: [u8; 2] = [0xEB, 0x04];
const GATE_TAIL: [u8; 9] = [0x03, 0x01, 0x00, 0x00, 0xBE, 0x05, 0x00, 0x00, 0x00];
const GATE_TARGET: [u8; 4] = [0x41, 0x83, 0xF8, 0x01];

const PROVIDER_VERSION: [u16; 4] = [310, 9, 16, 0];
const KERNEL_NAMES: [&str; 26] = [
    "BlendCandidatesFused",
    "BlendCandidatesFGLite",
    "Copy4Channel",
    "DL1Net_Input",
    "DL1Net_Output",
    "DetectMenus",
    "DetectMenusHudless",
    "Distortion",
    "DownsampleDistortion",
    "DownsampleRGBAndEstimateUIFused",
    "EstimateIntermMvecsScatter",
    "EstimatePrev2CurrScatter",
    "InitMvecQualityMask",
    "InputMvecProcessing",
    "MenuDetectionOutput",
    "OutputPull",
    "OutputPullMiddle",
    "OutputPush",
    "OutputPushFine",
    "Prev2CurrUnpackPull",
    "Prev2CurrPullMiddle",
    "Prev2CurrPush",
    "Prev2CurrPushFine",
    "Scatter3d",
    "WarpBlendingWeights",
    "ZeroBuffer",
];
const TEMPORAL_SLOT: usize = 10;
const DESCRIPTOR_LEN: usize = 48;
const NAME_LEN: usize = 96;
const FATBIN_MAGIC: u32 = 0xBA55_ED50;

const SOURCE_FATBIN_LEN: usize = 98704;
const SOURCE_FATBIN_SHA: &str = "FBA7599CC9CDC1EED947AD5ADB94436052E8C17AD7FD268C2590AB36A0C731E9";
const SOURCE_PTX_SHA: &str = "D1EB7A60C57915238AA228511DA16386F95AAAA5A0D1C1B7903F1DA8FB9519B4";
const OUTPUT_FATBIN_SHA: &str = "579ACF3317ED39B45AC0ABBC70F4DC812A53AE0F8B11E528B7B5542681E8BEF4";
const ENTRY_HEADER_LEN: usize = 104;
const SM120_ENTRY_LEN: usize = 28144;
const SM120_PAYLOAD: u64 = 28040;
const SM120_COMPRESSED: u32 = 28040;
const SM120_RAW: u64 = 90732;
const SM89_PAYLOAD: u64 = 30408;
const SM89_COMPRESSED: usize = 30402;
const SM89_RAW: usize = 99626;
const COMPRESSED_FLAGS: u64 = 0x2041;
const PLAIN_FLAGS: u64 = 0x41;

const JOIN_LABEL: &[u8] = b"$L__BB0_3:";
const MIDPOINT: &[u8] = b"0f3F000000";
const MUL_PREFIX: &[u8] = b"mul.ftz.f32 ";
const MIDPOINT_SITES: usize = 104;
const TEMPORAL_INPUT: &[u8] = b"ld.param.f32 %f134, [Kernel_EstimateIntermMvecsScatter_param_0+32];\r\n\
mov.f32 %f135, 0f3F800000;\r\n\
sub.ftz.f32 %f136, %f135, %f134;\r\n";

static WRAPPER: AtomicUsize = AtomicUsize::new(0);
static PROVIDER: AtomicUsize = AtomicUsize::new(0);
static APPLIED: OnceLock<Applied> = OnceLock::new();
static LOST_LOGGED: AtomicBool = AtomicBool::new(false);

/// Frames between checks that NGX still runs our patched provider while generating more than one.
pub const CHECK_INTERVAL: u64 = 60;

/// Absolute addresses of the patches and the retimed clone the temporal entry points at.
struct Applied {
    wrapper: usize,
    provider: usize,
    clamp: usize,
    gate: usize,
    entry: usize,
    clone: usize,
}

/// Patches our own sl.dlss_g.dll and nvngx_dlssg.dll in memory before slInit; all or nothing.
pub fn prepare(streamline: &Path, luid: LUID) {
    if !crate::config::get().frame_generation.unlock_mfg {
        crate::info!("mfg: unlock_mfg is off, DLSS-G stays at NVIDIA's limit");
        return;
    }
    // Proton's nvcuda.dll is an empty stub, so the GPU check could never pass.
    if crate::platform::is_wine() {
        crate::info!("mfg: unlock_mfg is not supported under Wine, DLSS-G stays at NVIDIA's limit");
        return;
    }
    match unsafe { unlock(streamline, luid) } {
        Ok(applied) => {
            let _ = APPLIED.set(applied);
            crate::info!("mfg: unlocked, DLSS-G can generate up to 5 frames per rendered frame");
        }
        Err(error) => crate::warn!("mfg: {error}, staying at NVIDIA's limit"),
    }
}

/// Drops our module references; call right before slShutdown so NGX never reloads a stock provider.
pub fn release() {
    for held in [&WRAPPER, &PROVIDER] {
        let module = held.swap(0, Ordering::Relaxed);
        if module != 0 {
            let _ = unsafe { FreeLibrary(HMODULE(module as _)) };
        }
    }
}

/// 1 once the patched modules are gone or another provider is loaded, otherwise no cap.
pub fn frames_cap() -> u32 {
    let Some(applied) = APPLIED.get() else { return u32::MAX };
    match unsafe { applied.check() } {
        Ok(()) => u32::MAX,
        Err(reason) => {
            if !LOST_LOGGED.swap(true, Ordering::Relaxed) {
                crate::warn!("mfg: {reason}, capping at 1 generated frame (x2)");
            }
            1
        }
    }
}

/// For the engage log line.
pub fn state() -> &'static str {
    match APPLIED.get() {
        None => "not applied",
        Some(_) if LOST_LOGGED.load(Ordering::Relaxed) => "lost",
        Some(_) => "retimed kernel",
    }
}

impl Applied {
    /// Streamline and NGX must still run the modules we patched, and no other DLSS-G provider.
    unsafe fn check(&self) -> Result<(), String> {
        if !is_mapped(self.wrapper) || !is_mapped(self.provider) {
            return Err("Streamline or NGX did not keep our patched modules loaded".into());
        }
        unsafe {
            let clamp = std::slice::from_raw_parts((self.clamp + CLAMP_PATCH_AT) as *const u8, CLAMP_PATCHED.len());
            let gate = std::slice::from_raw_parts((self.gate + GATE_PATCH_AT) as *const u8, GATE_PATCHED.len());
            if clamp != CLAMP_PATCHED || gate != GATE_PATCHED || (self.entry as *const usize).read_volatile() != self.clone {
                return Err("patched modules were reloaded or changed".into());
            }
        }
        if let Some(other) = other_provider_loaded(self.provider) {
            return Err(format!("another nvngx_dlssg.dll ({other}) is loaded and would run unpatched"));
        }
        Ok(())
    }
}

fn is_mapped(base: usize) -> bool {
    let mut module = HMODULE::default();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    unsafe { GetModuleHandleExW(flags, PCWSTR(base as _), &mut module) }.is_ok() && module.0 as usize == base
}

/// A same-or-newer copy (an NVIDIA app override) would run unpatched; NGX skips older driver copies.
fn other_provider_loaded(ours: usize) -> Option<String> {
    let mut modules = [HMODULE::default(); 1024];
    let mut needed = 0;
    let size = size_of_val(&modules) as u32;
    if !unsafe { K32EnumProcessModules(GetCurrentProcess(), modules.as_mut_ptr(), size, &mut needed) }.as_bool() {
        return Some("module list unavailable".into());
    }
    let count = (needed as usize / size_of::<HMODULE>()).min(modules.len());
    modules[..count].iter().filter(|module| module.0 as usize != ours).find_map(|&module| {
        let mut path = [0u16; 520];
        let len = unsafe { GetModuleFileNameW(Some(module), &mut path) } as usize;
        let path = String::from_utf16_lossy(&path[..len]);
        let name = path.rsplit(['\\', '/']).next()?;
        if !name.eq_ignore_ascii_case("nvngx_dlssg.dll") {
            return None;
        }
        let older = unsafe { module_version(module) }.is_some_and(|version| version < PROVIDER_VERSION);
        (!older).then_some(path)
    })
}

unsafe fn unlock(streamline: &Path, luid: LUID) -> Result<Applied, String> {
    let (major, minor) = cuda_capability(luid)?;
    if (major, minor) != (8, 9) {
        return Err(format!("GPU compute capability {major}.{minor} is not Ada (8.9), nothing to unlock"));
    }
    let wrapper_path = std::path::absolute(streamline.join("sl.dlss_g.dll")).map_err(|e| e.to_string())?;
    crate::ffi::sl::verify_embedded_signature(&wrapper_path)?;
    let wrapper = load(&wrapper_path)?;
    WRAPPER.store(wrapper.0 as usize, Ordering::Relaxed);
    let provider_path = std::path::absolute(streamline.join("nvngx_dlssg.dll")).map_err(|e| e.to_string())?;
    crate::ffi::sl::verify_nvidia_publisher(&provider_path)?;
    let provider = load(&provider_path)?;
    PROVIDER.store(provider.0 as usize, Ordering::Relaxed);
    let wrapper_version = unsafe { module_version(wrapper) }.ok_or("sl.dlss_g.dll has no version")?;
    let provider_version = unsafe { module_version(provider) }.ok_or("nvngx_dlssg.dll has no version")?;
    crate::info!("mfg: Ada GPU, sl.dlss_g.dll {}, nvngx_dlssg.dll {}", dotted(wrapper_version), dotted(provider_version));
    if provider_version != PROVIDER_VERSION {
        return Err(format!("nvngx_dlssg.dll {} has no known profile (needs {})", dotted(provider_version), dotted(PROVIDER_VERSION)));
    }
    let wrapper = unsafe { Image::new(wrapper) }.ok_or("sl.dlss_g.dll: bad PE image")?;
    let provider = unsafe { Image::new(provider) }.ok_or("nvngx_dlssg.dll: bad PE image")?;

    let clamp = locate_clamp(&wrapper)?;
    crate::info!(
        "mfg: sl.dlss_g.dll clamp found once at RVA {:#x} (compiled max {})",
        clamp - wrapper.base,
        unsafe { (clamp as *const u8).add(1).cast::<u32>().read_unaligned() }
    );
    let gate = unsafe { locate_gate(&provider) }?;
    crate::info!("mfg: nvngx_dlssg.dll count gate found once at RVA {:#x}", gate - provider.base);
    let temporal = unsafe { locate_temporal(&provider) }?;
    crate::info!(
        "mfg: nvngx_dlssg.dll temporal kernel table found once, slot {TEMPORAL_SLOT} entry at RVA {:#x}, retimed fatbin {} bytes",
        temporal.entry - provider.base,
        temporal.fatbin.len()
    );

    // Clamp last: if anything before it fails, DLSS-G still reports NVIDIA's own maximum.
    let clone = unsafe { build_clone(&temporal) }.map_err(|e| format!("temporal kernel not prepared: {e}"))?;
    if let Err(error) = unsafe { swap_entry(temporal.entry, temporal.descriptor, clone) } {
        let _ = unsafe { VirtualFree(clone as _, 0, MEM_RELEASE) };
        return Err(format!("temporal kernel not swapped: {error}"));
    }
    crate::info!("mfg: retimed temporal kernel in at RVA {:#x}", temporal.entry - provider.base);
    if let Err(error) = unsafe { patch_code(gate + GATE_PATCH_AT, &GATE_ORIGINAL, &GATE_PATCHED) } {
        unsafe { roll_back_entry(&temporal, clone) };
        return Err(format!("count gate not patched: {error}"));
    }
    crate::info!("mfg: applied count gate at RVA {:#x}", gate + GATE_PATCH_AT - provider.base);
    if let Err(error) = unsafe { patch_code(clamp + CLAMP_PATCH_AT, &CLAMP_ORIGINAL, &CLAMP_PATCHED) } {
        unsafe { roll_back_gate(gate) };
        unsafe { roll_back_entry(&temporal, clone) };
        return Err(format!("clamp not patched: {error}"));
    }
    crate::info!("mfg: applied clamp at RVA {:#x}", clamp + CLAMP_PATCH_AT - wrapper.base);
    Ok(Applied {
        wrapper: wrapper.base,
        provider: provider.base,
        clamp,
        gate,
        entry: temporal.entry,
        clone,
    })
}

/// Points the temporal entry back at the stock descriptor; the clone is freed only if that held.
unsafe fn roll_back_entry(temporal: &Temporal, clone: usize) {
    match unsafe { swap_entry(temporal.entry, clone, temporal.descriptor) } {
        Ok(()) => {
            let _ = unsafe { VirtualFree(clone as _, 0, MEM_RELEASE) };
            crate::info!("mfg: rolled back temporal kernel");
        }
        Err(error) => crate::error!("mfg: temporal kernel not rolled back: {error}"),
    }
}

/// Puts the count gate back after the clamp patch failed.
unsafe fn roll_back_gate(gate: usize) {
    match unsafe { patch_code(gate + GATE_PATCH_AT, &GATE_PATCHED, &GATE_ORIGINAL) } {
        Ok(()) => crate::info!("mfg: rolled back count gate"),
        Err(error) => crate::error!("mfg: count gate not rolled back: {error}"),
    }
}

/// Held until `release`, so Streamline and NGX get these same patched modules by path.
fn load(path: &Path) -> Result<HMODULE, String> {
    let path = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_WITH_ALTERED_SEARCH_PATH) }.map_err(|e| format!("{}: {e}", path.display()))
}

fn dotted(version: [u16; 4]) -> String {
    format!("{}.{}.{}.{}", version[0], version[1], version[2], version[3])
}

/// Compute capability of the CUDA device on `luid`, the check MFG Unlocker uses for Ada.
fn cuda_capability(luid: LUID) -> Result<(i32, i32), String> {
    type Init = unsafe extern "system" fn(u32) -> i32;
    type Count = unsafe extern "system" fn(*mut i32) -> i32;
    type Get = unsafe extern "system" fn(*mut i32, i32) -> i32;
    type Attribute = unsafe extern "system" fn(*mut i32, i32, i32) -> i32;
    type Luid = unsafe extern "system" fn(*mut u8, *mut u32, i32) -> i32;
    const MAJOR: i32 = 75;
    const MINOR: i32 = 76;
    unsafe {
        let cuda = LoadLibraryExW(w!("nvcuda.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|e| format!("nvcuda.dll: {e}"))?;
        let find = |name: PCSTR| GetProcAddress(cuda, name).ok_or("nvcuda.dll is missing an export");
        let init: Init = std::mem::transmute(find(s!("cuInit"))?);
        let count: Count = std::mem::transmute(find(s!("cuDeviceGetCount"))?);
        let get: Get = std::mem::transmute(find(s!("cuDeviceGet"))?);
        let attribute: Attribute = std::mem::transmute(find(s!("cuDeviceGetAttribute"))?);
        let device_luid: Luid = std::mem::transmute(find(s!("cuDeviceGetLuid"))?);
        let mut devices = 0;
        if init(0) != 0 || count(&mut devices) != 0 {
            return Err("CUDA did not initialize".into());
        }
        let wanted = [luid.LowPart.to_le_bytes(), luid.HighPart.to_le_bytes()].concat();
        let mut found = Vec::new();
        for ordinal in 0..devices {
            let (mut device, mut major, mut minor, mut raw, mut mask) = (0, 0, 0, [0u8; 8], 0);
            if get(&mut device, ordinal) != 0
                || attribute(&mut major, MAJOR, device) != 0
                || attribute(&mut minor, MINOR, device) != 0
                || device_luid(raw.as_mut_ptr(), &mut mask, device) != 0
            {
                return Err(format!("CUDA device {ordinal} did not answer"));
            }
            if raw[..] == wanted[..] {
                found.push((major, minor));
            }
        }
        match found[..] {
            [capability] => Ok(capability),
            _ => Err(format!("{} CUDA devices match the adapter LUID", found.len())),
        }
    }
}

unsafe fn module_version(module: HMODULE) -> Option<[u16; 4]> {
    unsafe {
        let info = FindResourceW(Some(module), PCWSTR(1 as _), PCWSTR(16 as _));
        if info.0.is_null() {
            return None;
        }
        let data = LockResource(LoadResource(Some(module), info).ok()?) as *const u8;
        if data.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(data, SizeofResource(Some(module), info) as usize);
        let at = memmem::find(bytes, &0xFEEF_04BDu32.to_le_bytes())?;
        let ms = u32_at(bytes, at + 8)?;
        let ls = u32_at(bytes, at + 12)?;
        Some([(ms >> 16) as u16, ms as u16, (ls >> 16) as u16, ls as u16])
    }
}

struct Section {
    rva: usize,
    len: usize,
    flags: u32,
}

/// A loaded PE image, read through its own headers.
struct Image {
    base: usize,
    len: usize,
    sections: Vec<Section>,
}

impl Image {
    unsafe fn new(module: HMODULE) -> Option<Image> {
        let base = module.0 as usize;
        let read16 = |at: usize| unsafe { (at as *const u16).read_unaligned() } as usize;
        let read32 = |at: usize| unsafe { (at as *const u32).read_unaligned() } as usize;
        if base == 0 || read16(base) != 0x5A4D {
            return None;
        }
        let nt = base + read32(base + 0x3C);
        let optional = nt + 24;
        if read32(nt) != 0x4550 || read16(optional) != 0x20B {
            return None;
        }
        let len = read32(optional + 56);
        let table = optional + read16(nt + 20);
        let sections = (0..read16(nt + 6))
            .map(|index| table + index * 40)
            .map(|header| Section { rva: read32(header + 12), len: read32(header + 8), flags: read32(header + 36) as u32 })
            .filter(|section| section.rva < len)
            .map(|section| Section { len: section.len.min(len - section.rva), ..section })
            .collect();
        Some(Image { base, len, sections })
    }

    fn bytes(&self, section: &Section) -> &[u8] {
        unsafe { std::slice::from_raw_parts((self.base + section.rva) as *const u8, section.len) }
    }

    fn contains(&self, address: usize, len: usize) -> bool {
        address >= self.base && address - self.base <= self.len && len <= self.len - (address - self.base)
    }

    /// Addresses of `len`-byte matches in sections with all `with` flags and no `without` flags.
    fn scan(&self, with: u32, without: u32, len: usize, matches: fn(&[u8]) -> bool) -> Vec<usize> {
        self.sections
            .iter()
            .filter(|section| section.flags & with == with && section.flags & without == 0)
            .flat_map(|section| find_all(self.bytes(section), len, matches).into_iter().map(|offset| self.base + section.rva + offset))
            .collect()
    }

    fn c_str(&self, address: usize) -> Option<&[u8]> {
        if !self.contains(address, 1) {
            return None;
        }
        let len = NAME_LEN.min(self.len - (address - self.base));
        let bytes = unsafe { std::slice::from_raw_parts(address as *const u8, len) };
        Some(&bytes[..bytes.iter().position(|&byte| byte == 0)?])
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

fn find_all(bytes: &[u8], len: usize, matches: fn(&[u8]) -> bool) -> Vec<usize> {
    (0..(bytes.len() + 1).saturating_sub(len)).filter(|&offset| matches(&bytes[offset..offset + len])).collect()
}

fn is_clamp(bytes: &[u8]) -> bool {
    bytes.len() >= CLAMP_LEN
        && bytes[0] == 0xBA
        && matches!(u32_at(bytes, 1), Some(1 | 3 | 5))
        && bytes[5..7] == [0x3B, 0xCA]
        && (bytes[7..10] == CLAMP_ORIGINAL || bytes[7..10] == CLAMP_PATCHED)
}

fn is_gate(bytes: &[u8]) -> bool {
    bytes.len() >= GATE_LEN
        && bytes[..2] == [0x84, 0xD2]
        && (bytes[2..4] == GATE_ORIGINAL || bytes[2..4] == GATE_PATCHED)
        && bytes[4..13] == GATE_TAIL
}

fn exactly_one(hits: Vec<usize>, what: &str) -> Result<usize, String> {
    match hits[..] {
        [one] => Ok(one),
        _ => Err(format!("{what} found {} times, need exactly 1", hits.len())),
    }
}

unsafe fn protection(address: usize) -> Option<PAGE_PROTECTION_FLAGS> {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let size = unsafe { VirtualQuery(Some(address as _), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    (size == size_of::<MEMORY_BASIC_INFORMATION>() && info.State == MEM_COMMIT).then_some(PAGE_PROTECTION_FLAGS(info.Protect.0 & 0xFF))
}

fn locate_clamp(image: &Image) -> Result<usize, String> {
    exactly_one(image.scan(SCN_EXECUTE, 0, CLAMP_LEN, is_clamp), "sl.dlss_g.dll clamp")
}

unsafe fn locate_gate(image: &Image) -> Result<usize, String> {
    let site = exactly_one(image.scan(SCN_EXECUTE, 0, GATE_LEN, is_gate), "nvngx_dlssg.dll count gate")?;
    let target = site + 8 + 0x103;
    if !image.contains(target, GATE_TARGET.len()) || unsafe { std::slice::from_raw_parts(target as *const u8, 4) } != GATE_TARGET {
        return Err("count gate branch target is not the single-frame path".into());
    }
    if (site + GATE_PATCH_AT) % 2 != 0 {
        return Err("count gate is not 2-byte aligned".into());
    }
    let mut image_base = 0u64;
    let function = unsafe { RtlLookupFunctionEntry(site as u64, &mut image_base, None) };
    if function.is_null() || image_base as usize != image.base {
        return Err("count gate has no unwind entry in nvngx_dlssg.dll".into());
    }
    let (begin, end) = unsafe { ((*function).BeginAddress as usize, (*function).EndAddress as usize) };
    if begin > site - image.base || end <= target - image.base + GATE_TARGET.len() {
        return Err("count gate and its target are in different functions".into());
    }
    let ends = [site, site + GATE_LEN - 1, target, target + GATE_TARGET.len() - 1];
    if ends.iter().any(|&at| unsafe { protection(at) } != Some(PAGE_EXECUTE_READ)) {
        return Err("count gate page is not PAGE_EXECUTE_READ".into());
    }
    Ok(site)
}

struct Temporal {
    entry: usize,
    descriptor: usize,
    fatbin: Vec<u8>,
}

/// The fatbin address and length of a `{name, fatbin, size, entry}` descriptor for `slot`.
fn descriptor_fatbin(image: &Image, descriptor: usize, slot: usize) -> Option<(usize, usize, u32)> {
    if !image.contains(descriptor, DESCRIPTOR_LEN) {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(descriptor as *const u8, DESCRIPTOR_LEN) };
    let name = image.c_str(u64_at(bytes, 0)? as usize)?;
    let entry = image.c_str(u64_at(bytes, 0x18)? as usize)?;
    if name != KERNEL_NAMES[slot].as_bytes() || entry.strip_prefix(b"Kernel_") != Some(name) {
        return None;
    }
    let fatbin = u64_at(bytes, 0x08)? as usize;
    let supplied = u32_at(bytes, 0x10)?;
    if !image.contains(fatbin, 16) {
        return None;
    }
    let header = unsafe { std::slice::from_raw_parts(fatbin as *const u8, 16) };
    let header_len = u16_at(header, 6)? as usize;
    let len = header_len.checked_add(u64_at(header, 8)? as usize)?;
    let fits = u32_at(header, 0)? == FATBIN_MAGIC && header_len >= 16 && image.contains(fatbin, len);
    (fits && (supplied == 0 || supplied as usize == len)).then_some((fatbin, len, supplied))
}

fn table_matches(image: &Image, table: usize) -> bool {
    (0..KERNEL_NAMES.len()).all(|slot| {
        let descriptor = unsafe { ((table + slot * 8) as *const usize).read_unaligned() };
        descriptor_fatbin(image, descriptor, slot).is_some()
    })
}

unsafe fn locate_temporal(image: &Image) -> Result<Temporal, String> {
    let table_len = KERNEL_NAMES.len() * 8;
    let mut tables = Vec::new();
    for section in image.sections.iter().filter(|s| s.flags & SCN_READ != 0 && s.flags & (SCN_WRITE | SCN_EXECUTE) == 0) {
        for offset in (0..(section.len + 1).saturating_sub(table_len)).step_by(8) {
            let table = image.base + section.rva + offset;
            let descriptor = unsafe { ((table + TEMPORAL_SLOT * 8) as *const usize).read() };
            if descriptor_fatbin(image, descriptor, TEMPORAL_SLOT).is_some() && table_matches(image, table) {
                tables.push(table);
            }
        }
    }
    let table = exactly_one(tables, "nvngx_dlssg.dll kernel table")?;
    let entry = table + TEMPORAL_SLOT * 8;
    let descriptor = unsafe { (entry as *const usize).read() };
    let (fatbin, len, supplied) = descriptor_fatbin(image, descriptor, TEMPORAL_SLOT).ok_or("temporal descriptor changed")?;
    if supplied == 0 {
        return Err("temporal descriptor size is still 0 (provider not initialized)".into());
    }
    if len != SOURCE_FATBIN_LEN {
        return Err(format!("temporal fatbin is {len} bytes, expected {SOURCE_FATBIN_LEN}"));
    }
    let source = unsafe { std::slice::from_raw_parts(fatbin as *const u8, len) };
    if sha256_hex(source) != SOURCE_FATBIN_SHA {
        return Err("temporal fatbin hash differs from the 310.9.16 profile".into());
    }
    let fatbin = retime_fatbin(source)?;
    if sha256_hex(&fatbin) != OUTPUT_FATBIN_SHA {
        return Err("retimed fatbin hash differs from MFG Unlocker's".into());
    }
    Ok(Temporal { entry, descriptor, fatbin })
}

/// Retimes the sm_89 PTX and drops the sm_89 cubin, so the driver has to JIT our PTX.
fn retime_fatbin(source: &[u8]) -> Result<Vec<u8>, String> {
    let sm120 = 16;
    let sm89 = sm120 + SM120_ENTRY_LEN;
    let layout = u32_at(source, 0) == Some(FATBIN_MAGIC)
        && u16_at(source, 6) == Some(16)
        && u64_at(source, 8) == Some(source.len() as u64 - 16)
        && u16_at(source, sm120) == Some(1)
        && u32_at(source, sm120 + 4) == Some(ENTRY_HEADER_LEN as u32)
        && u64_at(source, sm120 + 8) == Some(SM120_PAYLOAD)
        && u32_at(source, sm120 + 16) == Some(SM120_COMPRESSED)
        && u32_at(source, sm120 + 28) == Some(120)
        && u64_at(source, sm120 + 40) == Some(COMPRESSED_FLAGS)
        && u64_at(source, sm120 + 56) == Some(SM120_RAW)
        && u16_at(source, sm89) == Some(1)
        && u32_at(source, sm89 + 4) == Some(ENTRY_HEADER_LEN as u32)
        && u64_at(source, sm89 + 8) == Some(SM89_PAYLOAD)
        && u32_at(source, sm89 + 16) == Some(SM89_COMPRESSED as u32)
        && u32_at(source, sm89 + 28) == Some(89)
        && u64_at(source, sm89 + 40) == Some(COMPRESSED_FLAGS)
        && u64_at(source, sm89 + 56) == Some(SM89_RAW as u64);
    if !layout {
        return Err("temporal fatbin layout differs from the 310.9.16 profile".into());
    }
    let body = sm89 + ENTRY_HEADER_LEN;
    let compressed = source.get(body..body + SM89_COMPRESSED).ok_or("sm_89 PTX truncated")?;
    let ptx = decompress_lz(compressed, SM89_RAW).ok_or("sm_89 PTX did not decompress")?;
    if sha256_hex(&ptx) != SOURCE_PTX_SHA {
        return Err("sm_89 PTX hash differs from the 310.9.16 profile".into());
    }
    let ptx = retime_ptx(&ptx).ok_or("sm_89 PTX has an unexpected midpoint layout")?;
    let padded = ptx.len().next_multiple_of(8);
    let mut out = source[..body].to_vec();
    out.extend_from_slice(&ptx);
    out.resize(body + padded, 0);
    out[sm89 + 8..sm89 + 16].copy_from_slice(&(padded as u64).to_le_bytes());
    out[sm89 + 16..sm89 + 20].copy_from_slice(&0u32.to_le_bytes());
    out[sm89 + 40..sm89 + 48].copy_from_slice(&PLAIN_FLAGS.to_le_bytes());
    out[sm89 + 56..sm89 + 64].copy_from_slice(&0u64.to_le_bytes());
    let payload = (out.len() - 16) as u64;
    out[8..16].copy_from_slice(&payload.to_le_bytes());
    Ok(out)
}

/// Loads t from the kernel parameters and swaps the 104 hard-coded 0.5 factors for 1-t, then t.
fn retime_ptx(ptx: &[u8]) -> Option<Vec<u8>> {
    let labels: Vec<usize> = memmem::find_iter(ptx, JOIN_LABEL).collect();
    let [label] = labels[..] else { return None };
    let insertion = label + memchr::memchr(b'\n', &ptx[label..])? + 1;
    let sites: Vec<usize> = memmem::find_iter(ptx, MIDPOINT)
        .filter(|&at| ptx.get(at + MIDPOINT.len()) == Some(&b';'))
        .filter(|&at| {
            let line = ptx[..at].iter().rposition(|&byte| byte == b'\n').map_or(0, |newline| newline + 1);
            ptx[line..at].starts_with(MUL_PREFIX)
        })
        .collect();
    if sites.len() != MIDPOINT_SITES || sites[0] <= insertion {
        return None;
    }
    let mut out = Vec::with_capacity(ptx.len() + TEMPORAL_INPUT.len());
    out.extend_from_slice(&ptx[..insertion]);
    out.extend_from_slice(TEMPORAL_INPUT);
    let mut from = insertion;
    for (index, &at) in sites.iter().enumerate() {
        out.extend_from_slice(&ptx[from..at]);
        out.extend_from_slice(if index < MIDPOINT_SITES / 2 { b"%f136" } else { b"%f134" });
        from = at + MIDPOINT.len();
    }
    out.extend_from_slice(&ptx[from..]);
    Some(out)
}

/// NVIDIA's LZ4-style block codec as used in fatbin entries.
fn decompress_lz(input: &[u8], len: usize) -> Option<Vec<u8>> {
    fn extend(input: &[u8], at: &mut usize, mut value: usize) -> Option<usize> {
        loop {
            let byte = *input.get(*at)?;
            *at += 1;
            value += byte as usize;
            if byte != 0xFF {
                return Some(value);
            }
        }
    }
    let mut out = Vec::with_capacity(len);
    let mut at = 0;
    while at < input.len() {
        let token = input[at];
        at += 1;
        let mut literals = (token >> 4) as usize;
        if literals == 15 {
            literals = extend(input, &mut at, literals)?;
        }
        if out.len() + literals > len {
            return None;
        }
        out.extend_from_slice(input.get(at..at + literals)?);
        at += literals;
        if at == input.len() {
            break;
        }
        let back = u16_at(input, at)? as usize;
        at += 2;
        if back == 0 || back > out.len() {
            return None;
        }
        let mut copy = 4 + (token & 15) as usize;
        if token & 15 == 15 {
            copy = extend(input, &mut at, copy)?;
        }
        if out.len() + copy > len {
            return None;
        }
        for _ in 0..copy {
            out.push(out[out.len() - back]);
        }
    }
    (out.len() == len).then_some(out)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut digest = [0u8; 32];
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut digest) };
    if status.is_err() {
        return String::new();
    }
    digest.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// Runs `write` with `len` bytes at `address` writable, then restores the old protection.
unsafe fn with_writable<T>(address: usize, len: usize, writable: PAGE_PROTECTION_FLAGS, write: impl FnOnce() -> T) -> Result<T, String> {
    let before = unsafe { protection(address) }.ok_or("page not committed")?;
    let mut old = PAGE_PROTECTION_FLAGS(0);
    unsafe { VirtualProtect(address as _, len, writable, &mut old) }.map_err(|e| format!("VirtualProtect: {e}"))?;
    let result = write();
    let mut ignored = PAGE_PROTECTION_FLAGS(0);
    let restored = unsafe { VirtualProtect(address as _, len, old, &mut ignored) }.is_ok() && unsafe { protection(address) } == Some(before);
    if !restored {
        return Err(format!("protection at {address:#x} not restored to {:#x}", before.0));
    }
    Ok(result)
}

/// Swaps `original` for `patched` in code nobody runs yet, so the page can drop execute while written.
unsafe fn patch_code(address: usize, original: &[u8], patched: &[u8]) -> Result<(), String> {
    let site = unsafe { std::slice::from_raw_parts(address as *const u8, original.len()) };
    if site != original {
        return Err(format!("site holds {site:02X?}, not the stock bytes"));
    }
    unsafe {
        with_writable(address, patched.len(), PAGE_READWRITE, || {
            if patched.len() == 2 && address % 2 == 0 {
                AtomicU16::from_ptr(address as *mut u16).store(u16::from_le_bytes([patched[0], patched[1]]), Ordering::SeqCst);
            } else {
                std::ptr::copy_nonoverlapping(patched.as_ptr(), address as *mut u8, patched.len());
            }
        })?;
        let _ = FlushInstructionCache(GetCurrentProcess(), Some(address as _), patched.len());
        let written = std::slice::from_raw_parts(address as *const u8, patched.len());
        if written != patched {
            return Err(format!("site reads {written:02X?} after the write"));
        }
    }
    Ok(())
}

/// A read-only clone of the descriptor that carries the retimed fatbin; the table entry is untouched.
unsafe fn build_clone(temporal: &Temporal) -> Result<usize, String> {
    let len = DESCRIPTOR_LEN + temporal.fatbin.len();
    unsafe {
        let block = VirtualAlloc(None, len, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as *mut u8;
        if block.is_null() {
            return Err("VirtualAlloc failed".into());
        }
        std::ptr::copy_nonoverlapping(temporal.descriptor as *const u8, block, DESCRIPTOR_LEN);
        let fatbin = block.add(DESCRIPTOR_LEN);
        std::ptr::copy_nonoverlapping(temporal.fatbin.as_ptr(), fatbin, temporal.fatbin.len());
        block.add(0x08).cast::<usize>().write_unaligned(fatbin as usize);
        block.add(0x10).cast::<u32>().write_unaligned(temporal.fatbin.len() as u32);
        let mut old = PAGE_PROTECTION_FLAGS(0);
        if VirtualProtect(block as _, len, PAGE_READONLY, &mut old).is_err() {
            let _ = VirtualFree(block as _, 0, MEM_RELEASE);
            return Err("VirtualProtect on the clone failed".into());
        }
        Ok(block as usize)
    }
}

/// Moves the table entry from `from` to `to`; NGX reads it when DLSS-G loads its kernels.
unsafe fn swap_entry(entry: usize, from: usize, to: usize) -> Result<(), String> {
    let pointer = entry as *mut usize;
    unsafe {
        let swapped = with_writable(entry, size_of::<usize>(), PAGE_READWRITE, || {
            // Plain same-value write first: an interlocked one may not break copy-on-write.
            pointer.write_volatile(pointer.read_volatile());
            AtomicUsize::from_ptr(pointer).compare_exchange(from, to, Ordering::SeqCst, Ordering::SeqCst)
        });
        match swapped {
            Ok(Ok(_)) if pointer.read_volatile() == to => Ok(()),
            Ok(Ok(_)) => Err("table entry did not keep the new value".into()),
            Ok(Err(seen)) => Err(format!("table entry changed under us ({seen:#x})")),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_matches_only_supported_maximums() {
        let stock = [0xBA, 5, 0, 0, 0, 0x3B, 0xCA, 0x0F, 0x42, 0xD1];
        assert!(is_clamp(&stock));
        let mut patched = stock;
        patched[7..].copy_from_slice(&CLAMP_PATCHED);
        assert!(is_clamp(&patched));
        let mut four = stock;
        four[1] = 4;
        assert!(!is_clamp(&four));
        let mut other_cmov = stock;
        other_cmov[8] = 0x43;
        assert!(!is_clamp(&other_cmov));
        assert!(!is_clamp(&stock[..9]));
    }

    #[test]
    fn clamp_scan_counts_every_hit() {
        let mut code = vec![0xCC; 64];
        code[3..13].copy_from_slice(&[0xBA, 1, 0, 0, 0, 0x3B, 0xCA, 0x0F, 0x42, 0xD1]);
        assert_eq!(find_all(&code, CLAMP_LEN, is_clamp), vec![3]);
        code[40..50].copy_from_slice(&[0xBA, 3, 0, 0, 0, 0x3B, 0xCA, 0x90, 0x90, 0x90]);
        let hits = find_all(&code, CLAMP_LEN, is_clamp);
        assert_eq!(hits, vec![3, 40]);
        assert!(exactly_one(hits, "clamp").is_err());
        assert_eq!(find_all(&code[54..], CLAMP_LEN, is_clamp), Vec::<usize>::new());
    }

    #[test]
    fn gate_needs_exact_displacement() {
        let mut code = vec![0x90; 32];
        code[10..23].copy_from_slice(&[0x84, 0xD2, 0x0F, 0x84, 0x03, 0x01, 0x00, 0x00, 0xBE, 0x05, 0x00, 0x00, 0x00]);
        assert_eq!(find_all(&code, GATE_LEN, is_gate), vec![10]);
        code[12..14].copy_from_slice(&GATE_PATCHED);
        assert_eq!(find_all(&code, GATE_LEN, is_gate), vec![10]);
        code[14] = 0x04;
        assert!(find_all(&code, GATE_LEN, is_gate).is_empty());
    }

    #[test]
    fn lz_literals_and_overlapping_matches() {
        // "abc" then copy 4 + 15 + 1 = 20 bytes from 3 back, then literal "Z".
        let input = [0x3F, b'a', b'b', b'c', 3, 0, 1, 0x10, b'Z'];
        let out = decompress_lz(&input, 24).unwrap();
        assert_eq!(&out, b"abcabcabcabcabcabcabcabZ");
        assert!(decompress_lz(&input, 25).is_none());
        assert!(decompress_lz(&[0x10, b'a', 2, 0], 5).is_none());
    }

    fn synthetic_ptx(sites: usize) -> Vec<u8> {
        let mut ptx = b".entry Kernel_EstimateIntermMvecsScatter(\r\n.param .align 8 .b8 param_0[40]\r\n)\r\n".to_vec();
        ptx.extend_from_slice(b"mov.f32 %f2, 0f3F000000;\r\n$L__BB0_3:\r\n");
        for index in 0..sites {
            ptx.extend_from_slice(format!("mul.ftz.f32 %f{index}, %f{index}, 0f3F000000;\r\n").as_bytes());
        }
        ptx.extend_from_slice(b"ret;\r\n");
        ptx
    }

    #[test]
    fn ptx_gets_time_input_and_scales() {
        let out = String::from_utf8(retime_ptx(&synthetic_ptx(MIDPOINT_SITES)).unwrap()).unwrap();
        let label = out.find("$L__BB0_3:\r\n").unwrap() + "$L__BB0_3:\r\n".len();
        assert!(out[label..].starts_with(std::str::from_utf8(TEMPORAL_INPUT).unwrap()));
        assert_eq!(out.matches("0f3F000000").count(), 1);
        assert!(out.contains("mul.ftz.f32 %f0, %f0, %f136;"));
        assert!(out.contains("mul.ftz.f32 %f51, %f51, %f136;"));
        assert!(out.contains("mul.ftz.f32 %f52, %f52, %f134;"));
        assert!(out.contains("mul.ftz.f32 %f103, %f103, %f134;"));
    }

    #[test]
    fn ptx_with_wrong_site_count_is_refused() {
        assert!(retime_ptx(&synthetic_ptx(MIDPOINT_SITES - 1)).is_none());
        assert!(retime_ptx(&synthetic_ptx(MIDPOINT_SITES + 1)).is_none());
        let doubled = [synthetic_ptx(0), synthetic_ptx(MIDPOINT_SITES)].concat();
        assert!(retime_ptx(&doubled).is_none());
    }

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(sha256_hex(b"abc"), "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD");
    }

    /// Locates (never patches) all three sites in the shipped 2.14.16 / 310.9.16 binaries.
    #[test]
    fn shipped_binaries_have_one_site_each() {
        let bin = std::path::absolute(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/streamline/bin")).unwrap();
        if !bin.join("nvngx_dlssg.dll").is_file() {
            eprintln!("skipped: no NVIDIA binaries in {}, run scripts/fetch_sdks.ps1", bin.display());
            return;
        }
        let wrapper_module = load(&bin.join("sl.dlss_g.dll")).unwrap();
        let provider_module = load(&bin.join("nvngx_dlssg.dll")).unwrap();
        assert_eq!(unsafe { module_version(provider_module) }, Some(PROVIDER_VERSION));
        let wrapper = unsafe { Image::new(wrapper_module) }.unwrap();
        let provider = unsafe { Image::new(provider_module) }.unwrap();
        assert_eq!(locate_clamp(&wrapper).unwrap() - wrapper.base, 0x59602);
        assert_eq!(unsafe { locate_gate(&provider) }.unwrap() - provider.base, 0x626B2);
        let temporal = unsafe { locate_temporal(&provider) }.unwrap();
        assert_eq!(temporal.entry - provider.base, 0x64D400);
        assert_eq!(temporal.fatbin.len(), 127504);
        unsafe {
            let _ = FreeLibrary(provider_module);
            let _ = FreeLibrary(wrapper_module);
        }
    }

    #[test]
    fn patch_code_refuses_other_bytes_and_restores_protection() {
        unsafe {
            let page = VirtualAlloc(None, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as *mut u8;
            assert!(!page.is_null());
            page.copy_from_nonoverlapping([0x84, 0xD2, 0x0F, 0x85].as_ptr(), 4);
            let mut old = PAGE_PROTECTION_FLAGS(0);
            VirtualProtect(page as _, 4096, PAGE_EXECUTE_READ, &mut old).unwrap();
            let site = page as usize + GATE_PATCH_AT;
            assert!(patch_code(site, &GATE_ORIGINAL, &GATE_PATCHED).is_err());
            assert_eq!(std::slice::from_raw_parts(site as *const u8, 2), [0x0F, 0x85]);
            VirtualProtect(page as _, 4096, PAGE_READWRITE, &mut old).unwrap();
            *page.add(3) = 0x84;
            VirtualProtect(page as _, 4096, PAGE_EXECUTE_READ, &mut old).unwrap();
            patch_code(site, &GATE_ORIGINAL, &GATE_PATCHED).unwrap();
            assert_eq!(std::slice::from_raw_parts(site as *const u8, 2), GATE_PATCHED);
            assert_eq!(protection(site), Some(PAGE_EXECUTE_READ));
            patch_code(site, &GATE_PATCHED, &GATE_ORIGINAL).unwrap();
            assert_eq!(std::slice::from_raw_parts(site as *const u8, 2), GATE_ORIGINAL);
            let _ = VirtualFree(page as _, 0, MEM_RELEASE);
        }
    }

    #[test]
    fn unlock_defaults_off_when_absent() {
        let config: crate::config::Config = toml::from_str("[frame_generation]\nmultiplier = 3\n").unwrap();
        assert!(!config.frame_generation.unlock_mfg);
        assert!(!crate::config::Config::default().frame_generation.unlock_mfg);
    }
}
