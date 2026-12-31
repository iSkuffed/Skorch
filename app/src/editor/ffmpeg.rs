//! The card that installs ffmpeg when it is missing, and the installing itself. Only a click on
//! it installs anything.
use super::Editor;
use crate::{audio, style};
use eframe::egui::{self, Context, RichText};
use std::{
    fs,
    io::{Read, Seek},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread::JoinHandle,
    time::Duration,
};

pub const MISSING: &str = "ffmpeg is not installed, and songs and exports need it. The user can \
                           install it from the Skorch window";
/// The Windows build, pinned: its address, bytes and SHA-256.
const URL: &str =
    "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip";
const SIZE: u64 = 119_467_219;
const SHA256: &str = "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd";
const UNSTOPPABLE: &str =
    "The package manager can't be stopped from here, so it will finish installing";
/// Each package manager and what installs ffmpeg with it, without asking anything.
const MANAGERS: [&[&str]; 4] = [
    &["apt-get", "install", "-y", "ffmpeg"],
    &["dnf", "install", "-y", "ffmpeg"],
    &["pacman", "-S", "--noconfirm", "--needed", "ffmpeg"],
    &["zypper", "--non-interactive", "install", "ffmpeg"],
];

/// What the installing thread tells the card.
enum Told {
    /// What it is doing, and how far the download is.
    At(&'static str, Option<f32>),
    Ended(Result<(), String>),
}

struct Job {
    told: Receiver<Told>,
    cancel: Arc<AtomicBool>,
    worker: JoinHandle<()>,
    step: &'static str,
    done: Option<f32>,
}

#[derive(Default)]
enum Card {
    #[default]
    Hidden,
    Ask,
    Installing(Job),
    Failed(String),
}

#[derive(Default)]
pub(super) struct Setup {
    /// The startup check's answer on its way.
    check: Option<Receiver<bool>>,
    card: Card,
}

enum Press {
    Install,
    Cancel,
    Close,
}

impl Setup {
    /// Looks for ffmpeg and ffplay on another thread.
    pub fn start(ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(present());
            ctx.request_repaint();
        });
        Self {
            check: Some(rx),
            card: Card::Hidden,
        }
    }

    pub fn up(&self) -> bool {
        !matches!(self.card, Card::Hidden)
    }

    /// The window is closing: nothing of an install is left running or lying around.
    pub fn stop(&mut self) {
        if let Card::Installing(job) = std::mem::take(&mut self.card) {
            job.cancel.store(true, Ordering::Relaxed);
            let _ = job.worker.join();
        }
    }
}

fn starts(name: &str) -> bool {
    audio::quiet(name)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn present() -> bool {
    starts("ffmpeg") && starts("ffplay")
}

/// The package manager to use, when there is one and pkexec to run it with.
fn manager(has: impl Fn(&str) -> bool) -> Option<&'static [&'static str]> {
    MANAGERS
        .into_iter()
        .find(|m| has(m[0]))
        .filter(|_| has("pkexec"))
}

fn this_manager() -> Option<&'static [&'static str]> {
    manager(|name| audio::on_path(name).is_some())
}

/// Where Windows keeps its own tools.
pub(super) fn system32() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map_or_else(|| "C:\\Windows".into(), PathBuf::from)
        .join("System32")
}

/// Windows' curl, to save `url` as `file` in `folder`. A plain file name, from inside the folder:
/// curl can't take every user name in a path.
pub(super) fn curl(tools: &Path, folder: &Path, url: &str, file: &str) -> Command {
    let mut curl = audio::quiet(&tools.join("curl.exe").to_string_lossy());
    curl.current_dir(folder)
        .args(["-fsSL", "--connect-timeout", "30"])
        .args(["--speed-limit", "1", "--speed-time", "60"])
        .args(["-o", file, url]);
    curl
}

