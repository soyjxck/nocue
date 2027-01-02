// SPDX-License-Identifier: GPL-3.0-or-later
use crate::logic::units::Separators;
use nocue_core::color::Rgb;
use nocue_user::BACKUP_EXTENSION;
pub use nocue_user::clock as local_time;
use std::{
    ffi::OsStr,
    os::{
        linux::net::SocketAddrExt,
        unix::{
            ffi::OsStrExt,
            net::{SocketAddr, UnixDatagram},
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const NO_DIALOG: &str = "Choosing a file needs kdialog or Zenity. Install one and try again.";

pub fn check_display(wayland: Option<&OsStr>, x11: Option<&OsStr>) -> Result<(), String> {
    if [wayland, x11].into_iter().flatten().any(|name| !name.is_empty()) {
        Ok(())
    } else {
        Err("Open noCUE from a Wayland or X11 desktop. For a terminal, use nocuectl.".into())
    }
}

/// The kernel releases the name on exit, including after a crash. Separate the demo from the live window.
pub fn claim(name: &str) -> Result<UnixDatagram, String> {
    let uid = rustix::process::geteuid().as_raw();
    SocketAddr::from_abstract_name(format!("nocue.{uid}.{name}")).and_then(|address| UnixDatagram::bind_addr(&address)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AddrInUse {
            "noCUE is already open. Switch to its window on your desktop.".into()
        } else {
            format!("Couldn't check for another noCUE window. {error}")
        }
    })
}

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
pub fn look_override() -> Option<bool> {
    match std::env::var("NOCUE_LOOK").as_deref() {
        Ok("light") => Some(false),
        Ok("dark") => Some(true),
        _ => None,
    }
}

pub fn looks() -> Looks {
    let dark = look_override().or_else(desktop_dark).unwrap_or(true);
    Looks { dark, dark_taskbar: dark, contrast: None }
}

/// Read the desktop portal once at launch. A missing portal or helper leaves the usual dark theme in place.
fn desktop_dark() -> Option<bool> {
    std::env::var_os("DBUS_SESSION_BUS_ADDRESS")?;
    let reply = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--timeout",
            "1",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
            "--method",
            "org.freedesktop.portal.Settings.Read",
            "org.freedesktop.appearance",
            "color-scheme",
        ])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !reply.status.success() {
        return None;
    }
    portal_dark(std::str::from_utf8(&reply.stdout).ok()?)
}

