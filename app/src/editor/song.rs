//! The song that goes with the picture: read for its bass and length, played with the preview, and
//! added, muted or removed in the bottom bar. Which song it is lives in [`Document::song`].
//!
//! [`Document::song`]: super::document::Document::song
use super::{Editor, Transport, icons, icons::Icon};
use crate::{audio, style};
use eframe::egui::{self, Context, RichText, Ui, vec2};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
};

/// How wide the song's name is in the bar, whatever it is.
const NAME_WIDTH: f32 = 132.0;

#[derive(Default)]
pub(super) struct Player {
    /// The file that was read, or is being read.
    path: Option<PathBuf>,
    loading: Option<Receiver<Result<audio::Song, String>>>,
    song: Option<audio::Song>,
    /// The file is not there, or is not a song.
    problem: Option<&'static str>,
    pub muted: bool,
    playback: audio::Playback,
    sounding: bool,
    /// The sound would not play, so time runs without it until the next pause or seek.
    silent: bool,
    /// Where the clock was left, to tell a seek from playing on.
    at: f64,
    dialog: Option<Receiver<Option<PathBuf>>>,
}

pub(super) enum Action {
    Choose,
    Remove,
}

impl Player {
    /// The song's length, once it has been read.
    pub fn secs(&self) -> Option<f64> {
        self.song.as_ref().map(|s| s.secs).filter(|s| *s > 0.0)
    }

    pub fn stop(&mut self) {
        self.playback.stop();
        self.sounding = false;
    }

    /// Has the song read again, as if it were another one.
    pub fn forget(&mut self) {
        self.path = None;
    }

    /// Reads the document's song when it is another one. Returns what to tell the user.
    fn follow(&mut self, ctx: &Context, path: Option<&PathBuf>) -> Option<String> {
        if self.path.as_ref() != path {
            self.stop();
            (self.song, self.loading, self.problem) = (None, None, None);
            self.silent = false;
            self.path = path.cloned();
            let path = self.path.clone()?;
            if !path.is_file() {
                self.problem = Some("Song not found");
                return Some(missing(&path));
            }
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(audio::analyse(&path).map_err(|e| format!("{e:#}")));
                ctx.request_repaint();
            });
            self.loading = Some(rx);
            return None;
        }
        let answer = match self.loading.as_ref()?.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("the reader stopped".into()),
        };
        self.loading = None;
        match answer {
            Ok(song) => {
                self.song = Some(song);
                // from the start, with the song
                self.at = -1.0;
                None
            }
            Err(e) => {
                self.problem = Some("Can't read song");
                let name = file_name(self.path.as_deref()?);
                Some(format!("Could not read {name} as a song: {e}"))
            }
        }
    }

    /// Moves the clock along the song, keeps the sound with it and sets the beat.
    fn drive(&mut self, transport: &mut Transport, passed: f64) -> Option<String> {
        let (secs, Some(path)) = (self.secs()?, self.path.clone()) else {
            return None;
        };
        if self.at < 0.0 {
            (transport.clock, self.at) = (0.0, 0.0);
        }
        let mut told = None;
        let sought = (transport.clock - self.at).abs() > 0.05;
        if sought || !transport.playing {
            self.silent = false;
        }
        let run = transport.playing && !transport.scrubbing;
        transport.clock = transport.clock.clamp(0.0, secs);
        if run && !self.muted && !self.silent {
            if !self.sounding || sought {
                match self.playback.play(&path, transport.clock) {
                    Ok(()) => self.sounding = true,
                    Err(e) => {
                        self.silent = true;
                        told = Some(format!("The song can't be played here: {e:#}"));
                    }
                }
            } else {
                match self.playback.position() {
                    Some(at) if at < secs => transport.clock = at,
                    // over: round to the start
                    Some(_) => {
                        self.stop();
                        transport.clock = 0.0;
                    }
                    None => {
                        self.sounding = false;
                        if transport.clock + 1.0 < secs {
                            self.silent = true;
                            told = Some("The song can't be played here".into());
                        } else {
                            transport.clock = 0.0;
                        }
                    }
                }
            }
        } else {
            if self.sounding {
                self.stop();
            }
            if run {
                transport.clock = (transport.clock + passed).rem_euclid(secs);
            }
        }
        self.at = transport.clock;
        // the same numbers an export draws with
        let song = self.song.as_ref()?;
        transport.beat = audio::beats(&song.bass, transport.clock, 30, 1)
            .first()
            .copied()
            .unwrap_or(0.0);
        told
    }
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

pub(super) fn missing(path: &Path) -> String {
    let name = file_name(path);
    format!("Can't find the song {name}. If it was moved, add it again; or remove it.")
}

