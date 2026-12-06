#![windows_subsystem = "windows"]

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use gidlss_installer::game::{self, Game};
use gidlss_installer::ops::{self, Layout};
use gidlss_installer::{Action, Args, Choice, Launch, sys, text};
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_COMMON_BUTTON_FLAGS, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TD_ERROR_ICON, TD_INFORMATION_ICON,
    TD_WARNING_ICON, TDCBF_CANCEL_BUTTON, TDCBF_CLOSE_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_USE_COMMAND_LINKS, TaskDialogIndirect,
};
use windows::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
use windows::Win32::UI::WindowsAndMessaging::IDCANCEL;
use windows::core::{HSTRING, PCWSTR};

const BROWSE: i32 = 101;
const TRY_AGAIN: i32 = 102;
/// The main dialog's links take ids from here up, in menu_choices order.
const FIRST_CHOICE: i32 = 110;

/// 0 done, 1 failed or uninstalled without a backup, 2 cancelled or bad arguments.
fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let raw: Vec<_> = std::env::args_os().skip(1).collect();
    let args = Args::parse(raw.clone());
    let quiet = Args::quiet_in(&raw);
    let ui = !quiet;
    let user = sys::desktop_user();
    let token = user.as_ref().ok().and_then(Option::as_ref);
    // As another account the token-less lookup lands in that profile, so the log goes next to the exe.
    let lookup = user.is_ok();
    let local_base =
        args.as_ref().ok().and_then(|args| args.local_appdata.clone()).or_else(|| lookup.then(|| sys::local_appdata(token)).flatten());
    let roaming_base =
        args.as_ref().ok().and_then(|args| args.appdata.clone()).or_else(|| lookup.then(|| sys::roaming_appdata(token)).flatten());
    let mut log = Log::open(local_base.as_deref());
    log.line(&format!("gi-dlss installer {}, arguments {raw:?}", env!("CARGO_PKG_VERSION")));
    let args = match Args::launch(args, quiet) {
        Launch::Run(args) => args,
        Launch::Refuse(error) => return log_fail(&mut log, 2, &error),
        Launch::Ignore(error) => {
            log.line(&format!("ignoring the arguments: {error}"));
            Args::default()
        }
    };
    if let Err(error) = user {
        return fail(&mut log, quiet, 1, &ops::Error::OtherUser(error));
    }
    let (Some(local_base), Some(roaming_base)) = (local_base, roaming_base) else {
        return fail(&mut log, quiet, 1, &ops::Error::NoAppData);
    };
    let payload = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)).unwrap_or_default();
    if ui {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        }
    }

    let game = match &args.game {
        Some(dir) => match game::resolve(dir) {
            Some(game) => Some(game),
            None if quiet => return log_fail(&mut log, 1, &format!("no GenshinImpact.exe or YuanShen.exe in {}", dir.display())),
            None if wrong_folder(dir) => pick_game(&mut log),
            None => None,
        },
        None => match detect(&payload) {
            Some(game) => Some(game),
            None if quiet => return log_fail(&mut log, 1, "game folder not found; pass --game <folder>"),
            None if not_found() => pick_game(&mut log),
            None => None,
        },
    };
    let Some(mut game) = game else {
        log.line("cancelled");
        return 2;
    };

    let action = loop {
        if let Some(action) = args.action {
            break action;
        }
        let layout = Layout::new(game.clone(), &local_base, &roaming_base);
        match menu(&layout) {
            Some(Choice::Run(action)) => break action,
            Some(Choice::ChangeFolder) => {
                if let Some(picked) = pick_game(&mut log) {
                    game = picked;
                }
            }
            None => {
                log.line("cancelled");
                return 2;
            }
        }
    };
    log.line(&format!("{action:?} in {}", game.dir.display()));

    while game::is_running(&game.exe) {
        if quiet {
            let name = game.exe.file_name().unwrap_or_default().to_string_lossy();
            return log_fail(&mut log, 1, &format!("{name} is running; close the game first"));
        }
        let buttons = [(TRY_AGAIN, text::TRY_AGAIN)];
        if dialog(TD_WARNING_ICON, text::RUNNING_HEADING, text::RUNNING_BODY, &buttons, TDCBF_CANCEL_BUTTON, false) != TRY_AGAIN {
            log.line("cancelled while the game was running");
            return 2;
        }
    }

    let layout = Layout::new(game, &local_base, &roaming_base);
    let result = match action {
        Action::Install => ops::install(&layout, &payload, sys::is_signed),
        Action::Uninstall => ops::uninstall(&layout),
    };
    match result {
        Ok(report) => {
            report.lines.iter().for_each(|line| log.line(line));
            if ui {
                let icon = if report.backup_missing { TD_WARNING_ICON } else { TD_INFORMATION_ICON };
                let (heading, body) = text::done(action, report.backup_missing);
                dialog(icon, heading, body, &[], TDCBF_CLOSE_BUTTON, false);
            }
            report.exit_code()
        }
        Err(error) => fail(&mut log, quiet, 1, &error),
    }
}

/// The installer's own folder, then what the launchers recorded, then the default folders.
fn detect(payload: &Path) -> Option<Game> {
    game::resolve(payload)
        .or_else(|| game::first(sys::launcher_locations()))
        .or_else(|| game::first(game::default_locations(&sys::fixed_drives())))
}

