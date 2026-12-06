//! The `-gidlss-debug` launch argument, which unlocks the debug overlay row in the DLSS tab.

use std::sync::OnceLock;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::System::Environment::GetCommandLineW;
use windows::Win32::UI::Shell::CommandLineToArgvW;

const FLAG: &str = "gidlss-debug";

/// True when the game was launched with `-gidlss-debug` or `--gidlss-debug`; read once.
pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        let enabled = arguments().iter().any(|argument| is_flag(argument));
        if enabled {
            crate::info!("debug: -{FLAG} given, the DLSS tab offers the debug overlay");
        }
        enabled
    })
}

fn is_flag(argument: &str) -> bool {
    let name = argument.strip_prefix("--").or_else(|| argument.strip_prefix('-'));
    name.is_some_and(|name| name.eq_ignore_ascii_case(FLAG))
}

fn arguments() -> Vec<String> {
    let mut count = 0;
    unsafe {
        let argv = CommandLineToArgvW(GetCommandLineW(), &mut count);
        if argv.is_null() {
            return Vec::new();
        }
        let arguments = (0..count.max(0) as usize).map(|i| (*argv.add(i)).to_string().unwrap_or_default()).collect();
        let _ = LocalFree(Some(HLOCAL(argv.cast())));
        arguments
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_matches_one_or_two_dashes_in_any_case() {
        assert!(is_flag("-gidlss-debug"));
        assert!(is_flag("--gidlss-debug"));
        assert!(is_flag("-GIDLSS-Debug"));
        assert!(!is_flag("gidlss-debug"));
        assert!(!is_flag("-gidlss-debugger"));
        assert!(!is_flag("---gidlss-debug"));
        assert!(!is_flag("-screen-fullscreen"));
    }
}
