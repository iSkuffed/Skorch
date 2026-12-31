//! The editor window: what is open, the files and questions around it, and where the panes go.
//!
//! State lives in [`Document`] and [`Work`], which draw nothing: the AI bridge (`remote.rs`) and
//! the export panel work on `Editor::document` and `Editor::transport`, and open files with
//! `Editor::load`.
mod brand;
mod canvas;
pub mod document;
pub mod exporting;
pub mod ffmpeg;
mod icons;
mod panels;
pub mod song;
pub mod update;
pub mod work;

use crate::style;
use canvas::Canvas;
use document::{Document, Opened, Waiting, is_recipe};
use eframe::egui::{
    self, Color32, ColorImage, Context, Key, Modifiers, Rect, RichText, Sense, Ui, UiBuilder,
    ViewportCommand, pos2, vec2,
};
use exporting::ExportState;
use icons::Icon;
use skorch_engine::draw::{Moment, Renderer};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Duration,
};
use work::Tool;

const TITLE_BAR: f32 = 52.0;
const BOTTOM_BAR: f32 = 62.0;
/// Frames a second the preview plays at.
const FPS: f64 = 30.0;
/// The longest side of the still picture's texture.
const STILL_SIDE: usize = 4096;

/// Where the preview is in its loop.
pub struct Transport {
    pub playing: bool,
    /// Seconds into the loop.
    pub clock: f64,
    /// The song's beat now, 0 to 1. The song panel sets it.
    pub beat: f32,
    /// The scrubber is held, so time stands.
    scrubbing: bool,
    at: f64,
}

impl Default for Transport {
    fn default() -> Self {
        Self {
            playing: true,
            clock: 0.0,
            beat: 0.0,
            scrubbing: false,
            at: 0.0,
        }
    }
}

/// What the window looks like for a picture.
struct Look {
    still: Arc<ColorImage>,
    soft: ColorImage,
    accent: Color32,
}

fn look(picture: &Arc<ColorImage>, max_side: usize) -> Look {
    let [w, h] = picture.size;
    let side = max_side.min(STILL_SIDE);
    let still = if w.max(h) <= side {
        picture.clone()
    } else {
        let scale = side as f32 / w.max(h) as f32;
        let [sw, sh] = [w, h].map(|v| ((v as f32 * scale) as usize).max(1));
        let pixels = (0..sw * sh)
            .map(|i| picture.pixels[(i / sw) * h / sh * w + (i % sw) * w / sw])
            .collect();
        Arc::new(ColorImage::new([sw, sh], pixels))
    };
    Look {
        soft: style::soften(&still),
        accent: style::dominant(still.pixels.iter().copied()),
        still,
    }
}

type Loaded = Result<(Opened, Option<Look>), String>;

/// What to do once nothing unsaved is in the way.
#[derive(Clone)]
enum Next {
    /// Ask which file to open.
    Choose,
    Load(PathBuf),
    Close,
    Restart,
}

enum Dialog {
    Open,
    Save,
}

#[derive(Default)]
pub struct Editor {
    pub document: Option<Box<Document>>,
    pub transport: Transport,
    /// An effects file waiting for its picture.
    waiting: Option<Box<Waiting>>,
    canvas: Canvas,
    backdrop: Option<style::Backdrop>,
    loading: Option<Receiver<Loaded>>,
    dialog: Option<(Dialog, Receiver<Option<PathBuf>>)>,
    /// What every file dialog starts from: on Windows it knows the window to stay in front of.
    dialogs: rfd::FileDialog,
    /// The question about unsaved changes is up, and what comes after it.
    confirm: Option<Next>,
    /// What comes after the save under way.
    after_save: Option<Next>,
    closing: bool,
    /// A short message, and until when it shows.
    message: Option<(String, bool, f64)>,
    renderer: Option<Renderer>,
    /// The picture the preview texture was last drawn from.
    rendered: Option<Arc<ColorImage>>,
    /// The renderer could not start: still pictures, and no further tries.
    failed: bool,
    title: String,
    /// The maker's mark in the title bar, once loaded.
    logo: Option<egui::TextureHandle>,
    /// For threads that finish to wake the window, where no frame hands one in.
    ctx: Context,
    export: exporting::Exporter,
    setup: ffmpeg::Setup,
    update: update::Update,
    player: song::Player,
    /// The graphics driver's complaint about the preview has been passed on.
    draw_warned: bool,
    /// The AI bridge's end in the window.
    pub remote: crate::remote::Remote,
}