fn portal_dark(reply: &str) -> Option<bool> {
    // Settings.Read wraps the numeric preference in two variants on older portals.
    match reply.trim() {
        "(<<uint32 1>>,)" | "(<uint32 1>,)" => Some(true),
        "(<<uint32 2>>,)" | "(<uint32 2>,)" => Some(false),
        _ => None,
    }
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

/// Empty when the user changed their mind. Errors are for the user.
pub fn choose_pictures(_: Option<WindowId>) -> Result<Vec<PathBuf>, String> {
    chosen(dialogs(Dialog::Pictures))
}

pub fn choose_backup(_: Option<WindowId>, save: bool) -> Result<Option<PathBuf>, String> {
    let files = chosen(dialogs(if save { Dialog::Save } else { Dialog::Review }))?;
    if files.len() > 1 {
        return Err("Choose one backup with no line breaks in its name.".into());
    }
    files.into_iter().next().map(|file| if save { as_backup(file) } else { Ok(file) }).transpose()
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}

enum Dialog {
    Pictures,
    Save,
    Review,
}

fn dialogs(kind: Dialog) -> [Command; 2] {
    let backups = format!("*.{BACKUP_EXTENSION}");
    let (title, label, filter) = match kind {
        Dialog::Pictures => ("Add pictures for the pump screen", "Pictures", "*.png *.jpg *.jpeg *.webp *.gif"),
        Dialog::Save => ("Save a noCUE backup", "noCUE backups", backups.as_str()),
        Dialog::Review => ("Review a noCUE backup", "noCUE backups", backups.as_str()),
    };
    let mut kde = Command::new("kdialog");
    let mut gtk = Command::new("zenity");
    kde.args(["--title", title]);
    gtk.args(["--file-selection", "--title", title]).arg(format!("--file-filter={label} | {filter}"));
    if matches!(kind, Dialog::Pictures) {
        kde.args(["--multiple", "--separate-output"]);
        gtk.args(["--multiple", "--separator=\n"]);
    }
    if matches!(kind, Dialog::Save) {
        let usual = home().join("noCUE backup").with_extension(BACKUP_EXTENSION);
        kde.arg("--getsavefilename").arg(&usual);
        gtk.args(["--save", "--confirm-overwrite", "--filename"]).arg(usual);
    } else {
        kde.arg("--getopenfilename").arg(home());
    }
    kde.arg(format!("{label} ({filter})"));
    [kde, gtk]
}

/// Both tools print one path per line. A cancelled dialog must never bring up a second one.
fn chosen([mut first, mut fallback]: [Command; 2]) -> Result<Vec<PathBuf>, String> {
    let run = |dialog: &mut Command| dialog.stdin(Stdio::null()).output();
    let answer = run(&mut first)
        .or_else(|error| if error.kind() == std::io::ErrorKind::NotFound { run(&mut fallback) } else { Err(error) })
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                NO_DIALOG.to_owned()
            } else {
                format!("Couldn't open the file dialog. {error}")
            }
        })?;
    match answer.status.code() {
        Some(0) => {
            let output = answer.stdout.strip_suffix(b"\n").unwrap_or(&answer.stdout);
            let files: Vec<_> = output.split(|byte| *byte == b'\n').map(|name| PathBuf::from(OsStr::from_bytes(name))).collect();
            if files.iter().all(|file| file.is_absolute()) {
                Ok(files)
            } else {
                Err("The file dialog returned an incomplete path. Choose a local file without line breaks in its name.".into())
            }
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
    fn a_desktop_must_have_a_display() {
        assert!(check_display(None, None).is_err());
        assert!(check_display(Some(OsStr::new("")), Some(OsStr::new(""))).is_err());
        assert!(check_display(Some(OsStr::new("wayland-0")), None).is_ok());
        assert!(check_display(None, Some(OsStr::new(":1"))).is_ok());
    }

    #[test]
    fn the_portal_may_prefer_light_dark_or_neither() {
        assert_eq!(portal_dark("(<<uint32 2>>,)\n"), Some(false));
        assert_eq!(portal_dark("(<uint32 1>,)"), Some(true));
        assert_eq!(portal_dark("(<<uint32 0>>,)"), None);
        assert_eq!(portal_dark("no reply"), None);
    }

    #[test]
    fn a_second_launch_cannot_open_the_same_window() {
        let name = format!("test.{}", std::process::id());
        let window = claim(&name).unwrap();
        let _demo = claim(&format!("{name}.Demo")).unwrap();
        assert!(claim(&name).unwrap_err().contains("already open"));
        drop(window);
        // Concurrent tests may briefly inherit the descriptor between fork and exec.
        let start = Instant::now();
        while claim(&name).is_err() {
            assert!(start.elapsed() < Duration::from_secs(2));
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn chosen_files_keep_every_byte_of_their_names() {
        let files =
            chosen([shell(r"printf '/a/one two.png\n/a/ends with a space \n/a/\377.gif\n'"), shell("exit 2")]).expect("three files");
        let names: [&[u8]; 3] = [b"/a/one two.png", b"/a/ends with a space ", b"/a/\xff.gif"];
        assert_eq!(files, names.map(|name| PathBuf::from(OsStr::from_bytes(name))));
    }

    #[test]
    fn a_dialog_that_cannot_open_is_not_taken_for_a_changed_mind() {
        let fallback = || shell("echo /home/me/file.nocue");
        let missing = || Command::new("/nowhere/kdialog");
        assert_eq!(chosen([shell("exit 1"), fallback()]), Ok(Vec::new()));
        assert!(chosen([shell("exit 2"), fallback()]).is_err_and(|problem| problem.contains("stopped")));
        assert_eq!(chosen([missing(), missing()]), Err(NO_DIALOG.into()));
        assert_eq!(chosen([missing(), fallback()]), Ok(vec![PathBuf::from("/home/me/file.nocue")]));
        assert!(chosen([shell("echo relative.nocue"), fallback()]).is_err());
    }

    #[test]
    fn both_pickers_distinguish_pictures_from_backups() {
        let has = |command: &Command, flag: &str| command.get_args().any(|arg| arg == flag);
        let [kde, gtk] = dialogs(Dialog::Pictures);
        assert!(has(&kde, "--multiple") && has(&kde, "--separate-output"));
        assert!(has(&gtk, "--multiple") && has(&gtk, "--separator=\n"));
        let [kde, gtk] = dialogs(Dialog::Save);
        assert!(has(&kde, "--getsavefilename") && has(&gtk, "--save") && has(&gtk, "--confirm-overwrite"));
        let [kde, gtk] = dialogs(Dialog::Review);
        assert!(has(&kde, "--getopenfilename") && !has(&gtk, "--save") && !has(&gtk, "--multiple"));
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
