use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static SINK: Mutex<Option<File>> = Mutex::new(None);
// Lines from before open(), such as Astrolabe calls the game makes right after loading the proxy.
static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());
const PENDING_MAX: usize = 256;

pub fn open(path: &Path) {
    open_sink(path, true);
}

/// Like open() but keeps the file; for a second copy writing into the first one's log.
pub fn append(path: &Path) {
    open_sink(path, false);
}

fn open_sink(path: &Path, truncate: bool) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if truncate {
        // The last session survives as gi_dlss.log.1, so a crash log isn't lost to the relaunch.
        let mut previous = path.as_os_str().to_owned();
        previous.push(".1");
        let _ = std::fs::rename(path, previous);
        let _ = File::create(path);
    }
    // Append mode, so two gi_dlss copies in one process never overwrite each other's lines.
    let mut file = OpenOptions::new().create(true).append(true).open(path).ok();
    let mut sink = SINK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(file) = file.as_mut() {
        for line in std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner())) {
            let _ = file.write_all(line.as_bytes());
        }
    }
    *sink = file;
}

pub fn is_open() -> bool {
    SINK.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

pub fn write(level: &str, message: std::fmt::Arguments) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = now.as_secs() % 86_400;
    let line = format!(
        "{:02}:{:02}:{:02}.{:03} [{level}] {message}\r\n",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        now.subsec_millis()
    );
    let mut sink = SINK.lock().unwrap_or_else(|e| e.into_inner());
    match sink.as_mut() {
        Some(file) => {
            let _ = file.write_all(line.as_bytes());
            let _ = file.flush();
        }
        None => {
            let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            if pending.len() < PENDING_MAX {
                pending.push(line);
            }
        }
    }
}

#[macro_export]
macro_rules! info {
    ($($arg:tt)*) => { $crate::log::write("info", format_args!($($arg)*)) };
}

#[macro_export]
macro_rules! warn {
    ($($arg:tt)*) => { $crate::log::write("warn", format_args!($($arg)*)) };
}

#[macro_export]
macro_rules! error {
    ($($arg:tt)*) => { $crate::log::write("error", format_args!($($arg)*)) };
}