impl Editor {
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>) -> Self {
        style::install(&cc.egui_ctx);
        let mut editor = Self {
            backdrop: Some(style::Backdrop::new(&cc.egui_ctx)),
            ctx: cc.egui_ctx.clone(),
            ..Self::default()
        };
        editor.remote = crate::remote::Remote::start(&cc.egui_ctx);
        editor.setup = ffmpeg::Setup::start(&cc.egui_ctx);
        if cfg!(windows) {
            editor.dialogs = rfd::FileDialog::new().set_parent(cc);
            editor.update = update::Update::start(&cc.egui_ctx);
        }
        if let Some(path) = open {
            editor.load(&cc.egui_ctx, path);
        }
        editor
    }

    /// Reads a picture or effects file on another thread. Whatever is open is replaced when it
    /// has been read; ask about unsaved changes first.
    pub fn load(&mut self, ctx: &Context, path: PathBuf) {
        let waiting = self.waiting.as_deref().cloned();
        let max_side = ctx.input(|i| i.max_texture_side);
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let loaded = document::open(&path, waiting)
                .map(|opened| {
                    let look = match &opened {
                        Opened::Document(d) => Some(look(&d.picture.image, max_side)),
                        Opened::NeedsPicture(_) => None,
                    };
                    (opened, look)
                })
                .map_err(|e| {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    format!("Could not open {name}: {e:#}")
                });
            let _ = tx.send(loaded);
            ctx.request_repaint();
        });
        self.loading = Some(rx);
    }

    pub fn say(&mut self, ctx: &Context, text: String, error: bool) {
        let time = ctx.input(|i| i.time) + if error { 8.0 } else { 2.5 };
        self.message = Some((text, error, time));
    }

    fn receive(&mut self, ctx: &Context) {
        match self.loading.as_ref().map(Receiver::try_recv) {
            Some(Ok(Ok((opened, look)))) => {
                self.loading = None;
                self.show(ctx, opened, look);
            }
            Some(Ok(Err(error))) => {
                self.loading = None;
                self.say(ctx, error, true);
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.loading = None;
                self.say(ctx, "Could not open the file".into(), true);
            }
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        let answer = match &self.dialog {
            Some((_, rx)) => match rx.try_recv() {
                Ok(answer) => answer,
                Err(TryRecvError::Disconnected) => None,
                Err(TryRecvError::Empty) => return,
            },
            None => return,
        };
        let Some((kind, _)) = self.dialog.take() else {
            return;
        };
        match (kind, answer) {
            (Dialog::Open, Some(path)) => self.load(ctx, path),
            (Dialog::Save, Some(path)) => self.save_as(ctx, path),
            (_, None) => self.after_save = None,
        }
    }

    fn show(&mut self, ctx: &Context, opened: Opened, look: Option<Look>) {
        self.canvas = Canvas::default();
        self.transport.clock = 0.0;
        self.confirm = None;
        self.draw_warned = false;
        match opened {
            Opened::Document(document) => {
                self.waiting = None;
                if let Some(look) = look {
                    let options = egui::TextureOptions {
                        mipmap_mode: Some(egui::TextureFilter::Linear),
                        ..egui::TextureOptions::LINEAR
                    };
                    self.canvas.still = Some(ctx.load_texture("still", look.still, options));
                    style::apply(ctx, look.accent);
                    if let Some(backdrop) = &mut self.backdrop {
                        backdrop.show(ctx, Some(look.soft));
                    }
                }
                self.document = Some(document);
            }
            Opened::NeedsPicture(waiting) => {
                self.document = None;
                self.waiting = Some(waiting);
                if let Some(backdrop) = &mut self.backdrop {
                    backdrop.show(ctx, None);
                }
            }
        }
    }

    fn choose(&mut self, ctx: &Context, kind: Dialog) {
        if self.dialog.is_some() {
            return;
        }
        let mut dialog = self.dialogs.clone();
        dialog = match kind {
            Dialog::Open if self.waiting.is_some() => {
                dialog.add_filter("Pictures", &["png", "jpg", "jpeg", "webp"])
            }
            Dialog::Open => dialog.add_filter(
                "Pictures and effects",
                &["png", "jpg", "jpeg", "webp", "skorch", "motion"],
            ),
            Dialog::Save => {
                let name = self.document.as_ref().map(|d| d.name.as_str());
                dialog
                    .add_filter("Skorch", &["skorch"])
                    .set_file_name(format!("{}.skorch", name.unwrap_or("Untitled")))
            }
        };
        if let Some(folder) = self
            .document
            .as_ref()
            .and_then(|d| d.path.as_deref())
            .and_then(Path::parent)
        {
            dialog = dialog.set_directory(folder);
        }
        let saving = matches!(kind, Dialog::Save);
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(if saving {
                dialog.save_file()
            } else {
                dialog.pick_file()
            });
            ctx.request_repaint();
        });
        self.dialog = Some((kind, rx));
    }

    /// Saves to the file it has, or asks for one.
    fn save(&mut self, ctx: &Context, ask: bool) {
        let Some(document) = &self.document else {
            return;
        };
        match document.path.clone().filter(|_| !ask) {
            Some(path) => self.write(ctx, &path),
            None => self.choose(ctx, Dialog::Save),
        }
    }

    /// The name the save dialog gave, with its ending.
    fn save_as(&mut self, ctx: &Context, path: PathBuf) {
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("skorch"))
        {
            return self.write(ctx, &path);
        }
        let mut named = path.into_os_string();
        named.push(".skorch");
        let named = PathBuf::from(named);
        // the dialog asked about replacing the name typed, not this one
        if named.exists() {
            self.after_save = None;
            let name = named.file_name().unwrap_or_default().to_string_lossy();
            let text = format!("{name} already exists. Choose it in the list to replace it.");
            self.say(ctx, text, true);
        } else {
            self.write(ctx, &named);
        }
    }

    fn write(&mut self, ctx: &Context, path: &Path) {
        let Some(document) = &mut self.document else {
            return;
        };
        match document.save(path) {
            Ok(()) => {
                let text = format!("Saved {}.skorch", document.name);
                self.say(ctx, text, false);
                if let Some(next) = self.after_save.take() {
                    self.run(ctx, next);
                }
            }
            Err(error) => {
                self.after_save = None;
                self.say(ctx, format!("{error:#}"), true);
            }
        }
    }

    /// Does `next`, asking first if it would lose something.
    fn request(&mut self, ctx: &Context, next: Next) {
        if self.document.as_ref().is_some_and(|d| d.dirty()) {
            self.confirm = Some(next);
        } else {
            self.run(ctx, next);
        }
    }

    fn run(&mut self, ctx: &Context, next: Next) {
        match next {
            Next::Choose => self.choose(ctx, Dialog::Open),
            Next::Load(path) => self.load(ctx, path),
            Next::Close | Next::Restart => {
                if matches!(next, Next::Restart) {
                    update::relaunch_after_close();
                }
                self.closing = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    /// Dropped files and the window being closed.
    fn outside(&mut self, ctx: &Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        if let Some(path) = dropped {
            if self.waiting.is_some() && is_recipe(&path) {
                self.waiting = None;
            }
            self.request(ctx, Next::Load(path));
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            // about the export first; unsaved changes are asked about after it
            if self.exporting() && self.confirm.is_none() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.export.close_asked = true;
            } else if self.document.as_ref().is_some_and(|d| d.dirty()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.confirm = Some(Next::Close);
            }
        }
    }

    fn keys(&mut self, ctx: &Context) {
        let asking = self.confirm.is_some() || self.export.close_asked || self.setup.up();
        if asking || self.export.open {
            return;
        }
        let shift = Modifiers::COMMAND | Modifiers::SHIFT;
        let took = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        // the files, even while typing a name. Shift first: without it Ctrl+S would take it too
        if took(shift, Key::S) {
            self.save(ctx, true);
        } else if took(Modifiers::COMMAND, Key::S) {
            self.save(ctx, false);
        }
        if took(Modifiers::COMMAND, Key::O) {
            self.request(ctx, Next::Choose);
        }
        if ctx.wants_keyboard_input() {
            return;
        }
        let Some(document) = &mut self.document else {
            return;
        };
        let picture = document.picture.image.size;
        let work = &mut document.work;
        if took(shift, Key::Z) || took(Modifiers::COMMAND, Key::Y) {
            work.travel(false);
        } else if took(Modifiers::COMMAND, Key::Z) {
            work.travel(true);
        }
        if took(Modifiers::COMMAND, Key::D) {
            work.set_selection(None);
        }
        if took(Modifiers::COMMAND, Key::Num0) {
            self.canvas.view = canvas::View::WHOLE;
        }
        if took(Modifiers::COMMAND, Key::Plus) || took(Modifiers::COMMAND, Key::Equals) {
            self.canvas.zoom_by(1.25, picture);
        }
        if took(Modifiers::COMMAND, Key::Minus) {
            self.canvas.zoom_by(0.8, picture);
        }
        if took(Modifiers::NONE, Key::Space) {
            self.transport.playing = !self.transport.playing;
        }
        if took(Modifiers::NONE, Key::Escape) {
            self.canvas.picking = None;
            work.gesture = None;
        }
        if took(Modifiers::NONE, Key::Delete) {
            work.remove(work.effect);
        }
        if took(Modifiers::NONE, Key::OpenBracket) {
            work.size = (work.size / 1.2).max(0.004);
        }
        if took(Modifiers::NONE, Key::CloseBracket) {
            work.size = (work.size * 1.2).min(0.5);
        }
        let keys = [
            Key::W,
            Key::C,
            Key::B,
            Key::E,
            Key::L,
            Key::R,
            Key::O,
            Key::A,
        ];
        for (key, tool) in keys.into_iter().zip(Tool::ALL) {
            if took(Modifiers::NONE, key) {
                work.choose_tool(tool);
                self.canvas.picking = None;
                if tool == Tool::Entire {
                    work.entire(work.mode);
                    self.canvas.show_selection = true;
                }
            }
        }
    }

    fn advance(&mut self, ctx: &Context) {
        let now = ctx.input(|i| i.time);
        let passed = (now - self.transport.at).clamp(0.0, 0.1);
        self.transport.at = now;
        // with a song the clock runs along it, not round the loop
        self.song_step(ctx, passed);
        let song = self.player.secs().is_some();
        let Some(work) = self.document.as_ref().map(|d| &d.work) else {
            return;
        };
        let live = work.motion.is_live();
        if self.transport.playing && (live || song) && !self.transport.scrubbing {
            if !song {
                self.transport.clock += passed;
            }
            // egui wakes a frame early, so that is added
            let early = ctx.input(|i| i.predicted_dt);
            ctx.request_repaint_after(
                Duration::from_secs_f64(1.0 / FPS) + Duration::from_secs_f32(early),
            );
        }
        if !song {
            self.transport.clock = self.transport.clock.rem_euclid(work.loop_secs);
        }
    }

    /// Draws the preview texture with everything as the frame left it.
    fn draw(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        let Some(document) = &mut self.document else {
            return;
        };
        if self.canvas.wanted == [0, 0] || self.failed {
            return;
        }
        if self.renderer.is_none() {
            match Renderer::new(frame) {
                Ok(renderer) => self.renderer = Some(renderer),
                Err(e) => {
                    self.failed = true;
                    let text = format!("Effects can't be shown here: {e}");
                    return self.say(ctx, text, true);
                }
            }
        }
        let motion = document.shown();
        let image = &document.picture.image;
        if let Some(renderer) = &mut self.renderer {
            let moment = Moment {
                time: self.transport.clock,
                beat: self.transport.beat,
                loop_secs: Some(document.work.loop_secs),
            };
            renderer.render(frame, image, &motion, self.canvas.wanted, moment);
            let broke = renderer.failed() && !self.draw_warned;
            if !self
                .rendered
                .as_ref()
                .is_some_and(|r| Arc::ptr_eq(r, image))
            {
                self.rendered = Some(image.clone());
                ctx.request_repaint();
            }
            if broke {
                self.draw_warned = true;
                let text = "The graphics driver reported an error, so some effects may look wrong";
                self.say(ctx, text.into(), true);
            }
        }
    }

    fn title_bar(&mut self, ui: &mut Ui, window: Rect) {
        let bar = Rect::from_min_size(window.min, vec2(window.width(), TITLE_BAR));
        let mut ui = ui.new_child(UiBuilder::new().id_salt("title").max_rect(bar));
        style::move_window(&ui, bar);
        let inside = bar.shrink2(vec2(style::GAP, 0.0));
        // level with the buttons beside them
        let dots = style::window_buttons(&ui, inside.translate(vec2(0.0, 2.0)));
        let left = window.left() + 26.0;
        brand::show(&mut ui, &mut self.logo, left, bar.center().y + 2.0);
        let ctx = ui.ctx().clone();
        let name = match (&self.document, &self.waiting) {
            (Some(d), _) => d.name.clone(),
            (None, Some(w)) => w.name.clone(),
            (None, None) => "Skorch".into(),
        };
        let dirty = self.document.as_ref().is_some_and(|d| d.dirty());
        let title = if self.document.is_some() || self.waiting.is_some() {
            format!("{}{name} - Skorch", if dirty { "• " } else { "" })
        } else {
            name.clone()
        };
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        // nothing open: the wordmark says it
        let text = match (&self.document, &self.waiting) {
            (None, None) => String::new(),
            _ if dirty => format!("• {name}"),
            _ => name,
        };

        let right = Rect::from_min_max(
            pos2(inside.center().x, inside.top() + 4.0),
            pos2(inside.right() - dots - 8.0, inside.bottom()),
        );
        let mut row = ui.new_child(
            UiBuilder::new()
                .id_salt("actions")
                .max_rect(right)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        let ui = &mut row;
        ui.spacing_mut().item_spacing.x = 6.0;
        let open = self.document.is_some();
        if ui
            .add_enabled(open, egui::Button::new("Save as…"))
            .on_hover_text("Ctrl+Shift+S")
            .clicked()
        {
            self.save(&ctx, true);
        }
        let save = egui::Button::new("Save").fill(if dirty {
            style::accent(ui).gamma_multiply(0.75)
        } else {
            style::white(0x16)
        });
        if ui.add_enabled(open, save).on_hover_text("Ctrl+S").clicked() {
            self.save(&ctx, false);
        }
        if ui.button("Open…").on_hover_text("Ctrl+O").clicked() {
            self.request(&ctx, Next::Choose);
        }
        ui.add_space(8.0);
        if self.document.is_some() && top_slot(ui, &self.export_state()) && !self.lacks(&["ffmpeg"])
        {
            self.open_export();
        }
        self.remote.button(ui);
        if let Some(document) = &mut self.document {
            ui.add_space(8.0);
            let work = &mut document.work;
            ui.add_enabled_ui(work.can_redo(), |ui| {
                if icons::button(ui, Icon::Redo, 30.0, false, "Redo", "Redo (Ctrl+Shift+Z)")
                    .clicked()
                {
                    work.travel(false);
                }
            });
            ui.add_enabled_ui(work.can_undo(), |ui| {
                let hint = match work.undo_name() {
                    "" => "Undo (Ctrl+Z)".into(),
                    step => format!("Undo {step} (Ctrl+Z)"),
                };
                if icons::button(ui, Icon::Undo, 30.0, false, "Undo", &hint).clicked() {
                    work.travel(true);
                }
            });
        }
        // the name, in the middle of the window, moved aside where the buttons need the room
        let end = ui.min_rect().left() - 12.0;
        let half = (end - bar.center().x).clamp(65.0, 210.0);
        let center = pos2(bar.center().x.min(end - half), bar.center().y + 2.0);
        let middle = Rect::from_center_size(center, vec2(2.0 * half, 20.0));
        ui.new_child(UiBuilder::new().max_rect(middle).layout(
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
        ))
        .add(
            egui::Label::new(style::title(&text, 13.5))
                .truncate()
                .sense(Sense::empty()),
        );
    }

    /// The panes around the picture.
    fn panes(&mut self, ui: &mut Ui, window: Rect) {
        let Some(backdrop) = &self.backdrop else {
            return;
        };
        let Some(document) = &mut self.document else {
            return;
        };
        let g = style::GAP;
        let body = Rect::from_min_max(
            pos2(window.left() + g, window.top() + TITLE_BAR),
            window.max - vec2(g, g),
        );
        let (left, right) = if window.width() < 1150.0 {
            (212.0, 272.0)
        } else {
            (236.0, 312.0)
        };
        let upper = body.with_max_y(body.bottom() - BOTTOM_BAR - g);
        let tools = upper.with_max_x(upper.left() + left);
        let effects = upper.with_min_x(upper.right() - right);
        let canvas = upper
            .with_min_x(tools.right() + g)
            .with_max_x(effects.left() - g);
        let bottom = body.with_min_y(body.bottom() - BOTTOM_BAR);
        for card in [tools, canvas, effects] {
            backdrop.glass(ui.painter(), window, card, style::PANEL_RADIUS);
        }
        backdrop.glass(ui.painter(), window, bottom, (BOTTOM_BAR / 2.0) as u8);

        let loading = self.loading.is_some();
        let pane = |ui: &mut Ui, salt: &str, card: Rect| {
            let inner = card.shrink(14.0);
            let mut child = ui.new_child(UiBuilder::new().id_salt(salt).max_rect(inner));
            child.set_clip_rect(card.shrink(2.0));
            if loading {
                child.disable();
            }
            child
        };
        panels::tools(
            &mut pane(ui, "tools", tools),
            &mut document.work,
            &mut self.canvas,
        );
        panels::effects(
            &mut pane(ui, "effects", effects),
            &mut document.work,
            &mut self.canvas,
            document.song.is_some(),
        );
        let live = self
            .renderer
            .as_ref()
            .filter(|_| {
                self.rendered
                    .as_ref()
                    .is_some_and(|r| Arc::ptr_eq(r, &document.picture.image))
            })
            .map(Renderer::id);
        let area = canvas.shrink(14.0);
        self.canvas.show(ui, area, document, live);
        let mut bar = ui.new_child(
            UiBuilder::new()
                .id_salt("transport")
                .max_rect(bottom.shrink2(vec2(11.0, 6.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        if loading {
            bar.disable();
        }
        let action = panels::transport(
            &mut bar,
            &mut document.work,
            &mut self.canvas,
            &mut self.transport,
            &mut self.player,
        );
        if let Some(action) = action {
            self.song_action(action);
        }
    }

    /// Nothing open yet, or an effects file without its picture.
    fn welcome(&mut self, ui: &mut Ui, window: Rect) {
        let Some(backdrop) = &self.backdrop else {
            return;
        };
        let card = Rect::from_center_size(window.center(), vec2(460.0, 370.0));
        backdrop.glass(ui.painter(), window, card, 30);
        let ctx = ui.ctx().clone();
        let mut ui = ui.new_child(
            UiBuilder::new()
                .id_salt("welcome")
                .max_rect(card.shrink(30.0))
                .layout(egui::Layout::top_down(egui::Align::Center)),
        );
        let ui = &mut ui;
        ui.add_space(8.0);
        let (mark, _) = ui.allocate_exact_size(vec2(88.0, 88.0), Sense::hover());
        let accent = style::accent(ui);
        ui.painter()
            .circle_filled(mark.center(), 44.0, accent.gamma_multiply(0.22));
        ui.painter().circle_stroke(
            mark.center(),
            44.0,
            egui::Stroke::new(1.0_f32, accent.gamma_multiply(0.6)),
        );
        icons::paint(ui.painter(), Icon::Picture, mark.center(), style::TEXT, 2.8);
        ui.add_space(14.0);
        if self.loading.is_some() {
            ui.label(style::title("Opening…", 22.0));
            ui.add_space(12.0);
            ui.add(egui::Spinner::new().size(28.0));
            return;
        }
        let (title, line, button) = match &self.waiting {
            Some(waiting) => (
                "Now its picture",
                format!(
                    "“{}” has effects but no picture. Drop the one it was made for.",
                    waiting.name
                ),
                "Choose picture…",
            ),
            None => (
                "Drop a picture here",
                "and give it moving light, weather and fog".to_owned(),
                "Open…",
            ),
        };
        ui.label(style::title(title, 22.0));
        ui.add_space(2.0);
        ui.add(
            egui::Label::new(RichText::new(line).color(style::DIM).size(13.5))
                .wrap()
                .halign(egui::Align::Center),
        );
        ui.add_space(14.0);
        let button = egui::Button::new(style::title(button, 14.0))
            .fill(accent.gamma_multiply(0.8))
            .min_size(vec2(170.0, 40.0));
        if ui.add(button).on_hover_text("Ctrl+O").clicked() {
            self.choose(&ctx, Dialog::Open);
        }
        ui.add_space(8.0);
        if self.waiting.is_some() {
            if ui.button("Cancel").clicked() {
                self.waiting = None;
            }
        } else {
            ui.label(style::dim("PNG, JPEG, WebP, .skorch or .motion"));
        }
    }

    /// The question about unsaved changes, the last message and the sign for a drop.
    fn over(&mut self, ctx: &Context, window: Rect) {
        if self.close_question(ctx) {
            // at once, not only when the window goes: the unsaved question may come first
            self.cancel_export();
            self.request(ctx, Next::Close);
        }
        if let Some(next) = self.confirm.clone() {
            let name = self
                .document
                .as_ref()
                .map_or("Untitled", |d| d.name.as_str());
            let mut answer = None;
            let modal = egui::Modal::new(egui::Id::new("unsaved"))
                .frame(egui::Frame::popup(&ctx.style()).inner_margin(22.0))
                .show(ctx, |ui| {
                    ui.set_width(360.0);
                    ui.add(
                        egui::Label::new(style::title(&format!("Save changes to “{name}”?"), 17.0))
                            .wrap(),
                    );
                    ui.label(style::dim("Without saving, they are lost."));
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        let accent = style::accent(ui).gamma_multiply(0.8);
                        let discard = RichText::new("Don't save").color(style::DANGER);
                        if ui
                            .add_sized([110.0, 34.0], egui::Button::new(discard))
                            .clicked()
                        {
                            answer = Some(Some(false));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_sized([110.0, 34.0], egui::Button::new("Save").fill(accent))
                                .clicked()
                            {
                                answer = Some(Some(true));
                            }
                            if ui
                                .add_sized([90.0, 34.0], egui::Button::new("Cancel"))
                                .clicked()
                            {
                                answer = Some(None);
                            }
                        });
                    });
                });
            if modal.should_close() {
                answer = Some(None);
            }
            match answer {
                Some(Some(true)) => {
                    self.confirm = None;
                    self.after_save = Some(next);
                    self.save(ctx, false);
                }
                Some(Some(false)) => {
                    self.confirm = None;
                    self.run(ctx, next);
                }
                Some(None) => self.confirm = None,
                None => {}
            }
        }
        let now = ctx.input(|i| i.time);
        if let Some((text, error, until)) = &self.message {
            if now >= *until {
                self.message = None;
            } else {
                let color = if *error { style::DANGER } else { style::TEXT };
                egui::Area::new(egui::Id::new("message"))
                    .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -BOTTOM_BAR - 30.0))
                    .order(egui::Order::Tooltip)
                    .interactable(false)
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style())
                            .inner_margin(egui::Margin::symmetric(18, 10))
                            .show(ui, |ui| {
                                ui.set_max_width((window.width() - 120.0).min(560.0));
                                ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                            });
                    });
                ctx.request_repaint_after(Duration::from_secs_f64(until - now));
            }
        }
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let p = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("drop"),
            ));
            let inside = window.shrink(18.0);
            p.rect_filled(window, style::WINDOW_RADIUS, Color32::from_black_alpha(150));
            let accent = ctx.style().visuals.hyperlink_color;
            p.rect_stroke(
                inside,
                style::WINDOW_RADIUS,
                egui::Stroke::new(2.0_f32, accent),
                egui::StrokeKind::Inside,
            );
            p.text(
                window.center(),
                egui::Align2::CENTER_CENTER,
                "Let go to open",
                style::display(24.0),
                style::TEXT,
            );
        }
    }
}

