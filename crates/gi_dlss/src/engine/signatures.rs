use std::fmt;

use memchr::memmem;

/// An IDA-style byte pattern: hex bytes separated by spaces, `?` or `??` for any byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    bytes: Vec<Option<u8>>,
    anchor_start: usize,
    anchor: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternError {
    Empty,
    AllWildcards,
    InvalidToken(String),
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "pattern is empty"),
            Self::AllWildcards => write!(f, "pattern has no fixed byte"),
            Self::InvalidToken(token) => write!(f, "invalid pattern token {token:?}"),
        }
    }
}

impl std::error::Error for PatternError {}

impl Pattern {
    pub fn parse(text: &str) -> Result<Self, PatternError> {
        let bytes = text.split_whitespace().map(parse_token).collect::<Result<Vec<_>, _>>()?;
        Self::from_bytes(bytes)
    }

    pub fn from_bytes(bytes: Vec<Option<u8>>) -> Result<Self, PatternError> {
        if bytes.is_empty() {
            return Err(PatternError::Empty);
        }
        let (anchor_start, anchor_len) = find_longest_fixed_run(&bytes);
        if anchor_len == 0 {
            return Err(PatternError::AllWildcards);
        }
        let anchor = bytes[anchor_start..anchor_start + anchor_len].iter().flatten().copied().collect();
        Ok(Self { bytes, anchor_start, anchor })
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn bytes(&self) -> &[Option<u8>] {
        &self.bytes
    }

    pub fn fixed_byte_count(&self) -> usize {
        self.bytes.iter().filter(|byte| byte.is_some()).count()
    }

    pub fn matches_at(&self, haystack: &[u8], offset: usize) -> bool {
        let Some(window) = haystack.get(offset..offset.saturating_add(self.bytes.len())) else {
            return false;
        };
        window.len() == self.bytes.len()
            && self.bytes.iter().zip(window).all(|(expected, actual)| expected.is_none_or(|byte| byte == *actual))
    }

    /// Yields every match offset in ascending order; matches may overlap.
    pub fn find_iter<'a>(&'a self, haystack: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
        let finder = memmem::Finder::new(&self.anchor);
        let mut position = 0;
        // memmem::find_iter skips overlapping hits, so step one byte past each anchor hit instead.
        std::iter::from_fn(move || {
            let hit = position + finder.find(haystack.get(position..)?)?;
            position = hit + 1;
            Some(hit)
        })
        .filter_map(move |hit| hit.checked_sub(self.anchor_start))
        .filter(move |&start| self.matches_at(haystack, start))
    }

    pub fn find_all(&self, haystack: &[u8]) -> Vec<usize> {
        self.find_iter(haystack).collect()
    }
}

impl fmt::Display for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (index, byte) in self.bytes.iter().enumerate() {
            if index > 0 {
                f.write_str(" ")?;
            }
            match byte {
                Some(value) => write!(f, "{value:02X}")?,
                None => f.write_str("??")?,
            }
        }
        Ok(())
    }
}

fn parse_token(token: &str) -> Result<Option<u8>, PatternError> {
    if token == "?" || token == "??" {
        return Ok(None);
    }
    // from_str_radix alone accepts a leading '+'.
    if token.len() != 2 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(PatternError::InvalidToken(token.to_string()));
    }
    u8::from_str_radix(token, 16).map(Some).map_err(|_| PatternError::InvalidToken(token.to_string()))
}

fn find_longest_fixed_run(bytes: &[Option<u8>]) -> (usize, usize) {
    let mut best = (0, 0);
    let mut run_start = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if byte.is_none() {
            run_start = index + 1;
        } else if index + 1 - run_start > best.1 {
            best = (run_start, index + 1 - run_start);
        }
    }
    best
}

/// A slice of a loaded image together with the RVA of its first byte.
#[derive(Clone, Copy, Debug)]
pub struct Region<'a> {
    pub rva: u32,
    pub bytes: &'a [u8],
}

