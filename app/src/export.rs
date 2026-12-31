//! Encode RGBA frames on a worker thread; only completed exports replace the destination.
use crate::audio::quiet;
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::{
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    thread,
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Mp4,
    WebM,
    Gif,
}
pub struct Job {
    pub format: Format,
    pub size: [u32; 2],
    pub fps: u32,
    pub frames: u32,
    pub song: Option<(PathBuf, f64)>,
    pub out: PathBuf,
}
/// Round up so no picture content is lost; render frames at this returned size.
pub fn legal_size(format: Format, size: [u32; 2]) -> [u32; 2] {
    if format == Format::Gif {
        size
    } else {
        size.map(|n| n.saturating_add(n % 2).max(2))
    }
}
struct State {
    cancelled: bool,
    child: Option<Child>,
}
pub struct Writer {
    frames: Option<SyncSender<Vec<u8>>>,
    empty: Receiver<Vec<u8>>,
    result: Receiver<Result<()>>,
    state: Arc<Mutex<State>>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Writer {
    pub fn start(job: Job, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (frames, incoming) = mpsc::sync_channel(4);
        let (back, empty) = mpsc::channel();
        for _ in 0..4 {
            let _ = back.send(Vec::new());
        }
        let (tx, result) = mpsc::channel();
        let state = Arc::new(Mutex::new(State {
            cancelled: false,
            child: None,
        }));
        let shared = state.clone();
        let worker = thread::spawn(move || {
            let r = write(job, incoming, back, &shared);
            let _ = tx.send(r);
            wake();
        });
        Self {
            frames: Some(frames),
            empty,
            result,
            state,
            worker: Some(worker),
        }
    }
    pub fn buffer(&self) -> Option<Vec<u8>> {
        self.empty.try_recv().ok()
    }
    pub fn push(&self, frame: Vec<u8>) {
        if let Some(tx) = &self.frames {
            let _ = tx.try_send(frame);
        }
    }
    pub fn end(&mut self) {
        self.frames = None;
    }
    pub fn done(&self) -> Option<Result<()>> {
        match self.result.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(anyhow!("export stopped"))),
        }
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        self.frames.take();
        {
            let mut state = self.state.lock().unwrap();
            state.cancelled = true;
            if let Some(child) = &mut state.child {
                let _ = child.kill();
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn encoder(candidates: &[&'static str], audio: bool) -> Result<&'static str> {
    for &name in candidates {
        let mut cmd = quiet("ffmpeg");
        cmd.args(["-v", "quiet", "-nostdin", "-f", "lavfi", "-i"])
            .arg(if audio {
                "anullsrc=r=48000:cl=stereo"
            } else {
                "color=s=16x16:r=1"
            })
            .args([
                "-frames",
                "1",
                if audio { "-c:a" } else { "-c:v" },
                name,
                "-f",
                "null",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if cmd.status().context("start ffmpeg")?.success() {
            return Ok(name);
        }
    }
    bail!(
        "no working {} encoder",
        if audio { "audio" } else { "video" }
    )
}
/// Settings that keep these pictures clean. Dark fog bands at ffmpeg's defaults, and a coarse last
/// frame beside a sharp first one shows where the loop joins.
fn quality(video: &str, size: [u32; 2], fps: u32, loops: bool) -> Vec<String> {
    // for the encoders that are steered by a bit rate: 0.3 bits a pixel, 2 to 80 Mbit/s
    let rate = (u64::from(size[0]) * u64::from(size[1]) * u64::from(fps) * 3 / 10)
        .clamp(2_000_000, 80_000_000)
        .to_string();
    let settings = match video {
        // In a loop the last frame, predicted from those before it, meets the first, coded afresh.
        // x264's usual savings make that join pop on dim, grainy pictures, so keep the detail.
        "libx264" if loops => "-preset slow -crf 12 -x264-params \
            no-dct-decimate=1:deadzone-inter=0:deadzone-intra=0:no-fast-pskip=1:\
            ipratio=1:pbratio=1:mbtree=0:psy=0:aq-mode=3"
            .to_owned(),
        "libx264" => "-preset slow -crf 16".to_owned(),
        "libopenh264" => format!("-b:v {rate}"),
        "libvpx-vp9" => "-b:v 0 -crf 22 -deadline good -cpu-used 2 -row-mt 1".to_owned(),
        "libvpx" => format!("-b:v {rate} -crf 8 -qmin 4 -qmax 36 -deadline good -cpu-used 2"),
        "libaom-av1" => "-b:v 0 -crf 20 -cpu-used 6 -row-mt 1".to_owned(),
        "librav1e" => "-qp 60 -speed 6".to_owned(),
        "libsvtav1" => "-crf 22 -preset 6".to_owned(),
        // mpeg4
        _ => "-q:v 2".to_owned(),
    };
    settings.split(' ').map(str::to_owned).collect()
}

/// RGB to video's colors by the HD matrix, and say so in the file, so players convert back alike.
const COLORS: &str = "scale=out_color_matrix=bt709:out_range=tv:flags=accurate_rnd+full_chroma_int,\
    format=yuv420p,\
    setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv";

fn write(
    job: Job,
    frames: Receiver<Vec<u8>>,
    back: mpsc::Sender<Vec<u8>>,
    shared: &Mutex<State>,
) -> Result<()> {
    ensure!(
        job.fps > 0 && job.frames > 0 && job.size[0] > 0 && job.size[1] > 0,
        "invalid export dimensions or duration"
    );
    ensure!(
        legal_size(job.format, job.size) == job.size,
        "video dimensions must be even"
    );
    let bytes = (job.size[0] as usize)
        .checked_mul(job.size[1] as usize)
        .and_then(|n| n.checked_mul(4))
        .context("frame too large")?;
    let dir = job
        .out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()
        .context("find output folder")?;
    let out = dir.join(job.out.file_name().context("invalid output filename")?);
    let song = if job.format == Format::Gif {
        None
    } else if let Some((path, start)) = &job.song {
        ensure!(start.is_finite() && *start >= 0.0, "invalid song start");
        let path = path.canonicalize().context("find song")?;
        ensure!(
            out.canonicalize().ok().as_ref() != Some(&path),
            "output is the song"
        );
        Some((path, *start))
    } else {
        None
    };
    let video = match job.format {
        Format::Mp4 => Some(encoder(&["libx264", "libopenh264", "mpeg4"], false)?),
        Format::WebM => Some(encoder(
            &[
                "libvpx-vp9",
                "libvpx",
                "libaom-av1",
                "librav1e",
                "libsvtav1",
            ],
            false,
        )?),
        Format::Gif => None,
    };
    let audio = if song.is_some() && job.format == Format::WebM {
        Some(encoder(&["libopus", "opus", "libvorbis", "vorbis"], true)?)
    } else {
        None
    };
    if shared.lock().unwrap().cancelled {
        bail!("export cancelled");
    }
    let mut part = tempfile::Builder::new();
    part.prefix(".skorch-");
    // as any new file would be: a temporary one is for its owner only
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        part.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let part = part.tempfile_in(&dir).context("create temporary output")?;
    let mut log = tempfile::tempfile_in(&dir).context("create ffmpeg log")?;
    let mut cmd = quiet("ffmpeg");
    cmd.args([
        "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s",
    ])
    .arg(format!("{}x{}", job.size[0], job.size[1]))
    .args(["-framerate", &job.fps.to_string(), "-i", "pipe:0"]);
    if let Some((path, start)) = &song {
        cmd.arg("-ss")
            .arg(start.to_string())
            .arg("-t")
            .arg((job.frames as f64 / job.fps as f64).to_string())
            .arg("-i")
            .arg(path);
    }
    if job.format == Format::Gif {
        cmd.args([
            "-filter_complex",
            "[0:v]split[a][b];[a]palettegen[p];[b][p]paletteuse",
            "-loop",
            "0",
            "-an",
            "-f",
            "gif",
        ]);
    } else {
        let video = video.unwrap();
        cmd.args(["-map", "0:v:0", "-vf", COLORS, "-c:v", video])
            .args(quality(video, job.size, job.fps, song.is_none()))
            .args(["-pix_fmt", "yuv420p"]);
        if song.is_some() {
            cmd.args([
                "-map",
                "1:a:0",
                "-c:a",
                audio.unwrap_or("aac"),
                "-b:a",
                "192k",
            ]);
        } else {
            cmd.arg("-an");
        }
        match job.format {
            Format::Mp4 => {
                cmd.args(["-movflags", "+faststart", "-f", "mp4"]);
            }
            Format::WebM => {
                cmd.args(["-f", "webm"]);
            }
            Format::Gif => unreachable!(),
        }
    }
    cmd.arg(part.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(log.try_clone()?);
    let mut child = cmd.spawn().context("start ffmpeg")?;
    let mut pipe = child.stdin.take().context("open ffmpeg input")?;
    {
        let mut state = shared.lock().unwrap();
        if state.cancelled {
            let _ = child.kill();
            let _ = child.wait();
            bail!("export cancelled");
        }
        state.child = Some(child);
    }
    let mut count = 0;
    let mut failure = None;
    while let Ok(frame) = frames.recv() {
        if frame.len() != bytes || count >= job.frames {
            failure = Some("invalid frame count or size");
            break;
        }
        if pipe.write_all(&frame).is_err() {
            failure = Some("ffmpeg stopped reading frames");
            break;
        }
        count += 1;
        let _ = back.send(frame);
    }
    drop(pipe);
    let status = loop {
        let mut state = shared.lock().unwrap();
        if state.cancelled
            && let Some(child) = &mut state.child
        {
            let _ = child.kill();
        }
        match state.child.as_mut().unwrap().try_wait()? {
            Some(status) => {
                state.child = None;
                break status;
            }
            None => {
                drop(state);
                thread::sleep(Duration::from_millis(10));
            }
        }
    };
    let mut state = shared.lock().unwrap();
    if state.cancelled {
        bail!("export cancelled");
    }
    if !status.success() || count != job.frames || failure.is_some() {
        let mut message = String::new();
        let _ = log.rewind().and_then(|_| log.read_to_string(&mut message));
        bail!(
            "{}: {}",
            failure.unwrap_or("ffmpeg failed or too few frames"),
            message.trim()
        );
    }
    part.persist(&out).context("replace output")?;
    state.child = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Command, time::Instant};
    fn run(job: Job, sent: u32) -> Result<()> {
        let len = job.size[0] as usize * job.size[1] as usize * 4;
        let mut writer = Writer::start(job, Arc::new(|| {}));
        let start = Instant::now();
        let mut n = 0;
        loop {
            assert!(start.elapsed().as_secs() < 60, "export hung");
            if let Some(result) = writer.done() {
                return result;
            }
            if n == sent {
                writer.end();
            } else if let Some(mut frame) = writer.buffer() {
                frame.resize(len, 180);
                writer.push(frame);
                n += 1;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }
    fn job(format: Format, out: PathBuf, song: Option<PathBuf>) -> Job {
        Job {
            format,
            size: legal_size(format, [31, 25]),
            fps: 10,
            frames: 10,
            song: song.map(|p| (p, 0.25)),
            out,
        }
    }
    #[test]
    fn formats_with_and_without_song() {
        let dir = tempfile::tempdir().unwrap();
        let song = dir.path().join("-tone.wav");
        assert!(
            Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:duration=2"
                ])
                .arg(&song)
                .status()
                .unwrap()
                .success()
        );
        for format in [Format::Mp4, Format::WebM, Format::Gif] {
            for with_song in [false, true] {
                let out = dir.path().join(format!("-{:?}-{with_song}", format));
                let j = job(format, out.clone(), with_song.then(|| song.clone()));
                let size = j.size;
                run(j, 10).unwrap();
                let probe = Command::new("ffprobe")
                    .args([
                        "-v",
                        "error",
                        "-count_frames",
                        "-show_streams",
                        "-show_format",
                        "-of",
                        "json",
                    ])
                    .arg(&out)
                    .output()
                    .unwrap();
                assert!(
                    probe.status.success(),
                    "{}",
                    String::from_utf8_lossy(&probe.stderr)
                );
                let info: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
                let streams = info["streams"].as_array().unwrap();
                let video = streams.iter().find(|s| s["codec_type"] == "video").unwrap();
                assert_eq!(video["width"].as_u64(), Some(size[0] as u64));
                assert_eq!(video["height"].as_u64(), Some(size[1] as u64));
                assert_eq!(video["nb_read_frames"].as_str(), Some("10"));
                let duration: f64 = info["format"]["duration"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap();
                assert!((duration - 1.0).abs() < 0.12, "{format:?}: {duration}");
                assert_eq!(
                    streams.iter().any(|s| s["codec_type"] == "audio"),
                    with_song && format != Format::Gif
                );
            }
        }
    }
    /// A dim loop of drifting fog: every frame differs from the one before by the same small
    /// step, the first from the last included, unless the encoder adds a step of its own.
    #[test]
    fn a_dark_loop_joins_without_a_pop() {
        const SIZE: [u32; 2] = [192, 128];
        const FRAMES: usize = 48;
        let frame = |i: usize| -> Vec<u8> {
            let phase = i as f32 / FRAMES as f32 * std::f32::consts::TAU;
            (0..SIZE[0] * SIZE[1])
                .flat_map(|at| {
                    let (x, y) = ((at % SIZE[0]) as f32, (at / SIZE[0]) as f32);
                    // a red square, to see that colors come back as they were
                    if x < 32.0 && y < 32.0 {
                        return [200, 30, 30, 255];
                    }
                    let fog = (x / 23.0 + phase).sin() + (y / 17.0 - phase).sin();
                    let grain = (at.wrapping_mul(2_654_435_761) >> 29) as f32;
                    let v = 14.0 + 6.0 * (fog + 2.0) + grain;
                    [v as u8, v as u8 + 3, v as u8 + 8, 255]
                })
                .collect()
        };
        let dir = tempfile::tempdir().unwrap();
        for format in [Format::Mp4, Format::WebM] {
            let out = dir.path().join(format!("loop-{format:?}"));
            let mut writer = Writer::start(
                Job {
                    format,
                    size: SIZE,
                    fps: 24,
                    frames: FRAMES as u32,
                    song: None,
                    out: out.clone(),
                },
                Arc::new(|| {}),
            );
            let start = Instant::now();
            let mut sent = 0;
            let result = loop {
                assert!(start.elapsed().as_secs() < 60, "export hung");
                if let Some(result) = writer.done() {
                    break result;
                }
                if sent == FRAMES {
                    writer.end();
                } else if let Some(mut buffer) = writer.buffer() {
                    buffer.clear();
                    buffer.extend(frame(sent));
                    writer.push(buffer);
                    sent += 1;
                }
                thread::sleep(Duration::from_millis(2));
            };
            result.unwrap();

            let read = Command::new("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(&out)
                .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .output()
                .unwrap();
            let frames: Vec<&[u8]> = read
                .stdout
                .chunks_exact((SIZE[0] * SIZE[1] * 3) as usize)
                .collect();
            assert_eq!(frames.len(), FRAMES);
            let apart = |a: &[u8], b: &[u8]| {
                let sum: u64 = a
                    .iter()
                    .zip(b)
                    .map(|(a, b)| u64::from(a.abs_diff(*b)))
                    .sum();
                sum as f64 / a.len() as f64
            };
            let mut steps: Vec<f64> = frames.windows(2).map(|w| apart(w[0], w[1])).collect();
            steps.sort_by(f64::total_cmp);
            let join = apart(frames[FRAMES - 1], frames[0]);
            let usual = steps[steps.len() / 2];
            assert!(
                join < usual * 1.25,
                "{format:?}: join {join}, usual {usual}"
            );

            let red = &frames[0][(16 * SIZE[0] as usize + 16) * 3..][..3];
            for (got, want) in red.iter().zip([200u8, 30, 30]) {
                assert!(
                    got.abs_diff(want) < 6,
                    "{format:?}: red came back as {red:?}"
                );
            }
            let probe = Command::new("ffprobe")
                .args(["-v", "error", "-show_entries", "stream=color_space", "-of"])
                .args(["default=nw=1:nk=1"])
                .arg(&out)
                .output()
                .unwrap();
            assert_eq!(probe.stdout.trim_ascii(), b"bt709");
            // the same rights as any file made here
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let plain = dir.path().join("plain");
                std::fs::write(&plain, b"").unwrap();
                let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode();
                assert_eq!(mode(&out), mode(&plain));
            }
        }
    }
    #[test]
    fn failure_and_cancel_preserve_destination() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("old.mp4");
        std::fs::write(&out, b"old").unwrap();
        assert!(
            run(
                job(Format::Mp4, out.clone(), Some(dir.path().join("missing"))),
                0
            )
            .is_err()
        );
        assert!(run(job(Format::Mp4, out.clone(), None), 2).is_err());
        let writer = Writer::start(job(Format::Mp4, out.clone(), None), Arc::new(|| {}));
        let frame = vec![128; 32 * 26 * 4];
        writer.push(frame);
        thread::sleep(Duration::from_millis(250));
        drop(writer);
        assert_eq!(std::fs::read(&out).unwrap(), b"old");
        let absent = dir.path().join("absent.mp4");
        assert!(
            run(
                job(
                    Format::Mp4,
                    absent.clone(),
                    Some(dir.path().join("missing"))
                ),
                0
            )
            .is_err()
        );
        assert!(!absent.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
