//! The picture with its effects, where the tools are used: zoom, pan and the selection over it.
use super::{document::Document, work::Tool};
use crate::style;
use eframe::egui::{
    self, Color32, CursorIcon, PointerButton, Pos2, Rect, Sense, Shape, Stroke, TextureHandle,
    TextureId, TextureOptions, Vec2, pos2, vec2,
};
use std::sync::Arc;

/// How far the preview zooms in.
pub const MAX_ZOOM: f32 = 16.0;
/// The most pixels a side the preview is drawn at.
const MAX_RENDER: f32 = 2048.0;

/// The part of the picture the canvas shows.
#[derive(Clone, Copy)]
pub struct View {
    pub zoom: f32,
    /// The point of the picture, in shares of it, at the middle of the canvas.
    center: Vec2,
}

/// The size of a picture of `aspect` (width over height) fitted into `area`.
fn fit(area: Vec2, aspect: f32) -> Vec2 {
    if area.x / area.y > aspect {
        vec2(area.y * aspect, area.y)
    } else {
        vec2(area.x, area.x / aspect)
    }
}

impl View {
    pub const WHOLE: Self = Self {
        zoom: 1.0,
        center: Vec2::splat(0.5),
    };

    /// Where the entire picture is, some of it outside `area` when zoomed in. An axis that fits
    /// is centred; one that doesn't never shows a gap.
    pub fn cover(&self, area: Rect, aspect: f32) -> Rect {
        let size = fit(area.size(), aspect) * self.zoom;
        let within = |center: f32, area: f32, size: f32| {
            if size <= area {
                0.5
            } else {
                center.clamp(area / 2.0 / size, 1.0 - area / 2.0 / size)
            }
        };
        let center = vec2(
            within(self.center.x, area.width(), size.x),
            within(self.center.y, area.height(), size.y),
        );
        Rect::from_min_size(area.center() - center * size, size)
    }

    /// Keeps what is shown, so that the next move starts there.
    fn settle(&mut self, area: Rect, aspect: f32) {
        let cover = self.cover(area, aspect);
        self.center = (area.center() - cover.min) / cover.size();
    }

    /// Zooms around a point of the canvas, which stays where it is.
    pub fn zoom(&mut self, at: Pos2, factor: f32, area: Rect, aspect: f32) {
        let cover = self.cover(area, aspect);
        let point = (at - cover.min) / cover.size();
        self.zoom = (self.zoom * factor).clamp(1.0, MAX_ZOOM);
        self.center = point - (at - area.center()) / (fit(area.size(), aspect) * self.zoom);
        self.settle(area, aspect);
    }

    pub fn drag(&mut self, by: Vec2, area: Rect, aspect: f32) {
        self.settle(area, aspect);
        self.center -= by / (fit(area.size(), aspect) * self.zoom);
        self.settle(area, aspect);
    }
}

/// The selection as a picture to lay over the other: a tint, and round it a line in black and
/// white dashes, which shows on anything. The line is `line` mask pixels thick.
fn overlay(shaped: &[u8], [w, h]: [usize; 2], line: usize) -> egui::ColorImage {
    let inside =
        |x: usize, y: usize| x < w && y < h && shaped.get(y * w + x).is_some_and(|v| *v > 127);
    let pixels = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let edge = inside(x, y)
                && !(inside(x.wrapping_sub(line), y)
                    && inside(x + line, y)
                    && inside(x, y.wrapping_sub(line))
                    && inside(x, y + line));
            if edge {
                if ((x + y) / (3 * line + 1)).is_multiple_of(2) {
                    Color32::WHITE
                } else {
                    Color32::BLACK
                }
            } else {
                let cover = shaped.get(i).copied().unwrap_or(0);
                Color32::from_rgba_unmultiplied(0, 170, 255, (u16::from(cover) * 90 / 255) as u8)
            }
        })
        .collect();
    egui::ColorImage::new([w, h], pixels)
}