/// What the AI bridge needs besides the public state.
impl Editor {
    /// A file is being read.
    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    /// The question about unsaved changes is up.
    pub fn asking(&self) -> bool {
        self.confirm.is_some()
    }

    /// The effects file that has no picture yet.
    pub fn waiting_name(&self) -> Option<&str> {
        self.waiting.as_ref().map(|w| w.name.as_str())
    }

    /// Opens on this thread, for a caller that has to answer with how it went.
    pub fn open_now(&mut self, ctx: &Context, path: &Path) -> anyhow::Result<()> {
        let max_side = ctx.input(|i| i.max_texture_side);
        let opened = document::open(path, self.waiting.as_deref().cloned())?;
        let look = match &opened {
            Opened::Document(d) => Some(look(&d.picture.image, max_side)),
            Opened::NeedsPicture(_) => None,
        };
        self.show(ctx, opened, look);
        Ok(())
    }
}

/// The export button, which shows how far a hidden export is. True when pressed.
fn top_slot(ui: &mut Ui, state: &ExportState) -> bool {
    let text = match state {
        ExportState::Running { done, frames, .. } => {
            format!(
                "Exporting {}%",
                u64::from(*done) * 100 / u64::from((*frames).max(1))
            )
        }
        _ => "Export…".into(),
    };
    let button = egui::Button::new(text)
        .fill(style::accent(ui).gamma_multiply(0.75))
        .min_size(vec2(82.0, 0.0));
    ui.add(button)
        .on_hover_text("Save it as a video or GIF")
        .clicked()
}

