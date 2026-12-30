//! The panes' contents: tools on the left, effects on the right, the bar along the bottom.
use super::{
    Transport,
    canvas::{Canvas, View},
    icons::{self, Icon},
    song::{self, Player},
    work::{Tool, Work},
};
use crate::style::{self, Unit};
use eframe::egui::{self, Color32, Rect, RichText, Sense, Stroke, Ui, UiBuilder, Vec2, pos2, vec2};
use skorch_engine::{
    project::LOOP_RANGE,
    recipe::{self, Combine, Effect, Filter, Kind, SettingUnit},
};

fn icon_of(tool: Tool) -> Icon {
    match tool {
        Tool::Wand => Icon::Wand,
        Tool::Color => Icon::Color,
        Tool::Brush => Icon::Brush,
        Tool::Eraser => Icon::Eraser,
        Tool::Lasso => Icon::Lasso,
        Tool::Rectangle => Icon::Rectangle,
        Tool::Ellipse => Icon::Ellipse,
        Tool::Entire => Icon::Entire,
    }
}

fn unit(unit: SettingUnit) -> Unit {
    match unit {
        SettingUnit::Percent => Unit::Percent,
        SettingUnit::Degrees => Unit::Degrees,
        SettingUnit::Seconds => Unit::Seconds,
        SettingUnit::Plain => Unit::Plain,
    }
}

fn heading(ui: &mut Ui, text: &str) {
    ui.label(style::title(text, 13.0));
}

fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, style::white(0x18));
}

/// The left pane: the tools, what the one in hand can be set to, and the selected area.
pub fn tools(ui: &mut Ui, work: &mut Work, canvas: &mut Canvas) {
    let width = ui.available_width();
    let side = ((width - 3.0 * 6.0) / 4.0).min(44.0).floor();
    let gap = (width - 4.0 * side) / 3.0;
    for row in Tool::ALL.chunks(4) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &tool in row {
                let chosen = work.tool == tool;
                let hint = format!("{} ({})", tool.name(), tool.key());
                if icons::button(ui, icon_of(tool), side, chosen, tool.name(), &hint).clicked() {
                    work.choose_tool(tool);
                    canvas.picking = None;
                    if tool == Tool::Entire {
                        let mode = work.mode_with(ui.input(|i| i.modifiers));
                        work.entire(mode);
                        canvas.show_selection = true;
                    }
                }
            }
        });
    }
    ui.add_space(2.0);
    ui.label(style::title(work.tool.name(), 16.0));
    // always two lines tall, so the options below never move
    let (hint, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    ui.new_child(UiBuilder::new().max_rect(hint))
        .add(egui::Label::new(style::dim(work.tool.hint())).wrap());
    rule(ui);
    style::scrolled(ui, "tool-options", |ui| {
        match work.tool {
            Tool::Wand | Tool::Color => {
                if style::setting(
                    ui,
                    "Tolerance",
                    &mut work.tolerance,
                    0.0..=1.0,
                    Unit::Percent,
                    false,
                )
                .changed()
                {
                    work.retolerate();
                }
            }
            Tool::Brush | Tool::Eraser => {
                style::setting(ui, "Size", &mut work.size, 0.004..=0.5, Unit::Percent, true);
                style::setting(
                    ui,
                    "Hardness",
                    &mut work.hardness,
                    0.0..=1.0,
                    Unit::Percent,
                    false,
                );
                style::setting(
                    ui,
                    "Opacity",
                    &mut work.opacity,
                    0.0..=1.0,
                    Unit::Percent,
                    false,
                );
            }
            Tool::Lasso | Tool::Rectangle | Tool::Ellipse | Tool::Entire => {}
        }
        if !work.tool.paints() {
            style::segmented(
                ui,
                &mut work.mode,
                &[
                    (Combine::Replace, "Replace", "The new pick is the selection"),
                    (Combine::Add, "Add", "Add to the selection (or hold Shift)"),
                    (
                        Combine::Subtract,
                        "Subtract",
                        "Take away from the selection (or hold Alt)",
                    ),
                ],
            );
        }
        if work.tool == Tool::Entire
            && ui
                .add_sized(
                    [ui.available_width(), 30.0],
                    egui::Button::new("Select entire picture"),
                )
                .clicked()
        {
            work.entire(work.mode);
            canvas.show_selection = true;
        }
        ui.add_space(4.0);
        rule(ui);
        selection(ui, work, canvas);
    });
}