pub struct Canvas {
    pub view: View,
    pub show_selection: bool,
    /// The eyedropper is in hand, and whether it is pressed.
    pub picking: Option<bool>,
    /// The picture is shown as it was.
    pub compare: bool,
    /// The picture as it is, without effects.
    pub still: Option<TextureHandle>,
    /// The size in pixels the preview is wanted at.
    pub wanted: [u32; 2],
    /// The selection's picture, and the area it was made from and its line.
    overlay: Option<(Arc<Vec<u8>>, usize, TextureHandle)>,
    /// Where the canvas was last drawn.
    area: Rect,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            view: View::WHOLE,
            show_selection: true,
            picking: None,
            compare: false,
            still: None,
            wanted: [0, 0],
            overlay: None,
            area: Rect::ZERO,
        }
    }
}

impl Canvas {
    /// Zooms around the middle, for the keys and the zoom button.
    pub fn zoom_by(&mut self, factor: f32, picture: [usize; 2]) {
        if self.area.is_positive() {
            let aspect = picture[0] as f32 / picture[1] as f32;
            self.view
                .zoom(self.area.center(), factor, self.area, aspect);
        }
    }

    /// Draws into `area` and lets the tool in hand work there. `live` is the picture with its
    /// effects.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        area: Rect,
        document: &mut Document,
        live: Option<TextureId>,
    ) {
        let ctx = ui.ctx().clone();
        self.area = area;
        // Windows shrinks a minimised window until the panels leave no room, or less than none
        if !area.is_positive() {
            return;
        }
        let response = ui.interact(area, ui.id().with("canvas"), Sense::click_and_drag());
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Picture"));
        let [w, h] = document.picture.image.size;
        let aspect = w as f32 / h as f32;
        if response.contains_pointer()
            && let Some(at) = ui.input(|i| i.pointer.hover_pos())
        {
            let (factor, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta));
            if factor != 1.0 {
                self.view.zoom(at, factor, area, aspect);
            }
            if scroll != Vec2::ZERO {
                self.view.drag(scroll, area, aspect);
            }
        }
        if response.dragged_by(PointerButton::Middle) {
            self.view.drag(response.drag_delta(), area, aspect);
            ctx.set_cursor_icon(CursorIcon::Grabbing);
        }
        let cover = self.view.cover(area, aspect);
        let visible = cover.intersect(area);
        let work = &mut document.work;
        let to_picture = |p: Pos2| {
            // what is dragged past the canvas's edge stops at what can be seen
            let at = (visible.clamp(p) - cover.min) / cover.size();
            [at.x, at.y].map(|v| v.clamp(0.0, 1.0))
        };
        let to_screen = |p: [f32; 2]| cover.min + vec2(p[0], p[1]) * cover.size();

        // not left to egui's click and drag: a brush has to paint as soon as it is pressed
        let (pressed, down, pointer) = ui.input(|i| {
            let p = &i.pointer;
            (p.primary_pressed(), p.primary_down(), p.interact_pos())
        });
        if pressed
            && (response.is_pointer_button_down_on() || response.clicked())
            && let Some(at) = response.interact_pointer_pos().or(pointer)
        {
            // a click beside the picture picks no color
            let takes_a_point =
                self.picking.is_some() || matches!(work.tool, Tool::Wand | Tool::Color);
            if !takes_a_point || visible.contains(at) {
                if self.picking.is_some() {
                    self.picking = Some(true);
                } else {
                    let keys = ui.input(|i| i.modifiers);
                    work.press(to_picture(at), keys);
                }
                // a press on the picture should show what it selected
                self.show_selection = true;
            }
        }
        if let Some(at) = pointer {
            if self.picking == Some(true) {
                work.pick(to_picture(at));
            }
            work.drag(to_picture(at));
        }
        if !down {
            work.release();
            if self.picking == Some(true) {
                self.picking = None;
            }
        }

        let painter = ui.painter().with_clip_rect(area);
        let uv = Rect::from_min_max(
            ((visible.min - cover.min) / cover.size()).to_pos2(),
            ((visible.max - cover.min) / cover.size()).to_pos2(),
        );
        let shadow = egui::Shadow {
            offset: [0, 6],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(110),
        };
        ui.painter()
            .add(shadow.as_shape(visible, egui::CornerRadius::same(8)));
        let put = |id: TextureId| style::textured(&painter, visible, 8, id, uv, Color32::WHITE);
        if let Some(shown) = live
            .filter(|_| !self.compare)
            .or_else(|| self.still.as_ref().map(TextureHandle::id))
        {
            put(shown);
        }

        // the size the preview is wanted at: what is seen, but never more than the picture has
        let pixels = cover.size() * ctx.pixels_per_point();
        let long = pixels.x.max(pixels.y);
        let cap = MAX_RENDER.min(w.max(h) as f32);
        let scale = (cap / long).min(1.0);
        self.wanted = [pixels.x, pixels.y].map(|v| (v * scale).round().max(1.0) as u32);

        // an effect kept to a color shows where that is, unless another area is being selected
        let shown = document.shown();
        let work = &document.work;
        let filtered = work
            .motion
            .effects
            .get(work.effect)
            .filter(|e| e.filter.is_some() && e.mask == work.selection)
            .and_then(|_| shown.effects.get(work.effect)?.mask)
            .and_then(|id| shown.mask(id));
        let selected = filtered
            .or_else(|| work.motion.mask(work.selection?))
            .filter(|_| self.show_selection && !self.compare);
        if let Some(mask) = selected {
            let size = work.motion.mask_size;
            // as thick on the screen at any zoom
            let line = (1.6 * size[0] as f32 / cover.width()).round().max(1.0) as usize;
            let stale = !matches!(&self.overlay, Some((from, had, _))
                if Arc::ptr_eq(from, &mask.shaped) && *had == line);
            if stale && mask.shaped.len() == size[0] * size[1] {
                let picture = overlay(&mask.shaped, size, line);
                let texture = ctx.load_texture("selection", picture, TextureOptions::LINEAR);
                self.overlay = Some((mask.shaped.clone(), line, texture));
            }
            if let Some((_, _, texture)) = &self.overlay {
                put(texture.id());
            }
        }

        // lines in white on black, which show on anything
        let strokes = [
            Stroke::new(3.5_f32, Color32::from_black_alpha(200)),
            Stroke::new(1.5_f32, Color32::WHITE),
        ];
        if let Some(gesture) = work.gesture.as_ref().filter(|g| g.outlines()) {
            let mut line: Vec<Pos2> = gesture.points.iter().map(|p| to_screen(*p)).collect();
            let ends = line.first().copied().zip(line.last().copied());
            match (work.tool, ends) {
                (Tool::Rectangle, Some((a, b))) => {
                    line = vec![a, pos2(b.x, a.y), b, pos2(a.x, b.y), a];
                }
                (Tool::Ellipse, Some((a, b))) => {
                    let (centre, radius) = (a + (b - a) / 2.0, (b - a) / 2.0);
                    line = (0..=64)
                        .map(|i| {
                            let (sin, cos) = (i as f32 / 64.0 * std::f32::consts::TAU).sin_cos();
                            centre + vec2(cos * radius.x, sin * radius.y)
                        })
                        .collect();
                }
                _ => {}
            }
            for stroke in strokes {
                painter.add(Shape::line(line.clone(), stroke));
            }
        }
        if (response.hovered() || response.dragged_by(PointerButton::Primary))
            && let Some(at) = response.hover_pos().or(response.interact_pointer_pos())
        {
            if self.picking.is_some() {
                ctx.set_cursor_icon(CursorIcon::Crosshair);
                // the color it would take, beside the pointer
                if let Some([r, g, b]) = work.palette.at(work.pixel(to_picture(at))) {
                    let to = |edge: f32, by: f32| if edge > 40.0 { by } else { -by };
                    let spot =
                        at + vec2(to(area.right() - at.x, 22.0), -to(at.y - area.top(), 22.0));
                    painter.circle_filled(spot, 13.0, Color32::from_rgb(r, g, b));
                    for stroke in strokes {
                        painter.circle_stroke(spot, 13.0, stroke);
                    }
                }
            } else if work.tool.paints() {
                ctx.set_cursor_icon(CursorIcon::None);
                let radius = (work.size / 2.0 * cover.width().min(cover.height())).max(2.0);
                for stroke in strokes {
                    painter.circle_stroke(at, radius, stroke);
                }
            } else {
                ctx.set_cursor_icon(CursorIcon::Crosshair);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_too_small_for_the_canvas_draws_nothing() {
        use crate::editor::document::{Opened, open};
        let folder = tempfile::tempdir().unwrap();
        let png = folder.path().join("wide.png");
        image::RgbImage::new(160, 90).save(&png).unwrap();
        let Opened::Document(mut document) = open(&png, None).unwrap() else {
            panic!("a picture is a document");
        };
        let ctx = egui::Context::default();
        for size in [vec2(-400.0, -150.0), vec2(0.0, 0.0), vec2(0.0, 300.0)] {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let area = Rect::from_min_size(pos2(10.0, 10.0), size);
                    Canvas::default().show(ui, area, &mut document, None);
                });
            });
        }
    }

    #[test]
    fn zooming_keeps_the_spot_under_the_mouse() {
        let area = Rect::from_min_size(pos2(20.0, 30.0), vec2(600.0, 500.0));
        for aspect in [2.0, 0.5, 1.0] {
            let under = |view: &View, at: Pos2| {
                let cover = view.cover(area, aspect);
                (at - cover.min) / cover.size()
            };
            let mut view = View::WHOLE;
            // the whole picture fits, centred
            let cover = view.cover(area, aspect);
            assert!(area.expand(0.01).contains_rect(cover));
            assert!((cover.center() - area.center()).length() < 1e-3);
            assert!((cover.aspect_ratio() - aspect).abs() < 1e-4);
            // once it is larger than the canvas both ways, the spot stays put
            view.zoom(area.center(), 4.0, area, aspect);
            let at = pos2(400.0, 200.0);
            for _ in 0..3 {
                let before = under(&view, at);
                view.zoom(at, 1.3, area, aspect);
                assert!((under(&view, at) - before).length() < 1e-4);
            }
            // dragging moves the picture with the mouse, and no further than its edge
            let before = under(&view, at);
            view.drag(vec2(30.0, 20.0), area, aspect);
            assert!((under(&view, at + vec2(30.0, 20.0)) - before).length() < 1e-4);
            view.drag(vec2(-99999.0, 99999.0), area, aspect);
            assert!(view.cover(area, aspect).expand(0.01).contains_rect(area));
            view.zoom(at, 1000.0, area, aspect);
            assert_eq!(view.zoom, MAX_ZOOM);
            view.zoom(at, 0.0001, area, aspect);
            assert!((view.cover(area, aspect).center() - area.center()).length() < 1e-3);
        }
    }

    #[test]
    fn the_selection_is_outlined_in_black_and_white() {
        let size = [200, 100];
        let shaped = skorch_engine::recipe::rectangle(size, [0.25, 0.25], [0.75, 0.75]);
        let picture = overlay(&shaped, size, 2);
        let pixel = |x: usize, y: usize| picture.pixels[y * size[0] + x];
        let line: Vec<_> = (50..150).map(|x| pixel(x, 25)).collect();
        assert!(line.contains(&Color32::WHITE) && line.contains(&Color32::BLACK));
        assert!(pixel(100, 50).a() > 0 && pixel(100, 50).a() < 255);
        assert_eq!(pixel(10, 10), Color32::TRANSPARENT);
    }
}
