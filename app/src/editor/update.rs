//! Skorch updating itself from its GitHub releases, on Windows, where it is one downloaded file.
//! A release holds skorch.exe and skorch.exe.minisig. The signature covers the file and a comment
//! naming its version ("skorch 0.2.0"), and nothing is put in place unless it matches. Only a
//! click installs anything. `release.sh` makes the releases.
use super::{BOTTOM_BAR, Editor, Next, ffmpeg};
use crate::style;
use eframe::egui::{self, Context, RichText};
use minisign_verify::{PublicKey, Signature};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread::JoinHandle,
};

const RELEASES: &str = "https://github.com/iSkuffed/Skorch/releases";
/// The public half of the key `release.sh` signs with.
const PUBLIC_KEY: &str = "RWQnDMOOITqJXuhVt9KWMeHQBucaXqyazlfwrBZbajhAF+y9cph4DH8u";
const FILE: &str = "skorch.exe";
const SIGNATURE: &str = "skorch.exe.minisig";

/// The program to start once this one has closed.
static RELAUNCH: Mutex<Option<PathBuf>> = Mutex::new(None);

#[derive(Clone)]
struct Release {
    version: String,
    signature: String,
}

enum Told {
    Found(Release),
    Ended(Result<(), String>),
}

#[derive(Default)]
enum State {
    #[default]
    Offered,
    Installing,
    Ready,
    Failed(String),
}

#[derive(Default)]
pub(super) struct Update {
    /// The newer version the notice is about. Without one there is no notice.
    release: Option<Release>,
    state: State,
    told: Option<Receiver<Told>>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

enum Press {
    Install,
    Later,
    Restart,
}

impl Update {
    /// Looks for a newer version on another thread. Without internet nothing is said.
    pub fn start(ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            if let Some(release) = latest(&ffmpeg::system32()) {
                let _ = tx.send(Told::Found(release));
                ctx.request_repaint();
            }
            // last, when the old copy that started this one has surely closed
            if let Ok(exe) = std::env::current_exe() {
                let _ = fs::remove_file(old_copy(&exe));
            }
        });
        Self {
            told: Some(rx),
            ..Self::default()
        }
    }

    /// The window is closing: a download is stopped and leaves nothing behind.
    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }

    fn install(&mut self, ctx: &Context, release: Release) {
        let (tx, rx) = mpsc::channel();
        let (ctx, cancel) = (ctx.clone(), self.cancel.clone());
        self.worker = Some(std::thread::spawn(move || {
            let ended = std::env::current_exe()
                .map_err(|e| e.to_string())
                .and_then(|exe| install(&ffmpeg::system32(), &exe, &release, &cancel));
            let _ = tx.send(Told::Ended(ended));
            ctx.request_repaint();
        }));
        self.told = Some(rx);
        self.state = State::Installing;
    }

    fn hear(&mut self) {
        match self.told.as_ref().map(Receiver::try_recv) {
            Some(Ok(Told::Found(release))) => self.release = Some(release),
            Some(Ok(Told::Ended(Ok(())))) => self.state = State::Ready,
            Some(Ok(Told::Ended(Err(why)))) => self.state = State::Failed(why),
            Some(Err(TryRecvError::Disconnected)) => {}
            Some(Err(TryRecvError::Empty)) | None => return,
        }
        self.told = None;
    }
}

/// Has `main` start the program again, from the file this one was started from.
pub(super) fn relaunch_after_close() {
    if let (Ok(mut slot), Ok(exe)) = (RELAUNCH.lock(), std::env::current_exe()) {
        *slot = Some(exe);
    }
}

/// Last thing in `main`, once the window has closed.
pub fn relaunch() {
    if let Some(exe) = RELAUNCH.lock().ok().and_then(|mut slot| slot.take()) {
        let _ = Command::new(exe).spawn();
    }
}

/// Whether `a` is a higher dotted version than `b`. Anything but plain numbers never is.
fn newer(a: &str, b: &str) -> bool {
    let parts = |version: &str| {
        version
            .split('.')
            .map(|part| part.parse::<u64>().ok())
            .collect::<Option<Vec<_>>>()
    };
    matches!((parts(a), parts(b)), (Some(a), Some(b)) if a > b)
}

