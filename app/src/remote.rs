//! The AI's hands. Each frame the UI thread takes the calls from the bridge (`mcp.rs`) and answers
//! them by changing the same state a person changes, each change as a named undo step. Also the
//! "AI" button in the title bar, with its switch.
use crate::{
    editor::{
        Editor,
        document::Document,
        exporting::{ExportRequest, ExportState, Format},
        work::Work,
    },
    mcp::{self, Call, Content, Reply},
    style,
};
use eframe::egui::{self, ColorImage, Context, Ui};
use serde_json::{Map, Value, json};
use skorch_engine::{
    draw::{Moment, Offscreen},
    project::LOOP_RANGE,
    recipe::{self, Combine, Effect, Filter, Kind, Motion, SettingUnit},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant},
};

/// How long the button stays lit after an AI did something, in seconds.
const LIT: f64 = 4.0;
/// Frames in one `view`, at most.
const MOMENTS: usize = 9;
/// The longest side of what `view` returns.
const SHEET: u32 = 2048;
/// Points in one `select`, at most.
const POINTS: usize = 2000;
/// The shortest frame. ponytail: a fixed 250 a second, not the monitor's rate
const FRAME: Duration = Duration::from_millis(4);

#[derive(Default)]
pub struct Remote {
    server: Option<mcp::Server>,
    calls: Option<Receiver<Call>>,
    /// Why there is no server.
    problem: String,
    /// The switch. Off, every call is refused.
    on: bool,
    offscreen: Option<Offscreen>,
    /// When an AI last did something, and what.
    acted: Option<(f64, String)>,
    /// When the last frame started.
    frame: Option<Instant>,
}

fn switch_file() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(".config")))?;
    Some(config.join("skorch/ai"))
}

impl Remote {
    pub fn start(ctx: &Context) -> Self {
        let on = switch_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .is_some_and(|s| s.trim() == "on");
        let mut remote = Self {
            on,
            ..Self::default()
        };
        remote.listen(ctx);
        remote
    }

    fn listen(&mut self, ctx: &Context) {
        let ctx = ctx.clone();
        match mcp::Server::start(Arc::new(move || ctx.request_repaint())) {
            Ok((server, calls)) => {
                (self.server, self.calls) = (Some(server), Some(calls));
                self.problem.clear();
            }
            Err(e) => self.problem = format!("The AI can't reach this window: {e}"),
        }
    }

    /// Closes the socket and frees what needs the OpenGL context.
    pub fn stop(&mut self) {
        self.calls = None;
        self.server = None;
        self.offscreen = None;
    }

    fn remember(&mut self) {
        let Some(file) = switch_file() else { return };
        let written = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&file, if self.on { "on\n" } else { "off\n" }));
        if let Err(e) = written {
            self.problem = format!("The switch could not be remembered: {e}");
        }
    }

    /// The "AI" button and what it opens. Goes into a right to left row.
    pub fn button(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        let busy = self.server.as_ref().is_some_and(|s| s.clients() > 0);
        let since = self.acted.as_ref().map(|(at, _)| now - at);
        let lit = self.on && (busy || since.is_some_and(|s| s < LIT));
        let accent = style::accent(ui);
        let text = if self.on { "● AI" } else { "AI" };
        // one width on and off, so the popup stays under the cursor when the switch is flipped
        let button = egui::Button::new(text)
            .min_size(egui::vec2(54.0, 0.0))
            .fill(if lit {
                accent.gamma_multiply(0.85)
            } else {
                style::white(0x16)
            });
        let hint = match &self.acted {
            Some((_, what)) if lit => format!("An AI just used Skorch: {what}"),
            _ if self.on => "An AI can drive Skorch".into(),
            _ => "Let an AI drive Skorch".into(),
        };
        let response = ui.add(button).on_hover_text(hint);
        if let Some(since) = since.filter(|s| *s < LIT) {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(LIT - since));
        }
        egui::Popup::from_toggle_button_response(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(330.0)
            .show(|ui| {
                ui.set_width(330.0);
                ui.add_space(4.0);
                if style::switch(ui, &mut self.on, "Let an AI drive Skorch").changed() {
                    self.remember();
                    if self.server.is_none() {
                        self.listen(ui.ctx());
                    }
                }
                ui.add(
                    egui::Label::new(style::dim(
                        "It can open, change, save and export. Everything it changes can be undone.",
                    ))
                    .wrap(),
                );
                if !self.problem.is_empty() {
                    ui.add(egui::Label::new(egui::RichText::new(&self.problem).color(style::DANGER)).wrap());
                }
                if let Some((at, what)) = &self.acted {
                    ui.label(style::dim(format!("Last: {what}, {:.0} s ago", now - at)));
                }
                ui.add_space(6.0);
                let command = command();
                ui.add(egui::Label::new(egui::RichText::new(&command).monospace().size(11.0)).wrap());
                if ui.button("Copy command").clicked() {
                    ui.ctx().copy_text(command);
                }
                ui.label(style::dim("Run it once in a terminal to add Skorch to Claude."));
                ui.add_space(4.0);
            });
    }
}

/// What adds this copy of Skorch to Claude.
fn command() -> String {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "skorch".into());
    let plain = exe
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c));
    let exe = if cfg!(windows) {
        // the one quoting cmd, PowerShell and Git Bash all read; a file name cannot hold a `"`
        format!("\"{exe}\"")
    } else if plain {
        exe
    } else {
        format!("'{}'", exe.replace('\'', r"'\''"))
    };
    format!("claude mcp add skorch -- {exe} mcp")
}

/// Answers the calls that have come in. Run once a frame.
pub fn serve(editor: &mut Editor, ctx: &Context, frame: &eframe::Frame) {
    // without vsync (see main.rs) nothing else bounds a run of repaints
    if let Some(last) = editor.remote.frame.replace(Instant::now()) {
        std::thread::sleep(FRAME.saturating_sub(last.elapsed()));
    }
    // a file the person is opening arrives first. One call a frame, so that what the last one
    // started (a song, an export) has had its turn before the next one looks
    if !editor.loading()
        && let Some(call) = editor.remote.calls.as_ref().and_then(|c| c.try_recv().ok())
    {
        let reply = if editor.remote.on {
            answer(editor, ctx, frame, &call.tool, &call.args)
        } else {
            Err(
                "AI control is switched off in Skorch. Ask the user to press the AI button in \
                 the title bar and turn on \"Let an AI drive Skorch\", then try again."
                    .into(),
            )
        };
        if editor.remote.on {
            let what = call.tool.replace('_', " ");
            editor.remote.acted = Some((ctx.input(|i| i.time), what));
        }
        let _ = call.reply.send(reply);
        ctx.request_repaint();
    }
}

