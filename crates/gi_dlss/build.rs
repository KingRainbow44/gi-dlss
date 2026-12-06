use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "src/astrolabe/exports.rs"]
mod astrolabe_exports;

use astrolabe_exports::ASTROLABE_EXPORTS;

// Win64 args sit in rcx/rdx/r8/r9/xmm0-3; eax carries the export index from the thunk.
const LAZY_STUB: &str = "
.seh_proc gi_dlss_astrolabe_lazy
gi_dlss_astrolabe_lazy:
    push rcx
    .seh_pushreg rcx
    push rdx
    .seh_pushreg rdx
    push r8
    .seh_pushreg r8
    push r9
    .seh_pushreg r9
    sub rsp, 0x68
    .seh_stackalloc 0x68
    .seh_endprologue
    movdqu [rsp + 0x20], xmm0
    movdqu [rsp + 0x30], xmm1
    movdqu [rsp + 0x40], xmm2
    movdqu [rsp + 0x50], xmm3
    mov ecx, eax
    call {resolve}
    movdqu xmm0, [rsp + 0x20]
    movdqu xmm1, [rsp + 0x30]
    movdqu xmm2, [rsp + 0x40]
    movdqu xmm3, [rsp + 0x50]
    add rsp, 0x68
    pop r9
    pop r8
    pop rdx
    pop rcx
    jmp rax
.seh_endproc
";

// Stands in for an export the original lacks; zeroes both integer and float results.
const ZERO_STUB: &str = "
.globl gi_dlss_astrolabe_zero
gi_dlss_astrolabe_zero:
    xor eax, eax
    xorps xmm0, xmm0
    ret
";

fn main() {
    println!("cargo:rerun-if-changed=src/astrolabe/exports.rs");
    write_astrolabe_thunks();

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ngx_lib_dir = manifest_dir.join("../../third_party/ngx/lib");
    println!("cargo:rustc-link-search=native={}", ngx_lib_dir.display());
    println!("cargo:rustc-link-lib=static=nvsdk_ngx_d");
    for system_lib in ["kernel32", "advapi32", "user32"] {
        println!("cargo:rustc-link-lib=dylib={system_lib}");
    }
    println!("cargo:rerun-if-changed={}", ngx_lib_dir.join("nvsdk_ngx_d.lib").display());
    println!("cargo:rerun-if-changed=build.rs");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    compile_shader(&manifest_dir.join("shaders/prepare.hlsl"), "cs_5_0", &out_dir.join("prepare.cso"));
    compile_shader(&manifest_dir.join("shaders/fg_flip.hlsl"), "cs_5_0", &out_dir.join("fg_flip.cso"));
    compile_shader(&manifest_dir.join("shaders/world_ui_vs.hlsl"), "vs_5_0", &out_dir.join("world_ui_vs.cso"));
    compile_shader(&manifest_dir.join("shaders/world_ui_depth.hlsl"), "ps_5_0", &out_dir.join("world_ui_depth.cso"));
    compile_shader(&manifest_dir.join("shaders/world_ui_composite.hlsl"), "ps_5_0", &out_dir.join("world_ui_composite.cso"));
    compile_shader(&manifest_dir.join("shaders/overlay_vs.hlsl"), "vs_5_0", &out_dir.join("overlay_vs.cso"));
    compile_shader(&manifest_dir.join("shaders/overlay_ps.hlsl"), "ps_5_0", &out_dir.join("overlay_ps.cso"));
}

fn write_astrolabe_thunks() {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    assert_eq!(std::env::var("CARGO_CFG_TARGET_ENV").as_deref(), Ok("msvc"), "the Astrolabe exports need link.exe");

    // Exported from the cdylib only, so sigscan and test exes linking the rlib stay clean.
    for name in ASTROLABE_EXPORTS {
        println!("cargo:rustc-cdylib-link-arg=/EXPORT:{name}");
    }
    // Each thunk jumps through its slot, lazy until resolved.
    let mut asm = String::from(".text\n");
    for (index, name) in ASTROLABE_EXPORTS.iter().enumerate() {
        writeln!(asm, ".globl {name}\n{name}:\n    mov eax, {index}\n    jmp qword ptr [rip + gi_dlss_astrolabe_slots + {}]", index * 8).unwrap();
    }
    asm.push_str(LAZY_STUB);
    asm.push_str(ZERO_STUB);
    asm.push_str(".data\n.p2align 3\n.globl gi_dlss_astrolabe_slots\ngi_dlss_astrolabe_slots:\n");
    for _ in ASTROLABE_EXPORTS {
        asm.push_str("    .quad gi_dlss_astrolabe_lazy\n");
    }
    std::fs::write(out_dir.join("astrolabe.s"), asm).expect("write astrolabe.s");
}

fn compile_shader(source: &Path, profile: &str, output: &Path) {
    println!("cargo:rerun-if-changed={}", source.display());
    let fxc = find_fxc().expect("fxc.exe not found: install the Windows 10/11 SDK");
    let status = Command::new(&fxc)
        .args(["/nologo", "/O3", "/T", profile, "/E", "main", "/Fo"])
        .arg(output)
        .arg(source)
        .status()
        .expect("run fxc");
    assert!(status.success(), "fxc failed on {}", source.display());
}

fn find_fxc() -> Option<PathBuf> {
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&kits).ok()?.filter_map(|e| e.ok().map(|e| e.path())).collect();
    versions.sort();
    versions.into_iter().rev().map(|v| v.join("x64").join("fxc.exe")).find(|p| p.exists())
}
