//! Pass breadcrumbs, GPU-loss dumps and a fence watchdog for frame generation hangs.

use std::collections::VecDeque;
use std::ffi::CStr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{BOOL, Interface, PCWSTR};

use crate::d3d11::state::OwnWork;

pub const RING_LEN: usize = 256;
const WORDS: usize = 9;
const GPU_PENDING_MAX: usize = 64;
const WATCH_TICK: Duration = Duration::from_millis(250);
/// Watchdog lines logged after each engage or DLSS toggle, one per tick; spans a 2 s TDR.
const HEARTBEAT_TICKS: u32 = 8;
const STALL_TICKS: u32 = 2;
const DRED_NODES_MAX: usize = 64;
const DRED_ALLOCATIONS_MAX: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Pass {
    Prepare = 1,
    FlipDepth,
    FlipMv,
    CopyInputs,
    Fsr2VanillaBefore,
    Fsr2VanillaAfter,
    DlssEval,
    HudlessCopy,
    UiBegin,
    UiReplay,
    WorldUiComposite,
    OverlayDraw,
    TagFrame,
    ApplyMode,
    DlssgWait,
    PresentCopy,
    RetireFree,
    DlssRetire,
    DlssReleaseBefore,
    DlssReleaseAfter,
    WorldUiDrop,
    D3d11Wait,
}

impl Pass {
    const ALL: [Pass; 22] = [
        Pass::Prepare,
        Pass::FlipDepth,
        Pass::FlipMv,
        Pass::CopyInputs,
        Pass::Fsr2VanillaBefore,
        Pass::Fsr2VanillaAfter,
        Pass::DlssEval,
        Pass::HudlessCopy,
        Pass::UiBegin,
        Pass::UiReplay,
        Pass::WorldUiComposite,
        Pass::OverlayDraw,
        Pass::TagFrame,
        Pass::ApplyMode,
        Pass::DlssgWait,
        Pass::PresentCopy,
        Pass::RetireFree,
        Pass::DlssRetire,
        Pass::DlssReleaseBefore,
        Pass::DlssReleaseAfter,
        Pass::WorldUiDrop,
        Pass::D3d11Wait,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Pass::Prepare => "prepare",
            Pass::FlipDepth => "flip_depth",
            Pass::FlipMv => "flip_mv",
            Pass::CopyInputs => "copy_inputs",
            Pass::Fsr2VanillaBefore => "fsr2_vanilla_before",
            Pass::Fsr2VanillaAfter => "fsr2_vanilla_after",
            Pass::DlssEval => "dlss_eval",
            Pass::HudlessCopy => "hudless_copy",
            Pass::UiBegin => "ui_begin",
            Pass::UiReplay => "ui_replay",
            Pass::WorldUiComposite => "world_ui_composite",
            Pass::OverlayDraw => "overlay_draw",
            Pass::TagFrame => "tag_frame",
            Pass::ApplyMode => "apply_mode",
            Pass::DlssgWait => "dlssg_wait",
            Pass::PresentCopy => "present_copy",
            Pass::RetireFree => "retire_free",
            Pass::DlssRetire => "dlss_retire",
            Pass::DlssReleaseBefore => "dlss_release_before",
            Pass::DlssReleaseAfter => "dlss_release_after",
            Pass::WorldUiDrop => "world_ui_drop",
            Pass::D3d11Wait => "d3d11_wait",
        }
    }

    fn from_u32(value: u32) -> Option<Pass> {
        Pass::ALL.iter().copied().find(|pass| *pass as u32 == value)
    }
}

/// What the bridge last published; every breadcrumb carries a copy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BridgeState {
    pub frame: u64,
    pub d3d11_signalled: u64,
    pub d3d12_signalled: u64,
    pub dlssg_fence: usize,
    pub dlssg_value: u64,
    pub mode: u32,
    pub generated: u32,
    pub increased: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crumb {
    pub seq: u64,
    pub pass: Pass,
    pub size: (u32, u32),
    pub format: u32,
    pub bridge: BridgeState,
}

struct Slot {
    seq: AtomicU64,
    words: [AtomicU64; WORDS],
}

impl Slot {
    const fn new() -> Slot {
        Slot { seq: AtomicU64::new(0), words: [const { AtomicU64::new(0) }; WORDS] }
    }
}

/// Fixed ring the render thread writes without locks; a slot read mid-write is skipped.
pub struct Ring {
    next: AtomicU64,
    slots: [Slot; RING_LEN],
}

