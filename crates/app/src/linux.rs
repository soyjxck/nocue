// SPDX-License-Identifier: GPL-3.0-or-later
use crate::logic::units::Separators;
use nocue_core::color::Rgb;
use nocue_user::BACKUP_EXTENSION;
pub use nocue_user::clock as local_time;
use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const NO_DIALOG: &str = "Choosing a file needs KDE's kdialog. Install it, then try again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowId(pub isize);
impl WindowId {
    pub fn reveal_if_hidden(self) {}
}
/// The colours of a contrast theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contrast {
    pub window: Rgb,
    pub window_text: Rgb,
    pub button: Rgb,
    pub button_text: Rgb,
    pub highlight: Rgb,
    pub highlight_text: Rgb,
    pub gray_text: Rgb,
}

/// Desktop appearance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Looks {
    pub dark: bool,
    pub dark_taskbar: bool,
    pub contrast: Option<Contrast>,
}

impl Default for Looks {
    fn default() -> Self {
        Self { dark: true, dark_taskbar: true, contrast: None }
    }
}
pub fn looks() -> Looks {
    Looks::default()
}
pub fn separators() -> Separators {
    Separators::default()
}
pub fn is_on_a_screen(_: i32, _: i32) -> bool {
    false
}
pub fn paint_title_bar(_: WindowId, _: Option<(u8, u8, u8)>, _: Option<(u8, u8, u8)>) {}
pub fn give_back_memory() {}
pub fn idle_time() -> Duration {
    Duration::ZERO
}
pub fn ordinary_user() -> bool {
    false
}
/// For a bug report.
pub fn system() -> String {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    format!("Linux {}", release.trim()).trim_end().into()
}
pub fn is_switched_off(_: &str) -> bool {
    false
}
pub fn update_error(s: &str) {
    eprintln!("{s}")
}

/// Opens a file in the program the desktop has for it. False when that didn't work. It can take a few seconds to find out.
pub fn open(file: &Path) -> bool {
    is_opened(Command::new("xdg-open").arg(file), Duration::from_secs(5))
}

/// `xdg-open` ends at once and says whether it found a program. On some desktops it stays for as long as that program is open.
/// Somebody has to wait for it even then, or it would be left behind as a zombie.
fn is_opened(opener: &mut Command, patience: Duration) -> bool {
    let Ok(mut opener) = opener.stdin(Stdio::null()).spawn() else { return false };
    let (tell, ended) = mpsc::channel();
    thread::spawn(move || tell.send(opener.wait().is_ok_and(|status| status.success())));
    ended.recv_timeout(patience).unwrap_or(true)
}
pub fn open_firmware() -> bool {
    false
}
pub fn copy(text: &str) -> bool {
    crate::runner::post(crate::runner::Event::Copy(text.to_owned()));
    true
}

/// Asks with KDE's own dialog, which the Steam Deck comes with. Empty when the user changed their mind. Errors are for the user.
pub fn choose_pictures(_: Option<WindowId>) -> Result<Vec<PathBuf>, String> {
    let types = "Pictures (*.png *.jpg *.jpeg *.webp *.gif)";
    chosen(dialog("Add pictures for the pump screen").args(["--multiple", "--separate-output", "--getopenfilename"]).arg(home()).arg(types))
}