fn text(value: Value) -> Reply {
    Ok(vec![Content::Text(value.to_string())])
}

fn answer(
    editor: &mut Editor,
    ctx: &Context,
    frame: &eframe::Frame,
    tool: &str,
    args: &Value,
) -> Reply {
    let schema = mcp::tools()
        .into_iter()
        .find(|t| t["name"] == tool)
        .ok_or_else(|| format!("Skorch has no tool called {tool}."))?;
    check(&schema["inputSchema"], args, "")?;
    match tool {
        "get_state" => text(state(editor)),
        "describe_effects" => text(describe()),
        "open" => open(editor, ctx, args),
        "save" => save(editor, ctx, args),
        "view" => view(editor, frame, args),
        "select" => {
            let name = format!("select {}", args["shape"].as_str().unwrap_or_default());
            let done = edit(editor, ctx, &name, |work| select(work, args))?;
            text(done)
        }
        "set_mask" => text(edit(editor, ctx, "change an area", |w| set_mask(w, args))?),
        "remove_mask" => text(edit(editor, ctx, "remove an area", |w| {
            remove_mask(w, args)
        })?),
        "add_effect" => {
            let name = format!("add {}", args["kind"].as_str().unwrap_or_default());
            text(edit(editor, ctx, &name, |w| add_effect(w, args))?)
        }
        "set_effect" => text(edit(editor, ctx, "change an effect", |w| {
            set_effect(w, args)
        })?),
        "remove_effect" => text(edit(editor, ctx, "remove an effect", |w| {
            let index = effect_index(w, &args["index"])?;
            let kind = w.motion.effects[index].kind.name();
            w.remove(index);
            Ok(json!({"removed": kind, "effects": effects(w)}))
        })?),
        "move_effect" => text(edit(editor, ctx, "reorder effects", |w| {
            let from = effect_index(w, &args["from"])?;
            let to = effect_index(w, &args["to"])?;
            let mut at = from;
            while at != to {
                w.move_effect(at, to < at);
                at = if to < at { at - 1 } else { at + 1 };
            }
            Ok(json!({"effects": effects(w)}))
        })?),
        "apply_preset" => {
            let name = format!("apply {}", args["name"].as_str().unwrap_or_default());
            text(edit(editor, ctx, &name, |w| apply_preset(w, args))?)
        }
        "set_loop" => {
            let seconds = args["seconds"].as_f64().unwrap_or_default();
            debug_assert!(LOOP_RANGE.contains(&seconds));
            text(edit(editor, ctx, "set the loop length", |w| {
                w.loop_secs = seconds;
                Ok(json!({"loop_seconds": seconds}))
            })?)
        }
        "play" => play(editor, args),
        "undo" | "redo" => {
            let work = &mut document(editor)?.work;
            let back = tool == "undo";
            let step = work
                .travel(back)
                .ok_or_else(|| format!("There is nothing to {tool}."))?;
            let step = if step.is_empty() {
                "a change made in the window".into()
            } else {
                step
            };
            editor.say(ctx, format!("AI {tool}: {step}"), false);
            let work = &document(editor)?.work;
            text(json!({
                (if back { "undone" } else { "redone" }): step,
                "effects": effects(work), "masks": masks(work), "loop_seconds": work.loop_secs,
            }))
        }
        "set_song" => set_song(editor, ctx, args),
        "export" => export(editor, ctx, args),
        "export_status" => text(progress(editor.export_state())),
        "cancel_export" => {
            if !matches!(editor.export_state(), ExportState::Running { .. }) {
                return Err("No export is running.".into());
            }
            editor.cancel_export();
            editor.say(ctx, "AI cancelled the export".into(), false);
            text(progress(editor.export_state()))
        }
        _ => Err(format!("Skorch has no tool called {tool}.")),
    }
}

// --- validation -------------------------------------------------------------------------------

fn is_a(value: &Value, kind: &str) -> bool {
    match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => false,
    }
}

/// Holds `value` against a tool's schema. `at` names it in what comes back.
fn check(schema: &Value, value: &Value, at: &str) -> Result<(), String> {
    let name = if at.is_empty() { "arguments" } else { at };
    let kinds: Vec<&str> = match &schema["type"] {
        Value::String(kind) => vec![kind],
        Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    if !kinds.is_empty() && !kinds.iter().any(|k| is_a(value, k)) {
        return Err(format!("`{name}` must be {}.", kinds.join(" or ")));
    }
    if value.is_null() {
        return Ok(());
    }
    if let Some(choices) = schema["enum"].as_array()
        && !choices.contains(value)
    {
        let choices: Vec<_> = choices.iter().filter_map(Value::as_str).collect();
        return Err(format!("`{name}` must be one of: {}.", choices.join(", ")));
    }
    if let Some(n) = value.as_f64() {
        let (min, max) = (schema["minimum"].as_f64(), schema["maximum"].as_f64());
        if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
            return Err(match (min, max) {
                (Some(a), Some(b)) => format!("`{name}` must be from {a} to {b}, not {n}."),
                (Some(a), None) => format!("`{name}` must be at least {a}, not {n}."),
                (None, b) => format!("`{name}` must be at most {}, not {n}.", b.unwrap_or(0.0)),
            });
        }
        if let Some(m) = schema["exclusiveMinimum"].as_f64()
            && n <= m
        {
            return Err(format!("`{name}` must be more than {m}."));
        }
    }
    if let (Some(map), Some(properties)) = (value.as_object(), schema["properties"].as_object()) {
        for (key, v) in map {
            match properties.get(key) {
                Some(s) => check(s, v, key)?,
                None if schema["additionalProperties"] == false => {
                    let known: Vec<_> = properties.keys().map(String::as_str).collect();
                    let known = if known.is_empty() {
                        "none".into()
                    } else {
                        known.join(", ")
                    };
                    return Err(format!(
                        "Unknown setting `{key}` in {name}. It takes: {known}."
                    ));
                }
                None => {}
            }
        }
        for key in schema["required"].as_array().into_iter().flatten() {
            if let Some(key) = key.as_str()
                && !map.contains_key(key)
            {
                return Err(format!("`{key}` is missing from {name}."));
            }
        }
    }
    if let Some(list) = value.as_array() {
        let count = list.len() as u64;
        let (min, max) = (schema["minItems"].as_u64(), schema["maxItems"].as_u64());
        if min.is_some_and(|m| count < m) || max.is_some_and(|m| count > m) {
            return Err(format!(
                "`{name}` has {count} entries; it needs {}.",
                if min == max {
                    format!("exactly {}", min.unwrap_or(0))
                } else {
                    format!("at least {}", min.unwrap_or(0))
                }
            ));
        }
        for (i, v) in list.iter().enumerate() {
            let each = schema["prefixItems"].get(i).unwrap_or(&schema["items"]);
            if each.is_object() {
                check(each, v, &format!("{name}[{i}]"))?;
            }
        }
    }
    Ok(())
}