/// The selected area: which, its name and edge.
fn selection(ui: &mut Ui, work: &mut Work, canvas: &mut Canvas) {
    heading(ui, "Selection");
    let mut chosen = work.selection;
    let current = work
        .selection
        .and_then(|id| work.motion.mask(id))
        .map_or("Nothing selected".to_owned(), |m| m.name.clone());
    egui::ComboBox::from_id_salt("selection")
        .width(ui.available_width())
        .truncate()
        .selected_text(current)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut chosen, None, "Nothing selected");
            for mask in &work.motion.masks {
                ui.selectable_value(&mut chosen, Some(mask.id), &mask.name);
            }
        });
    if chosen != work.selection {
        work.set_selection(chosen);
        canvas.show_selection = true;
    }
    style::switch(ui, &mut canvas.show_selection, "Show outline");
    let Some(id) = work.selection else {
        let text = if work.full() {
            "16 areas is the most. Delete one to make another."
        } else {
            "Select part of the picture to keep an effect inside it."
        };
        ui.add(egui::Label::new(style::dim(text)).wrap());
        return;
    };
    let Some(mask) = work.motion.mask_mut(id) else {
        return;
    };
    let name = ui.label("Name");
    ui.add(
        egui::TextEdit::singleline(&mut mask.name)
            .char_limit(32)
            .desired_width(f32::INFINITY)
            .margin(vec2(8.0, 5.0)),
    )
    .labelled_by(name.id);
    let (mut feather, mut inverted) = (mask.feather, mask.inverted);
    style::setting(
        ui,
        "Feather",
        &mut feather,
        recipe::FEATHER_RANGE,
        Unit::Pixels,
        false,
    );
    style::switch(ui, &mut inverted, "Invert");
    work.set_edge(feather.round(), inverted);
    ui.horizontal(|ui| {
        let each = vec2(
            (ui.available_width() - ui.spacing().item_spacing.x) / 2.0,
            30.0,
        );
        if ui
            .add_sized(each, egui::Button::new("New area"))
            .on_hover_text("Leave this area as it is and select another (Ctrl+D)")
            .clicked()
        {
            work.set_selection(None);
        }
        let delete = RichText::new("Delete").color(style::DANGER);
        if ui
            .add_sized(each, egui::Button::new(delete))
            .on_hover_text("Delete this area. Effects that use it are switched off")
            .clicked()
        {
            work.remove_area(id);
        }
    });
}

fn plain(kind: Kind) -> Effect {
    Effect {
        on: true,
        mask: None,
        filter: None,
        beat: 0.0,
        kind,
    }
}

/// The right pane: the effects in the order they are drawn, and the chosen one's settings.
pub fn effects(ui: &mut Ui, work: &mut Work, canvas: &mut Canvas, has_song: bool) {
    let height = ui.available_height();
    ui.horizontal(|ui| {
        ui.label(style::title("Effects", 16.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let add = egui::Button::new("+ Add").fill(style::accent(ui).gamma_multiply(0.75));
            egui::containers::menu::MenuButton::from_button(add).ui(ui, |ui| {
                ui.set_min_width(170.0);
                for kind in Kind::all() {
                    if ui.button(kind.name()).clicked() {
                        work.add(vec![plain(kind)]);
                        canvas.picking = None;
                    }
                }
                ui.separator();
                ui.menu_button("Presets", |ui| {
                    ui.set_min_width(150.0);
                    for (name, make) in recipe::PRESETS {
                        if ui.button(name).clicked() {
                            work.add(make());
                            canvas.picking = None;
                        }
                    }
                });
            });
        });
    });
    let list = (height * 0.32).clamp(122.0, 264.0).floor();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), list), Sense::hover());
    let mut inside = ui.new_child(UiBuilder::new().max_rect(rect));
    inside.set_clip_rect(rect.intersect(ui.clip_rect()));
    effect_list(&mut inside, work, canvas);
    rule(ui);
    style::scrolled(ui, "effect-settings", |ui| {
        effect_settings(ui, work, canvas, has_song);
    });
}

