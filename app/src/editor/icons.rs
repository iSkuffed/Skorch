//! Line icons painted with egui, in a square of 16 around a centre.
use eframe::egui::{
    self, Color32, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2, vec2,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Wand,
    Color,
    Brush,
    Eraser,
    Lasso,
    Rectangle,
    Ellipse,
    Entire,
    Play,
    Pause,
    Undo,
    Redo,
    Up,
    Down,
    Close,
    Compare,
    Picture,
    Sound,
    Muted,
}

pub fn paint(p: &Painter, icon: Icon, c: Pos2, color: Color32, scale: f32) {
    let stroke = Stroke::new(1.4 * scale.max(1.0).sqrt(), color);
    let at = |(x, y): (f32, f32)| c + vec2(x, y) * scale;
    let line = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().copied().map(at).collect(),
            stroke,
        ));
    };
    let closed = |points: &[(f32, f32)]| {
        p.add(Shape::closed_line(
            points.iter().copied().map(at).collect(),
            stroke,
        ));
    };
    // points around an oval, from one part of a turn to another
    let oval = |(x, y): (f32, f32), (rx, ry): (f32, f32), from: f32, to: f32| {
        (0..=24)
            .map(|i| {
                let turn = std::f32::consts::TAU * egui::lerp(from..=to, i as f32 / 24.0);
                (x + rx * turn.cos(), y + ry * turn.sin())
            })
            .collect::<Vec<_>>()
    };
    let dashed = |points: Vec<(f32, f32)>| {
        let points: Vec<_> = points.into_iter().map(at).collect();
        p.extend(Shape::dashed_line(
            &points,
            stroke,
            2.8 * scale,
            2.0 * scale,
        ));
    };
    let solid = |points: &[(f32, f32)]| {
        p.add(Shape::convex_polygon(
            points.iter().copied().map(at).collect(),
            color,
            Stroke::NONE,
        ));
    };
    match icon {
        Icon::Wand => {
            line(&[(-6.5, 6.5), (0.8, -0.8)]);
            for (x, y, r) in [(4.2, -4.2, 2.7), (-3.5, -4.0, 1.6), (5.2, 3.2, 1.6)] {
                line(&[(x - r, y), (x + r, y)]);
                line(&[(x, y - r), (x, y + r)]);
            }
        }
        Icon::Color => {
            // a drop: most of a circle, closed by its tip
            let mut drop = oval((0.0, 2.2), (4.6, 4.6), -0.07, 0.57);
            drop.push((0.0, -7.0));
            closed(&drop);
            line(&oval((0.0, 2.2), (2.2, 2.2), 0.05, 0.25));
        }
        Icon::Brush => {
            line(&[(6.5, -6.5), (-0.5, 0.5)]);
            closed(&[
                (-0.5, 0.5),
                (1.0, 3.5),
                (-1.5, 6.0),
                (-6.5, 6.5),
                (-5.0, 4.5),
                (-4.5, 1.5),
                (-2.5, -0.2),
            ]);
        }
        Icon::Eraser => {
            closed(&[
                (-6.5, 2.0),
                (1.5, -6.0),
                (6.5, -1.0),
                (-1.0, 6.5),
                (-2.0, 6.5),
            ]);
            line(&[(-2.5, -2.0), (2.5, 3.0)]);
            line(&[(-1.0, 6.5), (6.5, 6.5)]);
        }
        Icon::Lasso => {
            closed(&oval((0.5, -2.0), (6.5, 4.4), 0.0, 1.0));
            line(&[(-3.5, 1.4), (-5.0, 3.2), (-3.2, 4.6), (-4.4, 7.0)]);
        }
        Icon::Rectangle => dashed(vec![
            (-6.5, -5.0),
            (6.5, -5.0),
            (6.5, 5.0),
            (-6.5, 5.0),
            (-6.5, -5.0),
        ]),
        Icon::Ellipse => dashed(oval((0.0, 0.0), (6.8, 5.4), 0.0, 1.0)),
        Icon::Entire | Icon::Picture => {
            closed(&[(-6.5, -6.0), (6.5, -6.0), (6.5, 6.0), (-6.5, 6.0)]);
            line(&[
                (-6.5, 3.5),
                (-2.5, -0.5),
                (0.5, 2.5),
                (2.5, 0.5),
                (6.5, 4.0),
            ]);
            p.circle_filled(at((2.8, -2.6)), 1.3 * scale, color);
        }
        Icon::Sound | Icon::Muted => {
            closed(&[
                (-6.5, -2.5),
                (-3.5, -2.5),
                (0.0, -6.0),
                (0.0, 6.0),
                (-3.5, 2.5),
                (-6.5, 2.5),
            ]);
            if icon == Icon::Sound {
                line(&oval((0.0, 0.0), (3.2, 3.2), -0.13, 0.13));
                line(&oval((0.0, 0.0), (6.4, 6.4), -0.13, 0.13));
            } else {
                line(&[(2.5, -2.5), (7.0, 2.5)]);
                line(&[(2.5, 2.5), (7.0, -2.5)]);
            }
        }
        Icon::Play => solid(&[(-3.5, -6.0), (6.0, 0.0), (-3.5, 6.0)]),
        Icon::Pause => {
            for x in [-3.2, 3.2] {
                p.rect_filled(
                    Rect::from_center_size(at((x, 0.0)), vec2(3.2, 12.0) * scale),
                    1.0,
                    color,
                );
            }
        }
        Icon::Undo | Icon::Redo => {
            let flip = if icon == Icon::Undo { 1.0 } else { -1.0 };
            let mut points = vec![(-5.5 * flip, -1.5)];
            points.extend(
                oval((0.0, 1.0), (5.5, 4.5), 0.62, 1.12)
                    .into_iter()
                    .map(|(x, y)| (x * flip, y)),
            );
            line(&points[1..]);
            line(&[
                (-6.2 * flip, -4.5),
                (-5.2 * flip, -0.8),
                (-1.4 * flip, -1.8),
            ]);
        }
        Icon::Up => line(&[(-4.0, 2.0), (0.0, -2.5), (4.0, 2.0)]),
        Icon::Down => line(&[(-4.0, -2.0), (0.0, 2.5), (4.0, -2.0)]),
        Icon::Close => {
            line(&[(-3.5, -3.5), (3.5, 3.5)]);
            line(&[(-3.5, 3.5), (3.5, -3.5)]);
        }
        Icon::Compare => {
            closed(&[(-6.5, -5.5), (6.5, -5.5), (6.5, 5.5), (-6.5, 5.5)]);
            line(&[(0.0, -7.5), (0.0, 7.5)]);
            p.rect_filled(
                Rect::from_min_max(at((-6.0, -5.0)), at((0.0, 5.0))),
                0.0,
                color.gamma_multiply(0.45),
            );
        }
    }
}

/// A round button with an icon. `name` is what a screen reader says, `hint` shows on hover.
pub fn button(
    ui: &mut Ui,
    icon: Icon,
    side: f32,
    chosen: bool,
    name: &str,
    hint: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, chosen, name)
    });
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let radius = side / 2.0;
        let accent = crate::style::accent(ui);
        let hot = enabled && (response.hovered() || response.has_focus());
        if chosen {
            p.circle_filled(rect.center(), radius, accent.gamma_multiply(0.75));
        } else if hot {
            p.circle_filled(rect.center(), radius, crate::style::white(0x22));
        }
        let color = if !enabled {
            crate::style::white(0x40)
        } else if response.is_pointer_button_down_on() {
            accent
        } else {
            crate::style::TEXT
        };
        paint(p, icon, rect.center(), color, (side / 36.0).clamp(1.0, 1.2));
    }
    if hint.is_empty() {
        response
    } else {
        response.on_hover_text(hint).on_disabled_hover_text(hint)
    }
}
