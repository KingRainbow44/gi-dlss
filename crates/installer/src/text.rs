use std::path::Path;

use crate::{Action, Choice};
use crate::ops::Error;

pub const TITLE: &str = "GI DLSS Installer";

pub const NOT_INSTALLED: &str = "GI DLSS is not installed yet.";
pub const INSTALLED: &str = "GI DLSS is installed.";
pub const INSTALL: &str = "Install";
pub const REINSTALL: &str = "Reinstall";
pub const INSTALL_NOTE: &str = "Run this again after each game update.";
pub const UNINSTALL: &str = "Uninstall";
pub const UNINSTALL_NOTE: &str = "Restores the original game files. Your settings are kept.";
pub const CHOOSE_FOLDER: &str = "Choose another game folder...";

pub const NOT_FOUND_HEADING: &str = "Genshin Impact wasn't found";
pub const NOT_FOUND_BODY: &str = "Select the folder that contains GenshinImpact.exe (usually named \"Genshin Impact game\").";
pub const BROWSE: &str = "Browse...";
pub const PICKER_TITLE: &str = "Select the folder that contains GenshinImpact.exe";

pub const WRONG_FOLDER_HEADING: &str = "That's not the game folder";
pub const TRY_AGAIN: &str = "Try again";

pub const RUNNING_HEADING: &str = "Genshin Impact is running";
pub const RUNNING_BODY: &str = "Close the game, then select Try again.";

pub const INSTALL_DONE_HEADING: &str = "GI DLSS is installed";
pub const INSTALL_DONE_BODY: &str = "Start the game and enable DLSS in Graphics settings.\n\nRun this installer again after each game update.";
pub const UNINSTALL_DONE_HEADING: &str = "GI DLSS is uninstalled";
pub const UNINSTALL_DONE_BODY: &str = "The original game files are restored.\nYour settings were kept.";
pub const NO_BACKUP_BODY: &str = "The original Astrolabe.dll backup wasn't found. Repair the game files in the launcher before playing.";
pub const NO_BACKUP_INSTALL: &str =
    "The original Astrolabe.dll backup wasn't found. Repair the game files in the launcher, then run this installer again.";

pub const ERROR_HEADING: &str = "Something went wrong";
pub const INCOMPLETE_PAYLOAD: &str =
    "Some installer files are missing. Extract the whole GI DLSS zip to a folder, then run the installer from there.";
pub const UNKNOWN_ASTROLABE: &str =
    "The game's Astrolabe.dll has been changed by something else. Repair the game files in the launcher, then run this installer again.";
pub const GAME_TOO_NEW: &str =
    "This version of Genshin Impact is newer than this GI DLSS release supports. Download the latest GI DLSS release.";
pub const FILE_ERROR: &str = "A game file couldn't be changed. Close the game and the launcher, then try again.";
pub const OWN_FILE_ERROR: &str = "A GI DLSS file couldn't be copied. Close the game, then try again.";
pub const NO_APPDATA: &str = "Your AppData folder couldn't be found.";
pub const OTHER_USER: &str = "Run the installer from your own Windows account.";

pub fn menu_heading(version: &str) -> String {
    format!("GI DLSS {version}")
}

pub fn menu_body(game_dir: &Path, installed: bool) -> String {
    let state = if installed { INSTALLED } else { NOT_INSTALLED };
    format!("Game folder:\n{}\n\n{state}", game_dir.display())
}

/// A command link shows the first line as its label and the rest as its note.
pub fn command_link(label: &str, note: &str) -> String {
    format!("{label}\n{note}")
}

/// The main dialog's links in order; Uninstall only shows when installed.
pub fn menu_choices(installed: bool) -> Vec<(Choice, String)> {
    let mut choices = vec![(Choice::Run(Action::Install), command_link(if installed { REINSTALL } else { INSTALL }, INSTALL_NOTE))];
    if installed {
        choices.push((Choice::Run(Action::Uninstall), command_link(UNINSTALL, UNINSTALL_NOTE)));
    }
    choices.push((Choice::ChangeFolder, CHOOSE_FOLDER.into()));
    choices
}

