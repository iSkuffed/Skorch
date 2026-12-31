//! Export: what the window and the AI bridge ask for, how it goes, and the panel. The frames are
//! drawn here, some at the start of every frame of the app, and `crate::export` writes them.
use super::{
    Editor,
    song::{self, Player, minutes},
};
pub use crate::export::Format;
use crate::{
    audio,
    export::{self, Job, Writer},
    style,
};
use eframe::egui::{self, ColorImage, Context, Rect, RichText, Ui, UiBuilder, vec2};
use skorch_engine::{
    draw::{Moment, Offscreen},
    recipe::Motion,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

/// How long a frame of the app may go on drawing the export's.
const TURN: Duration = Duration::from_millis(9);
/// The longest side of an export.
pub const MAX_SIDE: u32 = 4096;
/// Half an hour at 60 frames a second.
const MAX_FRAMES: f64 = 108_000.0;
/// ffmpeg holds every frame of a GIF in memory to choose its colors.
const GIF_BYTES: u64 = 2 << 30;
/// Long sides offered besides the picture's own.
const PRESETS: [u32; 6] = [1920, 1280, 1080, 720, 640, 480];
const CARD: egui::Vec2 = vec2(470.0, 440.0);

/// What to export. `ExportRequest::new` gives everything its default.
#[derive(Debug, Clone)]
pub struct ExportRequest {
    /// Absolute, ending in `.mp4`, `.webm` or `.gif` as `format` says.
    pub out: PathBuf,
    pub format: Format,
    /// `None`: the picture's own size.
    pub size: Option<[u32; 2]>,
    /// `None`: 30, or 25 for a GIF.
    pub fps: Option<u32>,
    /// `None`: one loop, or the song to its end. Without a song, rounded to whole loops.
    pub seconds: Option<f64>,
    /// Seconds into the song where it starts. Unused without one.
    pub start: f64,
    /// Replace `out` if it is there.
    pub overwrite: bool,
}

impl ExportRequest {
    pub fn new(out: PathBuf, format: Format) -> Self {
        Self {
            out,
            format,
            size: None,
            fps: None,
            seconds: None,
            start: 0.0,
            overwrite: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum ExportState {
    #[default]
    Idle,
    /// `frames` is 0 while the song is still being read.
    Running {
        done: u32,
        frames: u32,
        out: PathBuf,
    },
    Done(PathBuf),
    Failed(String),
}

/// When each frame is.
#[derive(Debug, PartialEq)]
enum Timeline {
    /// Whole loops of `per_loop` frames each, so the last frame runs into the first.
    Loops {
        per_loop: u32,
        frames: u32,
    },
    Song {
        start: f64,
        frames: u32,
    },
}

impl Timeline {
    fn loops(loop_secs: f64, fps: u32, seconds: Option<f64>) -> Result<Self, String> {
        let per_loop = (loop_secs * f64::from(fps)).round().max(1.0);
        let loops = seconds.map_or(1.0, |s| (s / loop_secs).round().max(1.0));
        Ok(Self::Loops {
            per_loop: per_loop as u32,
            frames: counted(per_loop * loops)?,
        })
    }

    fn song(secs: f64, fps: u32, seconds: Option<f64>, start: f64) -> Result<Self, String> {
        if start >= secs {
            return Err(format!("The song is only {} long", minutes(secs)));
        }
        let start = start.max(0.0);
        let length = seconds.unwrap_or(secs).min(secs - start);
        Ok(Self::Song {
            start,
            frames: counted((length * f64::from(fps)).round().max(1.0))?,
        })
    }

    fn frames(&self) -> u32 {
        match *self {
            Self::Loops { frames, .. } | Self::Song { frames, .. } => frames,
        }
    }

    /// The moment's time for frame `i`.
    fn time(&self, i: u32, fps: u32, loop_secs: f64) -> f64 {
        match *self {
            Self::Loops { per_loop, .. } => {
                loop_secs * f64::from(i % per_loop) / f64::from(per_loop)
            }
            Self::Song { start, .. } => start + f64::from(i) / f64::from(fps),
        }
    }
}

fn counted(frames: f64) -> Result<u32, String> {
    if frames > MAX_FRAMES {
        return Err("That is too long to export. Choose a shorter length.".into());
    }
    Ok(frames as u32)
}

/// What stays as it was when the export began.
struct Plan {
    format: Format,
    size: [u32; 2],
    fps: u32,
    loop_secs: f64,
    song: Option<PathBuf>,
    out: PathBuf,
    motion: Motion,
    picture: Arc<ColorImage>,
}

/// The frames' times, and the bass at each with a song.
type Prepared = Result<(Timeline, Vec<f32>), String>;

struct Drawing {
    plan: Plan,
    timeline: Timeline,
    beats: Vec<f32>,
    writer: Writer,
    offscreen: Offscreen,
    at: u32,
}

enum Stage {
    Preparing(Receiver<Prepared>, Box<Plan>),
    Drawing(Box<Drawing>),
}

#[derive(Default)]
pub(super) struct Exporter {
    stage: Option<Stage>,
    /// How the last one ended.
    last: ExportState,
    panel: Option<Panel>,
    pub open: bool,
    /// The window was closed with an export running, and the question about it is up.
    pub close_asked: bool,
}

struct Panel {
    /// The picture it was made for.
    picture: Arc<ColorImage>,
    format: Format,
    /// For video, and for GIF.
    size: [[u32; 2]; 2],
    fps: [u32; 2],
    loops: u32,
    part: bool,
    start: f64,
    length: f64,
    out: PathBuf,
    dialog: Option<Receiver<Option<PathBuf>>>,
    asking: bool,
    error: Option<String>,
}

enum Press {
    Choose,
    Export,
    Replace,
    Cancel,
    Show(PathBuf),
    Again,
    Close,
}

fn extension(format: Format) -> &'static str {
    match format {
        Format::Mp4 => "mp4",
        Format::WebM => "webm",
        Format::Gif => "gif",
    }
}

/// `shape` at `value` pixels wide (`axis` 0) or tall (`axis` 1).
fn locked(shape: [usize; 2], axis: usize, value: u32) -> [u32; 2] {
    let ratio = shape[1 - axis] as f64 / shape[axis].max(1) as f64;
    // neither side may pass the limits
    let most = (f64::from(MAX_SIDE) / ratio).floor().max(2.0) as u32;
    let value = value.clamp(2, most.min(MAX_SIDE));
    let other = ((f64::from(value) * ratio).round() as u32).clamp(2, MAX_SIDE);
    if axis == 0 {
        [value, other]
    } else {
        [other, value]
    }
}

/// `shape` with its long side at most `long`.
fn fit(shape: [usize; 2], long: u32) -> [u32; 2] {
    let axis = usize::from(shape[1] > shape[0]);
    locked(
        shape,
        axis,
        long.min(shape[axis].min(MAX_SIDE as usize) as u32),
    )
}

fn check_out(out: &Path, format: Format, overwrite: bool) -> Result<(), String> {
    let ending = extension(format);
    if !out.is_absolute() {
        return Err("Give the whole path of the file to export to".into());
    }
    if !out
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ending))
    {
        return Err(format!("The file name should end in .{ending}"));
    }
    if !out.parent().is_some_and(Path::is_dir) {
        return Err("The folder to export to is not there".into());
    }
    if out.is_dir() {
        return Err("That is a folder, not a file".into());
    }
    if out.exists() && !overwrite {
        return Err(format!("{} already exists", song::file_name(out)));
    }
    Ok(())
}

fn default_out(document_path: Option<&Path>, name: &str, format: Format) -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let folder = document_path
        .and_then(Path::parent)
        .filter(|p| p.is_absolute())
        .map(Path::to_owned)
        .or_else(|| Some(home.join("Videos")).filter(|p| p.is_dir()))
        .unwrap_or(home);
    folder.join(format!("{name}.{}", extension(format)))
}