fn effect_list(ui: &mut Ui, work: &mut Work, canvas: &mut Canvas) {
    let (mut choose, mut remove, mut moved) = (None, None, None);
    let count = work.motion.effects.len();
    // a new, moved or newly chosen effect is brought into view
    let now = (work.effect, count);
    let seen = egui::Id::new("effect-seen");
    let follow = ui.data_mut(|d| d.get_temp::<(usize, usize)>(seen) != Some(now));
    ui.data_mut(|d| d.insert_temp(seen, now));
    style::scrolled(ui, "effect-list", |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        if count == 0 {
            ui.add_space(8.0);
            ui.label(style::dim("No effects yet"));
        }
        for i in 0..count {
            let effect = &work.motion.effects[i];
            let mut area = match effect.mask {
                None => "Entire picture".to_owned(),
                Some(id) => work
                    .motion
                    .mask(id)
                    .map_or("Deleted area".to_owned(), |m| m.name.clone()),
            };
            if effect.filter.is_some() {
                area.push_str(", by color");
            }
            let kind = effect.kind.name();
            let mut on = effect.on;
            let chosen = work.effect == i;
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
            if chosen && follow {
                ui.scroll_to_rect(row, None);
            }
            let response = ui.interact(row, ui.id().with(("effect", i)), Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    true,
                    chosen,
                    format!("{kind}, {area}"),
                )
            });
            let accent = style::accent(ui);
            if chosen {
                ui.painter()
                    .rect_filled(row, 12.0, accent.gamma_multiply(0.28));
                ui.painter().rect_stroke(
                    row,
                    12.0,
                    Stroke::new(1.0_f32, accent.gamma_multiply(0.7)),
                    egui::StrokeKind::Inside,
                );
            } else {
                let fill = if response.hovered() { 0x1c } else { 0x0c };
                ui.painter().rect_filled(row, 12.0, style::white(fill));
            }
            let mut child = ui.new_child(
                UiBuilder::new()
                    .id_salt(("row", i))
                    .max_rect(row.shrink2(vec2(8.0, 0.0)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            if style::switch(&mut child, &mut on, "")
                .on_hover_text("Show this effect")
                .changed()
            {
                work.motion.effects[i].on = on;
            }
            let buttons = 3.0 * 22.0;
            let text = Rect::from_min_max(
                pos2(child.cursor().left(), row.top()),
                pos2(row.right() - 8.0 - buttons - 4.0, row.bottom()),
            );
            let painter = ui.painter().with_clip_rect(text.intersect(ui.clip_rect()));
            let ink = if on { style::TEXT } else { style::DIM };
            painter.text(
                pos2(text.left(), row.center().y - 8.0),
                egui::Align2::LEFT_CENTER,
                kind,
                style::display(13.0),
                ink,
            );
            let small = egui::FontId::proportional(11.5);
            let mut job = egui::text::LayoutJob::simple_singleline(area, small, style::DIM);
            job.wrap = egui::text::TextWrapping::truncate_at_width(text.width());
            let galley = painter.layout_job(job);
            painter.galley(pos2(text.left(), row.center().y + 2.0), galley, style::DIM);
            let mut child = ui.new_child(
                UiBuilder::new()
                    .id_salt(("buttons", i))
                    .max_rect(row.shrink2(vec2(8.0, 0.0)))
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            child.spacing_mut().item_spacing.x = 0.0;
            if icons::button(
                &mut child,
                Icon::Close,
                22.0,
                false,
                "Delete effect",
                "Delete",
            )
            .clicked()
            {
                remove = Some(i);
            }
            child.add_enabled_ui(i + 1 < count, |ui| {
                let hint = "Draw later, over the others";
                if icons::button(ui, Icon::Down, 22.0, false, "Move down", hint).clicked() {
                    moved = Some((i, false));
                }
            });
            child.add_enabled_ui(i > 0, |ui| {
                let hint = "Draw earlier, under the others";
                if icons::button(ui, Icon::Up, 22.0, false, "Move up", hint).clicked() {
                    moved = Some((i, true));
                }
            });
            if response.clicked() {
                choose = Some(i);
            }
        }
    });
    if choose.is_some() || moved.is_some() || remove.is_some() {
        canvas.picking = None;
    }
    if let Some(i) = choose {
        work.choose_effect(i);
    }
    if let Some((i, up)) = moved {
        work.move_effect(i, up);
    }
    if let Some(i) = remove {
        work.remove(i);
    }
}

/// The chosen effect's area and settings, or the presets to start from.
fn effect_settings(ui: &mut Ui, work: &mut Work, canvas: &mut Canvas, has_song: bool) {
    if work.motion.effects.is_empty() {
        heading(ui, "Start with a preset");
        let gap = ui.spacing().item_spacing.x;
        let each = vec2((ui.available_width() - gap) / 2.0, 36.0);
        for row in recipe::PRESETS.chunks(2) {
            ui.horizontal(|ui| {
                for (name, make) in row {
                    if ui.add_sized(each, egui::Button::new(*name)).clicked() {
                        work.add(make());
                    }
                }
            });
        }
        ui.add_space(4.0);
        ui.add(
            egui::Label::new(style::dim(
                "Or add one with + Add. A selected area keeps the effect inside it.",
            ))
            .wrap(),
        );
        return;
    }
    let index = work.effect.min(work.motion.effects.len() - 1);
    work.effect = index;
    let current = work.motion.effects[index].mask;
    let mut area = current;
    let label = ui.label("Area");
    let name = |id: u32| {
        work.motion
            .mask(id)
            .map_or("Deleted area", |m| m.name.as_str())
    };
    ui.horizontal(|ui| {
        let button = 112.0;
        let gap = ui.spacing().item_spacing.x;
        egui::ComboBox::from_id_salt("effect-area")
            .width(ui.available_width() - button - gap)
            .truncate()
            .selected_text(current.map_or("Entire picture", name))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut area, None, "Entire picture");
                for mask in &work.motion.masks {
                    ui.selectable_value(&mut area, Some(mask.id), &mask.name);
                }
            })
            .response
            .labelled_by(label.id);
        let other = work.selection.is_some() && work.selection != current;
        if ui
            .add_enabled(
                other,
                egui::Button::new("Use selection").min_size(vec2(button, 28.0)),
            )
            .on_hover_text("Move this effect to the selected area")
            .clicked()
        {
            area = work.selection;
        }
    });
    if area != current {
        work.motion.effects[index].mask = area;
        work.set_selection(area);
    }
    let had = canvas.picking;
    filter_settings(ui, work, canvas, index);
    if had.is_none() && canvas.picking.is_some() {
        // the picture shows this effect's color, not some other area
        work.set_selection(work.motion.effects[index].mask);
        canvas.show_selection = true;
    }
    rule(ui);
    let effect = &mut work.motion.effects[index];
    heading(ui, effect.kind.name());
    if let Some(color) = effect.kind.color_mut() {
        ui.horizontal(|ui| {
            let label = ui.label("Color");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().interact_size = vec2(58.0, 22.0);
                ui.color_edit_button_srgb(color).labelled_by(label.id);
            });
        });
    }
    for (label, value, range, shown, log) in effect.kind.settings() {
        style::setting(ui, label, value, range, unit(shown), log);
    }
    let hint = "How much the effect swells with the song's beat. 0% is not at all.";
    style::setting(
        ui,
        "React to music",
        &mut effect.beat,
        recipe::BEAT_RANGE,
        Unit::Percent,
        false,
    )
    .on_hover_text(hint);
    if !has_song {
        ui.add(egui::Label::new(style::dim("Needs a song: add one in the bottom bar")).wrap());
    }
}