fn path_of(value: &Value) -> Result<PathBuf, String> {
    let given = value.as_str().unwrap_or_default();
    let path = match given.strip_prefix("~/") {
        Some(rest) => std::env::home_dir().map_or_else(|| PathBuf::from(given), |h| h.join(rest)),
        None => PathBuf::from(given),
    };
    if !path.is_absolute() || given.len() > 4096 || given.contains('\0') {
        return Err(format!(
            "Give the whole path, starting with {} or ~/, not \"{given}\".",
            if cfg!(windows) {
                "a drive like C:\\"
            } else {
                "/"
            }
        ));
    }
    Ok(path)
}

// --- the document -----------------------------------------------------------------------------

fn document(editor: &mut Editor) -> Result<&mut Document, String> {
    editor.document.as_deref_mut().ok_or_else(|| {
        "No picture is open. Call open with the path of a PNG, JPEG, WebP or .skorch file.".into()
    })
}

/// Makes one change as one named undo step. `change` leaves everything alone when it fails.
fn edit(
    editor: &mut Editor,
    ctx: &Context,
    name: &str,
    change: impl FnOnce(&mut Work) -> Result<Value, String>,
) -> Result<Value, String> {
    let work = &mut document(editor)?.work;
    // what the person did stays a step of its own, and a drag under way is let go
    work.commit();
    work.gesture = None;
    let done = change(work)?;
    work.commit_as(&format!("AI: {name}"));
    editor.say(ctx, format!("AI: {name}"), false);
    Ok(done)
}

fn round(v: f32) -> f64 {
    (f64::from(v) * 10_000.0).round() / 10_000.0
}

/// The share of the picture an area covers, and the box around it.
fn extent(shaped: &[u8], [w, h]: [usize; 2]) -> (f64, Value) {
    let (mut sum, mut low, mut high) = (0u64, [usize::MAX; 2], [0; 2]);
    for (i, v) in shaped.iter().enumerate() {
        sum += u64::from(*v);
        if *v > 127 {
            let at = [i % w, i / w];
            for axis in 0..2 {
                low[axis] = low[axis].min(at[axis]);
                high[axis] = high[axis].max(at[axis] + 1);
            }
        }
    }
    let share = sum as f64 / 255.0 / (w * h).max(1) as f64;
    let bounds = if low[0] == usize::MAX {
        Value::Null
    } else {
        let at = |v: usize, side: usize| round(v as f32 / side as f32);
        json!([at(low[0], w), at(low[1], h), at(high[0], w), at(high[1], h)])
    };
    ((share * 10_000.0).round() / 10_000.0, bounds)
}

fn mask_value(work: &Work, id: u32) -> Value {
    let Some(mask) = work.motion.mask(id) else {
        return Value::Null;
    };
    let (coverage, bounds) = extent(&mask.shaped, mask.size);
    json!({"id": mask.id, "name": mask.name, "feather": round(mask.feather),
           "inverted": mask.inverted, "coverage": coverage, "bounds": bounds})
}

fn masks(work: &Work) -> Vec<Value> {
    work.motion
        .masks
        .iter()
        .map(|m| mask_value(work, m.id))
        .collect()
}

fn effect_value(index: usize, effect: &Effect) -> Value {
    let mut kind = effect.kind.clone();
    let mut settings: Map<String, Value> = kind
        .settings()
        .into_iter()
        .map(|(name, v, ..)| (name.to_lowercase(), json!(round(*v))))
        .collect();
    if let Some(color) = kind.color_mut() {
        settings.insert("color".into(), json!(color));
    }
    let filter = effect
        .filter
        .map(|f| json!({"color": f.color, "tolerance": round(f.tolerance), "exclude": f.exclude}));
    json!({"index": index, "kind": effect.kind.name(), "on": effect.on, "mask": effect.mask,
           "beat": round(effect.beat), "filter": filter, "settings": settings})
}

fn effects(work: &Work) -> Vec<Value> {
    let list = work.motion.effects.iter().enumerate();
    list.map(|(i, e)| effect_value(i, e)).collect()
}

fn state(editor: &mut Editor) -> Value {
    let (playing, time) = (editor.transport.playing, editor.transport.clock);
    let waiting = editor.waiting_name().map(str::to_owned);
    let (song_seconds, song_problem) = editor.song_info();
    let Some(document) = &editor.document else {
        return match waiting {
            Some(name) => json!({"open": false, "waiting_for_picture_of": name,
                "hint": "Call open with the picture these effects were made for."}),
            None => json!({"open": false, "hint": "Call open with a picture or .skorch file."}),
        };
    };
    let work = &document.work;
    let [width, height] = document.picture.image.size;
    json!({
        "open": true,
        "name": document.name,
        "project_file": document.path.as_deref().map(Path::to_string_lossy),
        "unsaved_changes": document.dirty(),
        "picture": {"width": width, "height": height},
        "loop_seconds": work.loop_secs,
        "song": document.song.as_deref().map(Path::to_string_lossy),
        "song_seconds": song_seconds,
        "song_problem": song_problem,
        "playing": playing,
        "time": (time * 1000.0).round() / 1000.0,
        "selection": work.selection,
        "masks": masks(work),
        "effects": effects(work),
        "can_undo": work.can_undo(),
        "can_redo": work.can_redo(),
    })
}