fn show_in_folder(file: &Path) -> std::io::Result<()> {
    use std::process::Command;
    let mut command;
    if cfg!(windows) {
        command = Command::new("explorer");
        command.arg("/select,").arg(file);
    } else if cfg!(target_os = "macos") {
        command = Command::new("open");
        command.arg("-R").arg(file);
    } else {
        command = Command::new("xdg-open");
        command.arg(file.parent().unwrap_or(file));
    }
    let mut child = command.spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

impl Editor {
    /// Begins an export of the picture as it is now. It goes on as the window draws; ask
    /// [`Editor::export_state`] how it goes.
    pub fn start_export(&mut self, request: ExportRequest) -> Result<(), String> {
        if self.export.stage.is_some() {
            return Err("An export is already running".into());
        }
        let Some(document) = &mut self.document else {
            return Err("Open a picture first".into());
        };
        if audio::find("ffmpeg").is_none() {
            return Err(super::ffmpeg::MISSING.into());
        }
        let format = request.format;
        let gif = format == Format::Gif;
        let fps = request.fps.unwrap_or(if gif { 25 } else { 30 });
        if gif && !(1..=50).contains(&fps) || gif && 100 % fps != 0 {
            return Err("A GIF can play at 10, 20, 25 or 50 frames a second".into());
        }
        if !(1..=60).contains(&fps) {
            return Err("Choose from 1 to 60 frames a second".into());
        }
        let size = request
            .size
            .unwrap_or_else(|| fit(document.picture.image.size, MAX_SIDE));
        if size.iter().any(|v| !(2..=MAX_SIDE).contains(v)) {
            return Err(format!("Each side must be from 2 to {MAX_SIDE} pixels"));
        }
        let size = export::legal_size(format, size);
        if request.seconds.is_some_and(|s| !(s > 0.0 && s.is_finite()))
            || !(request.start >= 0.0 && request.start.is_finite())
        {
            return Err("The length and start must be positive numbers".into());
        }
        check_out(&request.out, format, request.overwrite)?;
        let song = document.song.clone();
        if let Some(song) = &song {
            if !song.is_file() {
                return Err(song::missing(song));
            }
            if song.canonicalize().ok() == request.out.canonicalize().ok() {
                return Err("The export can't replace the song".into());
            }
        }
        let loop_secs = document.work.loop_secs;
        let plan = Plan {
            format,
            size,
            fps,
            loop_secs,
            song: song.clone(),
            out: request.out,
            motion: document.shown(),
            picture: document.picture.image.clone(),
        };
        let (tx, rx) = mpsc::channel();
        match song {
            None => {
                let timeline = Timeline::loops(loop_secs, fps, request.seconds)?;
                check_memory(format, size, timeline.frames())?;
                let _ = tx.send(Ok((timeline, Vec::new())));
            }
            Some(path) => {
                let (seconds, start) = (request.seconds, request.start);
                let ctx = self.ctx.clone();
                std::thread::spawn(move || {
                    let prepared = audio::analyse(&path)
                        .map_err(|e| format!("{e:#}"))
                        .and_then(|read| {
                            let timeline = Timeline::song(read.secs, fps, seconds, start)?;
                            check_memory(format, size, timeline.frames())?;
                            let Timeline::Song { start, frames } = timeline else {
                                unreachable!()
                            };
                            let beats = audio::beats(&read.bass, start, fps, frames);
                            Ok((timeline, beats))
                        });
                    let _ = tx.send(prepared);
                    ctx.request_repaint();
                });
            }
        }
        self.export.stage = Some(Stage::Preparing(rx, Box::new(plan)));
        self.export.last = ExportState::Idle;
        self.ctx.request_repaint();
        Ok(())
    }

    pub fn export_state(&self) -> ExportState {
        match &self.export.stage {
            None => self.export.last.clone(),
            Some(Stage::Preparing(_, plan)) => ExportState::Running {
                done: 0,
                frames: 0,
                out: plan.out.clone(),
            },
            Some(Stage::Drawing(d)) => ExportState::Running {
                done: d.at,
                frames: d.timeline.frames(),
                out: d.plan.out.clone(),
            },
        }
    }

    pub(super) fn exporting(&self) -> bool {
        self.export.stage.is_some()
    }

    /// The question before closing stops an export. True when the answer is to close.
    pub(super) fn close_question(&mut self, ctx: &Context) -> bool {
        if !self.export.close_asked {
            return false;
        }
        if !self.exporting() {
            // it finished while we were asking
            self.export.close_asked = false;
            return false;
        }
        let mut close = None;
        let modal = egui::Modal::new(egui::Id::new("close-export"))
            .frame(egui::Frame::popup(&ctx.style()).inner_margin(22.0))
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.label(style::title("Stop the export and close?", 17.0));
                ui.label(style::dim("It is not finished, so no file will be saved."));
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    let stop = RichText::new("Stop and close").color(style::DANGER);
                    if ui
                        .add_sized([130.0, 34.0], egui::Button::new(stop))
                        .clicked()
                    {
                        close = Some(true);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let fill = style::accent(ui).gamma_multiply(0.8);
                        let keep = egui::Button::new("Keep exporting").fill(fill);
                        if ui.add_sized([130.0, 34.0], keep).clicked() {
                            close = Some(false);
                        }
                    });
                });
            });
        if modal.should_close() {
            close = close.or(Some(false));
        }
        self.export.close_asked = close.is_none();
        close == Some(true)
    }

    /// Stops the export under way. No file is left, and one that was to be replaced stays.
    pub fn cancel_export(&mut self) {
        if self.export.stage.take().is_some() {
            self.export.last = ExportState::Idle;
            self.ctx.request_repaint();
        }
    }

    /// At the start of every frame: goes on with the export.
    pub(super) fn export_step(&mut self, ctx: &Context, frame: &eframe::Frame) {
        let ended = match self.export.stage.take() {
            None => return,
            Some(Stage::Preparing(rx, plan)) => match rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    self.export.stage = Some(Stage::Preparing(rx, plan));
                    return;
                }
                Err(TryRecvError::Disconnected) => Err("it could not be started".to_owned()),
                Ok(prepared) => prepared.and_then(|(timeline, beats)| {
                    let offscreen = Offscreen::new(frame)?;
                    let wake = ctx.clone();
                    let job = Job {
                        format: plan.format,
                        size: plan.size,
                        fps: plan.fps,
                        frames: timeline.frames(),
                        song: match (&plan.song, &timeline) {
                            (Some(path), Timeline::Song { start, .. }) => {
                                Some((path.clone(), *start))
                            }
                            _ => None,
                        },
                        out: plan.out.clone(),
                    };
                    let writer = Writer::start(job, Arc::new(move || wake.request_repaint()));
                    self.export.stage = Some(Stage::Drawing(Box::new(Drawing {
                        plan: *plan,
                        timeline,
                        beats,
                        writer,
                        offscreen,
                        at: 0,
                    })));
                    ctx.request_repaint();
                    Ok(None)
                }),
            },
            Some(Stage::Drawing(mut drawing)) => match drawing.writer.done() {
                Some(Ok(())) => Ok(Some(drawing.plan.out.clone())),
                Some(Err(e)) => Err(format!("{e:#}")),
                None => match drawing.turn(ctx) {
                    Ok(()) => {
                        self.export.stage = Some(Stage::Drawing(drawing));
                        return;
                    }
                    // dropping the writer leaves no file, and an older one as it was
                    Err(e) => Err(e),
                },
            },
        };
        match ended {
            Ok(None) => {}
            Ok(Some(out)) => {
                // the panel only tells of its own file
                let panel = self.export.panel.as_ref().filter(|_| self.export.open);
                if panel.is_none_or(|p| p.out != out) {
                    let text = format!("Exported {}", song::file_name(&out));
                    self.say(ctx, text, false);
                }
                self.export.last = ExportState::Done(out);
            }
            Err(why) => {
                let why = format!("Could not export: {why}");
                if !self.export.open {
                    self.say(ctx, why.clone(), true);
                }
                self.export.last = ExportState::Failed(why);
            }
        }
    }

    /// Opens the panel, set up for the open picture.
    pub(super) fn open_export(&mut self) {
        let Some(document) = &self.document else {
            return;
        };
        let picture = &document.picture.image;
        let same = self
            .export
            .panel
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(&p.picture, picture));
        if !same {
            self.export.panel = Some(Panel {
                picture: picture.clone(),
                format: Format::Mp4,
                size: [fit(picture.size, MAX_SIDE), fit(picture.size, 640)],
                fps: [30, 25],
                loops: 1,
                part: false,
                start: 0.0,
                length: 15.0,
                out: default_out(document.path.as_deref(), &document.name, Format::Mp4),
                dialog: None,
                asking: false,
                error: None,
            });
        }
        self.export.open = true;
    }

    pub(super) fn export_panel(&mut self, ctx: &Context) {
        if !self.export.open {
            return;
        }
        let state = self.export_state();
        let loop_secs = self.document.as_ref().map(|d| d.work.loop_secs);
        let (Some(panel), Some(backdrop), Some(loop_secs)) =
            (&mut self.export.panel, &self.backdrop, loop_secs)
        else {
            self.export.open = false;
            return;
        };
        if self
            .document
            .as_ref()
            .is_none_or(|d| !Arc::ptr_eq(&d.picture.image, &panel.picture))
        {
            self.export.open = false;
            return;
        }
        // an export the AI made, or one from before the settings changed, is not this panel's
        let state = match state {
            ExportState::Done(out) if out != panel.out => ExportState::Idle,
            state => state,
        };
        match panel.dialog.as_ref().map(Receiver::try_recv) {
            Some(Ok(Some(mut out))) => {
                panel.dialog = None;
                let ending = extension(panel.format);
                if !out
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case(ending))
                {
                    out.as_mut_os_string().push(format!(".{ending}"));
                }
                panel.out = out;
                (panel.asking, panel.error) = (false, None);
            }
            Some(Ok(None) | Err(TryRecvError::Disconnected)) => panel.dialog = None,
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        let has_song = self.document.as_ref().is_some_and(|d| d.song.is_some());
        let player = &self.player;
        let window = ctx.content_rect();
        let mut press = None;
        let modal = egui::Modal::new(egui::Id::new("export"))
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let (card, _) = ui.allocate_exact_size(CARD, egui::Sense::hover());
                backdrop.glass(ui.painter(), window, card, style::PANEL_RADIUS);
                let inside: Rect = card.shrink(24.0);
                let mut ui = ui.new_child(UiBuilder::new().id_salt("export-card").max_rect(inside));
                let ui = &mut ui;
                ui.label(style::title("Export", 20.0));
                ui.add_space(6.0);
                let running = matches!(state, ExportState::Running { .. });
                ui.add_enabled_ui(!running, |ui| {
                    settings(ui, panel, player, has_song, loop_secs, &mut press);
                });
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    foot(ui, panel, &state, &mut press);
                });
            });
        if modal.should_close() || matches!(press, Some(Press::Close)) {
            self.export.open = false;
            return;
        }
        match press {
            None | Some(Press::Close) => {}
            Some(Press::Choose) if panel.dialog.is_none() => {
                let mut dialog = self
                    .dialogs
                    .clone()
                    .set_title("Export")
                    .add_filter(extension(panel.format), &[extension(panel.format)])
                    .set_file_name(song::file_name(&panel.out));
                if let Some(folder) = panel.out.parent() {
                    dialog = dialog.set_directory(folder);
                }
                let (tx, rx) = mpsc::channel();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(dialog.save_file());
                    ctx.request_repaint();
                });
                panel.dialog = Some(rx);
            }
            Some(Press::Choose) => {}
            Some(Press::Export) if panel.out.exists() => {
                (panel.asking, panel.error) = (true, None);
            }
            Some(press @ (Press::Export | Press::Replace)) => {
                let gif = panel.format == Format::Gif;
                let i = usize::from(gif);
                let mut request = ExportRequest::new(panel.out.clone(), panel.format);
                request.size = Some(panel.size[i]);
                request.fps = Some(panel.fps[i]);
                request.overwrite = matches!(press, Press::Replace);
                if !has_song {
                    request.seconds = Some(f64::from(panel.loops) * loop_secs);
                } else if panel.part {
                    (request.seconds, request.start) = (Some(panel.length), panel.start);
                }
                panel.asking = false;
                let started = self.start_export(request);
                if let Some(panel) = &mut self.export.panel {
                    panel.error = started.err();
                }
            }
            Some(Press::Cancel) => {
                panel.asking = false;
                self.cancel_export();
            }
            Some(Press::Again) => self.export.last = ExportState::Idle,
            Some(Press::Show(file)) => {
                if let Err(e) = show_in_folder(&file) {
                    panel.error = Some(format!("Could not show the folder: {e}"));
                }
            }
        }
    }
}

