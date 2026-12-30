//! The recipe being edited and the state of the tools. Nothing here draws, so the window, an AI
//! bridge and the tests all drive the editor the same way. Points are 0..1 across and down the
//! picture. Call [`Work::commit`] after a change to make it one undo step.
use eframe::egui::Modifiers;
use skorch_engine::recipe::{self, Combine, Effect, Motion, Palette};
use std::sync::Arc;

/// How many steps can be undone.
pub const HISTORY: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Wand,
    Color,
    Brush,
    Eraser,
    Lasso,
    Rectangle,
    Ellipse,
    Entire,
}

impl Tool {
    pub const ALL: [Self; 8] = [
        Self::Wand,
        Self::Color,
        Self::Brush,
        Self::Eraser,
        Self::Lasso,
        Self::Rectangle,
        Self::Ellipse,
        Self::Entire,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Wand => "Wand",
            Self::Color => "Color",
            Self::Brush => "Brush",
            Self::Eraser => "Eraser",
            Self::Lasso => "Lasso",
            Self::Rectangle => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Entire => "Entire picture",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Wand => "Click to select touching pixels of a similar color",
            Self::Color => "Click to select a similar color everywhere",
            Self::Brush => "Paint the area. Hold Alt to erase",
            Self::Eraser => "Paint over what should not be selected",
            Self::Lasso => "Draw around the area",
            Self::Rectangle => "Drag out a rectangle",
            Self::Ellipse => "Drag out an ellipse",
            Self::Entire => "Select the whole picture",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Wand => "W",
            Self::Color => "C",
            Self::Brush => "B",
            Self::Eraser => "E",
            Self::Lasso => "L",
            Self::Rectangle => "R",
            Self::Ellipse => "O",
            Self::Entire => "A",
        }
    }

    pub fn paints(self) -> bool {
        matches!(self, Self::Brush | Self::Eraser)
    }
}

/// What undo goes back to.
#[derive(Clone)]
struct Step {
    motion: Motion,
    loop_secs: f64,
    selection: Option<u32>,
    effect: usize,
    /// What the change that led here was called, if anything.
    name: String,
}

/// A tool at work, from the press to the release.
pub struct Gesture {
    mode: Combine,
    pub points: Vec<[f32; 2]>,
    /// The brush's: the area painted, what was in it before, and the stroke so far.
    paint: Option<(u32, Arc<Vec<u8>>, Vec<u8>)>,
}

impl Gesture {
    /// Whether it has an outline to show while it is drawn.
    pub fn outlines(&self) -> bool {
        self.paint.is_none()
    }
}

/// The last Wand or Color click, so that the tolerance can redo it.
struct Click {
    mask: u32,
    point: [usize; 2],
    connected: bool,
    base: Arc<Vec<u8>>,
    mode: Combine,
}

pub struct Work {
    pub motion: Motion,
    /// Seconds one loop of the animation lasts.
    pub loop_secs: f64,
    /// The area the tools change, and that a new effect takes. `None` is nothing selected.
    pub selection: Option<u32>,
    /// The effect whose settings show.
    pub effect: usize,
    pub tool: Tool,
    pub mode: Combine,
    pub tolerance: f32,
    /// The brush's width, as a share of the picture's shorter side.
    pub size: f32,
    pub hardness: f32,
    pub opacity: f32,
    /// The picture's colors, for the color tools.
    pub palette: Palette,
    pub gesture: Option<Gesture>,
    click: Option<Click>,
    /// The state as of the last step kept, and the steps before and after it.
    now: Step,
    undo: Vec<Step>,
    redo: Vec<Step>,
}