fn describe() -> Value {
    let kinds: Vec<Value> = Kind::all()
        .into_iter()
        .map(|mut kind| {
            let name = kind.name();
            let mut settings: Map<String, Value> = kind
                .settings()
                .into_iter()
                .map(|(label, v, range, unit, _)| {
                    let unit = match unit {
                        SettingUnit::Percent => "fraction",
                        SettingUnit::Degrees => "degrees, 0 is right, 90 is down",
                        SettingUnit::Seconds => "seconds",
                        SettingUnit::Plain => "number",
                    };
                    let value = json!({"min": round(*range.start()), "max": round(*range.end()),
                                       "default": round(*v), "unit": unit});
                    (label.to_lowercase(), value)
                })
                .collect();
            if let Some(color) = kind.color_mut() {
                settings.insert(
                    "color".into(),
                    json!({"default": color, "unit": "[r,g,b] 0..255"}),
                );
            }
            json!({"kind": name, "settings": settings})
        })
        .collect();
    let presets: Vec<Value> = recipe::PRESETS
        .iter()
        .map(|(name, make)| {
            let kinds: Vec<_> = make().iter().map(|e| e.kind.name()).collect();
            json!({"name": name, "adds": kinds})
        })
        .collect();
    json!({
        "effects": kinds,
        "presets": presets,
        "notes": "Lengths and sizes are shares of the picture's shorter side. Sway moves the \
                  picture itself. Effects draw in order, later ones on top.",
        "limits": {"effects": recipe::MAX_EFFECTS, "masks": recipe::MAX_MASKS,
                   "view_times": MOMENTS, "view_max_side": SHEET, "select_points": POINTS},
    })
}

// --- files ------------------------------------------------------------------------------------

fn open(editor: &mut Editor, ctx: &Context, args: &Value) -> Reply {
    let path = path_of(&args["path"])?;
    if !path.is_file() {
        return Err(format!("There is no file at {}.", path.display()));
    }
    if editor.asking() {
        return Err(
            "Skorch is asking the user about unsaved changes. Try again once they have \
                    answered."
                .into(),
        );
    }
    if let Some(d) = &editor.document
        && d.dirty()
        && args["discard_unsaved"] != true
    {
        return Err(format!(
            "\"{}\" has unsaved changes. Call save first, or, if the user agrees to lose them, \
             call open again with discard_unsaved: true.",
            d.name
        ));
    }
    editor.open_now(ctx, &path).map_err(|e| {
        format!(
            "Could not open {}: {e:#}. It must be a PNG, JPEG, WebP, .skorch or .motion file.",
            path.display()
        )
    })?;
    editor.say(ctx, "AI opened a file".into(), false);
    text(state(editor))
}

/// Never writes over a file unless told to.
fn free(path: &Path, args: &Value) -> Result<(), String> {
    if path.exists() && args["overwrite"] != true {
        return Err(format!(
            "{} already exists. Pass overwrite: true to replace it, or give another path.",
            path.display()
        ));
    }
    if !path.parent().is_some_and(Path::is_dir) {
        return Err(format!(
            "The folder for {} does not exist. Choose an existing folder.",
            path.display()
        ));
    }
    Ok(())
}

fn save(editor: &mut Editor, ctx: &Context, args: &Value) -> Reply {
    let document = document(editor)?;
    let path = match args.get("path") {
        Some(given) => {
            let mut path = path_of(given)?;
            match path.extension() {
                None => {
                    path.set_extension("skorch");
                }
                Some(e) if e.eq_ignore_ascii_case("skorch") => {}
                Some(_) => return Err("A project is saved to a path ending in .skorch.".into()),
            }
            path
        }
        None => document.path.clone().ok_or(
            "This picture has no project file yet: call save with a path ending in .skorch.",
        )?,
    };
    free(&path, args)?;
    document.work.commit();
    document.save(&path).map_err(|e| format!("{e:#}."))?;
    editor.say(ctx, "AI saved the project".into(), false);
    text(json!({"saved": path.to_string_lossy()}))
}

fn set_song(editor: &mut Editor, ctx: &Context, args: &Value) -> Reply {
    document(editor)?;
    let path = match &args["path"] {
        Value::Null => None,
        given => {
            let path = path_of(given)?;
            if !path.is_file() {
                return Err(format!("There is no file at {}.", path.display()));
            }
            if crate::audio::find("ffmpeg").is_none() {
                return Err(format!("{}.", crate::editor::ffmpeg::MISSING));
            }
            Some(path)
        }
    };
    editor.set_song(path.clone());
    let what = if path.is_some() {
        "set the song"
    } else {
        "removed the song"
    };
    editor.say(ctx, format!("AI {what}"), false);
    let path = path.as_deref().map(Path::to_string_lossy);
    text(
        json!({"song": path, "note": "The song is not part of undo. get_state shows song_seconds \
        once it has been read, or song_problem."}),
    )
}

fn export(editor: &mut Editor, ctx: &Context, args: &Value) -> Reply {
    document(editor)?;
    let (format, ending) = match args["format"].as_str() {
        Some("mp4") => (Format::Mp4, "mp4"),
        Some("webm") => (Format::WebM, "webm"),
        _ => (Format::Gif, "gif"),
    };
    let out = path_of(&args["path"])?;
    if !out
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ending))
    {
        return Err(format!("For {ending}, `path` must end in .{ending}."));
    }
    free(&out, args)?;
    if matches!(editor.export_state(), ExportState::Running { .. }) {
        return Err("An export is already running. Wait (export_status) or cancel_export.".into());
    }
    let mut request = ExportRequest::new(out.clone(), format);
    let whole = |v: &Value| u32::try_from(v.as_u64().unwrap_or(0)).unwrap_or(u32::MAX);
    request.size = args["size"]
        .as_array()
        .map(|s| [whole(&s[0]), whole(&s[1])]);
    request.fps = args.get("fps").map(whole);
    request.seconds = args["seconds"].as_f64();
    request.overwrite = args["overwrite"] == true;
    editor
        .start_export(request)
        .map_err(|e| format!("The export did not start: {}.", e.trim_end_matches('.')))?;
    editor.say(ctx, "AI is exporting".into(), false);
    text(
        json!({"started": out.to_string_lossy(), "hint": "Call export_status until state is done."}),
    )
}