fn check_memory(format: Format, size: [u32; 2], frames: u32) -> Result<(), String> {
    let bytes = u64::from(size[0]) * u64::from(size[1]) * 4 * u64::from(frames);
    if format == Format::Gif && bytes > GIF_BYTES {
        return Err(
            "A GIF this big needs too much memory. Make it smaller or shorter, or \
                    export a video."
                .into(),
        );
    }
    Ok(())
}

impl Drawing {
    /// Draws as many frames as there is time and room for.
    fn turn(&mut self, ctx: &Context) -> Result<(), String> {
        let from = Instant::now();
        let frames = self.timeline.frames();
        while self.at < frames && from.elapsed() < TURN {
            let Some(mut buffer) = self.writer.buffer() else {
                break;
            };
            let plan = &self.plan;
            let moment = Moment {
                time: self.timeline.time(self.at, plan.fps, plan.loop_secs),
                beat: self.beats.get(self.at as usize).copied().unwrap_or(0.0),
                loop_secs: Some(plan.loop_secs),
            };
            self.offscreen
                .render(&plan.picture, &plan.motion, plan.size, moment, &mut buffer);
            if self.offscreen.failed() {
                return Err("the graphics driver reported an error while drawing. \
                            Try a smaller size."
                    .into());
            }
            self.writer.push(buffer);
            self.at += 1;
        }
        if self.at >= frames {
            // the writer wakes the window when the file is finished
            self.writer.end();
        } else {
            ctx.request_repaint_after(Duration::from_millis(3));
        }
        Ok(())
    }
}

