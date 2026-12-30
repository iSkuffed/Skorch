//! Liquid glass, the only look: the picture blurred and dimmed fills the window, and panes of
//! frosted glass float over it. Ported from Skratch's `style.rs` and `liquid-glass.toml`.
//! Everything is painted with egui primitives; the only bundled assets are the Inter faces.
use eframe::egui::{
    self, Align2, Color32, ColorImage, Context, CornerRadius, CursorIcon, FontFamily, FontId, Mesh,
    Painter, PointerButton, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Ui, Vec2, ViewportCommand, ecolor::HsvaGamma as Hsva,
    epaint::RectShape, pos2, vec2, viewport::ResizeDirection,
};

pub const TEXT: Color32 = Color32::from_rgb(245, 245, 247);
pub const DIM: Color32 = Color32::from_rgb(161, 161, 170);
/// Menus and dialogs: solid, so they read over anything.
pub const POPUP: Color32 = Color32::from_rgb(37, 37, 43);
/// For deleting things and for errors.
pub const DANGER: Color32 = Color32::from_rgb(255, 105, 97);
/// The system blue, for pictures with no colour to follow.
const BLUE: Color32 = Color32::from_rgb(10, 132, 255);

pub const WINDOW_RADIUS: u8 = 22;
pub const PANEL_RADIUS: u8 = 22;
/// The space between panes, and between them and the window's edge.
pub const GAP: f32 = 12.0;

const BLUR: f32 = 9.0;
const SATURATION: f32 = 1.6;
const DIM_BACKDROP: f32 = 0.62;

pub fn white(alpha: u8) -> Color32 {
    Color32::from_white_alpha(alpha)
}

fn display_family() -> FontFamily {
    FontFamily::Name("display".into())
}

/// The semibold face.
pub fn display(size: f32) -> FontId {
    FontId::new(size, display_family())
}

pub fn title(text: &str, size: f32) -> RichText {
    RichText::new(text).font(display(size)).color(TEXT)
}

pub fn dim(text: impl Into<String>) -> RichText {
    RichText::new(text).color(DIM).size(12.5)
}

/// The accent follows the picture's hue and is kept for controls.
pub fn accent(ui: &Ui) -> Color32 {
    ui.visuals().hyperlink_color
}

pub fn install(ctx: &Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut display = fonts.families[&FontFamily::Proportional].clone();
    for (key, data) in [
        (
            "inter",
            &include_bytes!("../assets/fonts/Inter-Regular.ttf")[..],
        ),
        (
            "inter-semibold",
            &include_bytes!("../assets/fonts/Inter-SemiBold.ttf")[..],
        ),
    ] {
        fonts
            .font_data
            .insert(key.into(), egui::FontData::from_static(data).into());
    }
    if let Some(body) = fonts.families.get_mut(&FontFamily::Proportional) {
        body.insert(0, "inter".into());
    }
    display.insert(0, "inter-semibold".into());
    fonts.families.insert(display_family(), display);
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    // Ctrl+plus and minus zoom the picture, not the interface
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    apply(ctx, BLUE);
}