fn progress(state: ExportState) -> Value {
    match state {
        ExportState::Idle => json!({"state": "idle"}),
        ExportState::Running { done, frames, out } => {
            json!({"state": "running", "done": done, "frames": frames, "path": out.to_string_lossy()})
        }
        ExportState::Done(out) => json!({"state": "done", "path": out.to_string_lossy()}),
        ExportState::Failed(error) => json!({"state": "failed", "error": error}),
    }
}

// --- selections and effects -------------------------------------------------------------------

fn points_of(value: &Value) -> Vec<[f32; 2]> {
    let number = |v: &Value| v.as_f64().unwrap_or_default() as f32;
    let list = value.as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .map(|p| [number(&p[0]), number(&p[1])])
        .collect()
}

fn known_mask(work: &Work, value: &Value) -> Result<u32, String> {
    let id = value.as_u64().and_then(|v| u32::try_from(v).ok());
    id.filter(|id| work.motion.mask(*id).is_some())
        .ok_or_else(|| {
            let ids: Vec<_> = work.motion.masks.iter().map(|m| m.id.to_string()).collect();
            if ids.is_empty() {
                format!("There is no mask {value}: there are no masks yet. Make one with select.")
            } else {
                format!(
                    "There is no mask {value}. The masks are: {}.",
                    ids.join(", ")
                )
            }
        })
}

fn select(work: &mut Work, args: &Value) -> Result<Value, String> {
    let shape = args["shape"].as_str().unwrap_or_default();
    let points = points_of(&args["points"]);
    let (least, most, what) = match shape {
        "all" => (0, 0, "no points"),
        "rectangle" | "ellipse" => (2, 2, "two points, opposite corners"),
        "lasso" => (3, POINTS, "3 to 2000 points around the area"),
        "brush" => (1, POINTS, "1 to 2000 points along the stroke"),
        _ => (1, 1, "one point to start from"),
    };
    if points.len() < least || points.len() > most {
        return Err(format!(
            "{shape} takes {what}; {} were given.",
            points.len()
        ));
    }
    for (key, only) in [
        ("tolerance", "wand"),
        ("connected", "wand"),
        ("size", "brush"),
        ("hardness", "brush"),
        ("opacity", "brush"),
    ] {
        if args.get(key).is_some() && shape != only {
            return Err(format!("`{key}` only applies to the {only} shape."));
        }
    }
    let mode = args["mode"].as_str().unwrap_or("new");
    let target = if args["mask"].is_null() {
        match mode {
            "new" => None,
            _ => work.selection.filter(|id| work.motion.mask(*id).is_some()),
        }
    } else {
        Some(known_mask(work, &args["mask"])?)
    };
    if target.is_none() && matches!(mode, "subtract" | "intersect") {
        return Err(format!(
            "Nothing is selected to {mode} with. Pass mask, or make a selection with mode new."
        ));
    }
    if target.is_none() && work.full() {
        return Err(
            "There are already 16 masks. Pass mask to reuse one, or remove_mask one.".into(),
        );
    }
    let number = |key: &str, default: f32| args[key].as_f64().map_or(default, |v| v as f32);
    let size = work.motion.mask_size;
    let mut picked = match shape {
        "all" => recipe::everything(size),
        "rectangle" => recipe::rectangle(size, points[0], points[1]),
        "ellipse" => recipe::ellipse(size, points[0], points[1]),
        "lasso" => recipe::lasso(size, &points),
        "brush" => {
            let width = number("size", 0.09);
            if !(0.004..=0.5).contains(&width) {
                return Err(format!("`size` must be from 0.004 to 0.5, not {width}."));
            }
            recipe::brush(
                size,
                &points,
                width,
                number("hardness", 0.7),
                number("opacity", 1.0),
            )
        }
        _ => work.palette.select(
            work.pixel(points[0]),
            number("tolerance", 0.3),
            args["connected"].as_bool().unwrap_or(true),
        ),
    };
    if matches!(mode, "new" | "add") && picked.iter().all(|v| *v == 0) {
        return Err("That shape covers no pixels. Give points further apart.".into());
    }
    let combine = match mode {
        "new" => Combine::Replace,
        "add" => Combine::Add,
        "subtract" => Combine::Subtract,
        // what both have is what is left after taking away all that is outside the shape
        _ => {
            picked.iter_mut().for_each(|v| *v = 255 - *v);
            Combine::Subtract
        }
    };
    work.set_selection(target);
    let id = work
        .select(&picked, combine)
        .ok_or("No mask could be made. Remove one with remove_mask.")?;
    let mut done = mask_value(work, id);
    done["hint"] = json!("Call view with show_selection: true to check the area.");
    Ok(done)
}

fn set_mask(work: &mut Work, args: &Value) -> Result<Value, String> {
    let id = known_mask(work, &args["id"])?;
    if ["name", "feather", "inverted"]
        .iter()
        .all(|k| args.get(k).is_none())
    {
        return Err("Nothing to change: pass name, feather or inverted.".into());
    }
    let name = match args["name"].as_str().map(str::trim) {
        Some(n) if n.is_empty() || n.chars().count() > 60 => {
            return Err("`name` must be 1 to 60 characters.".into());
        }
        name => name,
    };
    if let (Some(name), Some(mask)) = (name, work.motion.mask_mut(id)) {
        mask.name = name.to_owned();
    }
    let before = work.selection;
    work.set_selection(Some(id));
    if let Some(mask) = work.motion.mask(id) {
        let feather = args["feather"].as_f64().map_or(mask.feather, |v| v as f32);
        let inverted = args["inverted"].as_bool().unwrap_or(mask.inverted);
        work.set_edge(feather, inverted);
    }
    work.set_selection(before);
    Ok(mask_value(work, id))
}