/// The version a signature says it is for. Not proven until the file is checked against it.
fn version(signature: &str) -> Option<String> {
    let signature = Signature::decode(signature).ok()?;
    let version = signature.trusted_comment().strip_prefix("skorch ")?;
    Some(version.to_owned())
}

fn latest(tools: &Path) -> Option<Release> {
    let dir = tempfile::tempdir().ok()?;
    let url = format!("{RELEASES}/latest/download/{SIGNATURE}");
    let mut curl = ffmpeg::curl(tools, dir.path(), &url, SIGNATURE);
    ffmpeg::run(&mut curl, &AtomicBool::new(false), || {}).ok()?;
    let signature = fs::read_to_string(dir.path().join(SIGNATURE)).ok()?;
    let version = version(&signature)?;
    newer(&version, env!("CARGO_PKG_VERSION")).then_some(Release { version, signature })
}

fn verify(bytes: &[u8], signature: &str) -> Result<(), String> {
    PublicKey::from_base64(PUBLIC_KEY)
        .and_then(|key| key.verify(bytes, &Signature::decode(signature)?, false))
        .map_err(|_| "The download has the wrong signature, so it was not installed.".into())
}

/// Downloads the release beside `exe`, checks it and puts it in place of `exe`.
fn install(tools: &Path, exe: &Path, release: &Release, cancel: &AtomicBool) -> Result<(), String> {
    let folder = exe.parent().ok_or("Skorch has no folder.")?;
    let cant = |e: std::io::Error| format!("Could not write to {}: {e}", folder.display());
    // on the same drive, so that the swap is only renames; gone however this ends
    let work = tempfile::Builder::new()
        .prefix(".skorch-update-")
        .tempdir_in(folder)
        .map_err(cant)?;
    let url = format!("{RELEASES}/download/v{}/{FILE}", release.version);
    let mut curl = ffmpeg::curl(tools, work.path(), &url, FILE);
    ffmpeg::run(&mut curl, cancel, || {}).map_err(|e| format!("The download failed. {e}"))?;
    let fresh = work.path().join(FILE);
    verify(&fs::read(&fresh).map_err(cant)?, &release.signature)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(String::new());
    }
    swap(&fresh, exe)
}