pub fn apply(ctx: &Context, accent: Color32) {
    let mut style = (*ctx.style()).clone();
    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = Color32::TRANSPARENT;
    v.window_fill = POPUP;
    v.window_stroke = Stroke::new(1.0_f32, white(0x24));
    v.window_corner_radius = CornerRadius::same(18);
    v.menu_corner_radius = CornerRadius::same(14);
    v.extreme_bg_color = Color32::from_black_alpha(0x38);
    v.text_edit_bg_color = Some(Color32::from_black_alpha(0x38));
    v.hyperlink_color = accent;
    v.error_fg_color = DANGER;
    v.selection.bg_fill = accent.gamma_multiply(0.55);
    v.selection.stroke = Stroke::new(1.0_f32, TEXT);
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    let w = &mut v.widgets;
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(229, 229, 234));
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, white(0x18));
    for state in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        state.corner_radius = CornerRadius::same(99);
    }
    w.inactive.weak_bg_fill = white(0x16);
    w.inactive.bg_fill = white(0x22);
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.hovered.weak_bg_fill = white(0x2a);
    w.hovered.bg_fill = white(0x40);
    w.hovered.bg_stroke = Stroke::new(1.0_f32, accent.gamma_multiply(0.6));
    w.hovered.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);
    w.active.weak_bg_fill = accent.gamma_multiply(0.7);
    w.active.bg_fill = accent;
    w.active.bg_stroke = Stroke::NONE;
    w.active.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);
    w.open.weak_bg_fill = w.hovered.weak_bg_fill;
    let s = &mut style.spacing;
    s.item_spacing = vec2(8.0, 8.0);
    s.button_padding = vec2(12.0, 5.0);
    s.interact_size.y = 28.0;
    s.slider_rail_height = 5.0;
    s.menu_margin = egui::Margin::same(8);
    s.combo_height = 400.0;
    // the bar floats in the margin every scroll area leaves for it, so nothing moves
    s.scroll = egui::style::ScrollStyle::floating();
    s.scroll.floating_allocated_width = 0.0;
    s.scroll.bar_width = 8.0;
    style.interaction.selectable_labels = false;
    style.text_styles = [
        (egui::TextStyle::Small, FontId::proportional(11.5)),
        (egui::TextStyle::Body, FontId::proportional(13.5)),
        (egui::TextStyle::Button, FontId::proportional(13.5)),
        (egui::TextStyle::Monospace, FontId::monospace(12.5)),
        (egui::TextStyle::Heading, display(20.0)),
    ]
    .into();
    ctx.set_style(style);
}

/// The one way to make a vertical scroll area. Its width is fixed to the space it is given, and
/// the bar floats beside it (see [`scrolled`]), so content never shifts.
#[allow(clippy::disallowed_methods)]
pub fn scroll() -> egui::ScrollArea {
    egui::ScrollArea::vertical().auto_shrink([false, false])
}

/// How far into the pane's padding a scroll bar reaches.
const GUTTER: f32 = 10.0;

/// A scroll area filling the rest of `ui`, with its content as wide as what is above it and the
/// bar beside that, in the padding.
pub fn scrolled(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    let room = ui.available_rect_before_wrap();
    let width = room.width();
    let wide = room.with_max_x(room.right() + GUTTER);
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(wide));
    child.set_clip_rect(wide.intersect(ui.clip_rect().expand2(vec2(GUTTER, 0.0))));
    scroll()
        .id_salt(id)
        .max_height(room.height())
        .show(&mut child, |ui| {
            ui.set_width(width);
            add(ui);
        });
    ui.advance_cursor_after_rect(room);
}

/// A bright colour standing for a picture: saturation-weighted average, pulled into a readable
/// range.
pub fn dominant(pixels: impl Iterator<Item = Color32>) -> Color32 {
    let (mut sum, mut weight) = ([0.0_f32; 3], 0.0_f32);
    for px in pixels.step_by(7) {
        let hsv = Hsva::from(px);
        let w = hsv.s * hsv.v * hsv.v + 0.001;
        for (total, channel) in sum.iter_mut().zip([px.r(), px.g(), px.b()]) {
            *total += channel as f32 * w;
        }
        weight += w;
    }
    if weight <= 0.0 {
        return BLUE;
    }
    let [r, g, b] = sum.map(|c| (c / weight) as u8);
    let mut hsv = Hsva::from(Color32::from_rgb(r, g, b));
    if hsv.s < 0.15 {
        return BLUE; // a grey picture has no hue worth following
    }
    hsv.s = hsv.s.clamp(0.45, 0.85);
    // white text sits on it
    hsv.v = hsv.v.clamp(0.7, 0.9);
    hsv.into()
}