fn remove_mask(work: &mut Work, args: &Value) -> Result<Value, String> {
    let id = known_mask(work, &args["id"])?;
    let before = work.selection;
    let used: Vec<usize> = (0..work.motion.effects.len())
        .filter(|i| work.motion.effects[*i].mask == Some(id))
        .collect();
    work.remove_area(id);
    work.set_selection(before);
    Ok(json!({"removed": id, "effects_switched_off": used, "masks": masks(work)}))
}

/// The mask asked for: none given is the selection, null the whole picture.
fn mask_for(work: &Work, args: &Value) -> Result<Option<u32>, String> {
    match args.get("mask") {
        None => Ok(work.selection.filter(|id| work.motion.mask(*id).is_some())),
        Some(Value::Null) => Ok(None),
        Some(id) => known_mask(work, id).map(Some),
    }
}

fn color_of(value: &Value) -> Option<[u8; 3]> {
    let list = value.as_array()?;
    let part = |i: usize| u8::try_from(list.get(i)?.as_u64()?).ok();
    (list.len() == 3).then_some([part(0)?, part(1)?, part(2)?])
}

fn put_settings(kind: &mut Kind, settings: &Value) -> Result<(), String> {
    let Some(given) = settings.as_object() else {
        return Ok(());
    };
    let name = kind.name();
    for (key, value) in given {
        if key == "color"
            && let Some(color) = kind.color_mut()
        {
            *color = color_of(value)
                .ok_or("`color` must be [r, g, b] with whole numbers from 0 to 255.")?;
            continue;
        }
        let mut known = Vec::new();
        let mut found = false;
        for (label, v, range, ..) in kind.settings() {
            let label = label.to_lowercase();
            if label == *key {
                let (low, high) = (*range.start(), *range.end());
                let number = value.as_f64().map(|n| n as f32);
                *v = number.filter(|n| range.contains(n)).ok_or_else(|| {
                    format!("{name} `{key}` must be a number from {low} to {high}, not {value}.")
                })?;
                found = true;
                break;
            }
            known.push(label);
        }
        if !found {
            if kind.color_mut().is_some() {
                known.push("color".into());
            }
            // the loop stopped early only when it found the key, so this is all of them
            return Err(format!(
                "{name} has no setting `{key}`. It has: {}.",
                known.join(", ")
            ));
        }
    }
    Ok(())
}

/// Beat and filter, as both adding and changing take them.
fn put_extras(effect: &mut Effect, args: &Value) -> Result<(), String> {
    if let Some(beat) = args["beat"].as_f64() {
        effect.beat = beat as f32;
    }
    match args.get("filter") {
        None => {}
        Some(Value::Null) => effect.filter = None,
        Some(given) => {
            if effect.filter.is_none() && given.get("color").is_none() {
                return Err("A new `filter` needs a color: {\"color\": [r, g, b]}.".into());
            }
            let mut filter = effect.filter.unwrap_or_default();
            if let Some(color) = given.get("color") {
                filter.color = color_of(color).ok_or("`color` must be [r, g, b].")?;
            }
            if let Some(t) = given["tolerance"].as_f64() {
                filter.tolerance = t as f32;
            }
            if let Some(exclude) = given["exclude"].as_bool() {
                filter.exclude = exclude;
            }
            effect.filter = Some::<Filter>(filter);
        }
    }
    Ok(())
}

fn too_many() -> String {
    format!(
        "A picture takes {} effects at most. Remove one with remove_effect first.",
        recipe::MAX_EFFECTS
    )
}

/// Adds as the window's button does, on `mask`, and leaves the selection as it was.
fn add(work: &mut Work, mask: Option<u32>, effects: Vec<Effect>) -> Result<(), String> {
    if work.motion.effects.len() + effects.len() > recipe::MAX_EFFECTS {
        return Err(too_many());
    }
    let before = work.selection;
    work.set_selection(mask);
    work.add(effects);
    work.set_selection(before);
    Ok(())
}

fn add_effect(work: &mut Work, args: &Value) -> Result<Value, String> {
    let kind = Kind::all()
        .into_iter()
        .find(|k| args["kind"] == k.name())
        .ok_or("Unknown effect kind; see describe_effects.")?;
    let mask = mask_for(work, args)?;
    let mut effect = Effect {
        on: true,
        mask,
        filter: None,
        beat: 0.0,
        kind,
    };
    put_settings(&mut effect.kind, &args["settings"])?;
    put_extras(&mut effect, args)?;
    add(work, mask, vec![effect])?;
    Ok(effect_value(work.effect, &work.motion.effects[work.effect]))
}

fn effect_index(work: &Work, value: &Value) -> Result<usize, String> {
    let count = work.motion.effects.len();
    value
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .filter(|i| *i < count)
        .ok_or_else(|| match count {
            0 => "There are no effects yet. Add one with add_effect.".into(),
            _ => format!(
                "There is no effect {value}. Indices run from 0 to {}.",
                count - 1
            ),
        })
}

fn set_effect(work: &mut Work, args: &Value) -> Result<Value, String> {
    let index = effect_index(work, &args["index"])?;
    if ["on", "settings", "mask", "beat", "filter"]
        .iter()
        .all(|k| args.get(k).is_none())
    {
        return Err("Nothing to change: pass on, settings, mask, beat or filter.".into());
    }
    let mut effect = work.motion.effects[index].clone();
    if args.get("mask").is_some() {
        effect.mask = mask_for(work, args)?;
    }
    if let Some(on) = args["on"].as_bool() {
        effect.on = on;
    }
    if effect.on && effect.mask.is_some_and(|id| work.motion.mask(id).is_none()) {
        return Err("This effect's mask was removed. Pass mask (an ID, or null) too.".into());
    }
    put_settings(&mut effect.kind, &args["settings"])?;
    put_extras(&mut effect, args)?;
    work.motion.effects[index] = effect;
    work.effect = index;
    Ok(effect_value(index, &work.motion.effects[index]))
}

fn apply_preset(work: &mut Work, args: &Value) -> Result<Value, String> {
    let name = args["name"].as_str().unwrap_or_default();
    let (_, make) = recipe::PRESETS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            let names: Vec<_> = recipe::PRESETS.iter().map(|p| p.0).collect();
            format!(
                "There is no preset \"{name}\". The presets are: {}.",
                names.join(", ")
            )
        })?;
    let mask = mask_for(work, args)?;
    add(work, mask, make())?;
    Ok(json!({"effects": effects(work)}))
}