/// Seconds as `m:ss`.
pub(super) fn minutes(secs: f64) -> String {
    let secs = secs.max(0.0) as u64;
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The song's controls. Laid out from the right, as the bar is there.
pub(super) fn slot(ui: &mut Ui, player: &mut Player) -> Option<Action> {
    let mut action = None;
    let Some(path) = player.path.clone() else {
        let button = egui::Button::new("+ Add song");
        if ui
            .add_sized([NAME_WIDTH, 30.0], button)
            .on_hover_text("Effects can move with its beat, and exports can have its sound")
            .clicked()
        {
            action = Some(Action::Choose);
        }
        return action;
    };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let hint = "Remove the song";
        if icons::button(ui, Icon::Close, 26.0, false, "Remove song", hint).clicked() {
            action = Some(Action::Remove);
        }
        let (icon, name) = if player.muted {
            (Icon::Muted, "Unmute")
        } else {
            (Icon::Sound, "Mute")
        };
        if icons::button(ui, icon, 30.0, player.muted, name, name).clicked() {
            player.muted = !player.muted;
        }
        ui.add_space(4.0);
        let text = match player.problem {
            Some(problem) => RichText::new(problem).color(style::DANGER).size(12.5),
            None if player.loading.is_some() => style::dim("Reading song…"),
            None => RichText::new(file_name(&path)).size(12.5),
        };
        let (rect, _) = ui.allocate_exact_size(vec2(NAME_WIDTH, 30.0), egui::Sense::hover());
        let mut inside = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let label = egui::Button::new(text).frame(false).truncate();
        let hint = format!("{}\nPress to choose another", path.display());
        if inside.add(label).on_hover_text(hint).clicked() {
            action = Some(Action::Choose);
        }
    });
    action
}

impl Editor {
    /// Gives the open picture a song, or takes it away. Nothing happens with no picture open.
    pub fn set_song(&mut self, path: Option<PathBuf>) {
        let Some(document) = &mut self.document else {
            return;
        };
        document.song = path.map(|p| std::path::absolute(&p).unwrap_or(p));
        self.ctx.request_repaint();
    }

    pub(super) fn song_action(&mut self, action: Action) {
        match action {
            Action::Remove => self.set_song(None),
            Action::Choose if self.player.dialog.is_none() => {
                // one to read the song, the other to play it
                if self.lacks(&["ffmpeg", "ffplay"]) {
                    return;
                }
                let mut dialog = rfd::FileDialog::new().set_title("Add song").add_filter(
                    "Songs",
                    &["mp3", "flac", "ogg", "opus", "m4a", "aac", "wav"],
                );
                let folder = self.document.as_ref().and_then(|d| d.song.as_deref());
                if let Some(folder) = folder.and_then(Path::parent).filter(|f| f.is_dir()) {
                    dialog = dialog.set_directory(folder);
                }
                let (tx, rx) = mpsc::channel();
                let ctx = self.ctx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(dialog.pick_file());
                    ctx.request_repaint();
                });
                self.player.dialog = Some(rx);
            }
            Action::Choose => {}
        }
    }

    /// Once a frame, before the clock moves: the dialog's answer and the document's song.
    pub(super) fn song_step(&mut self, ctx: &Context, passed: f64) {
        match self.player.dialog.as_ref().map(Receiver::try_recv) {
            Some(Ok(Some(path))) => {
                self.player.dialog = None;
                self.set_song(Some(path));
            }
            Some(Ok(None) | Err(TryRecvError::Disconnected)) => self.player.dialog = None,
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        let path = self.document.as_ref().and_then(|d| d.song.as_ref());
        if let Some(problem) = self.player.follow(ctx, path) {
            self.say(ctx, problem, true);
        }
        if let Some(problem) = self.player.drive(&mut self.transport, passed) {
            self.say(ctx, problem, true);
        }
        if self.player.secs().is_none() {
            self.transport.beat = 0.0;
        }
    }
}

/// What the AI bridge needs of the song.
impl Editor {
    /// Its length once it has been read, and why it can't be.
    pub fn song_info(&self) -> (Option<f64>, Option<&'static str>) {
        // the one just set may not have been looked at yet
        if self.document.as_ref().and_then(|d| d.song.as_ref()) != self.player.path.as_ref() {
            return (None, None);
        }
        (self.player.secs(), self.player.problem)
    }

    /// The beat `time` seconds into the song, 0 without one.
    pub fn beat_at(&self, time: f64) -> f32 {
        self.player
            .song
            .as_ref()
            .and_then(|s| audio::beats(&s.bass, time, 30, 1).first().copied())
            .unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(secs: f64) -> Player {
        Player {
            path: Some("/no/such.wav".into()),
            song: Some(audio::Song {
                bass: vec![1.0; (secs * 30.0) as usize],
                secs,
            }),
            muted: true,
            at: -1.0,
            ..Player::default()
        }
    }

    #[test]
    fn the_clock_covers_the_song_and_follows_its_bass() {
        let mut player = player(10.0);
        let mut transport = Transport {
            clock: 4.0,
            ..Transport::default()
        };
        // a song just read starts at its start
        player.drive(&mut transport, 0.1);
        assert!((transport.clock - 0.1).abs() < 1e-9);
        transport.clock = 9.95;
        player.drive(&mut transport, 0.1);
        assert!((transport.clock - 0.05).abs() < 1e-9, "round to the start");
        transport.playing = false;
        transport.clock = 5.0;
        player.drive(&mut transport, 0.1);
        assert_eq!(transport.clock, 5.0);
        assert!(transport.beat > 0.9);
    }

    #[test]
    fn a_missing_song_is_said_once() {
        let ctx = Context::default();
        let mut player = Player::default();
        let path = PathBuf::from("/no/such/tune.mp3");
        let said = player.follow(&ctx, Some(&path)).unwrap();
        assert!(said.contains("tune.mp3"));
        assert!(player.follow(&ctx, Some(&path)).is_none() && player.secs().is_none());
        assert!(player.follow(&ctx, None).is_none() && player.problem.is_none());
        assert_eq!(minutes(75.4), "1:15");
    }
}
