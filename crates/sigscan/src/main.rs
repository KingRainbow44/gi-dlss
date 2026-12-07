use std::path::{Path, PathBuf};
use std::process::ExitCode;

use gi_dlss::astrolabe::ASTROLABE_EXPORTS;
use gi_dlss::engine::signatures::{Pattern, PeHeaders};
use gi_dlss::engine::versions::{VersionDatabase, VersionEntry};
use iced_x86::{Decoder, DecoderOptions, FlowControl, Formatter, Instruction, IntelFormatter, Mnemonic, OpKind, Register};

const USAGE: &str = "usage: gi_dlss_sigscan <image-file> [--versions config/versions.toml] [--version 7.2.0] [--layout file|memory] [--suggest <rva>]... [--astrolabe]";
const SUGGEST_MIN_BYTES: usize = 16;
const SUGGEST_MAX_BYTES: usize = 48;
const SUGGEST_MAX_INSTRUCTIONS: usize = 96;
const SUGGEST_MAX_START_INSTRUCTIONS: usize = 24;
const SPAN_MAX_BYTES: usize = 256;

struct Options {
    image: PathBuf,
    versions: PathBuf,
    version: Option<String>,
    layout: Option<Layout>,
    suggest: Vec<u32>,
    astrolabe: bool,
}

#[derive(Clone, Copy, Debug)]
enum Layout {
    File,
    Memory,
}

struct LoadedImage {
    bytes: Vec<u8>,
    headers: PeHeaders,
    layout: Layout,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn run(args: &[String]) -> Result<bool, String> {
    let Some(options) = parse_options(args)? else {
        println!("{USAGE}");
        return Ok(true);
    };
    let image = load_image(&options.image, options.layout)?;
    println!(
        "{}: {:?} layout, image base {:#x}, size of image {:#x}, {} sections",
        options.image.display(),
        image.layout,
        image.headers.image_base,
        image.headers.size_of_image,
        image.headers.sections.len()
    );
    if options.astrolabe {
        return check_astrolabe_exports(&image.bytes);
    }
    if !options.suggest.is_empty() {
        let mut all_found = true;
        for &rva in &options.suggest {
            all_found &= print_suggestion(&image.bytes, rva);
        }
        return Ok(all_found);
    }
    let database = VersionDatabase::load(&options.versions)?;
    let entries: Vec<&VersionEntry> = match &options.version {
        Some(version) => vec![database.find(version).ok_or_else(|| format!("no entry for version {version}"))?],
        None => database.versions.iter().collect(),
    };
    let mut all_resolved = true;
    for entry in entries {
        all_resolved &= scan_version(&image.bytes, entry)?;
    }
    Ok(all_resolved)
}

/// Returns `None` when help was requested.
fn parse_options(args: &[String]) -> Result<Option<Options>, String> {
    let mut image = None;
    let mut versions = PathBuf::from("config/versions.toml");
    let mut version = None;
    let mut layout = None;
    let mut suggest = Vec::new();
    let mut astrolabe = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let mut value = || iter.next().cloned().ok_or_else(|| format!("{arg} needs a value\n{USAGE}"));
        match arg.as_str() {
            "--versions" => versions = PathBuf::from(value()?),
            "--version" => version = Some(value()?),
            "--layout" => layout = Some(parse_layout(&value()?)?),
            "--suggest" => suggest.push(parse_rva(&value()?)?),
            "--astrolabe" => astrolabe = true,
            "-h" | "--help" => return Ok(None),
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}\n{USAGE}")),
            path if image.is_none() => image = Some(PathBuf::from(path)),
            extra => return Err(format!("unexpected argument {extra}\n{USAGE}")),
        }
    }
    let image = image.ok_or(USAGE)?;
    Ok(Some(Options { image, versions, version, layout, suggest, astrolabe }))
}

fn parse_layout(text: &str) -> Result<Layout, String> {
    match text {
        "file" => Ok(Layout::File),
        "memory" => Ok(Layout::Memory),
        _ => Err(format!("invalid layout {text}, expected file or memory")),
    }
}

fn parse_rva(text: &str) -> Result<u32, String> {
    let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("invalid hex rva {text}"));
    }
    u32::from_str_radix(digits, 16).map_err(|_| format!("invalid hex rva {text}"))
}

fn detect_layout(file_len: usize, headers: &PeHeaders) -> Result<Layout, String> {
    if file_len == headers.size_of_image as usize {
        Ok(Layout::Memory)
    } else if file_len as u64 >= headers.raw_end() {
        Ok(Layout::File)
    } else {
        Err("truncated: neither file nor memory layout".into())
    }
}

