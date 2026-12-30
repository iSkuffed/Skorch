//! `skorch-player file.skorch [--still]`: a window with the picture moving in it.
use eframe::egui;
use skorch_player::Player;
use std::{path::PathBuf, process::ExitCode};

struct App(Player);

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(egui::Color32::BLACK))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                self.0.show(ui, frame, rect);
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.0.destroy();
    }
}

fn main() -> ExitCode {
    let mut file = None;
    let mut still = false;
    for arg in std::env::args_os().skip(1) {
        if arg == "--still" {
            still = true;
        } else if file.is_none() {
            file = Some(PathBuf::from(arg));
        } else {
            file = None;
            break;
        }
    }
    let Some(file) = file else {
        eprintln!("usage: skorch-player file.skorch [--still]");
        return ExitCode::from(2);
    };
    let mut player = match Player::open(&file) {
        Ok(player) => player,
        Err(why) => {
            eprintln!("skorch-player: {}: {why}", file.display());
            return ExitCode::FAILURE;
        }
    };
    if still {
        player.stop();
    }
    let [w, h] = player.picture_size().map(|v| v as f32);
    let scale = 960.0 / w.max(h);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([(w * scale).max(200.0), (h * scale).max(200.0)]),
        ..Default::default()
    };
    let run = eframe::run_native(
        "Skorch player",
        options,
        Box::new(|_| Ok(Box::new(App(player)))),
    );
    match run {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("skorch-player: {why}");
            ExitCode::FAILURE
        }
    }
}
