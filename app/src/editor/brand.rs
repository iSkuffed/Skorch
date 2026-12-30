//! The top left: the maker's mark, then the app's name, "Skrch" with a small living flame for the o.
use crate::style;
use eframe::egui::{
    self, Color32, ColorImage, CursorIcon, Mesh, OpenUrl, Painter, Pos2, Rect, Sense, Shape,
    Stroke, TextureFilter, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};
use std::{f32::consts::PI, time::Duration};

const HOME: &str = "https://github.com/iSkuffed";
const LOGO_HEIGHT: f32 = 19.0;
const EMBERS: u32 = 8;

/// Draws it all from `left`, level with `middle`.
pub fn show(ui: &mut Ui, logo: &mut Option<TextureHandle>, left: f32, middle: f32) {
    let logo = logo.get_or_insert_with(|| {
        let image = image::load_from_memory(include_bytes!("../../assets/sk-logo.png"))
            .expect("the bundled logo")
            .to_rgba8();
        let size = [image.width() as usize, image.height() as usize];
        let options = TextureOptions {
            mipmap_mode: Some(TextureFilter::Linear),
            ..TextureOptions::LINEAR
        };
        let image = ColorImage::from_rgba_unmultiplied(size, &image);
        ui.ctx().load_texture("sk-logo", image, options)
    });
    let width = LOGO_HEIGHT * logo.aspect_ratio();
    let centre = pos2(left + width / 2.0, middle);
    let hit = Rect::from_center_size(centre, Vec2::splat(30.0));
    let response = ui
        .interact(hit, ui.id().with("github"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("iSkuffed on GitHub");
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Link, true, "iSkuffed on GitHub")
    });
    let tint = if response.hovered() || response.has_focus() {
        Color32::from_rgb(242, 151, 79)
    } else {
        style::white(0xbf)
    };
    let rect = Rect::from_center_size(centre, vec2(width, LOGO_HEIGHT));
    style::textured(ui.painter(), rect, 0, logo.id(), style::WHOLE_UV, tint);
    if response.clicked() {
        ui.ctx().open_url(OpenUrl::new_tab(HOME));
    }

    let divider = left + width + 11.0;
    ui.painter().vline(
        divider,
        middle - 9.0..=middle + 9.0,
        Stroke::new(1.0_f32, style::white(0x24)),
    );

    let left = divider + 11.0;
    let p = ui.painter();
    let [sk, rch] =
        ["Sk", "rch"].map(|t| p.layout_no_wrap(t.into(), style::display(22.0), style::TEXT));
    let ink = |galley: &egui::Galley, i: usize| -galley.rows[0].glyphs[i].uv_rect.offset.y;
    let (cap, x_height) = (ink(&sk, 0), ink(&rch, 0));
    // the capitals' middle sits on `middle`
    let row = &sk.rows[0];
    let drop = row.pos.y + row.glyphs[0].pos.y;
    let top = (middle + cap / 2.0 - drop).round();
    let baseline = top + drop;

    // as wide as an o, and its tip as high as a capital
    let size = vec2(x_height * 1.05, cap * 1.06);
    let foot = pos2(left + sk.size().x + 0.8 + size.x / 2.0, baseline + 0.4);
    let after = foot.x + size.x / 2.0 + 0.3;
    p.galley(pos2(left, top), sk, style::TEXT);
    p.galley(pos2(after, top), rch, style::TEXT);

    // it burns on the spot: quick small flickers in its height, and licks that climb its sides
    let t = ui.input(|i| i.time);
    let wave = |rate: f64, shift: f64| (t * rate + shift).sin() as f32;
    let flicker = 0.5 * wave(7.3, 0.0) + 0.3 * wave(11.9, 1.7) + 0.2 * wave(19.1, 0.5);
    let climb = (t * 8.0).rem_euclid(std::f64::consts::TAU) as f32;
    embers(ui.painter(), foot, size, t);
    flame(
        ui.painter(),
        foot,
        vec2(size.x, size.y * (1.0 + 0.07 * flicker)),
        climb,
        [
            Color32::from_rgb(255, 179, 71),
            Color32::from_rgb(255, 122, 60),
        ],
    );
    let cream = Color32::from_rgb(255, 241, 207);
    flame(
        ui.painter(),
        foot - vec2(0.0, 1.6),
        vec2(size.x * 0.5, size.y * (0.5 - 0.06 * flicker)),
        climb + 1.0,
        [cream, cream],
    );

    // the flame moves only while someone may be looking
    if ui.input(|i| i.focused) {
        // egui wakes a frame early, so that is added: playback's own requests stay the sooner
        let early = ui.input(|i| i.predicted_dt);
        ui.ctx()
            .request_repaint_after(Duration::from_millis(40) + Duration::from_secs_f32(early));
    }
}