/// A picture shrunk, blurred and made more colourful, to stretch over the window. Blurring a
/// 64 px copy is quick and, with linear filtering, looks like a much bigger blur.
pub fn soften(picture: &ColorImage) -> ColorImage {
    let [w, h] = picture.size;
    let scale = 64.0 / w.max(h) as f32;
    let [sw, sh] = [w, h].map(|v| ((v as f32 * scale).round() as usize).max(1));
    // the average of a few points in each cell is plenty under this much blur
    let small = image::RgbaImage::from_fn(sw as u32, sh as u32, |x, y| {
        let mut sum = [0u32; 4];
        for j in 0..4 {
            for i in 0..4 {
                let px = (x as usize * 4 + i) * w / (sw * 4);
                let py = (y as usize * 4 + j) * h / (sh * 4);
                for (total, c) in sum.iter_mut().zip(picture.pixels[py * w + px].to_array()) {
                    *total += u32::from(c);
                }
            }
        }
        image::Rgba(sum.map(|v| (v / 16) as u8))
    });
    let mut small = image::imageops::blur(&small, BLUR * 0.5);
    for px in small.pixels_mut() {
        let [r, g, b, _] = px.0.map(f32::from);
        let grey = 0.299 * r + 0.587 * g + 0.114 * b;
        for (out, c) in px.0.iter_mut().zip([r, g, b]) {
            *out = (grey + (c - grey) * SATURATION).round().clamp(0.0, 255.0) as u8;
        }
        px.0[3] = 255;
    }
    ColorImage::from_rgba_unmultiplied([sw, sh], small.as_raw())
}

/// The part of a `size` picture that covers `rect` without stretching, in texture coordinates.
fn cover_uv(size: Vec2, rect: Rect) -> Rect {
    let scale = (rect.width() / size.x).max(rect.height() / size.y);
    let seen = rect.size() / scale / size;
    Rect::from_center_size(pos2(0.5, 0.5), seen)
}

pub const WHOLE_UV: Rect = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));

/// A texture over `rect` with round corners.
pub fn textured(p: &Painter, rect: Rect, radius: u8, id: egui::TextureId, uv: Rect, tint: Color32) {
    p.add(RectShape::filled(rect, CornerRadius::same(radius), tint).with_texture(id, uv));
}

/// What fills the window behind the panes.
pub struct Backdrop {
    gradient: TextureHandle,
    grain: TextureHandle,
    picture: Option<TextureHandle>,
    previous: Option<TextureHandle>,
    since: f64,
}

impl Backdrop {
    pub fn new(ctx: &Context) -> Self {
        let stops = [
            Color32::from_rgb(29, 43, 77),
            Color32::from_rgb(20, 16, 38),
            Color32::from_rgb(11, 11, 16),
        ];
        const ROWS: usize = 64;
        let pixels = (0..ROWS)
            .map(|row| {
                let at = row as f32 / (ROWS - 1) as f32 * (stops.len() - 1) as f32;
                let (i, t) = (at.floor() as usize, at.fract());
                stops[i].lerp_to_gamma(stops[(i + 1).min(stops.len() - 1)], t)
            })
            .collect();
        let gradient = ctx.load_texture(
            "backdrop-gradient",
            ColorImage::new([1, ROWS], pixels),
            TextureOptions::LINEAR,
        );
        Self {
            gradient,
            grain: grain_texture(ctx),
            picture: None,
            previous: None,
            since: 0.0,
        }
    }

    /// Shows a picture already [`soften`]ed, fading over from the last one.
    pub fn show(&mut self, ctx: &Context, softened: Option<ColorImage>) {
        self.previous = self.picture.take();
        self.picture = softened.map(|i| ctx.load_texture("backdrop", i, TextureOptions::LINEAR));
        self.since = ctx.input(|i| i.time);
    }

    /// The part of the window's picture that lies under `rect`, painted there.
    fn under(&self, p: &Painter, window: Rect, rect: Rect, radius: u8) {
        let part = |full: Rect| {
            let at = |q: Pos2| {
                let f = (q - window.min) / window.size();
                full.min + f * full.size()
            };
            Rect::from_min_max(at(rect.min), at(rect.max))
        };
        textured(
            p,
            rect,
            radius,
            self.gradient.id(),
            part(WHOLE_UV),
            Color32::WHITE,
        );
        let fade = ((p.ctx().input(|i| i.time) - self.since) / 0.6).clamp(0.0, 1.0) as f32;
        if fade < 1.0 {
            p.ctx().request_repaint();
        }
        let under = if self.picture.is_some() {
            1.0
        } else {
            1.0 - fade
        };
        let mut covered = 0.0_f32;
        for (texture, alpha) in [(&self.previous, under), (&self.picture, fade)] {
            let Some(texture) = texture else { continue };
            if alpha <= 0.0 {
                continue;
            }
            let uv = part(cover_uv(texture.size_vec2(), window));
            textured(
                p,
                rect,
                radius,
                texture.id(),
                uv,
                Color32::WHITE.gamma_multiply(alpha),
            );
            covered = covered.max(alpha);
        }
        if covered > 0.0 {
            p.rect_filled(
                rect,
                radius,
                Color32::from_black_alpha(alpha(DIM_BACKDROP * covered)),
            );
        }
    }