fn old_copy(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

/// Windows won't overwrite a running program but will rename it, so the old one moves aside.
fn swap(fresh: &Path, exe: &Path) -> Result<(), String> {
    let old = old_copy(exe);
    // shortcut: an AI's `skorch mcp` from before the last update still holds the old copy, and
    // then this one fails; number the old copies if that turns out to happen
    fs::rename(exe, &old).map_err(|e| {
        format!("Could not move the old version aside. Close any AI still using Skorch. {e}")
    })?;
    fs::rename(fresh, exe).map_err(|e| {
        let left = match fs::rename(&old, exe) {
            Ok(()) => String::new(),
            Err(_) => format!(" Skorch is now {}.", old.display()),
        };
        format!("Could not put the new version in place: {e}.{left}")
    })
}

impl Editor {
    /// Once a frame: the notice about a newer version, in the corner above the bottom bar.
    pub(super) fn update_notice(&mut self, ctx: &Context) {
        self.update.hear();
        let Some(release) = self.update.release.clone() else {
            return;
        };
        // one question at a time
        let asking = self.confirm.is_some() || self.export.close_asked || self.setup.up();
        if asking || self.export.open {
            return;
        }
        let (state, exporting) = (&self.update.state, self.exporting());
        let version = &release.version;
        let card = |ui: &mut egui::Ui| {
            ui.set_width(250.0);
            let title = |ui: &mut egui::Ui, text: &str| ui.label(style::title(text, 15.0));
            let later = ("Later", Press::Later);
            match state {
                State::Offered => {
                    title(ui, &format!("Skorch {version} is out"));
                    ui.hyperlink_to("What's new", format!("{RELEASES}/tag/v{version}"));
                    ffmpeg::buttons(ui, later, Some(("Install", Press::Install)))
                }
                State::Installing => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!("Downloading Skorch {version}"));
                    });
                    None
                }
                State::Ready => {
                    title(ui, &format!("Skorch {version} is ready"));
                    let line = if exporting {
                        "Restart when the export is done to use it."
                    } else {
                        "Restart to use it."
                    };
                    ffmpeg::wrapped(ui, style::dim(line));
                    let restart = (!exporting).then_some(("Restart", Press::Restart));
                    ffmpeg::buttons(ui, later, restart)
                }
                State::Failed(why) => {
                    title(ui, "The update failed");
                    ffmpeg::wrapped(ui, RichText::new(why).size(13.0));
                    ui.hyperlink_to("Download it yourself", format!("{RELEASES}/latest"));
                    ffmpeg::buttons(ui, later, Some(("Try again", Press::Install)))
                }
            }
        };
        let press = egui::Area::new(egui::Id::new("update"))
            .order(egui::Order::Foreground)
            .anchor(
                egui::Align2::RIGHT_BOTTOM,
                egui::vec2(-24.0, -BOTTOM_BAR - 36.0),
            )
            .show(ctx, |ui| {
                let frame = egui::Frame::popup(ui.style()).inner_margin(18.0);
                frame.show(ui, card).inner
            })
            .inner;
        match press {
            Some(Press::Install) => self.update.install(ctx, release),
            Some(Press::Later) => self.update.release = None,
            // unsaved changes are asked about first
            Some(Press::Restart) => self.request(ctx, Next::Restart),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "the new program" signed with the release key, as a version nobody can be offered.
    const SIGNED: &str = "untrusted comment: signature from minisign secret key
RUQnDMOOITqJXtGTVElcFfrcy4fDegZZdqdNa1dj5RMMmyUuRlypfFZTYCnZgy0P5G6AXVntCBlpRGWoLJLHGiYUyv5Pg4Fw5Ak=
trusted comment: skorch 0.0.1
znWzQiQogpTLB5inLLvyW/xF2eAKRK5VDYyyzSIIjolWuCj9CTBzvlUCltBHf9Ysxq+yVdXFnN/1B9+UTblMCQ==
";

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("0.10.0", "0.9.3") && newer("1.0.0", "0.99.99"));
        assert!(!newer("0.1.0", "0.1.0") && !newer("0.1.0", "0.2.0"));
        assert!(!newer("0.2.0-beta", "0.1.0") && !newer("../9", "0.1.0"));
    }

    #[test]
    fn the_signature_covers_the_file_and_its_version() {
        assert_eq!(version(SIGNED).as_deref(), Some("0.0.1"));
        verify(b"the new program", SIGNED).unwrap();
        assert!(verify(b"another program", SIGNED).is_err());
        let lying = SIGNED.replace("skorch 0.0.1", "skorch 9.0.0");
        assert_eq!(version(&lying).as_deref(), Some("9.0.0"));
        assert!(verify(b"the new program", &lying).is_err());
        assert_eq!(version("not a signature"), None);
    }

    /// With a stand-in for curl: what is in place, and what is left behind, after each ending.
    #[cfg(unix)]
    #[test]
    fn only_a_signed_download_replaces_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let (tools, app) = (dir.path().join("tools"), dir.path().join("app"));
        fs::create_dir(&tools).unwrap();
        fs::create_dir(&app).unwrap();
        let exe = app.join("my skorch.exe");
        fs::write(&exe, "the old program").unwrap();
        let release = Release {
            version: "0.0.1".into(),
            signature: SIGNED.into(),
        };
        let update = |script: &str| {
            ffmpeg::tests::tool(&tools, "curl.exe", script);
            install(&tools, &exe, &release, &AtomicBool::new(false))
        };
        let files = || fs::read_dir(&app).unwrap().count();

        assert!(update("exit 22").unwrap_err().contains("download failed"));
        let malware = update("printf malware > skorch.exe");
        assert!(malware.unwrap_err().contains("wrong signature"));
        assert_eq!(fs::read_to_string(&exe).unwrap(), "the old program");
        assert_eq!(files(), 1, "download left behind");

        update("printf 'the new program' > skorch.exe").unwrap();
        assert_eq!(fs::read_to_string(&exe).unwrap(), "the new program");
        let old = fs::read_to_string(old_copy(&exe)).unwrap();
        assert_eq!(old, "the old program");
        assert_eq!(files(), 2);
    }
}
