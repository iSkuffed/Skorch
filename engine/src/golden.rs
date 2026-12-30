// The cases that must draw byte for byte as Skratch 0.6.0 drew them (square picture, no loop).
// `include!`d by the test in `draw.rs`, and by the throwaway program that ran Skratch's own
// drawing code to make the reference frames, so it only uses what both have.

type Case = (String, Arc<egui::ColorImage>, Motion, u32, f64, f32);

fn golden_cover(side: usize) -> Arc<egui::ColorImage> {
    Arc::new(egui::ColorImage::new(
        [side, side],
        (0..side * side)
            .map(|i| {
                let (x, y) = (i % side, i / side);
                let dot = (x % 61).abs_diff(30).pow(2) + (y % 53).abs_diff(26).pow(2) < 60;
                if dot {
                    egui::Color32::from_rgb(255, 250, (y % 200) as u8)
                } else {
                    let bright = if (x / 37 + y / 41) % 2 == 0 { 190 } else { 30 };
                    egui::Color32::from_rgb((x * 255 / side) as u8, (y * 255 / side) as u8, bright)
                }
            })
            .collect(),
    ))
}

fn golden_mask(id: u32, inside: impl Fn(f32, f32) -> f32) -> Mask {
    let shaped = (0..1024 * 1024)
        .map(|i| (inside((i % 1024) as f32 + 0.5, (i / 1024) as f32 + 0.5) * 255.0) as u8)
        .collect();
    Mask {
        id,
        shaped: Arc::new(shaped),
        ..Mask::default()
    }
}

fn golden_cases() -> Vec<Case> {
    let masks = [
        None,
        Some(golden_mask(1, |x, _| if x < 512.0 { 1.0 } else { 0.0 })),
        Some(golden_mask(2, |x, y| ((330.0 - (x - 600.0).hypot(y - 450.0)) / 60.0).clamp(0.0, 1.0))),
    ];
    let covers = [golden_cover(256), golden_cover(1000)];
    let mut out: Vec<Case> = Vec::new();
    let effect = |kind: Kind, mask: Option<&Mask>| Effect {
        on: true,
        mask: mask.map(|m| m.id),
        filter: None,
        beat: 0.5,
        kind,
    };
    let motion = |effects: Vec<Effect>, masks: &[&Mask]| Motion {
        masks: masks.iter().map(|&m| m.clone()).collect(),
        effects,
        ..Motion::default()
    };
    // every effect, as it comes and with its sliders at both ends
    for (k, kind) in Kind::all().into_iter().enumerate() {
        let mut lowest = kind.clone();
        for (_, value, range, _, _) in lowest.settings() {
            *value = *range.start();
        }
        let mut highest = kind.clone();
        for (_, value, range, _, _) in highest.settings() {
            *value = *range.end();
        }
        for (m, mask) in masks.iter().enumerate() {
            let used: Vec<&Mask> = mask.iter().collect();
            let made = motion(vec![effect(kind.clone(), mask.as_ref())], &used);
            for (t, (time, beat)) in [(0.0, 0.0), (3.0, 0.8), (40.0, 0.0), (37_000.123, 0.3)]
                .into_iter()
                .enumerate()
            {
                let side = if t == 2 { 513 } else { 256 };
                let cover = covers[usize::from(t % 2 == 1)].clone();
                out.push((format!("{k}-{m}-{t}"), cover, made.clone(), side, time, beat));
            }
        }
        for (e, kind) in [lowest, highest].into_iter().enumerate() {
            let made = motion(vec![effect(kind, None)], &[]);
            out.push((format!("{k}-end{e}"), covers[0].clone(), made, 300, 17.25, 1.0));
        }
    }
    // all of them at once, two of them swaying
    let mut kinds = Kind::all();
    kinds.extend(Kind::all().pop());
    let all = motion(kinds.into_iter().map(|k| effect(k, None)).collect(), &[]);
    for (i, side) in [256, 800, 1080].into_iter().enumerate() {
        out.push((format!("all-{i}"), covers[1].clone(), all.clone(), side, 12.5 + i as f64, 0.6));
    }
    for (name, make) in PRESETS {
        out.push((name.replace(' ', "-"), covers[1].clone(), motion(make(), &[]), 640, 9.75, 0.4));
    }
    out
}