/// None when the user cancelled.
fn menu(layout: &Layout) -> Option<Choice> {
    let installed = layout.is_installed();
    let choices = text::menu_choices(installed);
    let buttons: Vec<(i32, &str)> = choices.iter().zip(FIRST_CHOICE..).map(|((_, label), id)| (id, label.as_str())).collect();
    let heading = text::menu_heading(env!("CARGO_PKG_VERSION"));
    let pressed = dialog(PCWSTR::null(), &heading, &text::menu_body(&layout.game.dir, installed), &buttons, TDCBF_CANCEL_BUTTON, true);
    let index = usize::try_from(pressed.checked_sub(FIRST_CHOICE)?).ok()?;
    choices.get(index).map(|(choice, _)| *choice)
}

/// True when the user chose Browse... over Cancel.
fn not_found() -> bool {
    let buttons = [(BROWSE, text::BROWSE)];
    dialog(TD_WARNING_ICON, text::NOT_FOUND_HEADING, text::NOT_FOUND_BODY, &buttons, TDCBF_CANCEL_BUTTON, false) == BROWSE
}

/// True when the user chose Try again over Cancel.
fn wrong_folder(dir: &Path) -> bool {
    let buttons = [(TRY_AGAIN, text::TRY_AGAIN)];
    dialog(TD_WARNING_ICON, text::WRONG_FOLDER_HEADING, &text::wrong_folder_body(dir), &buttons, TDCBF_CANCEL_BUTTON, false) == TRY_AGAIN
}

/// Asks until the user picks a game folder or gives up.
fn pick_game(log: &mut Log) -> Option<Game> {
    loop {
        let dir = match pick_folder() {
            Ok(dir) => dir?,
            Err(error) => {
                log.line(&format!("folder picker failed: {error}"));
                return None;
            }
        };
        if let Some(game) = game::resolve(&dir) {
            return Some(game);
        }
        if !wrong_folder(&dir) {
            return None;
        }
    }
}

/// Ok(None) when the user cancelled.
fn pick_folder() -> windows::core::Result<Option<PathBuf>> {
    unsafe {
        let picker: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let options = picker.GetOptions()?;
        picker.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)?;
        picker.SetTitle(&HSTRING::from(text::PICKER_TITLE))?;
        match picker.Show(None) {
            Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
            result => result?,
        }
        let path = picker.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let dir = path.to_string().map(PathBuf::from);
        CoTaskMemFree(Some(path.0 as *const _));
        Ok(Some(dir?))
    }
}

/// Returns the pressed button id; IDCANCEL when closed or when the dialog could not show.
fn dialog(icon: PCWSTR, instruction: &str, content: &str, buttons: &[(i32, &str)], common: TASKDIALOG_COMMON_BUTTON_FLAGS, links: bool) -> i32 {
    let (title, instruction, content) = (HSTRING::from(text::TITLE), HSTRING::from(instruction), HSTRING::from(content));
    let labels: Vec<HSTRING> = buttons.iter().map(|(_, label)| HSTRING::from(*label)).collect();
    let buttons: Vec<TASKDIALOG_BUTTON> =
        buttons.iter().zip(&labels).map(|((id, _), label)| TASKDIALOG_BUTTON { nButtonID: *id, pszButtonText: PCWSTR(label.as_ptr()) }).collect();
    let mut flags = TDF_ALLOW_DIALOG_CANCELLATION;
    if links {
        flags |= TDF_USE_COMMAND_LINKS;
    }
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: flags,
        dwCommonButtons: common,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        Anonymous1: TASKDIALOGCONFIG_0 { pszMainIcon: icon },
        pszMainInstruction: PCWSTR(instruction.as_ptr()),
        pszContent: PCWSTR(content.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        ..Default::default()
    };
    let mut pressed = IDCANCEL.0;
    match unsafe { TaskDialogIndirect(&config, Some(&mut pressed), None, None) } {
        Ok(()) => pressed,
        Err(_) => IDCANCEL.0,
    }
}

fn show_error(error: &ops::Error) {
    dialog(TD_ERROR_ICON, text::ERROR_HEADING, &text::error_body(error), &[], TDCBF_CLOSE_BUTTON, false);
}

fn fail(log: &mut Log, quiet: bool, code: i32, error: &ops::Error) -> i32 {
    log_fail(log, code, &error.to_string());
    if !quiet {
        show_error(error);
    }
    code
}

fn log_fail(log: &mut Log, code: i32, error: &str) -> i32 {
    log.line(&format!("error: {error}"));
    code
}

/// %LOCALAPPDATA%\Genshin Impact\gidlss\logs\installer.log, else next to the exe.
struct Log(Option<File>);

impl Log {
    fn open(local_base: Option<&Path>) -> Log {
        let in_appdata = local_base.map(|base| ops::gidlss_dir(base).join("logs"));
        let next_to_exe = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
        let file = [in_appdata, next_to_exe].into_iter().flatten().find_map(|dir| {
            std::fs::create_dir_all(&dir).ok()?;
            File::options().create(true).append(true).open(dir.join("installer.log")).ok()
        });
        Log(file)
    }

    fn line(&mut self, text: &str) {
        let Some(file) = &mut self.0 else { return };
        let t = unsafe { GetLocalTime() };
        let _ = writeln!(file, "{}-{:02}-{:02} {:02}:{:02}:{:02} {text}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    }
}
