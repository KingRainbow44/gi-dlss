//! Investigation mode: shader catalogue and per-frame call traces, started by creating `capture.trigger`.

use std::ffi::c_void;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Write;
use std::sync::Mutex;

use super::describe;
use super::dxbc::{BindingKind, Reflection};
use super::state::{ContextState, ShaderInfo, ShaderKind};
use crate::passes::ShaderRole;

struct Trace {
    frames_left: u32,
    frame: u64,
    sequence: u32,
    calls: u32,
    file: Option<File>,
}

static TRACE: Mutex<Trace> = Mutex::new(Trace { frames_left: 0, frame: 0, sequence: 0, calls: 0, file: None });
static FOCUS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static CATALOGUE: Mutex<Option<File>> = Mutex::new(None);

fn enabled() -> bool {
    crate::config::get().trace.enabled
}

pub fn on_shader_created(kind: ShaderKind, reflection: &Reflection, role: ShaderRole, bytecode: &[u8]) {
    if !enabled() {
        return;
    }
    let interesting = crate::passes::is_interesting(reflection) || role != ShaderRole::None;
    let mut line = format!("{:?} {} role={:?} out={}", kind, reflection.hash_hex(), role, reflection.render_target_outputs);
    for binding in &reflection.bindings {
        let _ = write!(line, " | {:?}{} {}", binding.kind, binding.slot, binding.name);
    }
    if interesting {
        for buffer in &reflection.constant_buffers {
            let _ = write!(line, "\r\n    cb {} ({} bytes):", buffer.name, buffer.size);
            for variable in &buffer.variables {
                let _ = write!(line, " {}@{}+{}", variable.name, variable.offset, variable.size);
            }
        }
    }
    let mut catalogue = CATALOGUE.lock().unwrap_or_else(|e| e.into_inner());
    if catalogue.is_none() {
        let path = crate::config::resolve(&crate::config::get().paths.logs).join("shaders.log");
        *catalogue = File::create(path).ok();
    }
    if let Some(file) = catalogue.as_mut() {
        let _ = write!(file, "{line}\r\n");
    }
    if crate::config::get().trace.dump_shaders {
        let directory = crate::config::resolve(&crate::config::get().paths.logs).join("shaders");
        let _ = std::fs::create_dir_all(&directory);
        let _ = std::fs::write(directory.join(format!("{}.dxbc", reflection.hash_hex())), bytecode);
    }
}

pub fn on_present(swap_chain: *mut c_void) {
    if !enabled() {
        return;
    }
    let mut trace = TRACE.lock().unwrap_or_else(|e| e.into_inner());
    trace.frame += 1;
    if trace.file.is_some() {
        let frame = trace.frame;
        let calls = trace.calls;
        if let Some(file) = trace.file.as_mut() {
            let _ = write!(file, "Present swapchain={swap_chain:p} frame={frame} calls={calls}\r\n");
        }
        trace.frames_left = trace.frames_left.saturating_sub(1);
        if trace.frames_left == 0 {
            trace.file = None;
            crate::info!("trace {} finished", trace.sequence);
        }
        return;
    }
    if trace.frame % 30 != 0 {
        return;
    }
    let trigger = crate::config::resolve("capture.trigger");
    if std::fs::remove_file(&trigger).is_err() {
        return;
    }
    trace.sequence += 1;
    trace.frames_left = crate::config::get().trace.frames.max(1);
    trace.calls = 0;
    let focus: Vec<String> = std::fs::read_to_string(crate::config::resolve("trace_focus.txt"))
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    if let Some(frames) = focus.iter().find_map(|l| l.strip_prefix("frames=")?.parse::<u32>().ok()) {
        trace.frames_left = frames.max(1);
    }
    *FOCUS.lock().unwrap_or_else(|e| e.into_inner()) = focus;
    let path = crate::config::resolve(&crate::config::get().paths.logs).join(format!("trace-{}.log", trace.sequence));
    trace.file = File::create(&path).ok();
    crate::info!("trace {} started -> {}", trace.sequence, path.display());
}

fn with_trace(write_line: impl FnOnce(&mut String)) {
    if !enabled() {
        return;
    }
    let mut trace = TRACE.lock().unwrap_or_else(|e| e.into_inner());
    if trace.file.is_none() {
        return;
    }
    trace.calls += 1;
    let mut line = format!("#{} ", trace.calls);
    write_line(&mut line);
    line.push_str("\r\n");
    if let Some(file) = trace.file.as_mut() {
        let _ = file.write_all(line.as_bytes());
    }
}

fn shader_label(shader: &Option<std::sync::Arc<ShaderInfo>>) -> String {
    match shader {
        Some(info) if info.role != ShaderRole::None => format!("{}[{:?}]", &info.reflection.hash_hex()[..8], info.role),
        Some(info) => info.reflection.hash_hex()[..8].to_string(),
        None => "-".into(),
    }
}

fn binding_name(shader: &Option<std::sync::Arc<ShaderInfo>>, kind: BindingKind, slot: usize) -> String {
    shader
        .as_ref()
        .and_then(|s| s.reflection.bindings.iter().find(|b| b.kind == kind && b.slot as usize == slot))
        .map_or_else(String::new, |b| b.name.clone())
}