impl Work {
    /// `motion.mask_size` must already be the picture's, and `palette` made at that size.
    pub fn new(motion: Motion, loop_secs: f64, palette: Palette) -> Self {
        // nothing, so an opened file plays without the tint of an area over it
        let selection = None;
        let now = Step {
            motion: motion.clone(),
            loop_secs,
            selection,
            effect: 0,
            name: String::new(),
        };
        Self {
            motion,
            loop_secs,
            selection,
            effect: 0,
            tool: Tool::Wand,
            mode: Combine::Replace,
            tolerance: 0.3,
            size: 0.09,
            hardness: 0.7,
            opacity: 1.0,
            palette,
            gesture: None,
            click: None,
            now,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    fn step(&self) -> Step {
        Step {
            motion: self.motion.clone(),
            loop_secs: self.loop_secs,
            selection: self.selection,
            effect: self.effect,
            name: String::new(),
        }
    }

    /// Keeps what changed as one step. Called whenever no drag is under way, so a drag is one.
    pub fn commit(&mut self) {
        self.commit_as("");
    }

    /// `commit`, with a name that `travel` gives back.
    pub fn commit_as(&mut self, name: &str) {
        if self.now.motion == self.motion && self.now.loop_secs == self.loop_secs {
            (self.now.selection, self.now.effect) = (self.selection, self.effect);
            return;
        }
        let mut now = self.step();
        now.name = name.into();
        self.undo.push(std::mem::replace(&mut self.now, now));
        if self.undo.len() > HISTORY {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
            || self.now.motion != self.motion
            || self.now.loop_secs != self.loop_secs
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The name of the step undo would take back, empty for a person's own.
    pub fn undo_name(&self) -> &str {
        if self.now.motion == self.motion && self.now.loop_secs == self.loop_secs {
            &self.now.name
        } else {
            ""
        }
    }

    /// One step back, or forward again. Gives the name of the change taken back or made again.
    pub fn travel(&mut self, back: bool) -> Option<String> {
        self.commit();
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let step = from.pop()?;
        let name = if back { &self.now.name } else { &step.name }.clone();
        to.push(self.now.clone());
        self.motion = step.motion.clone();
        self.loop_secs = step.loop_secs;
        self.selection = step.selection;
        self.effect = step.effect;
        self.now = step;
        self.gesture = None;
        self.click = None;
        Some(name)
    }

    pub fn set_selection(&mut self, selection: Option<u32>) {
        self.selection = selection.filter(|id| self.motion.mask(*id).is_some());
        self.click = None;
    }

    pub fn choose_tool(&mut self, tool: Tool) {
        self.tool = tool;
        self.gesture = None;
        self.click = None;
    }

    pub fn choose_effect(&mut self, index: usize) {
        self.effect = index;
        let mask = self.motion.effects.get(index).and_then(|e| e.mask);
        self.set_selection(mask);
    }

    /// Whether another area can be made.
    pub fn full(&self) -> bool {
        self.motion.masks.len() >= recipe::MAX_MASKS
    }

    /// The area a tool changes: the selection, or a new one. Taking away from nothing makes none.
    fn target(&mut self, mode: Combine) -> Option<u32> {
        if let Some(id) = self.selection.filter(|id| self.motion.mask(*id).is_some()) {
            return Some(id);
        }
        if mode == Combine::Subtract || self.full() {
            return None;
        }
        let number = (1..)
            .find(|n| {
                let name = format!("Area {n}");
                self.motion.masks.iter().all(|m| m.name != name)
            })
            .unwrap_or(1);
        let id = self.motion.try_new_mask(format!("Area {number}"))?.id;
        self.selection = Some(id);
        Some(id)
    }

    fn drawn(&self, id: u32) -> Arc<Vec<u8>> {
        self.motion
            .mask(id)
            .map_or_else(Default::default, |m| m.drawn.clone())
    }

    /// Makes the area `base` with `picked` put in or taken out. In an inverted area that is done
    /// to what shows as selected, not to what is kept.
    fn put(&mut self, id: u32, base: &[u8], picked: &[u8], mode: Combine) {
        let size = self.motion.mask_size;
        let Some(mask) = self.motion.mask_mut(id) else {
            return;
        };
        let flip = |v: &mut Vec<u8>| v.iter_mut().for_each(|v| *v = 255 - *v);
        let mut drawn = base.to_vec();
        drawn.resize(size[0] * size[1], 0);
        if mask.inverted {
            flip(&mut drawn);
        }
        recipe::combine(&mut drawn, picked, mode);
        if mask.inverted {
            flip(&mut drawn);
        }
        mask.drawn = Arc::new(drawn);
        mask.reshape();
    }

    /// Puts `picked` (a byte per mask pixel) into the selection, making an area without one.
    /// The way every selection tool ends, and the one to call with a shape made elsewhere.
    pub fn select(&mut self, picked: &[u8], mode: Combine) -> Option<u32> {
        let id = self.target(mode)?;
        let base = self.drawn(id);
        self.put(id, &base, picked, mode);
        Some(id)
    }

    /// Softens and inverts the selected area.
    pub fn set_edge(&mut self, feather: f32, inverted: bool) {
        let Some(mask) = self.selection.and_then(|id| self.motion.mask_mut(id)) else {
            return;
        };
        if (mask.feather, mask.inverted) == (feather, inverted) {
            return;
        }
        if mask.inverted != inverted {
            self.click = None;
        }
        (mask.feather, mask.inverted) = (feather, inverted);
        mask.reshape();
    }

    pub fn remove_area(&mut self, id: u32) {
        self.motion.remove_mask(id);
        self.set_selection(None);
    }

    /// How a gesture started with these keys held combines.
    pub fn mode_with(&self, keys: Modifiers) -> Combine {
        if self.tool == Tool::Eraser || keys.alt {
            Combine::Subtract
        } else if keys.shift || self.tool == Tool::Brush {
            Combine::Add
        } else {
            self.mode
        }
    }

    /// The mask pixel at a point.
    pub fn pixel(&self, at: [f32; 2]) -> [usize; 2] {
        std::array::from_fn(|i| {
            let side = self.motion.mask_size[i];
            ((at[i].max(0.0) * side as f32) as usize).min(side.saturating_sub(1))
        })
    }

    /// How far apart two points are, in mask pixels, across and down.
    fn apart(&self, a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
        std::array::from_fn(|i| (a[i] - b[i]).abs() * self.motion.mask_size[i] as f32)
    }

    fn stroke(&self, points: &[[f32; 2]]) -> Vec<u8> {
        recipe::brush(
            self.motion.mask_size,
            points,
            self.size,
            self.hardness,
            self.opacity,
        )
    }

    /// A press on the picture.
    pub fn press(&mut self, at: [f32; 2], keys: Modifiers) {
        let mode = self.mode_with(keys);
        self.click = None;
        self.gesture = None;
        match self.tool {
            Tool::Wand | Tool::Color => {
                let Some(mask) = self.target(mode) else {
                    return;
                };
                let click = Click {
                    mask,
                    point: self.pixel(at),
                    connected: self.tool == Tool::Wand,
                    base: self.drawn(mask),
                    mode,
                };
                self.click = Some(click);
                self.retolerate();
            }
            Tool::Brush | Tool::Eraser => {
                let Some(id) = self.target(mode) else {
                    return;
                };
                let base = self.drawn(id);
                let stroke = self.stroke(&[at]);
                self.put(id, &base, &stroke, mode);
                self.gesture = Some(Gesture {
                    mode,
                    points: vec![at],
                    paint: Some((id, base, stroke)),
                });
            }
            Tool::Lasso | Tool::Rectangle | Tool::Ellipse => {
                self.gesture = Some(Gesture {
                    mode,
                    points: vec![at],
                    paint: None,
                });
            }
            Tool::Entire => self.entire(mode),
        }
    }

    pub fn drag(&mut self, at: [f32; 2]) {
        let Some(mut gesture) = self.gesture.take() else {
            return;
        };
        let apart = gesture.points.last().map_or(f32::MAX, |p| {
            let [x, y] = self.apart(*p, at);
            x.hypot(y)
        });
        match self.tool {
            Tool::Rectangle | Tool::Ellipse => {
                gesture.points.truncate(1);
                gesture.points.push(at);
            }
            _ if apart < 1.5 => {}
            _ => {
                if gesture.paint.is_some() {
                    let from = *gesture.points.last().unwrap_or(&at);
                    let more = self.stroke(&[from, at]);
                    if let Some((id, base, stroke)) = &mut gesture.paint {
                        recipe::combine(stroke, &more, Combine::Add);
                        self.put(*id, base, stroke, gesture.mode);
                    }
                }
                gesture.points.push(at);
            }
        }
        self.gesture = Some(gesture);
    }

    pub fn release(&mut self) {
        let Some(gesture) = self.gesture.take() else {
            return;
        };
        if gesture.paint.is_some() {
            return;
        }
        let points = &gesture.points;
        let (Some(&first), Some(&last)) = (points.first(), points.last()) else {
            return;
        };
        let tiny = self.apart(first, last).iter().any(|v| *v < 2.0);
        let size = self.motion.mask_size;
        let picked = match self.tool {
            Tool::Rectangle if !tiny => recipe::rectangle(size, first, last),
            Tool::Ellipse if !tiny => recipe::ellipse(size, first, last),
            Tool::Lasso if points.len() > 2 => recipe::lasso(size, points),
            _ => return,
        };
        self.select(&picked, gesture.mode);
    }

    pub fn entire(&mut self, mode: Combine) {
        self.click = None;
        self.select(&recipe::everything(self.motion.mask_size), mode);
    }

    /// Does the last Wand or Color click again, with the tolerance as it is now.
    pub fn retolerate(&mut self) {
        let Some(click) = self.click.take() else {
            return;
        };
        let picked = self
            .palette
            .select(click.point, self.tolerance, click.connected);
        self.put(click.mask, &click.base, &picked, click.mode);
        self.click = Some(click);
    }

    /// The eyedropper: the shown effect's filter takes the color at a point.
    pub fn pick(&mut self, at: [f32; 2]) {
        let color = self.palette.at(self.pixel(at));
        let effect = self.motion.effects.get_mut(self.effect);
        if let (Some(color), Some(filter)) = (color, effect.and_then(|e| e.filter.as_mut())) {
            filter.color = color;
        }
    }

    /// Adds effects on the selection, or on the entire picture without one, and shows the first.
    pub fn add(&mut self, effects: Vec<Effect>) {
        let mask = self.selection.filter(|id| self.motion.mask(*id).is_some());
        let first = self.motion.effects.len();
        for mut effect in effects {
            if self.motion.effects.len() < recipe::MAX_EFFECTS {
                effect.mask = mask;
                self.motion.effects.push(effect);
            }
        }
        if self.motion.effects.len() > first {
            self.effect = first;
        }
    }

    pub fn remove(&mut self, index: usize) {
        if index >= self.motion.effects.len() {
            return;
        }
        self.motion.effects.remove(index);
        if self.effect > index || self.effect >= self.motion.effects.len() {
            self.effect = self.effect.saturating_sub(1);
        }
    }

    /// Draws an effect earlier (`up`, under the others) or later.
    pub fn move_effect(&mut self, index: usize, up: bool) {
        let other = if up {
            index.checked_sub(1)
        } else {
            Some(index + 1)
        };
        let Some(other) = other.filter(|o| *o < self.motion.effects.len()) else {
            return;
        };
        self.motion.effects.swap(index, other);
        if self.effect == index {
            self.effect = other;
        } else if self.effect == other {
            self.effect = index;
        }
    }

    /// The recipe as it is saved: without areas that hold nothing and that no effect uses.
    pub fn finished(&self) -> Motion {
        let mut motion = self.motion.clone();
        let effects = &motion.effects;
        motion.masks.retain(|m| {
            effects.iter().any(|e| e.mask == Some(m.id)) || m.shaped.iter().any(|v| *v > 0)
        });
        motion
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skorch_engine::recipe::{Filter, mask_size};

    fn snow() -> Vec<Effect> {
        recipe::light_snow()
    }

    /// A picture 400 by 200: red on the left half, blue on the right.
    fn work() -> Work {
        let size = mask_size([400, 200]);
        let pixels = (0..size[0] * size[1])
            .flat_map(|i| {
                if i % size[0] < size[0] / 2 {
                    [220, 20, 20, 255]
                } else {
                    [20, 20, 220, 255]
                }
            })
            .collect();
        let motion = Motion {
            mask_size: size,
            ..Motion::default()
        };
        Work::new(motion, 6.0, Palette::new(pixels, size))
    }

    /// How much of the mask pixel at (x, y) is selected.
    fn at(work: &Work, x: usize, y: usize) -> u8 {
        let id = work.selection.expect("a selection");
        work.motion.mask(id).unwrap().shaped[y * work.motion.mask_size[0] + x]
    }

    /// A mask pixel as a point of the picture.
    fn p(x: usize, y: usize) -> [f32; 2] {
        [x as f32 / 1024.0, y as f32 / 512.0]
    }

    fn drag(work: &mut Work, from: [f32; 2], to: [f32; 2], keys: Modifiers) {
        work.press(from, keys);
        work.drag(to);
        work.release();
        work.commit();
    }

    #[test]
    fn undo_goes_back_a_step_and_redo_forward() {
        let mut work = work();
        work.add(snow());
        work.commit();
        work.tool = Tool::Rectangle;
        drag(&mut work, p(10, 10), p(100, 100), Modifiers::NONE);
        // nothing changed, so nothing is kept
        work.commit();
        assert_eq!(work.undo.len(), 2);
        work.travel(true);
        assert!(work.motion.masks.is_empty() && work.selection.is_none());
        assert_eq!(work.motion.effects.len(), 1);
        work.travel(true);
        assert!(work.motion.effects.is_empty() && !work.can_undo());
        work.travel(true);
        work.travel(false);
        work.travel(false);
        assert_eq!(at(&work, 50, 50), 255);
        // a change after going back drops what was ahead
        work.travel(true);
        work.remove(0);
        work.commit();
        assert!(!work.can_redo());
        // the loop's length is a step too
        work.loop_secs = 9.0;
        work.commit();
        work.travel(true);
        assert_eq!(work.loop_secs, 6.0);
        for _ in 0..HISTORY + 10 {
            work.add(snow());
            work.remove(0);
            work.add(snow());
            work.commit();
            work.motion.effects[0].beat = 1.0 - work.motion.effects[0].beat;
            work.commit();
        }
        assert_eq!(work.undo.len(), HISTORY);
    }

    #[test]
    fn the_tools_change_the_selection_on_a_wide_picture() {
        let mut work = work();
        assert_eq!(work.motion.mask_size, [1024, 512]);
        // taking away from nothing makes no area
        work.tool = Tool::Eraser;
        drag(&mut work, p(50, 50), p(60, 60), Modifiers::NONE);
        assert!(work.motion.masks.is_empty());
        work.tool = Tool::Brush;
        work.hardness = 1.0;
        // 40 mask pixels wide, round on a picture twice as wide as high
        work.size = 40.0 / 512.0;
        drag(&mut work, p(100, 100), p(200, 100), Modifiers::NONE);
        assert_eq!((at(&work, 150, 100), at(&work, 150, 160)), (255, 0));
        assert_eq!((at(&work, 150, 118), at(&work, 150, 123)), (255, 0));
        assert_eq!((at(&work, 218, 100), at(&work, 223, 100)), (255, 0));
        assert_eq!(work.motion.masks[0].name, "Area 1");
        work.tool = Tool::Eraser;
        drag(&mut work, p(150, 100), p(150, 100), Modifiers::NONE);
        assert_eq!((at(&work, 150, 100), at(&work, 110, 100)), (0, 255));
        // a rectangle replaces, adds with Shift and takes away with Alt
        work.tool = Tool::Rectangle;
        drag(&mut work, p(0, 0), p(50, 50), Modifiers::NONE);
        assert_eq!((at(&work, 10, 10), at(&work, 110, 100)), (255, 0));
        drag(&mut work, p(300, 300), p(350, 350), Modifiers::SHIFT);
        assert_eq!((at(&work, 10, 10), at(&work, 320, 320)), (255, 255));
        drag(&mut work, p(0, 0), p(20, 20), Modifiers::ALT);
        assert_eq!((at(&work, 10, 10), at(&work, 30, 30)), (0, 255));
        // a click that drags nothing out leaves it be
        drag(&mut work, p(400, 400), p(400, 400), Modifiers::NONE);
        assert_eq!(at(&work, 30, 30), 255);
        // inverted, adding still adds to what shows
        work.set_edge(0.0, true);
        work.commit();
        assert_eq!(at(&work, 30, 30), 0);
        drag(&mut work, p(20, 20), p(40, 40), Modifiers::SHIFT);
        assert_eq!(at(&work, 30, 30), 255);
        work.set_selection(None);
        work.tool = Tool::Ellipse;
        drag(&mut work, p(0, 0), p(200, 100), Modifiers::NONE);
        assert_eq!(work.motion.masks[1].name, "Area 2");
        assert_eq!((at(&work, 100, 50), at(&work, 5, 5)), (255, 0));
        work.tool = Tool::Lasso;
        work.press(p(500, 100), Modifiers::NONE);
        work.drag(p(700, 100));
        work.drag(p(700, 300));
        work.drag(p(500, 300));
        work.release();
        assert_eq!((at(&work, 600, 200), at(&work, 100, 50)), (255, 0));
    }

    #[test]
    fn the_tolerance_redoes_the_last_click() {
        let mut work = work();
        work.tolerance = 0.2;
        work.press(p(10, 10), Modifiers::NONE);
        work.commit();
        assert_eq!((at(&work, 100, 100), at(&work, 900, 100)), (255, 0));
        work.tolerance = 1.0;
        work.retolerate();
        work.commit();
        assert_eq!(at(&work, 900, 100), 255);
        work.tolerance = 0.2;
        work.retolerate();
        assert_eq!(at(&work, 900, 100), 0);
        work.travel(true);
        work.travel(true);
        // the click is forgotten once undone, so the tolerance changes nothing
        work.retolerate();
        assert_eq!(at(&work, 900, 100), 0);
        work.tool = Tool::Entire;
        work.entire(Combine::Replace);
        assert_eq!(at(&work, 900, 100), 255);
    }

    #[test]
    fn a_new_effect_takes_the_selection_or_the_whole_picture() {
        let mut work = work();
        work.add(snow());
        assert_eq!(work.motion.effects[0].mask, None);
        work.tool = Tool::Ellipse;
        drag(&mut work, p(100, 100), p(300, 300), Modifiers::NONE);
        let area = work.selection.unwrap();
        work.add(recipe::dreamy());
        assert_eq!(work.effect, 1);
        assert!(
            work.motion.effects[1..]
                .iter()
                .all(|e| e.mask == Some(area))
        );
        // choosing an effect takes up its area
        work.choose_effect(0);
        assert_eq!(work.selection, None);
        work.choose_effect(1);
        assert_eq!(work.selection, Some(area));
        work.move_effect(1, true);
        assert_eq!((work.effect, work.motion.effects[1].mask), (0, None));
        work.remove(0);
        assert_eq!(work.effect, 0);
        // an empty area nothing uses is not saved; a used one is
        work.set_selection(None);
        work.tool = Tool::Brush;
        work.opacity = 0.0;
        drag(&mut work, p(5, 5), p(5, 5), Modifiers::NONE);
        assert_eq!(work.motion.masks.len(), 2);
        assert_eq!(work.finished().masks.len(), 1);
    }

    #[test]
    fn the_eyedropper_sets_the_shown_effects_color() {
        let mut work = work();
        work.pick(p(10, 10));
        work.add(snow());
        work.pick(p(10, 10));
        assert_eq!(work.motion.effects[0].filter, None);
        work.motion.effects[0].filter = Some(Filter::default());
        work.commit();
        work.pick([1.0, 1.0]);
        work.commit();
        let color = |work: &Work| work.motion.effects[0].filter.unwrap().color;
        assert_eq!(color(&work), [20, 20, 220]);
        work.travel(true);
        assert_eq!(color(&work), Filter::default().color);
    }
}