/// A row's name, in a column of its own.
fn name(ui: &mut Ui, text: &str) {
    let row = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(egui::vec2(84.0, 28.0), row, |ui| {
        ui.set_min_width(84.0);
        ui.label(style::dim(text));
    });
}

fn seconds(ui: &mut Ui, value: &mut f64, range: std::ops::RangeInclusive<f64>) -> egui::Response {
    ui.add(
        egui::DragValue::new(value)
            .range(range)
            .speed(0.25)
            .custom_formatter(|v, _| format!("{}:{:04.1}", (v / 60.0) as u64, v % 60.0))
            .custom_parser(|text| {
                text.trim().split(':').try_fold(0.0, |sum, part| {
                    part.trim().parse::<f64>().ok().map(|v| sum * 60.0 + v)
                })
            }),
    )
}

fn settings(
    ui: &mut Ui,
    panel: &mut Panel,
    player: &Player,
    has_song: bool,
    loop_secs: f64,
    press: &mut Option<Press>,
) {
    ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
    ui.spacing_mut().interact_size = vec2(58.0, 28.0);
    let before = panel.format;
    ui.horizontal(|ui| {
        name(ui, "Format");
        style::segmented(
            ui,
            &mut panel.format,
            &[
                (Format::Mp4, "MP4", "Plays nearly everywhere"),
                (Format::WebM, "WebM", "Smaller, for the web"),
                (Format::Gif, "GIF", "No sound, large files"),
            ],
        );
    });
    if panel.format != before {
        panel.out.set_extension(extension(panel.format));
        (panel.asking, panel.error) = (false, None);
    }
    let gif = panel.format == Format::Gif;
    let i = usize::from(gif);
    let shape = panel.picture.size;
    let original = fit(shape, MAX_SIDE);
    let size = &mut panel.size[i];
    ui.horizontal(|ui| {
        name(ui, "Size");
        let named = |s: [u32; 2]| {
            if s == original {
                format!("Original, {} × {}", s[0], s[1])
            } else {
                format!("{} × {}", s[0], s[1])
            }
        };
        egui::ComboBox::from_id_salt("export-size")
            .width(ui.available_width())
            .selected_text(named(*size))
            .show_ui(ui, |ui| {
                ui.selectable_value(size, original, named(original));
                for long in PRESETS {
                    let axis = usize::from(shape[1] > shape[0]);
                    let preset = locked(shape, axis, long);
                    if preset != original {
                        ui.selectable_value(size, preset, named(preset));
                    }
                }
            });
    });
    ui.horizontal(|ui| {
        name(ui, "");
        for (axis, label) in ["Width", "Height"].into_iter().enumerate() {
            let mut value = size[axis];
            let label = ui.label(label);
            if ui
                .add(egui::DragValue::new(&mut value).range(2..=MAX_SIDE))
                .labelled_by(label.id)
                .changed()
            {
                *size = locked(shape, axis, value);
            }
        }
        let legal = export::legal_size(panel.format, *size);
        if legal != *size {
            ui.label(style::dim(format!("as {} × {}", legal[0], legal[1])));
        }
    });
    ui.horizontal(|ui| {
        name(ui, "Frame rate");
        let choices: &[(u32, &str, &str)] = if gif {
            &[
                (10, "10", "Small file, choppy"),
                (20, "20", "Frames a second"),
                (25, "25", "Frames a second"),
                (50, "50", "Smooth, large file"),
            ]
        } else {
            &[
                (24, "24", "Frames a second"),
                (30, "30", "Frames a second"),
                (60, "60", "Smooth, larger file"),
            ]
        };
        style::segmented(ui, &mut panel.fps[i], choices);
    });
    ui.horizontal(|ui| {
        name(ui, "Length");
        if !has_song {
            ui.add(
                egui::DragValue::new(&mut panel.loops)
                    .range(1..=100)
                    .speed(0.05),
            );
            let total = f64::from(panel.loops) * loop_secs;
            let word = if panel.loops == 1 { "loop" } else { "loops" };
            ui.label(style::dim(format!("{word}, {total:.1} s")));
        } else {
            style::segmented(
                ui,
                &mut panel.part,
                &[
                    (false, "Whole song", "From its start to its end"),
                    (true, "A part", "Choose where it starts and how long it is"),
                ],
            );
        }
    });
    ui.horizontal(|ui| {
        name(ui, "");
        let secs = player.secs();
        if !has_song {
            ui.label(style::dim("It loops without a seam"));
        } else if panel.part {
            let whole = secs.unwrap_or(3600.0).max(1.0);
            panel.start = panel.start.min(whole - 1.0);
            panel.length = panel.length.min(whole - panel.start);
            let label = ui.label("From");
            seconds(ui, &mut panel.start, 0.0..=whole - 1.0).labelled_by(label.id);
            let label = ui.label("for");
            seconds(ui, &mut panel.length, 1.0..=whole - panel.start).labelled_by(label.id);
        } else {
            let text = secs.map_or("The song".to_owned(), |s| format!("All {}", minutes(s)));
            ui.label(style::dim(text));
        }
    });
    ui.horizontal(|ui| {
        name(ui, "File");
        if ui.button("Choose…").clicked() {
            *press = Some(Press::Choose);
        }
        let file = egui::Label::new(song::file_name(&panel.out)).truncate();
        ui.add(file).on_hover_text(panel.out.display().to_string());
    });
    ui.horizontal(|ui| {
        name(ui, "");
        let folder = panel.out.parent().unwrap_or(Path::new("/"));
        ui.add(egui::Label::new(style::dim(folder.display().to_string())).truncate());
    });
}