impl Ring {
    pub const fn new() -> Ring {
        Ring { next: AtomicU64::new(0), slots: [const { Slot::new() }; RING_LEN] }
    }

    pub fn push(&self, pass: Pass, size: (u32, u32), format: u32, bridge: &BridgeState) -> u64 {
        let seq = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let slot = &self.slots[((seq - 1) % RING_LEN as u64) as usize];
        slot.seq.store(0, Ordering::Relaxed);
        fence(Ordering::Release);
        let words = [
            bridge.frame,
            pass as u64 | (format as u64) << 32,
            size.0 as u64 | (size.1 as u64) << 32,
            bridge.d3d11_signalled,
            bridge.d3d12_signalled,
            bridge.dlssg_fence as u64,
            bridge.dlssg_value,
            bridge.mode as u64 | (bridge.generated as u64) << 32,
            bridge.increased as u64,
        ];
        for (word, value) in slot.words.iter().zip(words) {
            word.store(value, Ordering::Relaxed);
        }
        slot.seq.store(seq, Ordering::Release);
        seq
    }

    /// Complete entries, oldest first.
    pub fn snapshot(&self) -> Vec<Crumb> {
        let mut crumbs: Vec<Crumb> = self
            .slots
            .iter()
            .filter_map(|slot| {
                let seq = slot.seq.load(Ordering::Acquire);
                if seq == 0 {
                    return None;
                }
                let w: [u64; WORDS] = std::array::from_fn(|i| slot.words[i].load(Ordering::Relaxed));
                fence(Ordering::Acquire);
                if slot.seq.load(Ordering::Relaxed) != seq {
                    return None;
                }
                Some(Crumb {
                    seq,
                    pass: Pass::from_u32(w[1] as u32)?,
                    size: (w[2] as u32, (w[2] >> 32) as u32),
                    format: (w[1] >> 32) as u32,
                    bridge: BridgeState {
                        frame: w[0],
                        d3d11_signalled: w[3],
                        d3d12_signalled: w[4],
                        dlssg_fence: w[5] as usize,
                        dlssg_value: w[6],
                        mode: w[7] as u32,
                        generated: (w[7] >> 32) as u32,
                        increased: w[8] != 0,
                    },
                })
            })
            .collect();
        crumbs.sort_by_key(|crumb| crumb.seq);
        crumbs
    }
}

static RING: Ring = Ring::new();
static ENABLED: AtomicBool = AtomicBool::new(true);
static DRED_ON: AtomicBool = AtomicBool::new(false);
static DUMPED: AtomicBool = AtomicBool::new(false);
/// BridgeState as words; fields may tear against each other, which a breadcrumb can live with.
static BRIDGE: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
static GPU: Mutex<Option<GpuCrumbs>> = Mutex::new(None);
static WATCH_GENERATION: AtomicU64 = AtomicU64::new(0);
static DLSSG_FENCE: Mutex<Option<ID3D12Fence>> = Mutex::new(None);
static HEARTBEAT: AtomicU32 = AtomicU32::new(0);

/// Once per present, so breadcrumbs follow `[diagnostics] breadcrumbs` live.
pub fn refresh(config: &crate::config::Config) {
    ENABLED.store(config.diagnostics.breadcrumbs, Ordering::Relaxed);
}

pub fn set_bridge(state: BridgeState) {
    let words = [
        state.frame,
        state.d3d11_signalled,
        state.d3d12_signalled,
        state.dlssg_fence as u64,
        state.dlssg_value,
        state.mode as u64 | (state.generated as u64) << 32,
        state.increased as u64,
    ];
    for (slot, word) in BRIDGE.iter().zip(words) {
        slot.store(word, Ordering::Relaxed);
    }
}

fn bridge() -> BridgeState {
    let w: [u64; 7] = std::array::from_fn(|i| BRIDGE[i].load(Ordering::Relaxed));
    BridgeState {
        frame: w[0],
        d3d11_signalled: w[1],
        d3d12_signalled: w[2],
        dlssg_fence: w[3] as usize,
        dlssg_value: w[4],
        mode: w[5] as u32,
        generated: (w[5] >> 32) as u32,
        increased: w[6] != 0,
    }
}

/// CPU breadcrumb; None while breadcrumbs are off.
pub fn crumb(pass: Pass, size: (u32, u32), format: u32) -> Option<u64> {
    if !ENABLED.load(Ordering::Relaxed) {
        return None;
    }
    Some(RING.push(pass, size, format, &bridge()))
}