fn play(editor: &mut Editor, args: &Value) -> Reply {
    let loop_secs = document(editor)?.work.loop_secs;
    // with a song the preview runs along it, not round the loop
    let length = editor.song_info().0.unwrap_or(loop_secs);
    if let Some(time) = args["time"].as_f64() {
        if !(0.0..length).contains(&time) {
            return Err(format!(
                "`time` must be from 0 to just under {length:.2} s."
            ));
        }
        editor.transport.clock = time;
    }
    editor.transport.playing = args["playing"].as_bool().unwrap_or_default();
    text(json!({"playing": editor.transport.playing, "time": editor.transport.clock}))
}

// --- view -------------------------------------------------------------------------------------

/// Digits, then `.` and `s`, three by five, a row in each three bits from the top.
const FONT: [u16; 12] = [
    0o75557, 0o26227, 0o71747, 0o71717, 0o55711, 0o74717, 0o74757, 0o71111, 0o75757, 0o75717,
    0o00002, 0o03416,
];

/// An RGBA picture being put together.
struct Sheet {
    width: usize,
    pixels: Vec<u8>,
}

impl Sheet {
    fn fill(&mut self, [x, y]: [usize; 2], [w, h]: [usize; 2], color: [u8; 3]) {
        for row in y..(y + h).min(self.pixels.len() / 4 / self.width) {
            for column in x..(x + w).min(self.width) {
                let i = (row * self.width + column) * 4;
                self.pixels[i..i + 3].copy_from_slice(&color);
            }
        }
    }

    fn label(&mut self, [x, y]: [usize; 2], text: &str, scale: usize) {
        let glyphs: Vec<u16> = text
            .chars()
            .filter_map(|c| match c {
                '0'..='9' => Some(FONT[c as usize - '0' as usize]),
                '.' => Some(FONT[10]),
                's' => Some(FONT[11]),
                _ => None,
            })
            .collect();
        let size = [(glyphs.len() * 4 + 1) * scale, 7 * scale];
        self.fill([x, y], size, [0; 3]);
        for (n, glyph) in glyphs.iter().enumerate() {
            for bit in 0..15 {
                if glyph >> (14 - bit) & 1 == 1 {
                    let at = [x + (n * 4 + 1 + bit % 3) * scale, y + (1 + bit / 3) * scale];
                    self.fill(at, [scale; 2], [255; 3]);
                }
            }
        }
    }
}

/// Tints what is selected in a frame and draws its edge in black and white dashes.
fn outline(rgba: &mut [u8], [w, h]: [usize; 2], shaped: &[u8], mask: [usize; 2]) {
    let cover = |x: usize, y: usize| {
        let at = (y * mask[1] / h) * mask[0] + x * mask[0] / w;
        shaped.get(at).copied().unwrap_or(0)
    };
    let line = (w.max(h) / 400).max(1);
    for y in 0..h {
        for x in 0..w {
            let inside = |x: usize, y: usize| x < w && y < h && cover(x, y) > 127;
            let edge = inside(x, y)
                && !(inside(x.wrapping_sub(line), y)
                    && inside(x + line, y)
                    && inside(x, y.wrapping_sub(line))
                    && inside(x, y + line));
            let pixel = &mut rgba[(y * w + x) * 4..][..3];
            if edge {
                let dash = ((x + y) / (4 * line)).is_multiple_of(2);
                pixel.fill(if dash { 255 } else { 0 });
            } else {
                let amount = u32::from(cover(x, y)) * 90 / 255;
                for (part, tint) in pixel.iter_mut().zip([0, 170, 255]) {
                    *part = ((u32::from(*part) * (255 - amount) + tint * amount) / 255) as u8;
                }
            }
        }
    }
}

fn png(width: usize, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = std::io::Cursor::new(Vec::new());
    let height = rgba.len() / 4 / width;
    image::write_buffer_with_format(
        &mut out,
        rgba,
        width as u32,
        height as u32,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|e| format!("The preview could not be encoded: {e}."))?;
    Ok(out.into_inner())
}

