use std::path::{Path, PathBuf};
use std::process::Command;

const SKIPPED_DIRS: [&str; 4] = ["target", "third_party", "dist", ".git"];
// Keep in sync with the negations in .gitignore; only the walk without git uses these.
const KEPT_IN_SKIPPED: [&str; 4] = [
    "dist/build.sh",
    "dist/build.bat",
    "third_party/README.md",
    "third_party/licenses",
];
const SCANNED_EXTENSIONS: [&str; 14] = [
    "rs", "md", "toml", "hlsl", "ps1", "sh", "bat", "txt", "cpp", "h", "manifest", "json", "yml",
    "ini",
];
const SCANNED_NAMES: [&str; 2] = [".gitignore", ".gitattributes"];
// Spelled backwards so this file passes its own scan.
const NAMES: [&str; 9] = [
    "rvig",
    "lootytinu",
    "rotcejnimm",
    "rxnepo",
    "ytilaerlautriv",
    "实现拟虚",
    "境實擬虛",
    "実現想仮",
    "실현상가",
];
const TOKEN: &str = "rv";
// Words that only start or end with the token and mean something else.
const ALLOWED: [&str; 8] = [
    "rrv", "marv", "iarv", "tnemiarv", "rvo", "rvs", "rvd", "rvn",
];

fn reversed(text: &str) -> String {
    text.chars().rev().collect()
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scanned(path: &Path) -> bool {
    let name = path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_ascii_lowercase();
    let extension = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase());
    SCANNED_NAMES.contains(&name.as_str())
        || extension.is_some_and(|ext| SCANNED_EXTENSIONS.contains(&ext.as_str()))
}

fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if path.is_dir() {
            if !SKIPPED_DIRS.contains(&name.as_str()) {
                walk(&path, files);
            }
        } else if scanned(&path) {
            files.push(path);
        }
    }
}

fn walked_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    walk(root, &mut files);
    for kept in KEPT_IN_SKIPPED {
        let path = root.join(kept);
        if path.is_dir() {
            walk(&path, &mut files);
        } else if path.is_file() {
            files.push(path);
        }
    }
    files
}