/// Loads a PE image into memory layout, detecting the file's layout unless one is given.
fn load_image(path: &Path, layout: Option<Layout>) -> Result<LoadedImage, String> {
    let file = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let headers = PeHeaders::parse(&file)?;
    let size_of_image = headers.size_of_image as usize;
    let layout = match layout {
        Some(layout) => layout,
        None => detect_layout(file.len(), &headers)?,
    };
    if let Layout::Memory = layout {
        if file.len() < size_of_image {
            return Err(format!("file is {:#x} bytes, shorter than SizeOfImage {size_of_image:#x}", file.len()));
        }
        let mut bytes = file;
        bytes.truncate(size_of_image);
        return Ok(LoadedImage { bytes, headers, layout });
    }
    let mut bytes = vec![0u8; size_of_image];
    let header_size = headers.sections.iter().map(|section| section.raw_offset as usize).filter(|&offset| offset > 0).min();
    let header_size = header_size.unwrap_or(0x1000).min(file.len());
    bytes[..header_size].copy_from_slice(&file[..header_size]);
    for section in &headers.sections {
        let virtual_size = if section.virtual_size == 0 { section.raw_size } else { section.virtual_size };
        let length = section.raw_size.min(virtual_size) as usize;
        let source = section.raw_offset as usize;
        let target = section.virtual_address as usize;
        let raw = file.get(source..source + length).ok_or_else(|| format!("section {} raw data truncated", section.name))?;
        bytes.get_mut(target..target + length).ok_or_else(|| format!("section {} outside image", section.name))?.copy_from_slice(raw);
    }
    Ok(LoadedImage { bytes, headers, layout: Layout::File })
}

/// Lists the image's exports and diffs them against the list gi_dlss.dll forwards.
fn check_astrolabe_exports(image: &[u8]) -> Result<bool, String> {
    let mut exports = export_names(image)?;
    exports.sort();
    for name in &exports {
        println!("  {name}");
    }
    let known = ASTROLABE_EXPORTS;
    let missing: Vec<&String> = exports.iter().filter(|name| !known.contains(&name.as_str())).collect();
    let stale: Vec<&str> = known.into_iter().filter(|name| !exports.iter().any(|export| export == name)).collect();
    for name in &missing {
        println!("not in gi_dlss.dll's list: {name}");
    }
    for name in &stale {
        println!("in gi_dlss.dll's list only: {name}");
    }
    println!("{} exports, {} missing from gi_dlss.dll, {} stale", exports.len(), missing.len(), stale.len());
    Ok(missing.is_empty() && stale.is_empty())
}