    /// The whole window behind the panes.
    pub fn paint(&self, p: &Painter, window: Rect, radius: u8) {
        self.under(p, window, window, radius);
        if self.picture.is_none() {
            // two soft lights, so the empty window is not flat
            for (x, y, r, colour) in [
                (
                    0.2,
                    0.25,
                    0.42,
                    Color32::from_rgba_unmultiplied(64, 110, 255, 38),
                ),
                (
                    0.82,
                    0.78,
                    0.46,
                    Color32::from_rgba_unmultiplied(196, 84, 220, 30),
                ),
            ] {
                let centre = window.min + window.size() * vec2(x, y);
                soft_disc(
                    &p.with_clip_rect(window.shrink(2.0)),
                    centre,
                    window.width() * r,
                    colour,
                );
            }
        }
        let mut mesh = Mesh::with_texture(self.grain.id());
        let area = window.shrink(f32::from(radius) * 0.3);
        let uv = Rect::from_min_size(Pos2::ZERO, area.size() / self.grain.size_vec2());
        mesh.add_rect_with_uv(area, uv, white(3));
        p.add(Shape::mesh(mesh));
    }

    /// A floating pane of glass: a soft shadow, the backdrop again (so the shadow does not cloud
    /// it), a thin white veil, a sheen along the top and a light rim.
    pub fn glass(&self, p: &Painter, window: Rect, card: Rect, radius: u8) {
        let shadow = egui::Shadow {
            offset: [0, 10],
            blur: 34,
            spread: 0,
            color: Color32::from_black_alpha(alpha(0.3)),
        };
        p.add(shadow.as_shape(card, CornerRadius::same(radius)));
        self.under(p, window, card, radius);
        p.rect_filled(card, radius, white(0x10));
        let band = Rect::from_min_size(
            card.min,
            vec2(card.width(), (card.height() * 0.55).min(90.0)),
        );
        p.add(Shape::mesh(fade_mesh(
            band,
            f32::from(radius),
            alpha(0.035),
        )));
        let rim = Stroke::new(1.0_f32, white(alpha(0.12)));
        p.rect_stroke(card, radius, rim, StrokeKind::Inside);
        let top = Rect::from_min_size(card.min, vec2(card.width(), f32::from(radius) + 2.0));
        p.with_clip_rect(top.intersect(p.clip_rect())).rect_stroke(
            card,
            radius,
            Stroke::new(1.0_f32, white(alpha(0.2))),
            StrokeKind::Inside,
        );
    }
}

pub fn alpha(amount: f32) -> u8 {
    (amount * 255.0).round().clamp(0.0, 255.0) as u8
}