/// Breadcrumb plus an event query behind the pass on the immediate context; render thread only.
pub fn crumb_gpu(context: &ID3D11DeviceContext, pass: Pass, size: (u32, u32), format: u32) {
    let Some(seq) = crumb(pass, size, format) else { return };
    let Ok(device) = (unsafe { context.GetDevice() }) else { return };
    let mut guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let gpu = guard.get_or_insert_with(|| GpuCrumbs::new(&device));
    if gpu.device != device.as_raw() as usize {
        *gpu = GpuCrumbs::new(&device);
    }
    // Full means the GPU is stuck behind the oldest entry, which is the one worth keeping.
    if gpu.pending.len() >= GPU_PENDING_MAX {
        gpu.dropped += 1;
        return;
    }
    let query = gpu.free.pop().or_else(|| {
        let desc = D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 };
        let mut query = None;
        unsafe { device.CreateQuery(&desc, Some(&mut query)) }.ok()?;
        query
    });
    let Some(query) = query else { return };
    let _own = OwnWork::begin();
    unsafe { context.End(&query) };
    gpu.pending.push_back((seq, pass, query));
}

/// Retires finished GPU breadcrumbs in order; call once per present on the render thread.
pub fn poll_gpu(context: &ID3D11DeviceContext) {
    let mut guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(gpu) = guard.as_mut() else { return };
    while let Some((seq, pass, query)) = gpu.pending.front() {
        if !unsafe { event_done(context, query) } {
            break;
        }
        gpu.last_done = Some((*seq, *pass));
        if let Some((_, _, query)) = gpu.pending.pop_front() {
            gpu.free.push(query);
        }
    }
}

struct GpuCrumbs {
    device: usize,
    free: Vec<ID3D11Query>,
    pending: VecDeque<(u64, Pass, ID3D11Query)>,
    last_done: Option<(u64, Pass)>,
    dropped: u64,
}

impl GpuCrumbs {
    fn new(device: &ID3D11Device) -> GpuCrumbs {
        GpuCrumbs { device: device.as_raw() as usize, free: Vec::new(), pending: VecDeque::new(), last_done: None, dropped: 0 }
    }
}

unsafe fn event_done(context: &ID3D11DeviceContext, query: &ID3D11Query) -> bool {
    let mut done = BOOL(0);
    let flags = D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32;
    let ok = unsafe { context.GetData(query, Some((&mut done as *mut BOOL).cast()), size_of::<BOOL>() as u32, flags) }.is_ok();
    ok && done.as_bool()
}

/// Starts a short run of watchdog lines and the every-present removal checks.
pub fn note_engage() {
    HEARTBEAT.store(HEARTBEAT_TICKS, Ordering::Relaxed);
}

/// Before D3D12CreateDevice: DRED applies to devices created afterwards.
pub fn enable_dred() {
    let mut settings: Option<ID3D12DeviceRemovedExtendedDataSettings1> = None;
    match unsafe { D3D12GetDebugInterface(&mut settings) } {
        Ok(()) => {
            let Some(settings) = settings else { return };
            unsafe {
                settings.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
                settings.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
                settings.SetBreadcrumbContextEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
            }
            DRED_ON.store(true, Ordering::Release);
            crate::info!("diag: DRED breadcrumbs and page faults on for the D3D12 bridge device");
        }
        Err(error) => crate::warn!("diag: DRED unavailable: {error}"),
    }
}

/// Right after our D3D12CreateDevice, so devices other mods create later keep the system default.
pub fn restore_dred_defaults() {
    if !DRED_ON.load(Ordering::Acquire) {
        return;
    }
    let mut settings: Option<ID3D12DeviceRemovedExtendedDataSettings1> = None;
    if unsafe { D3D12GetDebugInterface(&mut settings) }.is_ok()
        && let Some(settings) = settings
    {
        unsafe {
            settings.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_SYSTEM_CONTROLLED);
            settings.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_SYSTEM_CONTROLLED);
            settings.SetBreadcrumbContextEnablement(D3D12_DRED_ENABLEMENT_SYSTEM_CONTROLLED);
        }
    }
}