/// The bottom of the card, laid out upwards: the buttons, and above them what is going on.
fn foot(ui: &mut Ui, panel: &mut Panel, state: &ExportState, press: &mut Option<Press>) {
    let main = |ui: &mut Ui, text: &str| {
        let fill = style::accent(ui).gamma_multiply(0.8);
        ui.add(
            egui::Button::new(style::title(text, 13.5))
                .fill(fill)
                .min_size(vec2(130.0, 34.0)),
        )
        .clicked()
    };
    let other = |ui: &mut Ui, text: &str| {
        ui.add(egui::Button::new(text).min_size(vec2(90.0, 34.0)))
            .clicked()
    };
    ui.horizontal(|ui| {
        ui.with_layout(
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| match state {
                ExportState::Running { .. } => {
                    if other(ui, "Cancel") {
                        *press = Some(Press::Cancel);
                    }
                    if other(ui, "Hide") {
                        *press = Some(Press::Close);
                    }
                }
                ExportState::Done(file) => {
                    if main(ui, "Show in folder") {
                        *press = Some(Press::Show(file.clone()));
                    }
                    if other(ui, "Close") {
                        *press = Some(Press::Close);
                    }
                    if other(ui, "Export again") {
                        *press = Some(Press::Again);
                    }
                }
                _ if panel.asking => {
                    if main(ui, "Replace") {
                        *press = Some(Press::Replace);
                    }
                    if other(ui, "Keep it") {
                        panel.asking = false;
                    }
                }
                _ => {
                    if main(ui, "Export") {
                        *press = Some(Press::Export);
                    }
                    if other(ui, "Close") {
                        *press = Some(Press::Close);
                    }
                }
            },
        );
    });
    ui.add_space(6.0);
    let red = |text: &str| RichText::new(text).color(style::DANGER);
    // what the panel was just told beats how the last export ended
    let complaint = panel.error.as_deref().or(match state {
        ExportState::Failed(why) => Some(why.as_str()),
        _ => None,
    });
    let line = match state {
        ExportState::Running { done, frames, .. } => {
            let share = *done as f32 / (*frames).max(1) as f32;
            let text = match () {
                () if *frames == 0 => "Reading the song…".to_owned(),
                () if done == frames => "Finishing the file…".to_owned(),
                () => format!("{:.0}%", share * 100.0),
            };
            ui.add(egui::ProgressBar::new(share).text(text));
            return;
        }
        ExportState::Done(file) => {
            if let Some(why) = complaint {
                ui.add(egui::Label::new(red(why)).wrap());
            }
            RichText::new(format!("Saved {}", song::file_name(file))).color(style::TEXT)
        }
        _ if panel.asking => RichText::new(format!(
            "{} already exists. Replace it?",
            song::file_name(&panel.out)
        )),
        _ => match complaint {
            Some(why) => red(why),
            None => return,
        },
    };
    // a long complaint from ffmpeg must not push out of the card
    ui.add(egui::Label::new(line).wrap_mode(egui::TextWrapMode::Truncate))
        .on_hover_text(complaint.unwrap_or_default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loops_are_whole_and_come_round() {
        let t = Timeline::loops(1.05, 30, None).unwrap();
        assert_eq!(t.frames(), 32);
        let twice = Timeline::loops(1.05, 30, Some(2.3)).unwrap();
        assert_eq!(twice.frames(), 64);
        assert_eq!(twice.time(32, 30, 1.05), twice.time(0, 30, 1.05));
        assert!(twice.time(31, 30, 1.05) < 1.05);
        // rounding to whole loops never gives none
        assert_eq!(Timeline::loops(6.0, 25, Some(0.5)).unwrap().frames(), 150);
        assert!(Timeline::loops(6.0, 60, Some(1e12)).is_err());
    }

    #[test]
    fn a_songs_part_stays_inside_it() {
        assert_eq!(Timeline::song(10.0, 30, None, 0.0).unwrap().frames(), 300);
        let part = Timeline::song(10.0, 20, Some(60.0), 7.5).unwrap();
        assert_eq!(part.frames(), 50);
        assert_eq!(part.time(20, 20, 6.0), 8.5);
        assert!(Timeline::song(10.0, 30, None, 10.0).is_err());
    }

    #[test]
    fn sizes_keep_their_shape_and_bounds() {
        assert_eq!(fit([3000, 1000], MAX_SIDE), [3000, 1000]);
        assert_eq!(fit([8000, 4000], MAX_SIDE), [4096, 2048]);
        assert_eq!(fit([1000, 2000], 640), [320, 640]);
        assert_eq!(locked([400, 200], 1, 100), [200, 100]);
        assert_eq!(locked([400, 200], 1, 4000), [4096, 2048]);
    }

    #[test]
    fn an_export_only_writes_where_it_may() {
        let folder = tempfile::tempdir().unwrap();
        let out = folder.path().join("a.mp4");
        assert!(check_out(&out, Format::Mp4, false).is_ok());
        std::fs::write(&out, b"old").unwrap();
        assert!(check_out(&out, Format::Mp4, false).is_err());
        assert!(check_out(&out, Format::Mp4, true).is_ok());
        assert!(check_out(&out, Format::Gif, true).is_err());
        assert!(check_out(Path::new("a.mp4"), Format::Mp4, true).is_err());
        assert!(check_out(&folder.path().join("no/a.mp4"), Format::Mp4, true).is_err());
        assert!(check_memory(Format::Gif, [1920, 1080], 4000).is_err());
        assert!(check_memory(Format::Mp4, [1920, 1080], 4000).is_ok());
    }

    #[test]
    fn the_bridge_is_told_why_not() {
        let mut editor = Editor::default();
        let request = ExportRequest::new("/tmp/a.mp4".into(), Format::Mp4);
        assert!(
            editor
                .start_export(request)
                .unwrap_err()
                .contains("picture")
        );
        assert_eq!(editor.export_state(), ExportState::Idle);
        editor.cancel_export();
    }
}