/// Export names of a memory-layout PE32+ image.
fn export_names(image: &[u8]) -> Result<Vec<String>, String> {
    let read_u32 = |offset: usize| {
        let bytes = image.get(offset..offset + 4).ok_or("export directory truncated")?;
        Ok::<_, String>(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    let nt = read_u32(0x3C)? as usize;
    let directory = read_u32(nt + 24 + 112)? as usize;
    if directory == 0 {
        return Err("no export directory".into());
    }
    let count = read_u32(directory + 24)? as usize;
    let names = read_u32(directory + 32)? as usize;
    (0..count)
        .map(|index| {
            let start = read_u32(names + index * 4)? as usize;
            let bytes = image.get(start..).ok_or("export name outside image")?;
            let end = bytes.iter().position(|&byte| byte == 0).ok_or("unterminated export name")?;
            Ok(String::from_utf8_lossy(&bytes[..end]).into_owned())
        })
        .collect()
}

fn scan_version(image: &[u8], entry: &VersionEntry) -> Result<bool, String> {
    println!("\nversion {} (exe size {:?})", entry.game_version, entry.exe_size);
    let width = entry.functions.keys().map(String::len).max().unwrap_or(0).max("function".len());
    println!("{:<width$} {:>4} {:>5} {:>11} {:>11}  status", "function", "req", "hits", "rva", "expected");
    let mut all_resolved = true;
    for (name, function) in &entry.functions {
        let expected = function.rva.map(|rva| format!("{rva:#x}")).unwrap_or_else(|| "-".into());
        let required = if function.required { "yes" } else { "no" };
        let Some(pattern) = function.parse_pattern().map_err(|error| format!("{name}: {error}"))? else {
            println!("{name:<width$} {required:>4} {:>5} {:>11} {expected:>11}  RVA ONLY", "-", "-");
            continue;
        };
        let starts: Vec<u32> = pattern
            .find_iter(image)
            .map(|offset| (offset as u32).wrapping_add_signed(function.offset))
            .collect();
        let status = match (starts.as_slice(), function.rva) {
            ([], _) => "MISSING",
            ([rva], Some(expected)) if *rva == expected => "ok",
            ([_], Some(_)) => "MOVED",
            ([_], None) => "ok",
            _ => "NOT UNIQUE",
        };
        all_resolved &= status == "ok";
        let found = starts.first().map(|rva| format!("{rva:#x}")).unwrap_or_else(|| "-".into());
        println!("{name:<width$} {required:>4} {:>5} {found:>11} {expected:>11}  {status}", starts.len());
        if starts.len() > 1 {
            let listed: Vec<String> = starts.iter().take(8).map(|rva| format!("{rva:#x}")).collect();
            println!("{:<width$} matches: {}", "", listed.join(", "));
        }
    }
    Ok(all_resolved)
}

struct DecodedInstruction {
    offset: usize,
    masked: Vec<Option<u8>>,
    text: String,
}

fn print_suggestion(image: &[u8], rva: u32) -> bool {
    println!("\nsuggest {rva:#x}");
    let instructions = decode_masked(image, rva, SUGGEST_MAX_INSTRUCTIONS, false);
    if instructions.is_empty() {
        println!("  no decodable code at {rva:#x}");
        return false;
    }
    match find_unique_window(image, &instructions) {
        Some((start, end, pattern)) => {
            for instruction in &instructions[start..end] {
                println!("  +{:#06x}  {}", instruction.offset, instruction.text);
            }
            println!("  pattern = \"{pattern}\"");
            let anchor = instructions[start].offset;
            if anchor > 0 {
                println!("  offset = -{anchor}");
            }
            println!("  ({} bytes, {} fixed, unique)", pattern.len(), pattern.fixed_byte_count());
            true
        }
        None => {
            for instruction in instructions.iter().take(8) {
                println!("  +{:#06x}  {}", instruction.offset, instruction.text);
            }
            let body = instructions.iter().map(|i| i.masked.len()).sum::<usize>() as u32;
            match find_spanning_window(image, rva, body) {
                Some((anchor, pattern)) => {
                    println!("  pattern = \"{pattern}\"");
                    if anchor < rva {
                        println!("  offset = {}", rva - anchor);
                    }
                    println!("  ({} bytes, {} fixed, unique, spans neighbouring code)", pattern.len(), pattern.fixed_byte_count());
                    true
                }
                None => {
                    println!("  no unique window of {SUGGEST_MIN_BYTES}-{SPAN_MAX_BYTES} bytes, alone or with its neighbours");
                    false
                }
            }
        }
    }
}

/// Decodes from `rva` to the first exit or padding (or on through both), wildcarding addresses and 64-bit immediates.
fn decode_masked(image: &[u8], rva: u32, max_instructions: usize, through_exits: bool) -> Vec<DecodedInstruction> {
    let Some(code) = image.get(rva as usize..) else {
        return Vec::new();
    };
    let mut decoder = Decoder::with_ip(64, code, rva as u64, DecoderOptions::NONE);
    let mut formatter = IntelFormatter::new();
    let mut instruction = Instruction::default();
    let mut decoded = Vec::new();
    while decoder.can_decode() && decoded.len() < max_instructions {
        let offset = decoder.position();
        decoder.decode_out(&mut instruction);
        if instruction.is_invalid() {
            break;
        }
        if !through_exits && (instruction.code() == iced_x86::Code::Int3 || instruction.mnemonic() == Mnemonic::Nop && !decoded.is_empty()) {
            break;
        }
        let raw = &code[offset..offset + instruction.len()];
        let mut masked: Vec<Option<u8>> = raw.iter().copied().map(Some).collect();
        let constants = decoder.get_constant_offsets(&instruction);
        if constants.has_displacement() && is_address_displacement(&instruction, constants.displacement_size()) {
            mask_range(&mut masked, constants.displacement_offset(), constants.displacement_size());
        }
        if constants.has_immediate() && (is_near_branch(&instruction) || constants.immediate_size() == 8) {
            mask_range(&mut masked, constants.immediate_offset(), constants.immediate_size());
        }
        let mut text = String::new();
        formatter.format(&instruction, &mut text);
        decoded.push(DecodedInstruction { offset, masked, text });
        if !through_exits && matches!(
            instruction.flow_control(),
            FlowControl::Return | FlowControl::UnconditionalBranch | FlowControl::IndirectBranch
        ) {
            break;
        }
    }
    decoded
}

/// RIP-relative, absolute and indexed (MSVC jump table) displacements shift between builds.
fn is_address_displacement(instruction: &Instruction, displacement_size: usize) -> bool {
    instruction.is_ip_rel_memory_operand()
        || displacement_size == 8
        || instruction.memory_base() == Register::None
        || instruction.memory_index() != Register::None
}

fn is_near_branch(instruction: &Instruction) -> bool {
    (0..instruction.op_count())
        .any(|operand| matches!(instruction.op_kind(operand), OpKind::NearBranch16 | OpKind::NearBranch32 | OpKind::NearBranch64))
}

fn mask_range(masked: &mut [Option<u8>], start: usize, length: usize) {
    for byte in &mut masked[start..start + length] {
        *byte = None;
    }
}

/// Finds the earliest instruction window that is unique in the image.
fn find_unique_window(image: &[u8], instructions: &[DecodedInstruction]) -> Option<(usize, usize, Pattern)> {
    for start in 0..instructions.len().min(SUGGEST_MAX_START_INSTRUCTIONS) {
        let mut bytes = Vec::new();
        let mut candidates: Option<Vec<usize>> = None;
        for end in start + 1..=instructions.len() {
            bytes.extend_from_slice(&instructions[end - 1].masked);
            if bytes.len() > SUGGEST_MAX_BYTES {
                break;
            }
            let trimmed = trim_trailing_wildcards(&bytes);
            if trimmed.len() < SUGGEST_MIN_BYTES {
                continue;
            }
            let Ok(pattern) = Pattern::from_bytes(trimmed) else {
                continue;
            };
            let remaining: Vec<usize> = match candidates.take() {
                Some(previous) => previous.into_iter().filter(|&offset| pattern.matches_at(image, offset)).collect(),
                None => pattern.find_iter(image).collect(),
            };
            if remaining.len() == 1 {
                return Some((start, end, pattern));
            }
            candidates = Some(remaining);
        }
    }
    None
}

/// Thunks and one-line getters repeat everywhere: run on into the next functions, else start at an earlier one.
fn find_spanning_window(image: &[u8], rva: u32, body: u32) -> Option<(u32, Pattern)> {
    if let Some(pattern) = unique_span(image, rva, rva + body) {
        return Some((rva, pattern));
    }
    // Padding or a ret usually precede code; 00/C3 can end an immediate, which sync often misses.
    let mut anchor = rva;
    while rva - anchor < SPAN_MAX_BYTES as u32 && anchor > 16 {
        anchor -= 16;
        if !matches!(image.get(anchor as usize - 1), Some(0xCC | 0x90 | 0x00 | 0xC3)) {
            continue;
        }
        let synced = decode_masked(image, anchor, SPAN_MAX_BYTES, true).iter().any(|i| anchor + i.offset as u32 == rva);
        if let Some(pattern) = synced.then(|| unique_span(image, anchor, rva + body)).flatten() {
            return Some((anchor, pattern));
        }
    }
    None
}

/// The shortest unique masked run from `start` that covers everything before `end`.
fn unique_span(image: &[u8], start: u32, end: u32) -> Option<Pattern> {
    let mut bytes = Vec::new();
    let mut candidates: Option<Vec<usize>> = None;
    for instruction in decode_masked(image, start, SPAN_MAX_BYTES, true) {
        bytes.extend_from_slice(&instruction.masked);
        if bytes.len() > SPAN_MAX_BYTES {
            return None;
        }
        let trimmed = trim_trailing_wildcards(&bytes);
        if (start as usize + bytes.len()) < end as usize || trimmed.len() < SUGGEST_MIN_BYTES {
            continue;
        }
        let pattern = Pattern::from_bytes(trimmed).ok()?;
        let remaining: Vec<usize> = match candidates.take() {
            Some(previous) => previous.into_iter().filter(|&offset| pattern.matches_at(image, offset)).collect(),
            None => pattern.find_iter(image).collect(),
        };
        if remaining.len() == 1 {
            return Some(pattern);
        }
        candidates = Some(remaining);
    }
    None
}

fn trim_trailing_wildcards(bytes: &[Option<u8>]) -> Vec<Option<u8>> {
    let end = bytes.iter().rposition(|byte| byte.is_some()).map_or(0, |index| index + 1);
    bytes[..end].to_vec()
}