/// First caller logs `reason`, the breadcrumb ring, unfinished D3D11 passes and DRED; later calls do nothing.
pub fn device_removed(device: Option<&ID3D12Device>, reason: &str) {
    if DUMPED.swap(true, Ordering::AcqRel) {
        return;
    }
    crate::error!("diag: GPU lost: {reason}");
    let crumbs = RING.snapshot();
    if !crumbs.is_empty() {
        crate::error!("diag: last {} breadcrumbs, oldest first", crumbs.len());
    }
    for c in crumbs {
        let b = c.bridge;
        crate::error!(
            "diag: #{} frame {} {} {}x{} fmt{} d3d11 {} d3d12 {} dlssg {:#x}={} mode {} gen {} inc {}",
            c.seq,
            b.frame,
            c.pass.name(),
            c.size.0,
            c.size.1,
            c.format,
            b.d3d11_signalled,
            b.d3d12_signalled,
            b.dlssg_fence,
            b.dlssg_value,
            b.mode,
            b.generated,
            b.increased as u8
        );
    }
    dump_gpu_crumbs();
    if let (Some(device), true) = (device, DRED_ON.load(Ordering::Acquire)) {
        unsafe { dump_dred(device) };
    }
}

fn dump_gpu_crumbs() {
    let guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(gpu) = guard.as_ref() else { return };
    match gpu.last_done {
        Some((seq, pass)) => crate::error!("diag: last D3D11 pass the GPU finished: #{seq} {}", pass.name()),
        None => crate::error!("diag: no D3D11 breadcrumb finished on the GPU"),
    }
    if !gpu.pending.is_empty() {
        let pending: Vec<String> = gpu.pending.iter().map(|(seq, pass, _)| format!("#{seq} {}", pass.name())).collect();
        crate::error!("diag: D3D11 passes queued but never seen finished: {}", pending.join(", "));
    }
    if gpu.dropped > 0 {
        crate::error!("diag: {} later D3D11 passes not tracked, the queue of {GPU_PENDING_MAX} was full", gpu.dropped);
    }
}

fn op_name(op: D3D12_AUTO_BREADCRUMB_OP) -> String {
    let name = match op {
        D3D12_AUTO_BREADCRUMB_OP_SETMARKER => "SetMarker",
        D3D12_AUTO_BREADCRUMB_OP_BEGINEVENT => "BeginEvent",
        D3D12_AUTO_BREADCRUMB_OP_ENDEVENT => "EndEvent",
        D3D12_AUTO_BREADCRUMB_OP_DRAWINSTANCED => "DrawInstanced",
        D3D12_AUTO_BREADCRUMB_OP_DRAWINDEXEDINSTANCED => "DrawIndexedInstanced",
        D3D12_AUTO_BREADCRUMB_OP_EXECUTEINDIRECT => "ExecuteIndirect",
        D3D12_AUTO_BREADCRUMB_OP_DISPATCH => "Dispatch",
        D3D12_AUTO_BREADCRUMB_OP_COPYBUFFERREGION => "CopyBufferRegion",
        D3D12_AUTO_BREADCRUMB_OP_COPYTEXTUREREGION => "CopyTextureRegion",
        D3D12_AUTO_BREADCRUMB_OP_COPYRESOURCE => "CopyResource",
        D3D12_AUTO_BREADCRUMB_OP_CLEARRENDERTARGETVIEW => "ClearRenderTargetView",
        D3D12_AUTO_BREADCRUMB_OP_CLEARUNORDEREDACCESSVIEW => "ClearUnorderedAccessView",
        D3D12_AUTO_BREADCRUMB_OP_RESOURCEBARRIER => "ResourceBarrier",
        D3D12_AUTO_BREADCRUMB_OP_PRESENT => "Present",
        _ => return format!("op{}", op.0),
    };
    name.to_string()
}

unsafe fn wide_or_narrow(wide: PCWSTR, narrow: *const u8) -> String {
    if !wide.is_null() {
        return unsafe { wide.to_string() }.unwrap_or_default();
    }
    if !narrow.is_null() {
        return unsafe { CStr::from_ptr(narrow.cast()) }.to_string_lossy().into_owned();
    }
    "?".into()
}

