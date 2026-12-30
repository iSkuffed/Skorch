//! Shows a `.skorch` file live in any egui rectangle, filling it ("cover" fit). Where OpenGL can't
//! draw the effects it shows the still picture instead. Nothing here panics on a bad file.
//!
//! ```ignore
//! let mut player = Player::open(Path::new("background.skorch"))?;
//! // every frame, before anything that goes on top of it:
//! player.show(ui, frame, ui.max_rect());
//! // and in `eframe::App::on_exit`:
//! player.destroy();
//! ```
use eframe::egui;
use skorch_engine::{
    draw::{Moment, Renderer},
    project::Project,
    recipe::{Filters, Motion},
};
use std::{path::Path, sync::Arc, time::Duration};

pub struct Player {
    /// The recipe with its filters already made into masks.
    motion: Motion,
    loop_secs: f64,
    picture: Arc<egui::ColorImage>,
    renderer: Option<Renderer>,
    /// Why there is only the still picture.
    still: Option<String>,
    texture: Option<egui::TextureHandle>,
    started: Option<f64>,
    /// The most pixels the effects are drawn at, on the long side. Lower it for a slow computer.
    pub max_side: u32,
}

impl Player {
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::new(Project::load(path).map_err(|e| format!("{e:#}"))?)
    }

    pub fn new(project: Project) -> Result<Self, String> {
        let picture = project.picture.ok_or("the file has no picture in it")?;
        let mut motion = project.motion;
        if motion.effects.iter().any(|e| e.on && e.filter.is_some()) {
            let palette = picture.palette(motion.mask_size);
            motion = Filters::default().apply(&motion, &palette);
        }
        Ok(Self {
            motion,
            loop_secs: project.loop_secs,
            picture: picture.image,
            renderer: None,
            still: None,
            texture: None,
            started: None,
            max_side: 2560,
        })
    }

    /// The picture's size, for a window of its shape.
    pub fn picture_size(&self) -> [usize; 2] {
        self.picture.size
    }

    /// Show only the still picture from now on.
    pub fn stop(&mut self) {
        self.fall_back("asked to".into());
    }

    /// Why the still picture is shown instead of the effects, if it is.
    pub fn still_because(&self) -> Option<&str> {
        self.still.as_deref()
    }

    fn fall_back(&mut self, why: String) {
        self.destroy();
        self.still = Some(why);
    }

    /// Give the graphics memory back. `show` takes it again if it is called after.
    pub fn destroy(&mut self) {
        if let Some(mut renderer) = self.renderer.take() {
            renderer.destroy();
        }
    }

    /// Paint into `rect`, cropping what doesn't fit its shape. Takes no space from `ui`.
    pub fn show(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame, rect: egui::Rect) {
        if !(rect.is_finite() && rect.width() >= 1.0 && rect.height() >= 1.0)
            || !ui.is_rect_visible(rect)
        {
            return;
        }
        let ctx = ui.ctx().clone();
        let id = match self.live(&ctx, frame, rect) {
            Some(id) => id,
            None => self.still_texture(&ctx),
        };
        let [w, h] = self.picture.size.map(|v| v.max(1) as f32);
        ui.painter_at(rect)
            .image(id, rect, cover(rect.size(), [w, h]), egui::Color32::WHITE);
    }

    fn live(
        &mut self,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
        rect: egui::Rect,
    ) -> Option<egui::TextureId> {
        if self.still.is_some() || !self.motion.is_live() {
            return None;
        }
        if self.renderer.is_none() {
            match Renderer::new(frame) {
                Ok(renderer) => self.renderer = Some(renderer),
                Err(why) => {
                    self.fall_back(why);
                    return None;
                }
            }
        }
        let now = ctx.input(|i| i.time);
        let time = now - *self.started.get_or_insert(now);
        let [w, h] = self.picture.size.map(|v| v.max(1) as f32);
        // as many pixels as the rectangle shows of the picture, at the picture's shape
        let scale = (rect.width() / w).max(rect.height() / h) * ctx.pixels_per_point();
        let scale = scale.min(self.max_side.max(1) as f32 / w.max(h));
        let size = [w, h].map(|v| ((v * scale).round() as u32).max(1));
        let moment = Moment {
            time,
            beat: 0.0,
            loop_secs: Some(self.loop_secs),
        };
        let renderer = self.renderer.as_mut()?;
        let id = renderer.render(frame, &self.picture, &self.motion, size, moment);
        if renderer.failed() {
            self.fall_back("the graphics card reported an error".into());
            return None;
        }
        ctx.request_repaint_after(Duration::from_secs_f64(1.0 / 60.0));
        Some(id)
    }

    /// The picture as it is, made small enough for egui to hold.
    fn still_texture(&mut self, ctx: &egui::Context) -> egui::TextureId {
        if let Some(texture) = &self.texture {
            return texture.id();
        }
        let most = ctx.input(|i| i.max_texture_side).max(1);
        let [w, h] = self.picture.size;
        let image = if w.max(h) <= most {
            self.picture.clone()
        } else {
            let [tw, th] = [w, h].map(|v| (v * most / w.max(h)).max(1));
            let bytes: Vec<u8> = self
                .picture
                .pixels
                .iter()
                .flat_map(|c| c.to_array())
                .collect();
            let small = image::RgbaImage::from_raw(w as u32, h as u32, bytes).map(|full| {
                let filter = image::imageops::FilterType::Triangle;
                image::imageops::resize(&full, tw as u32, th as u32, filter)
            });
            Arc::new(match small {
                Some(small) => egui::ColorImage::from_rgba_premultiplied([tw, th], &small),
                None => egui::ColorImage::filled([1, 1], egui::Color32::BLACK),
            })
        };
        let texture = ctx.load_texture("skorch-still", image, egui::TextureOptions::LINEAR);
        let id = texture.id();
        self.texture = Some(texture);
        id
    }
}

/// The part of a picture that fills a rectangle of another shape, as texture coordinates.
fn cover(rect: egui::Vec2, [w, h]: [f32; 2]) -> egui::Rect {
    let narrower = (rect.x / rect.y) / (w / h);
    let shown = egui::vec2(narrower.min(1.0), (1.0 / narrower).min(1.0));
    egui::Rect::from_center_size(egui::pos2(0.5, 0.5), shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_fills_and_crops_the_middle() {
        let uv = cover(egui::vec2(100.0, 100.0), [200.0, 100.0]);
        assert_eq!(
            (uv.min.x, uv.max.x, uv.min.y, uv.max.y),
            (0.25, 0.75, 0.0, 1.0)
        );
        let uv = cover(egui::vec2(400.0, 100.0), [200.0, 100.0]);
        assert_eq!(
            (uv.min.x, uv.max.x, uv.min.y, uv.max.y),
            (0.0, 1.0, 0.25, 0.75)
        );
    }

    #[test]
    fn a_bad_file_is_an_error() {
        let dir = std::env::temp_dir().join(format!("skorch-player-{}", std::process::id()));
        std::fs::write(&dir, b"not a project").unwrap();
        assert!(Player::open(&dir).is_err());
        std::fs::remove_file(&dir).unwrap();
        assert!(Player::open(&dir).is_err());
        assert!(Player::new(Project::default()).is_err());
    }
}