impl Region<'_> {
    pub fn contains(&self, rva: u32) -> bool {
        rva.checked_sub(self.rva).is_some_and(|delta| (delta as usize) < self.bytes.len())
    }
}

pub fn scan_regions(pattern: &Pattern, regions: &[Region]) -> Vec<u32> {
    regions
        .iter()
        .flat_map(|region| {
            pattern
                .find_iter(region.bytes)
                .filter_map(move |offset| u32::try_from(offset).ok().and_then(|offset| region.rva.checked_add(offset)))
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedBy {
    Pattern,
    /// The pattern matched once, but not at the configured RVA.
    PatternMoved,
    /// The pattern matched more than once and one of the matches sits at the configured RVA.
    FallbackAmongMatches,
    /// No pattern is configured for this function.
    FallbackOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub rva: u32,
    pub by: ResolvedBy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveError {
    InvalidPattern(PatternError),
    NotFound,
    Ambiguous(Vec<u32>),
    NothingConfigured,
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::InvalidPattern(error) => write!(f, "{error}"),
            Self::NotFound => write!(f, "pattern not found"),
            Self::Ambiguous(rvas) => write!(f, "pattern matched {} times and none is the fallback RVA", rvas.len()),
            Self::NothingConfigured => write!(f, "neither pattern nor rva configured"),
        }
    }
}

impl std::error::Error for ResolveError {}

/// Unique pattern match wins; the fallback RVA counts only if the pattern also matches there.
pub fn resolve_function(
    pattern: Option<&Pattern>,
    offset_to_start: i32,
    fallback_rva: Option<u32>,
    regions: &[Region],
) -> Result<Resolved, ResolveError> {
    let Some(pattern) = pattern else {
        return fallback_rva.map(|rva| Resolved { rva, by: ResolvedBy::FallbackOnly }).ok_or(ResolveError::NothingConfigured);
    };
    let mut starts: Vec<u32> = scan_regions(pattern, regions)
        .into_iter()
        .filter_map(|match_rva| match_rva.checked_add_signed(offset_to_start))
        .filter(|&start| regions.iter().any(|region| region.contains(start)))
        .collect();
    starts.sort_unstable();
    starts.dedup();
    match (starts.as_slice(), fallback_rva) {
        ([], _) => Err(ResolveError::NotFound),
        ([rva], Some(expected)) if *rva != expected => Ok(Resolved { rva: *rva, by: ResolvedBy::PatternMoved }),
        ([rva], _) => Ok(Resolved { rva: *rva, by: ResolvedBy::Pattern }),
        (_, Some(rva)) if starts.binary_search(&rva).is_ok() => Ok(Resolved { rva, by: ResolvedBy::FallbackAmongMatches }),
        _ => Err(ResolveError::Ambiguous(starts)),
    }
}

#[derive(Clone, Debug)]
pub struct SectionHeader {
    pub name: String,
    pub virtual_address: u32,
    pub virtual_size: u32,
    pub raw_offset: u32,
    pub raw_size: u32,
    pub characteristics: u32,
}

impl SectionHeader {
    const MEM_EXECUTE: u32 = 0x2000_0000;

    pub fn is_executable(&self) -> bool {
        self.characteristics & Self::MEM_EXECUTE != 0
    }
}

#[derive(Clone, Debug)]
pub struct PeHeaders {
    pub image_base: u64,
    pub size_of_image: u32,
    pub sections: Vec<SectionHeader>,
}

impl PeHeaders {
    /// Parses the DOS, NT and section headers of a PE32+ image from its first bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if read_u16(bytes, 0)? != 0x5A4D {
            return Err("missing MZ signature".into());
        }
        let nt = read_u32(bytes, 0x3C)? as usize;
        if read_u32(bytes, nt)? != 0x4550 {
            return Err("missing PE signature".into());
        }
        let section_count = read_u16(bytes, nt + 6)? as usize;
        let optional_size = read_u16(bytes, nt + 20)? as usize;
        if optional_size < 0x70 {
            return Err(format!("optional header too small ({optional_size:#x} bytes)"));
        }
        let optional = nt + 24;
        if read_u16(bytes, optional)? != 0x20B {
            return Err("not a PE32+ image".into());
        }
        let image_base = read_u64(bytes, optional + 24)?;
        let size_of_image = read_u32(bytes, optional + 56)?;
        let sections = (0..section_count)
            .map(|index| read_section_header(bytes, optional + optional_size + index * 40))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { image_base, size_of_image, sections })
    }

    pub fn executable_sections(&self) -> impl Iterator<Item = &SectionHeader> {
        self.sections.iter().filter(|section| section.is_executable())
    }

    /// End of the last section's raw data; an Authenticode overlay lies past it.
    pub fn raw_end(&self) -> u64 {
        self.sections.iter().map(|section| section.raw_offset as u64 + section.raw_size as u64).max().unwrap_or(0)
    }
}