/// Runs a command to its end, or until Cancel. Its output if it worked, its last line if not.
pub(super) fn run(
    command: &mut Command,
    cancel: &AtomicBool,
    mut tick: impl FnMut(),
) -> Result<String, String> {
    let lost = |e: std::io::Error| format!("Could not run the installer: {e}");
    let mut log = tempfile::tempfile().map_err(lost)?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(lost)?)
        .stderr(log.try_clone().map_err(lost)?)
        .spawn()
        .map_err(lost)?;
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            // what pkexec started runs as root: it can't be killed, and is not waited for
            child.kill().map_err(|_| UNSTOPPABLE.to_owned())?;
            let _ = child.wait();
            return Err(String::new());
        }
        if let Some(status) = child.try_wait().map_err(lost)? {
            break status;
        }
        tick();
        std::thread::sleep(Duration::from_millis(100));
    };
    let mut said = Vec::new();
    log.rewind().map_err(lost)?;
    log.read_to_end(&mut said).map_err(lost)?;
    let said = String::from_utf8_lossy(&said);
    if status.success() {
        return Ok(said.into_owned());
    }
    // curl names the fault first and follows it with advice
    let mut lines = said.lines().map(str::trim).filter(|l| !l.is_empty());
    let why = lines
        .clone()
        .find(|l| l.starts_with("curl: ("))
        .or_else(|| lines.next_back());
    Err(why.map_or_else(|| status.to_string(), |l| l.chars().take(200).collect()))
}

/// Whether certutil's output names the pinned hash. Older ones put spaces between the bytes.
fn hashed(output: &str) -> bool {
    output.lines().any(|line| {
        line.split_whitespace()
            .collect::<String>()
            .eq_ignore_ascii_case(SHA256)
    })
}

/// Windows: downloads, checks and unpacks in a folder of its own inside `root`, then moves the two
/// programs into `root`/bin. `tools` is System32.
fn download(
    tools: &Path,
    root: &Path,
    cancel: &AtomicBool,
    tell: &dyn Fn(&'static str, Option<f32>),
) -> Result<(), String> {
    const ZIP: &str = "ffmpeg.zip";
    let cant = |e: std::io::Error| format!("Could not write to {}: {e}", root.display());
    fs::create_dir_all(root).map_err(cant)?;
    // gone with everything in it, however this ends
    let work = tempfile::Builder::new()
        .prefix("ffmpeg-")
        .tempdir_in(root)
        .map_err(cant)?;
    let tool = |name: &str| {
        let mut command = audio::quiet(&tools.join(name).to_string_lossy());
        command.current_dir(work.path());
        command
    };

    tell("Downloading", Some(0.0));
    run(&mut curl(tools, work.path(), URL, ZIP), cancel, || {
        let bytes = fs::metadata(work.path().join(ZIP)).map_or(0, |m| m.len());
        tell("Downloading", Some((bytes as f32 / SIZE as f32).min(1.0)));
    })
    .map_err(|e| format!("The download failed. {e}"))?;

    tell("Checking the download", None);
    let mut certutil = tool("certutil.exe");
    certutil.args(["-hashfile", ZIP, "SHA256"]);
    let said = run(&mut certutil, cancel, || {})
        .map_err(|e| format!("The download could not be checked. {e}"))?;
    if !hashed(&said) {
        return Err("The download is not the file Skorch expects, so it was not installed.".into());
    }

    tell("Unpacking", None);
    let mut tar = tool("tar.exe");
    tar.args(["-xf", ZIP, "--strip-components=2"]).args([
        "ffmpeg-9.1-essentials_build/bin/ffmpeg.exe",
        "ffmpeg-9.1-essentials_build/bin/ffplay.exe",
    ]);
    run(&mut tar, cancel, || {}).map_err(|e| format!("Could not unpack the download. {e}"))?;

    let names = ["ffmpeg.exe", "ffplay.exe"];
    if names.iter().any(|n| !work.path().join(n).is_file()) {
        return Err("The download did not have ffmpeg in it.".into());
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(String::new());
    }
    // whole files or none: a rename on the same drive
    let bin = root.join("bin");
    fs::create_dir_all(&bin).map_err(cant)?;
    for name in names {
        fs::rename(work.path().join(name), bin.join(name)).map_err(cant)?;
    }
    Ok(())
}

fn install(cancel: &AtomicBool, tell: &dyn Fn(&'static str, Option<f32>)) -> Result<(), String> {
    if cfg!(windows) {
        let root =
            audio::own_folder().ok_or("There is no %LOCALAPPDATA% folder to install into.")?;
        download(&system32(), &root, cancel, tell)?;
    } else {
        let manager = this_manager().ok_or("Install ffmpeg with your package manager.")?;
        let program = audio::on_path(manager[0]).ok_or("The package manager is gone.")?;
        let mut command = audio::quiet("pkexec");
        command.arg(program).args(&manager[1..]);
        tell("Installing. Enter your password if asked", None);
        run(&mut command, cancel, || {})?;
    }
    if present() {
        Ok(())
    } else {
        Err("It was installed, but ffmpeg and ffplay still don't start.".into())
    }
}

fn begin(ctx: &Context) -> Card {
    let (tx, told) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let (ctx, stop) = (ctx.clone(), cancel.clone());
    let worker = std::thread::spawn(move || {
        let send = |what| {
            let _ = tx.send(what);
            ctx.request_repaint();
        };
        let ended = install(&stop, &|step, done| send(Told::At(step, done)));
        send(Told::Ended(ended));
    });
    Card::Installing(Job {
        told,
        cancel,
        worker,
        step: "Starting",
        done: None,
    })
}

/// What pressing Install does here, or why there is no Install.
fn offer() -> (String, bool) {
    if cfg!(windows) {
        let line = "Install downloads it from github.com/GyanD, about 120 MB, for Skorch alone.";
        return (line.into(), true);
    }
    match this_manager() {
        Some(manager) => (
            format!(
                "Install adds the ffmpeg package with {}. You will be asked for your password.",
                manager[0]
            ),
            true,
        ),
        None => ("Install ffmpeg with your package manager.".into(), false),
    }
}

/// The two buttons at the foot of the card: a quiet one, and the one in the accent colour.
pub(super) fn buttons<P>(
    ui: &mut egui::Ui,
    left: (&str, P),
    right: Option<(&str, P)>,
) -> Option<P> {
    let mut press = None;
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        if ui
            .add_sized([110.0, 34.0], egui::Button::new(left.0))
            .clicked()
        {
            press = Some(left.1);
        }
        if let Some((text, what)) = right {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let fill = style::accent(ui).gamma_multiply(0.8);
                let button = egui::Button::new(text).fill(fill);
                if ui.add_sized([110.0, 34.0], button).clicked() {
                    press = Some(what);
                }
            });
        }
    });
    press
}