pub fn choose_backup(_: Option<WindowId>, save: bool) -> Result<Option<PathBuf>, String> {
    let types = format!("noCUE backups (*.{BACKUP_EXTENSION})");
    if save {
        let usual = home().join("noCUE backup").with_extension(BACKUP_EXTENSION);
        let file = chosen(dialog("Save a noCUE backup").arg("--getsavefilename").arg(usual).arg(types))?.pop();
        file.map(as_backup).transpose()
    } else {
        Ok(chosen(dialog("Review a noCUE backup").arg("--getopenfilename").arg(home()).arg(types))?.pop())
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}

fn dialog(title: &str) -> Command {
    let mut dialog = Command::new("kdialog");
    dialog.args(["--title", title]);
    dialog
}

/// What `kdialog` prints is one file per line, in the bytes the file system has for it.
fn chosen(dialog: &mut Command) -> Result<Vec<PathBuf>, String> {
    let answer = dialog.stdin(Stdio::null()).output().map_err(|_| NO_DIALOG)?;
    match answer.status.code() {
        Some(0) => {
            let names = answer.stdout.split(|byte| *byte == b'\n').filter(|name| !name.is_empty());
            Ok(names.map(|name| OsStr::from_bytes(name).into()).collect())
        }
        Some(1) => Ok(Vec::new()),
        _ => Err("The file dialog stopped before a file was chosen. Try again in a moment.".into()),
    }
}

/// A name without the ending gets it. The dialog has only asked about replacing the file it was given.
fn as_backup(file: PathBuf) -> Result<PathBuf, String> {
    if file.extension().is_some_and(|ending| ending.eq_ignore_ascii_case(BACKUP_EXTENSION)) {
        return Ok(file);
    }
    let mut name = file.into_os_string();
    name.push(".");
    name.push(BACKUP_EXTENSION);
    let file = PathBuf::from(name);
    if file.symlink_metadata().is_ok() {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        return Err(format!("There is already a file named {name}. Choose it to replace it, or type another name."));
    }
    Ok(file)
}
pub struct Startup;
impl Startup {
    pub fn for_this_user(_: &Path) -> Self {
        Self
    }
    pub fn is_on(&self) -> bool {
        false
    }
    pub fn set(&self, _: bool) -> bool {
        false
    }
}
pub mod bluetooth {
    #[derive(Clone, Debug)]
    pub struct Candidate(String);
    impl Candidate {
        pub fn name(&self) -> &str {
            &self.0
        }
        pub fn transport(&self) -> &'static str {
            "Bluetooth"
        }
    }
    #[cfg(test)]
    pub fn fake(name: &str) -> Candidate {
        Candidate(name.into())
    }
    pub fn scan(_: u16) -> Result<Vec<Candidate>, String> {
        Err("Use Linux Bluetooth settings to pair devices.".into())
    }
    pub fn pair(_: u16, _: Candidate) -> Result<String, String> {
        Err("Use Linux Bluetooth settings to pair devices.".into())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::tests::Folder;

    fn shell(script: &str) -> Command {
        let mut shell = Command::new("sh");
        shell.args(["-c", script]);
        shell
    }

    #[test]
    fn chosen_files_keep_every_byte_of_their_names() {
        let files = chosen(&mut shell(r"printf '/a/one two.png\n/a/ends with a space \n/a/\377.gif\n'")).expect("three files");
        let names: [&[u8]; 3] = [b"/a/one two.png", b"/a/ends with a space ", b"/a/\xff.gif"];
        assert_eq!(files, names.map(|name| PathBuf::from(OsStr::from_bytes(name))));
    }

    #[test]
    fn a_dialog_that_cannot_open_is_not_taken_for_a_changed_mind() {
        assert_eq!(chosen(&mut shell("exit 1")), Ok(Vec::new()));
        assert!(chosen(&mut shell("kill -ABRT $$")).is_err_and(|problem| problem.contains("stopped")));
        assert_eq!(chosen(&mut Command::new("/nowhere/kdialog")), Err(NO_DIALOG.into()));
    }

    #[test]
    fn a_backup_gets_its_ending_but_never_replaces_a_file_unasked() {
        let folder = Folder::new("Backups");
        let old = folder.write("old.nocue", b"somebody's backup");
        assert_eq!(as_backup(old.clone()), Ok(old.clone()), "the dialog has asked about this one");
        assert_eq!(as_backup(old.with_file_name("NEW.NoCue")), Ok(old.with_file_name("NEW.NoCue")));
        assert_eq!(as_backup(old.with_file_name("of 1.1")), Ok(old.with_file_name("of 1.1.nocue")));
        assert!(as_backup(old.with_extension("")).is_err_and(|problem| problem.contains("old.nocue")));
    }

    #[test]
    fn what_opens_a_file_says_whether_it_worked_and_leaves_no_zombie() {
        let patience = Duration::from_secs(20);
        assert!(is_opened(&mut shell("exit 0"), patience));
        assert!(!is_opened(&mut shell("exit 3"), patience), "no program for it");
        assert!(!is_opened(&mut Command::new("/nowhere/xdg-open"), patience));

        let folder = Folder::new("Opener");
        let note = folder.write("pid", b"");
        let begun = Instant::now();
        assert!(is_opened(shell("echo $$ > \"$0\"; sleep 1").arg(&note), Duration::from_millis(300)), "it is still open");
        assert!(begun.elapsed() < Duration::from_millis(900), "nobody waits for the user to close it");
        let pid = std::fs::read_to_string(&note).expect("its number");
        let process = Path::new("/proc").join(pid.trim());
        assert!(process.exists());
        while process.exists() {
            assert!(begun.elapsed() < patience, "a zombie stays");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_bug_report_names_the_kernel() {
        let system = system();
        assert!(system.strip_prefix("Linux ").is_some_and(|release| release.starts_with(|c: char| c.is_ascii_digit())), "{system}");
        assert!(!system.contains('\n'));
    }
}
