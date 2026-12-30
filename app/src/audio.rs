//! Song analysis and simple external playback.
use anyhow::{Context, Result, bail};
use std::{
    io::Read,
    path::Path,
    process::{Child, Command, Stdio},
    time::Instant,
};

pub const RATE: f32 = 30.0;
pub struct Song {
    pub bass: Vec<f32>,
    pub secs: f64,
}

/// Decode to mono and measure low-frequency energy in 1/30 second windows.
pub fn analyse(path: &Path) -> Result<Song> {
    let path = path.canonicalize().context("find song")?;
    let mut child = Command::new("ffmpeg")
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
        let child = Command::new("ffplay")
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