/// Sparks that leave the flame, rise, cool and go out, each a little different every time.
fn embers(p: &Painter, foot: Pos2, size: Vec2, t: f64) {
    for i in 0..EMBERS {
        let i = f64::from(i);
        let lives = t / (1.1 + 0.17 * i) + 0.37 * i;
        let age = lives.fract() as f32;
        // the same few random numbers for as long as this one lives
        let random = |k: f64| {
            let x = (lives.floor() * 12.9898 + i * 78.233 + k * 37.719).sin() * 43758.5453;
            x.rem_euclid(1.0) as f32
        };
        let rise = age * (9.0 + 6.0 * random(0.0));
        let drift = (random(1.0) - 0.4) * 9.0 * age + (age * 7.0 + 6.0 * random(2.0)).sin() * 0.8;
        let from = foot + vec2((random(3.0) - 0.5) * size.x * 0.5, -0.72 * size.y);
        let colour = Color32::from_rgb(255, 214, 120)
            .lerp_to_gamma(Color32::from_rgb(255, 122, 48), age)
            .gamma_multiply((2.2 * (1.0 - age)).min(1.0));
        let radius = egui::lerp(0.8..=1.25, random(4.0)) * (1.0 - 0.35 * age);
        p.circle_filled(from + vec2(drift, -rise), radius, colour);
    }
}

/// A teardrop standing on `foot`, its tip bent in a gentle S. `climb` is where the ripple up its sides is.
/// `colours` run from the bottom to the top.
fn flame(p: &Painter, foot: Pos2, size: Vec2, climb: f32, colours: [Color32; 2]) {
    const STEPS: usize = 24;
    // the widest sin(a) * sin(a/2)^1.5 gets
    const WIDEST: f32 = 0.7055;
    let side = |i: usize, way: f32| {
        let a = PI * i as f32 / STEPS as f32;
        let up = (1.0 + a.cos()) / 2.0;
        // only the upper part bends, so the foot stays put
        let u = ((up - 0.35) / 0.65).max(0.0);
        let bend = 0.26 * u * u * (2.6 * u - 1.6) + 0.06 * up * (up * 6.0 - climb).sin();
        let half = a.sin() * (a / 2.0).sin().powf(1.5) / WIDEST / 2.0;
        foot + vec2((way * half + bend) * size.x, -up * size.y)
    };
    // clockwise from the tip: down the right, up the left
    let outline: Vec<Pos2> = (0..=STEPS)
        .map(|i| side(i, 1.0))
        .chain((1..STEPS).rev().map(|i| side(i, -1.0)))
        .collect();
    let n = outline.len();
    let pixel = 1.0 / p.ctx().pixels_per_point();
    let mut mesh = Mesh::default();
    // meshes are not smoothed, so the edge fades out over a pixel: two vertices a point
    for (i, &at) in outline.iter().enumerate() {
        let along = outline[(i + 1) % n] - outline[(i + n - 1) % n];
        let out = vec2(along.y, -along.x).normalized() * pixel / 2.0;
        let up = ((foot.y - at.y) / size.y).clamp(0.0, 1.0);
        mesh.colored_vertex(at - out, colours[0].lerp_to_gamma(colours[1], up));
        mesh.colored_vertex(at + out, Color32::TRANSPARENT);
    }
    let inner = |i: usize| 2 * (i % n) as u32;
    for i in 0..n {
        let (a, b) = (inner(i), inner(i + 1));
        mesh.add_triangle(a, a + 1, b + 1);
        mesh.add_triangle(a, b + 1, b);
    }
    // the inside, in rows from one side to the other
    for i in 0..STEPS {
        let (right, left) = ([inner(i), inner(i + 1)], [inner(n - i), inner(n - i - 1)]);
        mesh.add_triangle(left[0], right[0], right[1]);
        mesh.add_triangle(left[0], right[1], left[1]);
    }
    p.add(Shape::mesh(mesh));
}