/// White fading out downwards, inside the round top corners of `rect`.
fn fade_mesh(rect: Rect, radius: f32, alpha: u8) -> Mesh {
    const ARC: u32 = 6;
    const BODY: u32 = 12;
    let radius = radius.min(rect.width() / 2.0).min(rect.height());
    let mut mesh = Mesh::default();
    let at = |y: f32| {
        let t = ((y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        white((f32::from(alpha) * (1.0 - t)) as u8)
    };
    let row = |mesh: &mut Mesh, y: f32, inset: f32| {
        let n = mesh.vertices.len() as u32;
        mesh.colored_vertex(pos2(rect.left() + inset, y), at(y));
        mesh.colored_vertex(pos2(rect.right() - inset, y), at(y));
        if n >= 2 {
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n, n + 1);
        }
    };
    for i in 0..=ARC {
        let turn = std::f32::consts::FRAC_PI_2 * i as f32 / ARC as f32;
        row(
            &mut mesh,
            rect.top() + radius * (1.0 - turn.cos()),
            radius * (1.0 - turn.sin()),
        );
    }
    for i in 1..=BODY {
        let y = egui::lerp(rect.top() + radius..=rect.bottom(), i as f32 / BODY as f32);
        row(&mut mesh, y, 0.0);
    }
    mesh
}

/// A round light, strongest in the middle and gone at `radius`.
fn soft_disc(p: &Painter, centre: Pos2, radius: f32, colour: Color32) {
    const STEPS: u32 = 64;
    const RINGS: u32 = 8;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(centre, colour);
    for ring in 1..=RINGS {
        let t = ring as f32 / RINGS as f32;
        let fill = colour.gamma_multiply((1.0 - t) * (1.0 - t));
        for i in 0..STEPS {
            let d = Vec2::angled(i as f32 * std::f32::consts::TAU / STEPS as f32);
            mesh.colored_vertex(centre + d * radius * t, fill);
        }
    }
    for i in 0..STEPS {
        let next = (i + 1) % STEPS;
        mesh.add_triangle(0, 1 + i, 1 + next);
        for ring in 0..RINGS - 1 {
            let (a, b) = (1 + ring * STEPS, 1 + (ring + 1) * STEPS);
            mesh.add_triangle(a + i, b + i, b + next);
            mesh.add_triangle(a + i, b + next, a + next);
        }
    }
    p.add(Shape::mesh(mesh));
}

/// Film grain: a small noise tile that repeats. It hides the banding that dark gradients show on
/// 8-bit displays.
fn grain_texture(ctx: &Context) -> TextureHandle {
    const SIDE: usize = 128;
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let pixels: Vec<u8> = (0..SIDE * SIDE)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            if seed & 0x100 == 0 { 0 } else { 255 }
        })
        .collect();
    let options = TextureOptions {
        magnification: egui::TextureFilter::Nearest,
        minification: egui::TextureFilter::Nearest,
        wrap_mode: egui::TextureWrapMode::Repeat,
        mipmap_mode: None,
    };
    ctx.load_texture(
        "grain",
        ColorImage::from_gray([SIDE, SIDE], &pixels),
        options,
    )
}

/// An on/off switch with a label after it.
pub fn switch(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let (track, gap) = (vec2(30.0, 18.0), 8.0);
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Button,
    );
    let label = if text.is_empty() {
        0.0
    } else {
        gap + galley.size().x
    };
    let size = vec2(track.x + label, ui.spacing().interact_size.y);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, text)
    });
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let rail = Rect::from_min_size(pos2(rect.left(), rect.center().y - track.y / 2.0), track);
        let fill = white(0x22).lerp_to_gamma(accent(ui), t);
        let radius = rail.height() / 2.0;
        let p = ui.painter();
        p.rect_filled(rail, radius, fill);
        if response.hovered() || response.has_focus() {
            p.rect_stroke(
                rail,
                radius,
                Stroke::new(1.0_f32, white(0x60)),
                StrokeKind::Inside,
            );
        }
        let knob = pos2(
            egui::lerp(rail.left() + radius..=rail.right() - radius, t),
            rail.center().y,
        );
        p.circle_filled(
            knob + vec2(0.0, 1.0),
            radius - 2.5,
            Color32::from_black_alpha(50),
        );
        p.circle_filled(knob, radius - 2.5, TEXT);
        if label > 0.0 {
            let text_at = pos2(rail.right() + gap, rect.center().y - galley.size().y / 2.0);
            p.galley(text_at, galley, ui.visuals().text_color());
        }
    }
    response
}

/// Choices side by side in one capsule, each as wide as the others.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, choices: &[(T, &str, &str)]) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 14.0, Color32::from_black_alpha(0x38));
    let each = width / choices.len() as f32;
    for (i, (choice, label, hint)) in choices.iter().enumerate() {
        let cell = Rect::from_min_size(
            rect.min + vec2(each * i as f32, 0.0),
            vec2(each, rect.height()),
        )
        .shrink(2.0);
        let response = ui.interact(cell, ui.id().with(("segment", i, *label)), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::RadioButton,
                true,
                *value == *choice,
                *label,
            )
        });
        if response.on_hover_text(*hint).clicked() {
            *value = *choice;
        }
        let chosen = *value == *choice;
        if chosen {
            ui.painter().rect_filled(cell, 12.0, white(0x30));
        }
        ui.painter().text(
            cell.center(),
            Align2::CENTER_CENTER,
            *label,
            FontId::proportional(12.5),
            if chosen { TEXT } else { DIM },
        );
    }
}