/// Tracked plus untracked-but-not-ignored files, or None without a usable git.
fn git_files(root: &Path) -> Option<Vec<PathBuf>> {
    let output = Command::new("git")
        .args(["ls-files", "-z", "-co", "--exclude-standard"])
        .current_dir(root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let files: Vec<PathBuf> = String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(|path| root.join(path))
        .filter(|path| path.is_file())
        .collect();
    (!files.is_empty()).then_some(files)
}

fn utf16(bytes: &[u8], big_endian: bool) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| {
            let pair = [pair[0], pair[1]];
            if big_endian {
                u16::from_be_bytes(pair)
            } else {
                u16::from_le_bytes(pair)
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

/// File text, or None for binary; mostly-NUL bytes on one parity read as BOM-less UTF-16.
fn decode(bytes: &[u8]) -> Option<String> {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => return Some(utf16(rest, false)),
        [0xFE, 0xFF, rest @ ..] => return Some(utf16(rest, true)),
        _ => {}
    }
    let nuls = |parity: usize| {
        bytes
            .iter()
            .skip(parity)
            .step_by(2)
            .filter(|&&b| b == 0)
            .count()
    };
    let (even, odd) = (nuls(0), nuls(1));
    let half = bytes.len() / 2;
    if odd > 0 && odd * 4 >= half && even * 4 < odd {
        return Some(utf16(bytes, false));
    }
    if even > 0 && even * 4 >= half && odd * 4 < even {
        return Some(utf16(bytes, true));
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Some(text.to_owned());
    }
    (!bytes.contains(&0)).then(|| String::from_utf8_lossy(bytes).into_owned())
}

fn halfwidth(c: char) -> char {
    match c {
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        _ => c,
    }
}

/// ASCII-letter words, split at non-letters, camelCase humps and acronym ends ("SetIDMode").
fn words(b: &[u8]) -> Vec<&[u8]> {
    let upper = |i: usize| b.get(i).is_some_and(u8::is_ascii_uppercase);
    let lower = |i: usize| b.get(i).is_some_and(u8::is_ascii_lowercase);
    let alpha = |i: usize| b.get(i).is_some_and(u8::is_ascii_alphabetic);
    // A plural "s" stays on its acronym, so "IDs" is one word.
    let plural = |i: usize| b.get(i) == Some(&b's') && !alpha(i + 1);
    let starts_word = |i: usize| {
        !alpha(i - 1)
            || (lower(i - 1) && upper(i))
            || (upper(i - 1) && upper(i) && lower(i + 1) && !plural(i + 1))
    };
    let mut words = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !alpha(i) {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        while alpha(end) && !starts_word(end) {
            end += 1;
        }
        words.push(&b[i..end]);
        i = end;
    }
    words
}

/// The token as a word, a whole capital run ("isIDenabled") or a word's head or tail.
fn has_token(text: &str) -> bool {
    let token = reversed(TOKEN);
    let allowed = ALLOWED.map(reversed);
    let b = text.as_bytes();
    let capital_run = b
        .split(|c| !c.is_ascii_uppercase())
        .any(|run| run.eq_ignore_ascii_case(token.as_bytes()));
    capital_run
        || words(b).into_iter().any(|word| {
            let word = String::from_utf8_lossy(word).to_ascii_lowercase();
            let stem = word.strip_suffix('s').unwrap_or(&word);
            (word.starts_with(&token) || word.ends_with(&token))
                && !allowed.iter().any(|a| *a == word || a == stem)
        })
}

/// The name spelled across separators ("Foo Bar", "foo_bar"), starting and ending on word edges.
fn joined(lower: &[char], name: &str) -> bool {
    let name: Vec<char> = name.chars().collect();
    let word_start =
        |i: usize| lower[i].is_alphanumeric() && (i == 0 || !lower[i - 1].is_alphanumeric());
    (0..lower.len()).filter(|&i| word_start(i)).any(|i| {
        let mut want = name.iter().peekable();
        for c in &lower[i..] {
            match want.peek() {
                None => return !c.is_alphanumeric(),
                Some(&w) if c == w => {
                    want.next();
                }
                Some(_) if !c.is_alphanumeric() => {}
                Some(_) => return false,
            }
        }
        want.peek().is_none()
    })
}

fn findings(line: &str) -> Vec<String> {
    let text: String = line.chars().map(halfwidth).collect();
    let flat = text.to_lowercase();
    let lower: Vec<char> = flat.chars().collect();
    let mut found: Vec<String> = NAMES
        .map(reversed)
        .into_iter()
        .filter(|name| flat.contains(name.as_str()) || joined(&lower, name))
        .collect();
    if has_token(&text) {
        found.push(reversed(TOKEN));
    }
    found
}

/// Fills {t}, {T} and {C} with the token in lower, upper and capitalized case.
fn spell(pattern: &str) -> String {
    let token = reversed(TOKEN);
    let upper = token.to_uppercase();
    let capital = format!("{}{}", &upper[..1], &token[1..]);
    pattern
        .replace("{t}", &token)
        .replace("{T}", &upper)
        .replace("{C}", &capital)
}

#[test]
fn token_check_splits_camel_case_and_separators() {
    let flagged = [
        "GiDlss_Set{C}Active",
        "Set{T}Active",
        "\"Btn{C}\"",
        "Is{C}Active",
        "{C}Mode",
        "{T}Mode",
        "is_{t}_active",
        "{T}: on",
        "Dynamic ({T})",
        "{t}2",
        "2{T}",
        "{T}-ready",
        "{T}模式",
        "{C}",
        "{T}mode",
        "{T}support",
        "is{T}enabled",
        "{T}s",
        "{T}r",
        "open{t}_api.dll",
        "steam{t}",
        "{t}mode = true",
        "ENABLE{T}",
        "{T}Chat",
    ];
    for pattern in flagged {
        let text = spell(pattern);
        assert_eq!(findings(&text), [reversed(TOKEN)], "{text}");
    }
    let wide: String = spell("{T}モード")
        .chars()
        .map(|c| {
            if c.is_ascii() {
                char::from_u32(c as u32 + 0xFEE0).unwrap()
            } else {
                c
            }
        })
        .collect();
    assert_eq!(findings(&wide), [reversed(TOKEN)], "{wide}");
    let clean = [
        "{T}R",
        "Dynamic ({T}R)",
        "{T}Rs",
        "Is{T}RPossible",
        "Get{T}RInfo",
        "opt_fps_{t}r",
        "{C}rInfo",
        "o{t}",
        "n{t}hi",
        "N{T}HI",
        "{T}AM",
        "estimated{T}AMUsage",
        "s{t}",
        "D{T}s",
        "n{t}ef",
        "rou{t}ez",
        "li{t}e",
        "{t}ai",
    ];
    for pattern in clean {
        let text = spell(pattern);
        assert!(findings(&text).is_empty(), "{text}");
    }
}

#[test]
fn names_match_in_any_case_and_across_separators() {
    for name in NAMES.map(reversed) {
        let chars: Vec<char> = name.chars().collect();
        let camel: String = chars[0]
            .to_uppercase()
            .chain(chars[1..].iter().copied())
            .collect();
        let mut texts = vec![
            format!("x{name}y"),
            name.to_uppercase(),
            format!("Use{camel}Api"),
        ];
        for k in 1..chars.len() {
            let head: String = chars[..k].iter().collect();
            let tail: String = chars[k..].iter().collect();
            texts.extend([" ", "_", "-", ". "].map(|sep| format!("({head}{sep}{tail}.exe)")));
        }
        for text in texts {
            assert!(findings(&text).contains(&name), "{text}");
        }
    }
    for text in ["loot ytinummoc", "marv ig", "sserdda lautriv"].map(reversed) {
        assert!(findings(&text).is_empty(), "{text}");
    }
}

#[test]
fn decode_reads_utf16_lossy_utf8_and_skips_binary() {
    let text = spell("{T}模式 = {T}");
    let le: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let be: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    assert_eq!(
        decode(&[[0xFF, 0xFE].as_slice(), &le].concat()).as_deref(),
        Some(text.as_str())
    );
    assert_eq!(
        decode(&[[0xFE, 0xFF].as_slice(), &be].concat()).as_deref(),
        Some(text.as_str())
    );
    assert_eq!(decode(&le).as_deref(), Some(text.as_str()));
    assert_eq!(decode(&be).as_deref(), Some(text.as_str()));
    let odd_length = [le.as_slice(), b"\n"].concat();
    assert_eq!(decode(&odd_length).as_deref(), Some(text.as_str()));
    for prefix in [b"caf\xE9 ".as_slice(), b"a\0 ", b"a\0b "] {
        let bytes = [prefix, text.as_bytes()].concat();
        assert_eq!(
            findings(&decode(&bytes).unwrap()),
            [reversed(TOKEN)],
            "{prefix:?}"
        );
    }
    assert_eq!(decode(b"MZ\x90\x00\x03\x00\x00\x00\x04\x00\xFF\xFF"), None);
}

#[test]
fn fallback_walk_keeps_negated_files_and_extra_extensions() {
    for name in [
        "a.cpp",
        "a.h",
        "a.manifest",
        "a.json",
        "a.yml",
        "a.ini",
        ".gitignore",
        ".gitattributes",
    ] {
        assert!(scanned(Path::new(name)), "{name}");
    }
    assert!(!scanned(Path::new("gi_dlss.dll")));
    let root = root();
    let files = walked_files(&root);
    for kept in ["dist/build.sh", "dist/build.bat", "third_party/README.md"] {
        let path = root.join(kept);
        assert!(!path.is_file() || files.contains(&path), "{kept}");
    }
    assert!(files.iter().all(|f| !f.starts_with(root.join("target"))));
}

#[test]
fn git_listing_includes_negated_files() {
    let root = root();
    if !root.join(".git").exists() {
        return;
    }
    let files = git_files(&root).expect("git ls-files failed in a git checkout");
    let kept = [
        "dist/build.sh",
        "dist/build.bat",
        "third_party/README.md",
        ".gitignore",
        ".gitattributes",
        "Cargo.lock",
        "README.md",
        "PLAN.md",
        "docs/API.md",
        "crates/gi_dlss/locale/strings.toml",
    ];
    for kept in kept {
        let path = root.join(kept);
        assert!(!path.is_file() || files.contains(&path), "{kept}");
    }
    let outside = |f: &PathBuf| {
        f.starts_with(root.join("target")) || f.starts_with(root.join("third_party/ngx"))
    };
    assert!(!files.iter().any(outside));
}

#[test]
fn repo_names_no_private_projects() {
    let root = root();
    let files = git_files(&root).unwrap_or_else(|| walked_files(&root));
    assert!(
        files.len() > 20,
        "listed only {} files from {}",
        files.len(),
        root.display()
    );
    let mut failures = Vec::new();
    for file in files {
        let bytes = std::fs::read(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let shown = file.strip_prefix(&root).unwrap_or(&file).display();
        let Some(text) = decode(&bytes) else {
            if scanned(&file) {
                failures.push(format!("{shown}: binary content in a text file"));
            }
            continue;
        };
        for (number, line) in text.lines().enumerate() {
            for found in findings(line) {
                failures.push(format!("{shown}:{}: {found}", number + 1));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "forbidden names:\n{}",
        failures.join("\n")
    );
}
