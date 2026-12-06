//! Developer triggers polled from Present: `dump.trigger` writes the decrypted game image for signature work.

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery};
use windows::Win32::System::ProcessStatus::{GetModuleInformation, MODULEINFO};
use windows::Win32::System::Threading::GetCurrentProcess;

static FRAMES: AtomicU64 = AtomicU64::new(0);

pub fn on_present() {
    let frame = FRAMES.fetch_add(1, Ordering::Relaxed);
    if frame == 600 {
        std::thread::spawn(crate::engine::verify_running_image);
        std::thread::spawn(crate::menu::install);
        std::thread::spawn(crate::fps::bind);
    }
    if frame % 60 != 0 {
        return;
    }
    if std::fs::remove_file(crate::config::resolve("dump.trigger")).is_ok() {
        std::thread::spawn(|| match dump_game_image() {
            Ok(path) => crate::info!("game image dumped to {path}"),
            Err(error) => crate::error!("game image dump: {error}"),
        });
    }
}

fn dump_game_image() -> Result<String, String> {
    unsafe {
        let module = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let mut info = MODULEINFO::default();
        GetModuleInformation(GetCurrentProcess(), module, &mut info, size_of::<MODULEINFO>() as u32).map_err(|e| e.to_string())?;
        let base = info.lpBaseOfDll as usize;
        let size = info.SizeOfImage as usize;
        let path = crate::config::resolve(&crate::config::get().paths.logs).join("GenshinImpact.dump");
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path).map_err(|e| e.to_string())?);
        let mut offset = 0usize;
        while offset < size {
            let mut region = MEMORY_BASIC_INFORMATION::default();
            if VirtualQuery(Some((base + offset) as *const _), &mut region, size_of::<MEMORY_BASIC_INFORMATION>()) == 0 {
                return Err(format!("VirtualQuery failed at +{offset:#x}"));
            }
            let region_end = (region.BaseAddress as usize + region.RegionSize).min(base + size);
            let length = region_end - (base + offset);
            let readable = region.State == MEM_COMMIT && (region.Protect.0 & (PAGE_NOACCESS.0 | PAGE_GUARD.0)) == 0;
            if readable {
                let bytes = std::slice::from_raw_parts((base + offset) as *const u8, length);
                file.write_all(bytes).map_err(|e| e.to_string())?;
            } else {
                file.write_all(&vec![0u8; length]).map_err(|e| e.to_string())?;
            }
            offset += length;
        }
        Ok(format!("{} ({size:#x} bytes from {base:#x})", path.display()))
    }
}