/// Which colors of the picture an effect is kept to.
fn filter_settings(ui: &mut Ui, work: &mut Work, canvas: &mut Canvas, index: usize) {
    let mut filter = work.motion.effects[index].filter;
    let before = filter.map(|f| f.exclude);
    let mut exclude = before;
    let name = |exclude| match exclude {
        None => "Every color",
        Some(false) => "Only this color",
        Some(true) => "All but this color",
    };
    let label = ui.label("Colors");
    egui::ComboBox::from_id_salt("effect-filter")
        .width(ui.available_width())
        .selected_text(name(before))
        .show_ui(ui, |ui| {
            for choice in [None, Some(false), Some(true)] {
                ui.selectable_value(&mut exclude, choice, name(choice));
            }
        })
        .response
        .labelled_by(label.id);
    if exclude != before {
        // until a color is picked, one the picture has
        let [w, h] = work.motion.mask_size;
        let middle = work.palette.at([w / 2, h / 2]);
        let old = filter.unwrap_or(Filter {
            color: middle.unwrap_or_default(),
            ..Filter::default()
        });
        filter = exclude.map(|exclude| Filter { exclude, ..old });
        canvas.picking = match (before, exclude) {
            (None, Some(_)) => Some(false),
            (_, None) => None,
            _ => canvas.picking,
        };
    }
    // the rows are always there, only greyed out, so nothing below moves
    ui.add_enabled_ui(filter.is_some(), |ui| {
        ui.horizontal(|ui| {
            let mut unused = [90; 3];
            ui.spacing_mut().interact_size.x = 58.0;
            ui.color_edit_button_srgb(filter.as_mut().map_or(&mut unused, |f| &mut f.color));
            let button = egui::Button::new("Pick from picture").selected(canvas.picking.is_some());
            if ui
                .add_sized([ui.available_width(), 28.0], button)
                .on_hover_text("Then click the color on the picture")
                .clicked()
            {
                canvas.picking = match canvas.picking {
                    None => Some(false),
                    Some(_) => None,
                };
            }
        });
        let mut unused = Filter::default().tolerance;
        style::setting(
            ui,
            "Color tolerance",
            filter.as_mut().map_or(&mut unused, |f| &mut f.tolerance),
            0.0..=1.0,
            Unit::Percent,
            false,
        )
        .on_hover_text("How far from the color still counts");
    });
    work.motion.effects[index].filter = filter;
}

