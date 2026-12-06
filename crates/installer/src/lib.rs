pub mod game;
pub mod ops;
pub mod pe;
pub mod sys;
pub mod text;

use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Install,
    Uninstall,
}

/// A command link on the main dialog.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    Run(Action),
    ChangeFolder,
}

/// Hidden switches for automation; a plain double-click passes none.
#[derive(Debug, Default, PartialEq)]
pub struct Args {
    pub game: Option<PathBuf>,
    pub action: Option<Action>,
    pub quiet: bool,
    /// Stand-ins for %APPDATA% and %LOCALAPPDATA%, for tests.
    pub appdata: Option<PathBuf>,
    pub local_appdata: Option<PathBuf>,
}

/// What a run does with its arguments.
#[derive(Debug, PartialEq)]
pub enum Launch {
    Run(Args),
    /// Unreadable arguments without --quiet: open as if double-clicked.
    Ignore(String),
    /// --quiet with bad arguments or no action: log it and exit 2.
    Refuse(String),
}

impl Args {
    /// Read raw, not parsed: a bad argument must not open a dialog that automation waits on forever.
    pub fn quiet_in(raw: &[OsString]) -> bool {
        raw.iter().any(|arg| arg == "--quiet")
    }

    pub fn launch(parsed: Result<Args, String>, quiet: bool) -> Launch {
        match parsed {
            Ok(args) if quiet && args.action.is_none() => Launch::Refuse("--quiet needs --install or --uninstall".into()),
            Ok(args) => Launch::Run(args),
            Err(error) if quiet => Launch::Refuse(error),
            Err(error) => Launch::Ignore(error),
        }
    }

    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, String> {
        let mut parsed = Args::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut value = |flag: &str| args.next().map(PathBuf::from).ok_or_else(|| format!("{flag} needs a path"));
            let action = |current: Option<Action>, wanted| match current {
                Some(other) if other != wanted => Err("--install and --uninstall exclude each other".to_string()),
                _ => Ok(Some(wanted)),
            };
            match arg.to_str() {
                Some("--game") => parsed.game = Some(value("--game")?),
                Some("--appdata") => parsed.appdata = Some(value("--appdata")?),
                Some("--localappdata") => parsed.local_appdata = Some(value("--localappdata")?),
                Some("--install") => parsed.action = action(parsed.action, Action::Install)?,
                Some("--uninstall") => parsed.action = action(parsed.action, Action::Uninstall)?,
                Some("--quiet") => parsed.quiet = true,
                Some(flag) if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
                _ if parsed.game.is_none() => parsed.game = Some(PathBuf::from(arg)),
                _ => return Err(format!("unexpected argument {}", arg.to_string_lossy())),
            }
        }
        Ok(parsed)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::Path;

    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gidlss-installer-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn parse(args: &[&str]) -> Result<Args, String> {
        Args::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn no_arguments_means_interactive() {
        assert_eq!(parse(&[]).unwrap(), Args::default());
    }

    #[test]
    fn parses_automation_flags() {
        let args = parse(&["--quiet", "--uninstall", "--game", r"D:\Games\GI", "--appdata", "a", "--localappdata", "l"]).unwrap();
        assert_eq!(args.game, Some(PathBuf::from(r"D:\Games\GI")));
        assert_eq!(args.action, Some(Action::Uninstall));
        assert!(args.quiet);
        assert_eq!((args.appdata.unwrap(), args.local_appdata.unwrap()), (PathBuf::from("a"), PathBuf::from("l")));
    }

    #[test]
    fn a_bare_path_is_the_game_folder() {
        assert_eq!(parse(&[r"C:\Game"]).unwrap().game, Some(PathBuf::from(r"C:\Game")));
        assert!(parse(&[r"C:\Game", r"C:\Other"]).is_err());
    }

    #[test]
    fn rejects_bad_flags() {
        assert!(parse(&["--install", "--uninstall"]).is_err());
        assert!(parse(&["--game"]).is_err());
        assert!(parse(&["--frobnicate"]).is_err());
    }

    fn launch(args: &[&str]) -> Launch {
        let raw: Vec<OsString> = args.iter().map(OsString::from).collect();
        Args::launch(Args::parse(raw.clone()), Args::quiet_in(&raw))
    }

    #[test]
    fn unreadable_arguments_open_the_normal_installer() {
        assert!(matches!(launch(&[r"C:\A", r"C:\B"]), Launch::Ignore(_)));
        assert!(matches!(launch(&["--frobnicate"]), Launch::Ignore(_)));
        assert!(matches!(launch(&["--game"]), Launch::Ignore(_)));
        assert_eq!(launch(&[]), Launch::Run(Args::default()));
        assert!(matches!(launch(&["--install"]), Launch::Run(Args { action: Some(Action::Install), quiet: false, .. })));
    }

    #[test]
    fn quiet_refuses_bad_arguments_and_a_missing_action() {
        assert!(matches!(launch(&["--quiet", "--frobnicate"]), Launch::Refuse(e) if e.contains("--frobnicate")));
        assert!(matches!(launch(&["--frobnicate", "--quiet"]), Launch::Refuse(_)));
        assert!(matches!(launch(&["--quiet"]), Launch::Refuse(e) if e.contains("needs --install")));
        assert!(matches!(launch(&["--quiet", "--uninstall"]), Launch::Run(Args { action: Some(Action::Uninstall), quiet: true, .. })));
    }
}