/// A label with its value to the right, and a slider under them as wide as the pane.
pub fn setting(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    show: Unit,
    log: bool,
) -> Response {
    let top = ui.available_width();
    let row = vec2(top, 18.0);
    let number = ui
        .allocate_ui_with_layout(
            row,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_size(row);
                let name = ui.label(label);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().interact_size = vec2(58.0, 18.0);
                    ui.spacing_mut().button_padding = vec2(6.0, 0.0);
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                    let widgets = &mut ui.visuals_mut().widgets;
                    widgets.hovered.corner_radius = CornerRadius::same(6);
                    widgets.active.corner_radius = CornerRadius::same(6);
                    let span = *range.end() - *range.start();
                    let fine = *range.end() <= 0.1;
                    let mut drag = egui::DragValue::new(value)
                        .range(range.clone())
                        .speed(span / 300.0);
                    drag = match show {
                        // shares under a tenth keep a decimal, or a small size reads as 1% from end
                        // to end
                        Unit::Percent => drag
                            .custom_formatter(move |v, _| {
                                format!("{:.*}%", usize::from(fine), v * 100.0)
                            })
                            .custom_parser(|s| {
                                let number = s.trim().trim_end_matches('%').trim().parse::<f64>();
                                number.ok().map(|v| v / 100.0)
                            }),
                        Unit::Degrees => drag.suffix("°").fixed_decimals(0),
                        Unit::Seconds => drag.suffix(" s").fixed_decimals(1),
                        Unit::Pixels => drag.suffix(" px").fixed_decimals(0),
                        Unit::Plain => drag.fixed_decimals(2),
                    };
                    ui.add(drag).labelled_by(name.id)
                })
                .inner
            },
        )
        .inner;
    ui.spacing_mut().slider_width = top;
    ui.spacing_mut().interact_size.y = 18.0;
    let slider = ui
        .scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let widgets = &mut ui.visuals_mut().widgets;
            for state in [
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
            ] {
                state.corner_radius = CornerRadius::same(3);
                state.bg_fill = white(0x30);
                state.fg_stroke = Stroke::new(4.0_f32, TEXT);
            }
            ui.add(
                egui::Slider::new(value, range)
                    .logarithmic(log)
                    .show_value(false),
            )
        })
        .inner;
    ui.spacing_mut().interact_size.y = 28.0;
    ui.add_space(2.0);
    number.union(slider)
}

#[derive(Clone, Copy)]
pub enum Unit {
    Percent,
    Degrees,
    Seconds,
    Pixels,
    Plain,
}