/// Heading and body of the success dialog.
pub fn done(action: Action, backup_missing: bool) -> (&'static str, &'static str) {
    match action {
        Action::Install => (INSTALL_DONE_HEADING, INSTALL_DONE_BODY),
        Action::Uninstall if backup_missing => (UNINSTALL_DONE_HEADING, NO_BACKUP_BODY),
        Action::Uninstall => (UNINSTALL_DONE_HEADING, UNINSTALL_DONE_BODY),
    }
}

pub fn wrong_folder_body(dir: &Path) -> String {
    format!("{} doesn't contain GenshinImpact.exe. Choose the folder named \"Genshin Impact game\".", dir.display())
}

pub fn error_body(error: &Error) -> String {
    match error {
        Error::IncompletePayload(_) => INCOMPLETE_PAYLOAD.into(),
        Error::UnknownAstrolabe(_) => UNKNOWN_ASTROLABE.into(),
        Error::GameTooNew(_) => GAME_TOO_NEW.into(),
        Error::NoBackup(_) => NO_BACKUP_INSTALL.into(),
        Error::File { reason, file_name, game, .. } => {
            let body = if *game { FILE_ERROR } else { OWN_FILE_ERROR };
            match reason {
                Some(reason) => format!("{body}\n\n{reason} ({file_name})"),
                // No Windows message to quote, and std's own English text isn't one.
                None => body.into(),
            }
        }
        Error::NoAppData => NO_APPDATA.into(),
        Error::OtherUser(_) => OTHER_USER.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wording the user approved; change it here only with their sign-off.
    const APPROVED: [(&str, &str); 31] = [
        (TITLE, "GI DLSS Installer"),
        (NOT_INSTALLED, "GI DLSS is not installed yet."),
        (INSTALLED, "GI DLSS is installed."),
        (INSTALL, "Install"),
        (REINSTALL, "Reinstall"),
        (INSTALL_NOTE, "Run this again after each game update."),
        (UNINSTALL, "Uninstall"),
        (UNINSTALL_NOTE, "Restores the original game files. Your settings are kept."),
        (CHOOSE_FOLDER, "Choose another game folder..."),
        (NOT_FOUND_HEADING, "Genshin Impact wasn't found"),
        (NOT_FOUND_BODY, "Select the folder that contains GenshinImpact.exe (usually named \"Genshin Impact game\")."),
        (BROWSE, "Browse..."),
        (PICKER_TITLE, "Select the folder that contains GenshinImpact.exe"),
        (WRONG_FOLDER_HEADING, "That's not the game folder"),
        (TRY_AGAIN, "Try again"),
        (RUNNING_HEADING, "Genshin Impact is running"),
        (RUNNING_BODY, "Close the game, then select Try again."),
        (INSTALL_DONE_HEADING, "GI DLSS is installed"),
        (INSTALL_DONE_BODY, "Start the game and enable DLSS in Graphics settings.\n\nRun this installer again after each game update."),
        (UNINSTALL_DONE_HEADING, "GI DLSS is uninstalled"),
        (UNINSTALL_DONE_BODY, "The original game files are restored.\nYour settings were kept."),
        (NO_BACKUP_BODY, "The original Astrolabe.dll backup wasn't found. Repair the game files in the launcher before playing."),
        (
            NO_BACKUP_INSTALL,
            "The original Astrolabe.dll backup wasn't found. Repair the game files in the launcher, then run this installer again.",
        ),
        (ERROR_HEADING, "Something went wrong"),
        (
            INCOMPLETE_PAYLOAD,
            "Some installer files are missing. Extract the whole GI DLSS zip to a folder, then run the installer from there.",
        ),
        (
            UNKNOWN_ASTROLABE,
            "The game's Astrolabe.dll has been changed by something else. Repair the game files in the launcher, then run this installer again.",
        ),
        (GAME_TOO_NEW, "This version of Genshin Impact is newer than this GI DLSS release supports. Download the latest GI DLSS release."),
        (FILE_ERROR, "A game file couldn't be changed. Close the game and the launcher, then try again."),
        (OWN_FILE_ERROR, "A GI DLSS file couldn't be copied. Close the game, then try again."),
        (NO_APPDATA, "Your AppData folder couldn't be found."),
        (OTHER_USER, "Run the installer from your own Windows account."),
    ];

    #[test]
    fn constants_match_the_approved_wording() {
        for (code, approved) in APPROVED {
            assert_eq!(code, approved);
        }
    }

    #[test]
    fn templates_match_the_approved_wording() {
        let dir = Path::new(r"D:\Games\Genshin Impact game");
        assert_eq!(menu_heading("1.2.3"), "GI DLSS 1.2.3");
        assert_eq!(menu_body(dir, false), "Game folder:\nD:\\Games\\Genshin Impact game\n\nGI DLSS is not installed yet.");
        assert_eq!(menu_body(dir, true), "Game folder:\nD:\\Games\\Genshin Impact game\n\nGI DLSS is installed.");
        let from_ini = crate::game::launcher_path("D:/Games/Genshin Impact game");
        assert_eq!(menu_body(&from_ini, true), menu_body(dir, true));
        assert_eq!(command_link(INSTALL, INSTALL_NOTE), "Install\nRun this again after each game update.");
        assert_eq!(
            wrong_folder_body(Path::new(r"C:\Downloads")),
            "C:\\Downloads doesn't contain GenshinImpact.exe. Choose the folder named \"Genshin Impact game\"."
        );
    }

    #[test]
    fn error_bodies_match_the_approved_wording() {
        let detail = || "log only".to_string();
        assert_eq!(error_body(&Error::IncompletePayload(detail())), INCOMPLETE_PAYLOAD);
        assert_eq!(error_body(&Error::UnknownAstrolabe(detail())), UNKNOWN_ASTROLABE);
        assert_eq!(error_body(&Error::GameTooNew(detail())), GAME_TOO_NEW);
        assert_eq!(error_body(&Error::NoAppData), "Your AppData folder couldn't be found.");
        assert_eq!(error_body(&Error::NoBackup(detail())), NO_BACKUP_INSTALL);
        assert_eq!(error_body(&Error::OtherUser(detail())), "Run the installer from your own Windows account.");
        let file = |reason: Option<&str>, file_name: &str, game| Error::File {
            reason: reason.map(String::from),
            file_name: file_name.into(),
            detail: detail(),
            game,
        };
        assert_eq!(
            error_body(&file(Some("Access is denied."), "Astrolabe.dll", true)),
            "A game file couldn't be changed. Close the game and the launcher, then try again.\n\nAccess is denied. (Astrolabe.dll)"
        );
        assert_eq!(error_body(&file(None, "Astrolabe.dll", true)), FILE_ERROR);
        assert_eq!(
            error_body(&file(Some("Access is denied."), "sl.interposer.dll", false)),
            "A GI DLSS file couldn't be copied. Close the game, then try again.\n\nAccess is denied. (sl.interposer.dll)"
        );
        assert_eq!(error_body(&file(None, "config.toml", false)), OWN_FILE_ERROR);
    }

    #[test]
    fn menu_shows_reinstall_and_uninstall_only_when_installed() {
        let install = Choice::Run(Action::Install);
        let uninstall = Choice::Run(Action::Uninstall);
        let change = (Choice::ChangeFolder, "Choose another game folder...".to_string());
        assert_eq!(menu_choices(false), [(install, "Install\nRun this again after each game update.".to_string()), change.clone()]);
        assert_eq!(
            menu_choices(true),
            [
                (install, "Reinstall\nRun this again after each game update.".to_string()),
                (uninstall, "Uninstall\nRestores the original game files. Your settings are kept.".to_string()),
                change,
            ]
        );
    }

    #[test]
    fn success_dialogs_match_the_outcome() {
        assert_eq!(done(Action::Install, false), (INSTALL_DONE_HEADING, INSTALL_DONE_BODY));
        assert_eq!(done(Action::Uninstall, false), (UNINSTALL_DONE_HEADING, UNINSTALL_DONE_BODY));
        assert_eq!(done(Action::Uninstall, true), (UNINSTALL_DONE_HEADING, NO_BACKUP_BODY));
    }
}