impl eframe::App for Editor {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.receive(ctx);
        self.export_step(ctx, frame);
        crate::remote::serve(self, ctx, frame);
        self.outside(ctx);
        self.keys(ctx);
        self.advance(ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let window = ui.max_rect();
                let radius = if style::maximized(ui.ctx()) {
                    0
                } else {
                    style::WINDOW_RADIUS
                };
                if let Some(backdrop) = &self.backdrop {
                    backdrop.paint(ui.painter(), window, radius);
                }
                self.title_bar(ui, window);
                if self.document.is_some() {
                    self.panes(ui, window);
                } else {
                    self.welcome(ui, window);
                }
                self.export_panel(ui.ctx());
                self.over(ui.ctx(), window);
                self.setup_card(ui.ctx());
                self.update_notice(ui.ctx());
            });
        style::resize_edges(ctx);
        // one undo step per drag, and per name typed
        if !ctx.input(|i| i.pointer.any_down())
            && !ctx.wants_keyboard_input()
            && let Some(document) = &mut self.document
        {
            document.work.commit();
        }
        self.draw(ctx, frame);
    }

    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        style::release_after_grab(ctx, raw);
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.remote.stop();
        self.cancel_export();
        self.setup.stop();
        self.update.stop();
        self.player.stop();
        if let Some(mut renderer) = self.renderer.take() {
            renderer.destroy();
        }
    }
}
