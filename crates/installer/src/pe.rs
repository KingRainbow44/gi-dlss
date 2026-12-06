use std::path::Path;

/// The module name a DLL was linked as and its exported names.
#[derive(Debug, Default)]
pub struct Exports {
    pub module: String,
    pub names: Vec<String>,
}

impl Exports {
    /// gi_dlss.dll, or gi_dlss_loader.dll with Astrolabe exports: earlier builds used the loader as the proxy.
    pub fn is_gidlss(&self) -> bool {
        self.module.eq_ignore_ascii_case("gi_dlss.dll")
            || (self.module.eq_ignore_ascii_case("gi_dlss_loader.dll") && self.has("Astrolabe_Init"))
    }

    pub fn has(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }
}

#[derive(Debug)]
pub enum ReadError {
    Io(std::io::Error),
    NotDll,
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            ReadError::Io(e) => e.fmt(f),
            ReadError::NotDll => f.write_str("not a readable DLL"),
        }
    }
}

pub fn read(path: &Path) -> Result<Exports, ReadError> {
    let bytes = std::fs::read(path).map_err(ReadError::Io)?;
    parse(&bytes).ok_or(ReadError::NotDll)
}

pub fn parse(bytes: &[u8]) -> Option<Exports> {
    let u16_at = |at: usize| bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let nt = u32_at(0x3C)?;
    if bytes.get(nt..nt + 4)? != b"PE\0\0" {
        return None;
    }
    let count = u16_at(nt + 6)?;
    let optional = nt + 24;
    let sections = optional + u16_at(nt + 20)?;
    let directories = match u16_at(optional)? {
        0x20B => optional + 112,
        0x10B => optional + 96,
        _ => return None,
    };
    let offset = |rva: usize| {
        (0..count).find_map(|i| {
            let header = sections + 40 * i;
            let start = u32_at(header + 12)?;
            let size = u32_at(header + 16)?;
            if rva >= start && rva < start + size { Some(rva - start + u32_at(header + 20)?) } else { None }
        })
    };
    let string = |rva: usize| {
        let at = offset(rva)?;
        let end = at + bytes.get(at..)?.iter().position(|&b| b == 0)?;
        Some(String::from_utf8_lossy(&bytes[at..end]).into_owned())
    };
    let directory = u32_at(directories)?;
    if directory == 0 {
        return Some(Exports::default());
    }
    let export = offset(directory)?;
    let names = offset(u32_at(export + 32)?);
    let count = u32_at(export + 24)?;
    Some(Exports {
        module: string(u32_at(export + 12)?)?,
        names: match names {
            Some(names) => (0..count).map(|i| string(u32_at(names + 4 * i)?)).collect::<Option<_>>()?,
            None if count == 0 => Vec::new(),
            None => return None,
        },
    })
}

/// A minimal PE32+ with one section holding an export directory, for tests.
#[cfg(test)]
pub fn fake_dll(module: &str, names: &[&str]) -> Vec<u8> {
    const RAW: usize = 0x400;
    const RVA: usize = 0x1000;
    let mut section = vec![0u8; 40 + 4 * names.len()];
    let mut strings = Vec::new();
    let mut string_rva = |text: &str, section_len: usize| {
        let rva = RVA + section_len + strings.len();
        strings.extend_from_slice(text.as_bytes());
        strings.push(0);
        rva as u32
    };
    let len = section.len();
    let module_rva = string_rva(module, len);
    let name_rvas: Vec<u32> = names.iter().map(|name| string_rva(name, len)).collect();
    section[12..16].copy_from_slice(&module_rva.to_le_bytes());
    section[24..28].copy_from_slice(&(names.len() as u32).to_le_bytes());
    section[32..36].copy_from_slice(&((RVA + 40) as u32).to_le_bytes());
    for (i, rva) in name_rvas.iter().enumerate() {
        section[40 + 4 * i..44 + 4 * i].copy_from_slice(&rva.to_le_bytes());
    }
    section.extend_from_slice(&strings);

    let mut image = vec![0u8; RAW];
    image[0..2].copy_from_slice(b"MZ");
    image[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    let nt = 0x40;
    image[nt..nt + 4].copy_from_slice(b"PE\0\0");
    image[nt + 4..nt + 6].copy_from_slice(&0x8664u16.to_le_bytes());
    image[nt + 6..nt + 8].copy_from_slice(&1u16.to_le_bytes());
    image[nt + 20..nt + 22].copy_from_slice(&240u16.to_le_bytes());
    let optional = nt + 24;
    image[optional..optional + 2].copy_from_slice(&0x20Bu16.to_le_bytes());
    image[optional + 112..optional + 116].copy_from_slice(&(RVA as u32).to_le_bytes());
    image[optional + 116..optional + 120].copy_from_slice(&(section.len() as u32).to_le_bytes());
    let header = optional + 240;
    image[header..header + 6].copy_from_slice(b".edata");
    image[header + 8..header + 12].copy_from_slice(&(section.len() as u32).to_le_bytes());
    image[header + 12..header + 16].copy_from_slice(&(RVA as u32).to_le_bytes());
    image[header + 16..header + 20].copy_from_slice(&(section.len() as u32).to_le_bytes());
    image[header + 20..header + 24].copy_from_slice(&(RAW as u32).to_le_bytes());
    image.extend_from_slice(&section);
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_module_and_names() {
        let exports = parse(&fake_dll("gi_dlss.dll", &["Astrolabe_Init", "Other"])).unwrap();
        assert_eq!(exports.module, "gi_dlss.dll");
        assert_eq!(exports.names, ["Astrolabe_Init", "Other"]);
        assert!(exports.is_gidlss());
    }

    #[test]
    fn tells_ours_from_the_original_and_the_plain_loader() {
        assert!(!parse(&fake_dll("Astrolabe.dll", &["Astrolabe_Init"])).unwrap().is_gidlss());
        assert!(parse(&fake_dll("gi_dlss_loader.dll", &["Astrolabe_Init"])).unwrap().is_gidlss());
        assert!(!parse(&fake_dll("gi_dlss_loader.dll", &["DllMain"])).unwrap().is_gidlss());
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse(b"not a dll").is_none());
        assert!(parse(&[0u8; 0x100]).is_none());
    }

    #[test]
    fn reads_the_built_gi_dlss_when_present() {
        let dll = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/release/gi_dlss.dll");
        if let Ok(exports) = read(&dll) {
            assert!(exports.is_gidlss());
            assert!(exports.has("Astrolabe_Init"));
        }
    }
}