/// Incomplete command lists with their last finished op, then the page fault and its allocations.
unsafe fn dump_dred(device: &ID3D12Device) {
    let Ok(dred) = device.cast::<ID3D12DeviceRemovedExtendedData1>() else {
        crate::error!("diag: DRED: no ID3D12DeviceRemovedExtendedData1 on the bridge device");
        return;
    };
    unsafe {
        match dred.GetAutoBreadcrumbsOutput1() {
            Ok(output) => {
                let mut node = output.pHeadAutoBreadcrumbNode;
                let mut incomplete = 0;
                for _ in 0..DRED_NODES_MAX {
                    let Some(n) = node.as_ref() else { break };
                    let last = n.pLastBreadcrumbValue.as_ref().copied().unwrap_or(0);
                    if last < n.BreadcrumbCount && !n.pCommandHistory.is_null() {
                        incomplete += 1;
                        let history = std::slice::from_raw_parts(n.pCommandHistory, n.BreadcrumbCount as usize);
                        let around: Vec<String> = (last.saturating_sub(2)..(last + 2).min(n.BreadcrumbCount))
                            .map(|i| format!("{}{}", if i == last { ">" } else { "" }, op_name(history[i as usize])))
                            .collect();
                        let contexts = if n.pBreadcrumbContexts.is_null() {
                            &[][..]
                        } else {
                            std::slice::from_raw_parts(n.pBreadcrumbContexts, n.BreadcrumbContextsCount as usize)
                        };
                        let marker = contexts
                            .iter()
                            .rfind(|c| c.BreadcrumbIndex <= last && !c.pContextString.is_null())
                            .and_then(|c| c.pContextString.to_string().ok())
                            .unwrap_or_default();
                        crate::error!(
                            "diag: DRED list '{}' on queue '{}' stopped at op {last} of {}: {} {marker}",
                            wide_or_narrow(n.pCommandListDebugNameW, n.pCommandListDebugNameA),
                            wide_or_narrow(n.pCommandQueueDebugNameW, n.pCommandQueueDebugNameA),
                            n.BreadcrumbCount,
                            around.join(" ")
                        );
                    }
                    node = n.pNext;
                }
                if incomplete == 0 {
                    crate::error!("diag: DRED: every recorded command list completed");
                }
            }
            Err(error) => crate::error!("diag: DRED breadcrumbs: {error}"),
        }
        match dred.GetPageFaultAllocationOutput1() {
            Ok(fault) if fault.PageFaultVA != 0 => {
                crate::error!("diag: DRED page fault at VA {:#x}", fault.PageFaultVA);
                for (label, head) in [("existing", fault.pHeadExistingAllocationNode), ("recently freed", fault.pHeadRecentFreedAllocationNode)] {
                    let mut node = head;
                    let mut names = Vec::new();
                    for _ in 0..DRED_ALLOCATIONS_MAX {
                        let Some(n) = node.as_ref() else { break };
                        names.push(format!("{} (type {})", wide_or_narrow(n.ObjectNameW, n.ObjectNameA), n.AllocationType.0));
                        node = n.pNext;
                    }
                    if !names.is_empty() {
                        crate::error!("diag: DRED {label} allocations at that VA: {}", names.join(", "));
                    }
                }
            }
            Ok(_) => crate::error!("diag: DRED reports no page fault"),
            Err(error) => crate::error!("diag: DRED page fault: {error}"),
        }
    }
}

/// What the watchdog thread holds; dropped when it stops.
pub struct Watch {
    pub device: ID3D12Device,
    pub to_d3d12: ID3D12Fence,
    pub to_d3d11: ID3D12Fence,
}

/// The fence DLSS-G signals once it read a frame's inputs; None while unknown.
pub fn set_dlssg_fence(fence: Option<ID3D12Fence>) {
    *DLSSG_FENCE.lock().unwrap_or_else(|e| e.into_inner()) = fence;
}

pub fn start_watchdog(watch: Watch) {
    let generation = WATCH_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    let spawned = std::thread::Builder::new().name("gi-dlss watchdog".into()).spawn(move || {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| watch_loop(&watch, generation)));
    });
    if let Err(error) = spawned {
        crate::warn!("diag: watchdog thread: {error}");
    }
}

pub fn stop_watchdog() {
    WATCH_GENERATION.fetch_add(1, Ordering::AcqRel);
    set_dlssg_fence(None);
}

/// Completed value that stopped moving while behind its target, in ticks.
#[derive(Default)]
struct Lag {
    completed: u64,
    ticks: u32,
}

impl Lag {
    /// True on the tick the lag reaches STALL_TICKS.
    fn update(&mut self, completed: u64, target: u64) -> bool {
        self.ticks = if completed < target && completed == self.completed { self.ticks + 1 } else { 0 };
        self.completed = completed;
        self.ticks == STALL_TICKS
    }
}

