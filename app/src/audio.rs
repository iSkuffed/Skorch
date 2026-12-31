//! Song analysis and simple external playback.
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsStr,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Instant,
};

/// Skorch's folder on Windows, where it installs ffmpeg. On Linux the package manager does that.
pub fn own_folder() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    (cfg!(windows) && local.is_absolute()).then(|| local.join("skorch"))
}

fn runs(file: &Path) -> bool {
    let Ok(about) = file.metadata() else {
        return false;
    };
    #[cfg(unix)]
    let allowed = std::os::unix::fs::PermissionsExt::mode(&about.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let allowed = true;
    about.is_file() && allowed
}

/// The first of `beside`, the folders of `path` and `own` that has the program.
fn find_in(
    name: &str,
    beside: Option<PathBuf>,
    path: &OsStr,
    own: Option<PathBuf>,
) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    beside
        .into_iter()
        .chain(std::env::split_paths(path))
        .chain(own)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(&file))
        .find(|file| runs(file))
}

pub fn on_path(name: &str) -> Option<PathBuf> {
    find_in(
        name,
        None,
        &std::env::var_os("PATH").unwrap_or_default(),
        None,
    )
}

/// Where ffmpeg or ffplay is: beside the app or on PATH, else in the folder Skorch installed to.
pub fn find(name: &str) -> Option<PathBuf> {
    let app = std::env::current_exe().ok();
    let beside = app.as_deref().and_then(Path::parent).map(Path::to_owned);
    let own = own_folder().map(|folder| folder.join("bin"));
    let path = std::env::var_os("PATH").unwrap_or_default();
    find_in(name, beside, &path, own)
}

/// ffmpeg, ffplay or a system tool, without a console window flashing up on Windows.
pub fn quiet(program: &str) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(find(program).unwrap_or_else(|| program.into()));
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    command
}

pub const RATE: f32 = 30.0;
pub struct Song {
    pub bass: Vec<f32>,
    pub secs: f64,
}

/// Decode to mono and measure low-frequency energy in 1/30 second windows.
pub fn analyse(path: &Path) -> Result<Song> {
    let path = path.canonicalize().context("find song")?;
    let mut child = quiet("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-vn", "-ac", "1", "-ar", "44100", "-f", "f32le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("start ffmpeg")?;
    let mut data = Vec::new();
    let read = child.stdout.take().unwrap().read_to_end(&mut data);
    if read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read.context("read decoded song")?;
    if !status.success() || data.is_empty() || data.len() % 4 != 0 {
        bail!("could not decode song");
    }
    let samples = data.len() / 4;
    let alpha = 1.0 - (-std::f32::consts::TAU * 150.0 / 44100.0).exp();
    let (mut low, mut sum) = (0.0, 0.0);
    let mut bass = Vec::new();
    let mut count = 0;
    for bytes in data.chunks_exact(4) {
        let s = f32::from_le_bytes(bytes.try_into().unwrap());
        low += alpha * (s - low);
        sum += low * low;
        count += 1;
        if count == 1470 {
            bass.push((sum / count as f32).sqrt());
            sum = 0.0;
            count = 0;
        }
    }
    if count > 0 {
        bass.push((sum / count as f32).sqrt());
    }
    let mut sorted = bass.clone();
    sorted.sort_by(f32::total_cmp);
    let top = sorted[sorted.len() * 95 / 100].max(1e-4);
    for level in &mut bass {
        *level = (*level / top).min(1.0).powi(2);
    }
    Ok(Song {
        bass,
        secs: samples as f64 / 44100.0,
    })
}

pub fn follow(pulse: f32, target: f32, dt: f32) -> f32 {
    let rate = if target > pulse { 40.0 } else { 5.0 };
    pulse + (target - pulse) * (1.0 - (-rate * dt.max(0.0)).exp())
}

pub fn beats(bass: &[f32], start: f64, fps: u32, count: u32) -> Vec<f32> {
    if fps == 0 {
        return vec![0.0; count as usize];
    }
    let start = if start.is_finite() {
        start.max(0.0)
    } else {
        0.0
    };
    let before = (start.min(1.0) * fps as f64) as u32;
    let mut pulse = 0.0;
    (0..before.saturating_add(count))
        .filter_map(|i| {
            let at = start + (i as f64 - before as f64) / fps as f64;
            let target = bass
                .get((at.max(0.0) * RATE as f64) as usize)
                .copied()
                .unwrap_or(0.0);
            pulse = follow(pulse, target, 1.0 / fps as f32);
            (i >= before).then_some(pulse)
        })
        .collect()
}

#[derive(Default)]
pub struct Playback {
    child: Option<Child>,
    anchor: Option<(f64, Instant)>,
}
impl Playback {
    pub fn play(&mut self, path: &Path, start: f64) -> Result<()> {
        self.stop();
        if !start.is_finite() || start < 0.0 {
            bail!("invalid playback position");
        }
        let path = path.canonicalize().context("find song")?;
        let child = quiet("ffplay")
            .args(["-v", "error", "-nodisp", "-autoexit", "-ss"])
            .arg(start.to_string())
            .arg("-i")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("start ffplay")?;
        self.child = Some(child);
        self.anchor = Some((start, Instant::now()));
        Ok(())
    }
    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.anchor = None;
    }
    pub fn position(&mut self) -> Option<f64> {
        if self.child.as_mut()?.try_wait().ok()?.is_some() {
            self.child = None;
            self.anchor = None;
            return None;
        }
        self.anchor
            .map(|(start, at)| start + at.elapsed().as_secs_f64())
    }
}
impl Drop for Playback {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn looks_beside_the_app_then_on_path_then_in_its_own_folder() {
        let dir = tempfile::tempdir().unwrap();
        let [beside, path, own] = ["beside", "path", "own"].map(|n| dir.path().join(n));
        let file = format!("tool{}", std::env::consts::EXE_SUFFIX);
        for folder in [&beside, &path, &own] {
            std::fs::create_dir(folder).unwrap();
            // a copy of this test program: something that may be run
            std::fs::copy(std::env::current_exe().unwrap(), folder.join(&file)).unwrap();
        }
        let joined = std::env::join_paths([dir.path(), &path]).unwrap();
        let found = || find_in("tool", Some(beside.clone()), &joined, Some(own.clone()));
        assert_eq!(found(), Some(beside.join(&file)));
        std::fs::remove_file(beside.join(&file)).unwrap();
        assert_eq!(found(), Some(path.join(&file)));
        std::fs::remove_file(path.join(&file)).unwrap();
        assert_eq!(found(), Some(own.join(&file)));
        std::fs::remove_file(own.join(&file)).unwrap();
        assert_eq!(found(), None);
    }

    #[test]
    fn analyses_a_tone_and_follows_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("-tone.wav");
        assert!(
            Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=60:duration=1"
                ])
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        let song = analyse(&path).unwrap();
        assert!((song.secs - 1.0).abs() < 0.01);
        assert_eq!(song.bass.len(), 30);
        assert!(song.bass.iter().any(|v| *v > 0.9));
        assert_eq!(beats(&song.bass, 0.2, 10, 7).len(), 7);
        assert!(analyse(&dir.path().join("missing")).is_err());
    }
}