pub(super) fn wrapped(ui: &mut egui::Ui, text: RichText) {
    ui.add(egui::Label::new(text).wrap());
}

impl Editor {
    /// True when what an action needs is missing: the card comes up in its place.
    pub(super) fn lacks(&mut self, programs: &[&str]) -> bool {
        let lacking = programs.iter().any(|p| audio::find(p).is_none());
        if lacking && !self.setup.up() {
            self.setup.card = Card::Ask;
        }
        lacking
    }

    /// Once a frame: the startup check, the install under way and the card.
    pub(super) fn setup_card(&mut self, ctx: &Context) {
        if let Some(found) = self.setup.check.as_ref().map(Receiver::try_recv)
            && !matches!(found, Err(TryRecvError::Empty))
        {
            self.setup.check = None;
            if found == Ok(false) && !self.setup.up() {
                self.setup.card = Card::Ask;
            }
        }
        self.hear(ctx);
        if !self.setup.up() {
            return;
        }
        let card = &self.setup.card;
        let modal = egui::Modal::new(egui::Id::new("ffmpeg"))
            .frame(egui::Frame::popup(&ctx.style()).inner_margin(22.0))
            .show(ctx, |ui| {
                ui.set_width(360.0);
                match card {
                    Card::Hidden => None,
                    Card::Ask => {
                        let title = "Skorch needs ffmpeg for songs and exports";
                        wrapped(ui, style::title(title, 17.0));
                        let (line, can) = offer();
                        wrapped(ui, style::dim(line));
                        let install = can.then_some(("Install", Press::Install));
                        buttons(ui, ("Not now", Press::Close), install)
                    }
                    Card::Installing(job) => {
                        ui.label(style::title("Installing ffmpeg", 17.0));
                        ui.add_space(8.0);
                        if let Some(done) = job.done {
                            ui.add(egui::ProgressBar::new(done).show_percentage());
                            ui.label(style::dim(format!("{}, about 120 MB", job.step)));
                        } else {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(style::dim(job.step));
                            });
                        }
                        buttons(ui, ("Cancel", Press::Cancel), None)
                    }
                    Card::Failed(reason) => {
                        ui.label(style::title("ffmpeg was not installed", 17.0));
                        wrapped(ui, RichText::new(reason).size(13.0));
                        ui.hyperlink_to("Get it from ffmpeg.org", "https://ffmpeg.org");
                        let again = offer().1.then_some(("Try again", Press::Install));
                        buttons(ui, ("Not now", Press::Close), again)
                    }
                }
            });
        let close = modal.should_close();
        let mut press = modal.inner;
        // Escape and a click outside put the question off, but don't stop an install
        if close && !matches!(self.setup.card, Card::Installing(_)) {
            press = Some(Press::Close);
        }
        match press {
            Some(Press::Install) => self.setup.card = begin(ctx),
            Some(Press::Close) => self.setup.card = Card::Hidden,
            Some(Press::Cancel) => {
                if let Card::Installing(job) = &mut self.setup.card {
                    job.cancel.store(true, Ordering::Relaxed);
                    (job.step, job.done) = ("Stopping", None);
                }
            }
            None => {}
        }
    }

    fn hear(&mut self, ctx: &Context) {
        let Card::Installing(job) = &mut self.setup.card else {
            return;
        };
        let cancelled = job.cancel.load(Ordering::Relaxed);
        let ended = loop {
            match job.told.try_recv() {
                Ok(Told::At(step, done)) if !cancelled => (job.step, job.done) = (step, done),
                Ok(Told::At(..)) => {}
                Ok(Told::Ended(ended)) => break ended,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => break Err("The installer stopped.".into()),
            }
        };
        match ended {
            Ok(()) => {
                self.setup.card = Card::Hidden;
                // a song that could not be read is read now
                self.player.forget();
                self.say(ctx, "ffmpeg is installed".into(), false);
            }
            Err(left) if cancelled => {
                self.setup.card = Card::Hidden;
                if !left.is_empty() {
                    self.say(ctx, left, true);
                }
            }
            Err(reason) => self.setup.card = Card::Failed(reason),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A script in `folder` to stand in for a Windows tool. Written by a shell, so no test thread
    /// holds the file open when it is run.
    #[cfg(unix)]
    pub fn tool(folder: &Path, name: &str, script: &str) {
        let done = Command::new("/bin/sh")
            .args([
                "-c",
                "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$0\" && chmod +x \"$0\"",
            ])
            .arg(folder.join(name))
            .arg(script)
            .status()
            .unwrap();
        assert!(done.success());
    }

    #[test]
    fn the_first_known_package_manager_is_used_and_only_with_pkexec() {
        let with = |have: &[&str]| manager(|n| have.contains(&n)).map(|m| m[0]);
        assert_eq!(with(&["pkexec", "zypper", "dnf"]), Some("dnf"));
        assert_eq!(with(&["pkexec", "apt-get", "dnf"]), Some("apt-get"));
        assert_eq!(with(&["pkexec", "pacman"]), Some("pacman"));
        assert_eq!(with(&["dnf"]), None);
        assert_eq!(with(&["pkexec"]), None);
    }

    #[test]
    fn only_the_pinned_hash_passes() {
        let spaced: Vec<&str> = (0..32).map(|i| &SHA256[2 * i..2 * i + 2]).collect();
        for good in [SHA256.to_owned(), SHA256.to_uppercase(), spaced.join(" ")] {
            assert!(hashed(&format!(
                "SHA256 hash of ffmpeg.zip:\r\n{good}\r\nCertUtil: done.\r\n"
            )));
        }
        assert!(!hashed(&SHA256.replace('b', "c")));
        assert!(!hashed(""));
    }

    /// Stand-ins for curl, certutil and tar: the steps, their order and what is left behind.
    #[cfg(unix)]
    #[test]
    fn a_wrong_hash_is_refused_before_unpacking() {
        let dir = tempfile::tempdir().unwrap();
        let (tools, root) = (dir.path().join("tools"), dir.path().join("skorch"));
        fs::create_dir(&tools).unwrap();
        let tool = |name: &str, script: &str| tool(&tools, name, script);
        let unpacked = dir.path().join("unpacked");
        tool("curl.exe", "echo zip > ffmpeg.zip");
        tool("certutil.exe", "echo 0000");
        tool(
            "tar.exe",
            &format!("touch '{}' ffmpeg.exe ffplay.exe", unpacked.display()),
        );
        let cancel = AtomicBool::new(false);
        let install = || download(&tools, &root, &cancel, &|_, _| {});
        assert!(install().unwrap_err().contains("not the file"));
        assert!(!unpacked.exists() && !root.join("bin").exists());
        assert_eq!(
            fs::read_dir(&root).unwrap().count(),
            0,
            "download left behind"
        );

        tool("certutil.exe", &format!("echo {SHA256}"));
        install().unwrap();
        assert!(root.join("bin/ffmpeg.exe").is_file() && root.join("bin/ffplay.exe").is_file());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1, "only bin stays");

        tool(
            "curl.exe",
            "printf 'curl: (6) no such host\\nMore details here\\n' >&2; exit 6",
        );
        assert!(install().unwrap_err().ends_with("curl: (6) no such host"));
    }
}