fn watch_loop(watch: &Watch, generation: u64) {
    let mut presents = bridge().frame;
    let mut still = 0u32;
    let mut stalled_since: Option<Instant> = None;
    let mut lags: [Lag; 3] = Default::default();
    let mut last_sample = String::new();
    loop {
        std::thread::sleep(WATCH_TICK);
        if WATCH_GENERATION.load(Ordering::Acquire) != generation {
            return;
        }
        if let Err(error) = unsafe { watch.device.GetDeviceRemovedReason() } {
            // Fences read u64::MAX after removal, so only the tick before still means anything.
            crate::error!("watchdog: last sample before removal: {last_sample}");
            device_removed(Some(&watch.device), &format!("watchdog: D3D12 device removed ({error})"));
            return;
        }
        let state = bridge();
        let dlssg = DLSSG_FENCE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|f| unsafe { f.GetCompletedValue() });
        let completed = unsafe { [watch.to_d3d12.GetCompletedValue(), watch.to_d3d11.GetCompletedValue()] };
        let sample = format!(
            "presents {} (+{}), to_d3d12 {}/{}, to_d3d11 {}/{}, dlssg {}/{}",
            state.frame,
            state.frame - presents.min(state.frame),
            completed[0],
            state.d3d11_signalled,
            completed[1],
            state.d3d12_signalled,
            dlssg.map_or("-".into(), |c| c.to_string()),
            state.dlssg_value
        );
        let fences = [(completed[0], state.d3d11_signalled), (completed[1], state.d3d12_signalled), (dlssg.unwrap_or(0), state.dlssg_value)];
        let names = ["to_d3d12", "to_d3d11", "dlssg"];
        for ((lag, (completed, target)), name) in lags.iter_mut().zip(fences).zip(names) {
            if lag.update(completed, target) {
                crate::warn!("watchdog: {name} fence stopped at {completed} short of {target}; {sample}");
            }
        }
        if state.frame == presents {
            still += 1;
            if still == STALL_TICKS {
                stalled_since = Some(Instant::now() - WATCH_TICK * STALL_TICKS);
                crate::warn!("watchdog: no present for {} ms; {sample}", (WATCH_TICK * STALL_TICKS).as_millis());
            }
        } else {
            still = 0;
            if let Some(since) = stalled_since.take() {
                crate::info!("watchdog: presents resumed after {} ms; {sample}", since.elapsed().as_millis());
            }
        }
        presents = state.frame;
        let heartbeat = HEARTBEAT.load(Ordering::Relaxed);
        if heartbeat > 0 {
            HEARTBEAT.store(heartbeat - 1, Ordering::Relaxed);
            crate::info!("watchdog: {sample}");
        }
        last_sample = sample;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_the_newest_entries_in_order_after_wrapping() {
        let ring = Ring::new();
        assert!(ring.snapshot().is_empty());
        let total = RING_LEN as u64 * 2 + 37;
        for i in 0..total {
            let bridge = BridgeState { frame: i, dlssg_fence: 0xdead_beef, dlssg_value: i * 3, generated: 2, increased: i % 2 == 0, ..Default::default() };
            ring.push(Pass::ALL[i as usize % Pass::ALL.len()], (i as u32, 1440), 41, &bridge);
        }
        let crumbs = ring.snapshot();
        assert_eq!(crumbs.len(), RING_LEN);
        assert_eq!(crumbs.first().unwrap().seq, total - RING_LEN as u64 + 1);
        assert_eq!(crumbs.last().unwrap().seq, total);
        assert!(crumbs.windows(2).all(|pair| pair[1].seq == pair[0].seq + 1));
        let last = crumbs.last().unwrap();
        let i = total - 1;
        assert_eq!(last.pass, Pass::ALL[i as usize % Pass::ALL.len()]);
        assert_eq!((last.size, last.format), ((i as u32, 1440), 41));
        assert_eq!((last.bridge.frame, last.bridge.dlssg_fence, last.bridge.dlssg_value), (i, 0xdead_beef, i * 3));
        assert_eq!((last.bridge.generated, last.bridge.increased), (2, i % 2 == 0));
    }

    #[test]
    fn pass_names_round_trip() {
        for pass in Pass::ALL {
            assert_eq!(Pass::from_u32(pass as u32), Some(pass));
            assert!(!pass.name().is_empty());
        }
        assert_eq!(Pass::from_u32(0), None);
    }

    #[test]
    fn lag_fires_once_when_a_fence_stops_short() {
        let mut lag = Lag::default();
        assert!(!lag.update(5, 10));
        assert!(!lag.update(5, 10));
        assert!(lag.update(5, 11));
        assert!(!lag.update(5, 12));
        assert!(!lag.update(12, 12));
        assert!(!lag.update(12, 12));
        assert!(!lag.update(12, 12));
    }
}