fn append_constant_buffers(line: &mut String, s: &ContextState, shader: &Option<std::sync::Arc<ShaderInfo>>, slots: &[usize]) {
    let Some(info) = shader else { return };
    for buffer in &info.reflection.constant_buffers {
        let Some(slot) = info.reflection.find_binding(BindingKind::ConstantBuffer, &buffer.name) else { continue };
        let pointer = slots.get(slot as usize).copied().unwrap_or(0);
        let _ = write!(line, "\r\n    b{slot} {} {pointer:#x}", buffer.name);
        let Some(bytes) = s.shadow(pointer) else {
            line.push_str(" (no shadow)");
            continue;
        };
        if !crate::passes::is_interesting(&info.reflection) {
            continue;
        }
        for variable in &buffer.variables {
            let start = variable.offset as usize;
            let end = (start + variable.size as usize).min(bytes.len());
            if start >= end {
                continue;
            }
            let floats: Vec<String> = bytes[start..end]
                .chunks_exact(4)
                .take(16)
                .map(|c| {
                    let raw = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                    let value = f32::from_bits(raw);
                    if value.is_finite() && (value == 0.0 || value.abs() > 1e-20) { format!("{value}") } else { format!("i{raw}") }
                })
                .collect();
            let _ = write!(line, " {}=[{}]", variable.name, floats.join(","));
        }
    }
}

pub fn on_draw(s: &ContextState, call: &str) {
    with_trace(|line| {
        let _ = write!(line, "{call} VS={} PS={} vp={:?}", shader_label(&s.vs), shader_label(&s.ps), s.viewport);
        for (slot, view) in s.rtv.iter().enumerate().filter(|(_, v)| **v != 0) {
            if let Some(info) = unsafe { describe::rtv_info(*view as *mut c_void) } {
                let _ = write!(line, "\r\n    RT{slot} {info}");
            }
        }
        if s.dsv != 0 {
            if let Some(info) = unsafe { describe::dsv_info(s.dsv as *mut c_void) } {
                let _ = write!(line, "\r\n    DS {info}");
            }
        }
        for (slot, view) in s.ps_srv.iter().enumerate().filter(|(_, v)| **v != 0) {
            let name = binding_name(&s.ps, BindingKind::Texture, slot);
            match unsafe { describe::srv_info(*view as *mut c_void) } {
                Some(info) => {
                    let _ = write!(line, "

    t{slot} {name} {info}");
                }
                None => {
                    let _ = write!(line, "

    t{slot} {name} (not a 2D texture)");
                }
            }
        }
        if is_focus(&s.vs) || is_focus(&s.ps) {
            append_raw_constant_buffers(line, s, "vs", &s.vs_cb);
            append_raw_constant_buffers(line, s, "ps", &s.ps_cb);
        }
        append_constant_buffers(line, s, &s.vs, &s.vs_cb);
        append_constant_buffers(line, s, &s.ps, &s.ps_cb);
    });
}

pub fn on_dispatch(s: &ContextState, x: u32, y: u32, z: u32) {
    with_trace(|line| {
        let _ = write!(line, "Dispatch({x},{y},{z}) CS={}", shader_label(&s.cs));
        for slot in 0..s.cs_uav.len() {
            let view = s.cs_uav[slot];
            if view == 0 {
                continue;
            }
            if let Some(info) = unsafe { describe::uav_info(view as *mut c_void) } {
                let _ = write!(line, "\r\n    u{slot} {} {info}", binding_name(&s.cs, BindingKind::Uav, slot));
            }
        }
        for slot in 0..s.cs_srv.len() {
            let view = s.cs_srv[slot];
            if view == 0 {
                continue;
            }
            if let Some(info) = unsafe { describe::srv_info(view as *mut c_void) } {
                let _ = write!(line, "\r\n    t{slot} {} {info}", binding_name(&s.cs, BindingKind::Texture, slot));
            }
        }
        append_constant_buffers(line, s, &s.cs, &s.cs_cb);
    });
}

pub fn on_copy(_s: &ContextState, call: &str, dst: *mut c_void, src: *mut c_void) {
    with_trace(|line| {
        let describe = |resource: *mut c_void| {
            let resource = unsafe { <windows::Win32::Graphics::Direct3D11::ID3D11Resource as windows::core::Interface>::from_raw_borrowed(&resource) };
            resource
                .and_then(|r| unsafe { describe::texture_info(r) })
                .map_or_else(|| "(buffer)".to_string(), |i| i.to_string())
        };
        let _ = write!(line, "{call} dst={} src={}", describe(dst), describe(src));
    });
}

pub fn on_clear(_s: &ContextState, view: *mut c_void) {
    with_trace(|line| {
        let info = unsafe { describe::rtv_info(view) };
        let _ = write!(line, "ClearRTV {}", info.map_or_else(|| "?".to_string(), |i| i.to_string()));
    });
}

fn is_focus(shader: &Option<std::sync::Arc<ShaderInfo>>) -> bool {
    let Some(info) = shader else { return false };
    let hash = info.reflection.hash_hex();
    let focus = FOCUS.lock().unwrap_or_else(|e| e.into_inner());
    focus.iter().any(|prefix| hash.starts_with(prefix.as_str()))
}

fn append_raw_constant_buffers(line: &mut String, s: &ContextState, stage: &str, slots: &[usize]) {
    for (slot, buffer) in slots.iter().enumerate().filter(|(_, b)| **b != 0) {
        let _ = write!(line, "

    {stage} b{slot} {buffer:#x}");
        let Some(bytes) = s.shadow(*buffer) else {
            line.push_str(" (no shadow)");
            continue;
        };
        for (index, chunk) in bytes.chunks_exact(16).take(64).enumerate() {
            let values: Vec<String> = chunk
                .chunks_exact(4)
                .map(|c| {
                    let raw = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                    let value = f32::from_bits(raw);
                    if value.is_finite() && (value == 0.0 || value.abs() > 1e-20) { format!("{value}") } else { format!("i{raw}") }
                })
                .collect();
            let _ = write!(line, "

      c{index}: {}", values.join(", "));
        }
    }
}