fn view(editor: &mut Editor, frame: &eframe::Frame, args: &Value) -> Reply {
    let clock = editor.transport.clock;
    if editor.remote.offscreen.is_none() {
        let offscreen = Offscreen::new(frame)
            .map_err(|e| format!("Skorch can't draw effects on this computer: {e}."))?;
        editor.remote.offscreen = Some(offscreen);
    }
    let times: Vec<f64> = match args["times"].as_array() {
        Some(list) => list.iter().filter_map(Value::as_f64).collect(),
        None => vec![(clock * 100.0).round() / 100.0],
    };
    if times.is_empty() || times.len() > MOMENTS {
        return Err(format!("`times` takes 1 to {MOMENTS} times in seconds."));
    }
    if times.iter().any(|t| !(0.0..=3600.0).contains(t)) {
        return Err("Each of `times` must be from 0 to 3600 seconds.".into());
    }
    let original = args["original"] == true;
    let times = if original { times[..1].to_vec() } else { times };
    let count = times.len();
    let max_side = args["max_side"]
        .as_u64()
        .unwrap_or(if count == 1 { 1024 } else { 512 });
    if !(64..=u64::from(SHEET)).contains(&max_side) {
        return Err(format!("`max_side` must be from 64 to {SHEET}."));
    }
    // the beat the song has at each time, as an export would draw it
    let beats: Vec<f32> = times.iter().map(|t| editor.beat_at(*t)).collect();
    let columns = (count as f64).sqrt().ceil() as usize;
    let rows = count.div_ceil(columns);
    let gap = 6;

    let Editor {
        document, remote, ..
    } = editor;
    let document = document
        .as_deref_mut()
        .ok_or("No picture is open. Call open first.")?;
    let offscreen = remote.offscreen.as_mut().ok_or("Nothing to draw with.")?;
    let [w, h] = document.picture.image.size;
    // the whole sheet has to fit in SHEET, so many frames are smaller ones
    let scale = (max_side as f64 / w.max(h) as f64)
        .min((SHEET as usize - gap * (columns - 1)) as f64 / (columns * w) as f64)
        .min((SHEET as usize - gap * (rows - 1)) as f64 / (rows * h) as f64)
        .min(1.0);
    let [fw, fh] = [w, h].map(|v| ((v as f64 * scale) as usize).max(1));
    let motion = if original {
        Motion {
            mask_size: document.work.motion.mask_size,
            ..Motion::default()
        }
    } else {
        document.shown()
    };
    let selected = document
        .work
        .selection
        .and_then(|id| document.work.motion.mask(id));
    let width = columns * fw + gap * (columns - 1);
    let height = rows * fh + gap * (rows - 1);
    let mut sheet = Sheet {
        width,
        pixels: [24, 24, 28, 255].repeat(width * height),
    };
    let image: &Arc<ColorImage> = &document.picture.image;
    let mut drawn = Vec::new();
    for (i, &time) in times.iter().enumerate() {
        let moment = Moment {
            time,
            beat: beats[i],
            loop_secs: Some(document.work.loop_secs),
        };
        offscreen.render(image, &motion, [fw as u32, fh as u32], moment, &mut drawn);
        if drawn.len() != fw * fh * 4 {
            return Err("The preview could not be drawn. Try a smaller max_side.".into());
        }
        drawn.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        if args["show_selection"] == true
            && let Some(mask) = selected
        {
            outline(&mut drawn, [fw, fh], &mask.shaped, mask.size);
        }
        let at = [(i % columns) * (fw + gap), (i / columns) * (fh + gap)];
        for y in 0..fh {
            let to = ((at[1] + y) * width + at[0]) * 4;
            sheet.pixels[to..to + fw * 4].copy_from_slice(&drawn[y * fw * 4..(y + 1) * fw * 4]);
        }
        if count > 1 {
            sheet.label(at, &format!("{time:.2}s"), (fw.min(fh) / 120).clamp(2, 6));
        }
    }
    let mut caption = if original {
        format!("The picture without effects, {fw}x{fh}.")
    } else {
        let list: Vec<_> = times.iter().map(|t| format!("{t:.2}")).collect();
        format!(
            "Frames {fw}x{fh} at {} s of a {} s loop, left to right then down.",
            list.join(", "),
            document.work.loop_secs
        )
    };
    if args["show_selection"] == true {
        caption += match selected {
            Some(_) => " The selected area is tinted blue and outlined.",
            None => " Nothing is selected, so there is no outline.",
        };
    }
    Ok(vec![
        Content::Text(caption),
        Content::Png(png(width, &sheet.pixels)?),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use skorch_engine::recipe::{Palette, mask_size};

    fn work() -> Work {
        let size = mask_size([200, 100]);
        let motion = Motion {
            mask_size: size,
            ..Motion::default()
        };
        Work::new(
            motion,
            6.0,
            Palette::new(vec![128; size[0] * size[1] * 4], size),
        )
    }

    fn valid(tool: &str, args: Value) -> Result<(), String> {
        let schema = mcp::tools()
            .into_iter()
            .find(|t| t["name"] == tool)
            .unwrap();
        check(&schema["inputSchema"], &args, "")
    }

    #[test]
    fn arguments_are_held_against_the_schema() {
        assert!(valid("select", json!({"shape": "wand", "points": [[0.5, 0.1]]})).is_ok());
        for (tool, args, says) in [
            ("select", json!({}), "`shape` is missing"),
            ("select", json!({"shape": "star"}), "one of"),
            (
                "select",
                json!({"shape": "wand", "points": [[2, 0]]}),
                "from 0 to 1",
            ),
            (
                "select",
                json!({"shape": "all", "colour": 1}),
                "Unknown setting `colour`",
            ),
            ("set_loop", json!({"seconds": 61}), "from 1 to 60"),
            ("set_effect", json!({"index": -1}), "at least 0"),
            ("set_effect", json!({"index": 0.5}), "integer"),
            (
                "add_effect",
                json!({"kind": "Fog", "filter": {"hue": 1}}),
                "`hue`",
            ),
            (
                "export",
                json!({"path": "a", "format": "mp4", "size": [1]}),
                "exactly 2",
            ),
        ] {
            let error = valid(tool, args).unwrap_err();
            assert!(error.contains(says), "{tool}: {error}");
        }
    }

    #[test]
    fn select_add_change_and_undo_by_name() {
        let mut work = work();
        let done = select(
            &mut work,
            &json!({"shape": "rectangle", "points": [[0, 0], [1, 0.5]]}),
        )
        .unwrap();
        assert_eq!(done["coverage"], 0.5);
        work.commit_as("AI: select");
        let id = done["id"].as_u64().unwrap();
        let done = select(
            &mut work,
            &json!({"shape": "rectangle", "points": [[0, 0], [0.5, 1]], "mode": "intersect"}),
        )
        .unwrap();
        assert_eq!(
            (done["id"].as_u64(), &done["coverage"]),
            (Some(id), &json!(0.25))
        );

        let fog = add_effect(
            &mut work,
            &json!({"kind": "Fog", "settings": {"opacity": 0.5}}),
        )
        .unwrap();
        assert_eq!(
            (fog["mask"].as_u64(), &fog["settings"]["opacity"]),
            (Some(id), &json!(0.5))
        );
        work.commit_as("AI: add Fog");
        let error =
            set_effect(&mut work, &json!({"index": 0, "settings": {"opacty": 1}})).unwrap_err();
        assert!(
            error.contains("opacity") && error.contains("color"),
            "{error}"
        );
        let error =
            set_effect(&mut work, &json!({"index": 0, "settings": {"opacity": 2}})).unwrap_err();
        assert!(error.contains("from 0 to 1"), "{error}");
        assert_eq!(work.travel(true).as_deref(), Some("AI: add Fog"));
        assert!(work.motion.effects.is_empty());
        assert_eq!(work.travel(false).as_deref(), Some("AI: add Fog"));
        assert_eq!(work.motion.effects.len(), 1);
    }

    #[test]
    fn relative_paths_and_taken_files_are_refused() {
        assert!(path_of(&json!("a.png")).is_err());
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(
            free(file.path(), &json!({}))
                .unwrap_err()
                .contains("overwrite")
        );
        assert!(free(file.path(), &json!({"overwrite": true})).is_ok());
    }
}