fn read_section_header(bytes: &[u8], offset: usize) -> Result<SectionHeader, String> {
    let name_bytes = bytes.get(offset..offset + 8).ok_or("section table truncated")?;
    let name_len = name_bytes.iter().position(|&byte| byte == 0).unwrap_or(8);
    Ok(SectionHeader {
        name: String::from_utf8_lossy(&name_bytes[..name_len]).into_owned(),
        virtual_size: read_u32(bytes, offset + 8)?,
        virtual_address: read_u32(bytes, offset + 12)?,
        raw_size: read_u32(bytes, offset + 16)?,
        raw_offset: read_u32(bytes, offset + 20)?,
        characteristics: read_u32(bytes, offset + 36)?,
    })
}

fn read_array<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N], String> {
    bytes
        .get(offset..offset + N)
        .and_then(|slice| slice.try_into().ok())
        .ok_or_else(|| format!("header read at {offset:#x} out of bounds"))
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    read_array(bytes, offset).map(u16::from_le_bytes)
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    read_array(bytes, offset).map(u32::from_le_bytes)
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, String> {
    read_array(bytes, offset).map(u64::from_le_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bytes_and_both_wildcard_forms() {
        let pattern = Pattern::parse("48 8b ?? ? 0F").unwrap();
        assert_eq!(pattern.bytes(), &[Some(0x48), Some(0x8B), None, None, Some(0x0F)]);
        assert_eq!(pattern.to_string(), "48 8B ?? ?? 0F");
        assert_eq!(pattern.fixed_byte_count(), 3);
    }

    #[test]
    fn rejects_malformed_patterns() {
        assert_eq!(Pattern::parse("   "), Err(PatternError::Empty));
        assert_eq!(Pattern::parse("?? ??"), Err(PatternError::AllWildcards));
        assert_eq!(Pattern::parse("48 8G"), Err(PatternError::InvalidToken("8G".into())));
        assert_eq!(Pattern::parse("488B"), Err(PatternError::InvalidToken("488B".into())));
        assert_eq!(Pattern::parse("48 ???"), Err(PatternError::InvalidToken("???".into())));
    }

    #[test]
    fn anchors_on_longest_fixed_run() {
        let pattern = Pattern::parse("?? 41 ?? 48 83 EC ?? 90").unwrap();
        assert_eq!((pattern.anchor_start, pattern.anchor.as_slice()), (3, &[0x48, 0x83, 0xEC][..]));
    }

    #[test]
    fn finds_every_match_including_leading_wildcards_and_overlaps() {
        let haystack = [0x90, 0xAA, 0xAA, 0xAA, 0x10, 0xAA, 0xAA, 0x20];
        let pattern = Pattern::parse("?? AA AA").unwrap();
        assert_eq!(pattern.find_all(&haystack), vec![0, 1, 4]);
    }

    #[test]
    fn respects_wildcards_and_haystack_end() {
        let haystack = [0x48, 0x8B, 0x05, 0x11, 0x22, 0x33, 0x44, 0xC3, 0x48, 0x8B, 0x05];
        let pattern = Pattern::parse("48 8B 05 ?? ?? ?? ?? C3").unwrap();
        assert_eq!(pattern.find_all(&haystack), vec![0]);
        assert!(!pattern.matches_at(&haystack, 8));
        assert!(!pattern.matches_at(&haystack, usize::MAX));
    }

    #[test]
    fn ignores_anchor_hits_too_close_to_the_start() {
        let haystack = [0xC3, 0x90, 0x90];
        let pattern = Pattern::parse("?? ?? C3").unwrap();
        assert!(pattern.find_all(&haystack).is_empty());
    }

    #[test]
    fn scans_regions_in_rva_space() {
        let first = [0x00, 0xCC, 0xC3];
        let second = [0xCC, 0xC3, 0x00];
        let regions = [Region { rva: 0x1000, bytes: &first }, Region { rva: 0x5000, bytes: &second }];
        assert_eq!(scan_regions(&Pattern::parse("CC C3").unwrap(), &regions), vec![0x1001, 0x5000]);
    }

    #[test]
    fn resolves_unique_match_with_offset() {
        let code = [0x90, 0x55, 0x48, 0x89, 0xE5, 0xC3];
        let regions = [Region { rva: 0x2000, bytes: &code }];
        let pattern = Pattern::parse("48 89 E5").unwrap();
        let resolved = resolve_function(Some(&pattern), -1, None, &regions).unwrap();
        assert_eq!(resolved, Resolved { rva: 0x2001, by: ResolvedBy::Pattern });
    }

    #[test]
    fn falls_back_only_when_the_rva_is_among_matches() {
        let code = [0xC3, 0x90, 0xC3, 0x90];
        let regions = [Region { rva: 0x100, bytes: &code }];
        let pattern = Pattern::parse("C3 90").unwrap();
        let resolved = resolve_function(Some(&pattern), 0, Some(0x102), &regions).unwrap();
        assert_eq!(resolved.by, ResolvedBy::FallbackAmongMatches);
        assert_eq!(
            resolve_function(Some(&pattern), 0, Some(0x101), &regions),
            Err(ResolveError::Ambiguous(vec![0x100, 0x102]))
        );
        let missing = Pattern::parse("CC CC").unwrap();
        assert_eq!(resolve_function(Some(&missing), 0, Some(0x100), &regions), Err(ResolveError::NotFound));
        assert_eq!(
            resolve_function(None, 0, Some(0x100), &regions),
            Ok(Resolved { rva: 0x100, by: ResolvedBy::FallbackOnly })
        );
        assert_eq!(resolve_function(None, 0, None, &regions), Err(ResolveError::NothingConfigured));
    }

    #[test]
    fn rejects_signed_hex_tokens() {
        assert_eq!(Pattern::parse("48 +A"), Err(PatternError::InvalidToken("+A".into())));
        assert_eq!(Pattern::parse("-1 48"), Err(PatternError::InvalidToken("-1".into())));
    }

    #[test]
    fn skips_region_matches_past_u32_max() {
        let code = [0xCC, 0xC3, 0xCC, 0xC3];
        let regions = [Region { rva: u32::MAX - 1, bytes: &code }];
        assert_eq!(scan_regions(&Pattern::parse("CC C3").unwrap(), &regions), vec![u32::MAX - 1]);
    }

    #[test]
    fn reports_unique_match_away_from_configured_rva_as_moved() {
        let code = [0x90, 0x55, 0x48, 0x89, 0xE5, 0xC3];
        let regions = [Region { rva: 0x2000, bytes: &code }];
        let pattern = Pattern::parse("48 89 E5").unwrap();
        let moved = Resolved { rva: 0x2001, by: ResolvedBy::PatternMoved };
        assert_eq!(resolve_function(Some(&pattern), -1, Some(0x9999), &regions), Ok(moved));
        let in_place = Resolved { rva: 0x2001, by: ResolvedBy::Pattern };
        assert_eq!(resolve_function(Some(&pattern), -1, Some(0x2001), &regions), Ok(in_place));
    }

    #[test]
    fn deduplicates_starts_from_overlapping_regions() {
        let code = [0x90, 0x48, 0x89, 0xE5];
        let regions = [Region { rva: 0x2000, bytes: &code }, Region { rva: 0x2000, bytes: &code }];
        let pattern = Pattern::parse("48 89 E5").unwrap();
        let resolved = resolve_function(Some(&pattern), 0, None, &regions).unwrap();
        assert_eq!(resolved, Resolved { rva: 0x2001, by: ResolvedBy::Pattern });
    }

    #[test]
    fn drops_starts_that_overflow_or_leave_every_region() {
        let code = [0x48, 0x89, 0xE5, 0x90];
        let pattern = Pattern::parse("48 89 E5").unwrap();
        let at_zero = [Region { rva: 0, bytes: &code }];
        assert_eq!(resolve_function(Some(&pattern), -1, None, &at_zero), Err(ResolveError::NotFound));
        let regions = [Region { rva: 0x100, bytes: &code }];
        assert_eq!(resolve_function(Some(&pattern), -1, Some(0xFF), &regions), Err(ResolveError::NotFound));
        assert_eq!(resolve_function(Some(&pattern), 4, None, &regions), Err(ResolveError::NotFound));
        let resolved = resolve_function(Some(&pattern), 3, None, &regions).unwrap();
        assert_eq!(resolved, Resolved { rva: 0x103, by: ResolvedBy::Pattern });
    }

    #[test]
    fn rejects_optional_header_smaller_than_its_read_fields() {
        let mut image = build_minimal_image();
        image[0x94..0x96].copy_from_slice(&0x6Fu16.to_le_bytes());
        assert!(PeHeaders::parse(&image).is_err());
    }

    fn build_minimal_image() -> Vec<u8> {
        let mut image = vec![0u8; 0x400];
        image[0..2].copy_from_slice(b"MZ");
        image[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        image[0x80..0x84].copy_from_slice(b"PE\0\0");
        image[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
        image[0x94..0x96].copy_from_slice(&0xF0u16.to_le_bytes());
        image[0x98..0x9A].copy_from_slice(&0x20Bu16.to_le_bytes());
        image[0xB0..0xB8].copy_from_slice(&0x1_4000_0000u64.to_le_bytes());
        image[0xD0..0xD4].copy_from_slice(&0x3000u32.to_le_bytes());
        let section = 0x98 + 0xF0;
        image[section..section + 5].copy_from_slice(b".text");
        image[section + 8..section + 12].copy_from_slice(&0x1234u32.to_le_bytes());
        image[section + 12..section + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        image[section + 16..section + 20].copy_from_slice(&0x1400u32.to_le_bytes());
        image[section + 20..section + 24].copy_from_slice(&0x400u32.to_le_bytes());
        image[section + 36..section + 40].copy_from_slice(&0x6000_0020u32.to_le_bytes());
        image
    }

    #[test]
    fn parses_minimal_pe32_plus_headers() {
        let image = build_minimal_image();
        let headers = PeHeaders::parse(&image).unwrap();
        assert_eq!(headers.image_base, 0x1_4000_0000);
        assert_eq!(headers.size_of_image, 0x3000);
        assert_eq!(headers.raw_end(), 0x1800);
        let text = &headers.sections[0];
        assert_eq!((text.name.as_str(), text.virtual_address, text.virtual_size), (".text", 0x1000, 0x1234));
        assert!(text.is_executable());
        assert!(PeHeaders::parse(&image[..0x90]).is_err());
    }
}