/// Dragging `rect` moves the window, double-clicking it maximises.
pub fn move_window(ui: &Ui, rect: Rect) {
    let maximized = maximized(ui.ctx());
    // leave the outer edge to `resize_edges`
    let area = rect.shrink2(vec2(6.0, 0.0)).with_min_y(rect.top() + 6.0);
    let drag = ui.interact(area, ui.id().with("drag"), Sense::click_and_drag());
    if drag.drag_started_by(PointerButton::Primary) {
        hand_to_compositor(ui.ctx(), ViewportCommand::StartDrag);
    }
    if drag.double_clicked() {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
}

pub fn maximized(ctx: &Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// The red, yellow and green dots, at the right end of `bar`. Returns how far they reach.
pub fn window_buttons(ui: &Ui, bar: Rect) -> f32 {
    let ctx = ui.ctx();
    let p = ui.painter();
    let maximized = maximized(ctx);
    // close in the corner, then maximise, then minimise
    let centre = |kind: usize| {
        let slot = [0.0, 2.0, 1.0][kind];
        pos2(bar.right() - 14.0 - slot * 20.0, bar.center().y)
    };
    let group = Rect::from_two_pos(centre(0), centre(1)).expand(9.0);
    let near = ui.rect_contains_pointer(group);
    let colours = [
        Color32::from_rgb(255, 95, 87),
        Color32::from_rgb(254, 188, 46),
        Color32::from_rgb(40, 200, 64),
    ];
    for (kind, name) in ["Close", "Minimize", "Maximize"].into_iter().enumerate() {
        let c = centre(kind);
        let response = ui
            .interact(
                Rect::from_center_size(c, Vec2::splat(18.0)),
                ui.id().with(("window", kind)),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
        p.circle_filled(c, 6.0, colours[kind]);
        p.circle_stroke(c, 6.0, Stroke::new(0.5_f32, Color32::from_black_alpha(40)));
        // the dots show their symbols together while the pointer is over any of them
        if near {
            let stroke = Stroke::new(1.2_f32, Color32::from_black_alpha(150));
            let line = |a: Vec2, b: Vec2| {
                p.line_segment([c + a, c + b], stroke);
            };
            match kind {
                0 => {
                    line(vec2(-2.8, -2.8), vec2(2.8, 2.8));
                    line(vec2(-2.8, 2.8), vec2(2.8, -2.8));
                }
                1 => line(vec2(-3.0, 0.0), vec2(3.0, 0.0)),
                _ => {
                    line(vec2(-3.0, 0.0), vec2(3.0, 0.0));
                    line(vec2(0.0, -3.0), vec2(0.0, 3.0));
                }
            }
        }
        if response.clicked() {
            ctx.send_viewport_cmd(match kind {
                0 => ViewportCommand::Close,
                1 => ViewportCommand::Minimized(true),
                _ => ViewportCommand::Maximized(!maximized),
            });
        }
    }
    62.0
}

const RELEASE: &str = "release_after_compositor_grab";

/// Starts a window-manager drag or resize. The compositor then owns the pointer and swallows
/// the button release, which would leave egui believing the button is still held.
fn hand_to_compositor(ctx: &Context, command: ViewportCommand) {
    ctx.send_viewport_cmd(command);
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(RELEASE), true));
    ctx.request_repaint();
}

/// Call from `App::raw_input_hook`: delivers the release the compositor ate.
pub fn release_after_grab(ctx: &Context, raw: &mut egui::RawInput) {
    if ctx.data_mut(|d| d.remove_temp::<bool>(egui::Id::new(RELEASE))) == Some(true) {
        raw.events.push(egui::Event::PointerButton {
            pos: ctx.input(|i| i.pointer.latest_pos()).unwrap_or(Pos2::ZERO),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
    }
}

/// Without a native frame the window needs its own invisible resize borders.
pub fn resize_edges(ctx: &Context) {
    const M: f32 = 6.0;
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    if maximized(ctx) {
        return;
    }
    let screen = ctx.content_rect();
    let (w, e) = (pos.x - screen.left() < M, screen.right() - pos.x < M);
    let (n, s) = (pos.y - screen.top() < M, screen.bottom() - pos.y < M);
    let (direction, cursor) = match (w, e, n, s) {
        (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNorthWest),
        (_, true, true, _) => (ResizeDirection::NorthEast, CursorIcon::ResizeNorthEast),
        (true, _, _, true) => (ResizeDirection::SouthWest, CursorIcon::ResizeSouthWest),
        (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeSouthEast),
        (true, ..) => (ResizeDirection::West, CursorIcon::ResizeWest),
        (_, true, ..) => (ResizeDirection::East, CursorIcon::ResizeEast),
        (_, _, true, _) => (ResizeDirection::North, CursorIcon::ResizeNorth),
        (_, _, _, true) => (ResizeDirection::South, CursorIcon::ResizeSouth),
        _ => return,
    };
    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        hand_to_compositor(ctx, ViewportCommand::BeginResize(direction));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_backdrop_keeps_the_pictures_shape_and_the_accent_its_hue() {
        let wide = ColorImage::filled([400, 100], Color32::from_rgb(200, 40, 40));
        assert_eq!(soften(&wide).size, [64, 16]);
        let tiny = ColorImage::filled([1, 1], Color32::from_rgb(1, 2, 3));
        assert_eq!(soften(&tiny).size, [64, 64]);
        let accent = dominant(wide.pixels.iter().copied());
        assert!(accent.r() > accent.b() + 50);
        let grey = dominant(std::iter::repeat_n(Color32::from_gray(90), 100));
        assert_eq!(grey, BLUE);
    }
}