/// The bar along the bottom: playing, where in the loop it is, how long the loop lasts, and how
/// the picture is looked at.
pub fn transport(
    ui: &mut Ui,
    work: &mut Work,
    canvas: &mut Canvas,
    transport: &mut Transport,
    player: &mut Player,
) -> Option<song::Action> {
    let mut action = None;
    ui.spacing_mut().item_spacing.x = 10.0;
    let (icon, name) = if transport.playing {
        (Icon::Pause, "Pause")
    } else {
        (Icon::Play, "Play")
    };
    if icons::button(ui, icon, 40.0, true, name, &format!("{name} (Space)")).clicked() {
        transport.playing = !transport.playing;
    }
    let song_secs = player.secs();
    let time = match song_secs {
        Some(_) => song::minutes(transport.clock),
        None => format!("{:.1} s", transport.clock),
    };
    ui.add_sized([40.0, 20.0], egui::Label::new(style::dim(time)));
    // from the right, and the scrubber takes what is left
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let zoom = format!("{:.0}%", canvas.view.zoom * 100.0);
        if ui
            .add_sized([62.0, 30.0], egui::Button::new(zoom))
            .on_hover_text(
                "Zoom. Ctrl+scroll on the picture, scroll or middle-drag to move. Press to see \
                 it whole (Ctrl+0)",
            )
            .clicked()
        {
            canvas.view = View::WHOLE;
        }
        canvas.compare = icons::button(
            ui,
            Icon::Compare,
            32.0,
            canvas.compare,
            "Compare",
            "Hold to see the picture without effects",
        )
        .is_pointer_button_down_on();
        ui.add_space(6.0);
        let length = ui
            .scope(|ui| {
                ui.spacing_mut().interact_size = vec2(58.0, 28.0);
                ui.add(
                    egui::DragValue::new(&mut work.loop_secs)
                        .range(LOOP_RANGE)
                        .speed(0.1)
                        .fixed_decimals(1)
                        .suffix(" s"),
                )
            })
            .inner
            .on_hover_text("How long one loop lasts. Drag, or click to type");
        let label = ui.label(style::dim("Loop"));
        length.labelled_by(label.id);
        action = song::slot(ui, player);
        match song_secs {
            Some(secs) => scrubber(ui, transport, secs, "Time in the song"),
            None => scrubber(ui, transport, work.loop_secs, "Time in the loop"),
        }
    });
    action
}

fn scrubber(ui: &mut Ui, transport: &mut Transport, length: f64, name: &str) {
    let width = ui.available_width().max(40.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click_and_drag());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::slider(enabled, transport.clock, name));
    let rail = Rect::from_center_size(rect.center(), vec2(width - 14.0, 6.0));
    transport.scrubbing = response.is_pointer_button_down_on();
    if let Some(at) = response
        .interact_pointer_pos()
        .filter(|_| transport.scrubbing)
    {
        let t = ((at.x - rail.left()) / rail.width()).clamp(0.0, 1.0);
        // the far end is the start again, so stop just short of it
        transport.clock = (f64::from(t) * length).min(length - 0.001);
    }
    let t = (transport.clock / length).clamp(0.0, 1.0) as f32;
    let x = egui::lerp(rail.left()..=rail.right(), t);
    let p = ui.painter();
    p.rect_filled(rail, 3.0, style::white(0x26));
    p.rect_filled(rail.with_max_x(x), 3.0, style::accent(ui));
    let knob = pos2(x, rail.center().y);
    p.circle_filled(knob + Vec2::Y, 7.5, Color32::from_black_alpha(70));
    p.circle_filled(knob, 7.0, style::TEXT);
}
