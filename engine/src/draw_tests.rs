//! These need a graphics card and Mesa or another EGL, so they are ignored by default:
//! `cargo test -p skorch-engine draw -- --ignored --test-threads=1`. No window is opened.
//!
//! `same_as_skratch` wants `SKORCH_GOLDEN`, a folder of the frames Skratch 0.6.0 itself drew for
//! the cases in `golden.rs` (`tests/make_golden.sh` makes them); without it that test fails.
//! `sheets` writes contact sheets
//! into `SKORCH_SHEETS`.
use super::*;
use crate::recipe::*;

const MASK_SIDE: usize = MASK_LONG;

/// A moment without a loop.
fn at(time: f64, beat: f32) -> Moment {
    Moment {
        time,
        beat,
        loop_secs: None,
    }
}
use std::ffi::{CStr, c_char, c_void};

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: i32) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// A context with no window or surface, current on this thread.
fn context(es: bool) -> Arc<glow::Context> {
    type Ptr = *mut c_void;
    unsafe {
        let egl = dlopen(c"libEGL.so.1".as_ptr(), 2);
        assert!(!egl.is_null(), "no libEGL");
        macro_rules! load {
            ($name:literal, $type:ty) => {{
                let at = dlsym(egl, $name.as_ptr());
                assert!(!at.is_null());
                std::mem::transmute::<Ptr, $type>(at)
            }};
        }
        let display = load!(
            c"eglGetPlatformDisplay",
            unsafe extern "C" fn(u32, Ptr, *const isize) -> Ptr
        )(0x31DD, std::ptr::null_mut(), std::ptr::null());
        let initialize = load!(
            c"eglInitialize",
            unsafe extern "C" fn(Ptr, *mut i32, *mut i32) -> u32
        );
        assert!(initialize(display, std::ptr::null_mut(), std::ptr::null_mut()) == 1);
        let bind = load!(c"eglBindAPI", unsafe extern "C" fn(u32) -> u32);
        assert!(bind(if es { 0x30A0 } else { 0x30A2 }) == 1);
        // version 3.0 of ES, or 3.3 core of the desktop's
        let attributes: &[i32] = if es {
            &[0x3098, 3, 0x30FB, 0, 0x3038]
        } else {
            &[0x3098, 3, 0x30FB, 3, 0x30FD, 1, 0x3038]
        };
        let null = std::ptr::null_mut();
        let context = load!(
            c"eglCreateContext",
            unsafe extern "C" fn(Ptr, Ptr, Ptr, *const i32) -> Ptr
        )(display, null, null, attributes.as_ptr());
        assert!(!context.is_null(), "no context");
        let current = load!(
            c"eglMakeCurrent",
            unsafe extern "C" fn(Ptr, Ptr, Ptr, Ptr) -> u32
        );
        assert!(current(display, null, null, context) == 1);
        let address = load!(
            c"eglGetProcAddress",
            unsafe extern "C" fn(*const c_char) -> Ptr
        );
        Arc::new(glow::Context::from_loader_function_cstr(|name: &CStr| {
            address(name.as_ptr())
        }))
    }
}

fn pixels(core: &Core) -> Vec<u8> {
    let mut out = Vec::new();
    core.read(&mut out);
    assert_eq!(unsafe { core.gl.get_error() }, glow::NO_ERROR);
    out
}

fn mask(id: u32, inside: impl Fn(usize, usize) -> bool) -> Mask {
    let shaped = (0..MASK_SIDE * MASK_SIDE)
        .map(|i| 255 * u8::from(inside(i % MASK_SIDE, i / MASK_SIDE)))
        .collect();
    Mask {
        id,
        shaped: Arc::new(shaped),
        ..Mask::default()
    }
}

fn kinds() -> Vec<(&'static str, Kind)> {
    vec![
        ("bloom", Kind::Bloom(Bloom::default())),
        ("glow", Kind::Glow(Glow::default())),
        ("particles", Kind::Particles(Particles::default())),
        ("rain", Kind::Rain(Rain::default())),
        ("snow", Kind::Snow(Snow::default())),
        ("embers", Kind::Embers(Embers::default())),
        ("dust", Kind::Dust(Dust::default())),
        ("fog", Kind::Fog(Fog::default())),
        ("sway", Kind::Sway(Sway::default())),
    ]
}

fn one(kind: Kind, mask: Option<&Mask>) -> Motion {
    Motion {
        masks: mask.cloned().into_iter().collect(),
        effects: vec![Effect {
            on: true,
            mask: mask.map(|m| m.id),
            filter: None,
            beat: 0.5,
            kind,
        }],
        ..Motion::default()
    }
}

/// The largest difference in any channel, over the pixels `of` chooses.
fn apart(a: &[u8], b: &[u8], of: impl Fn(usize) -> bool) -> u8 {
    a.iter()
        .zip(b)
        .enumerate()
        .filter(|(i, _)| of(i / 4))
        .map(|(_, (a, b))| a.abs_diff(*b))
        .max()
        .unwrap_or(0)
}

#[test]
#[ignore = "needs a graphics card"]
fn draws_as_promised() {
    const SIDE: u32 = 256;
    let cover = Arc::new(egui::ColorImage::new(
        [256, 256],
        (0..256 * 256)
            .map(|i| {
                let (x, y) = (i % 256, i / 256);
                let bright = if (x / 32 + y / 32) % 2 == 0 { 230 } else { 30 };
                egui::Color32::from_rgb(x as u8, y as u8, bright)
            })
            .collect(),
    ));
    for es in [false, true] {
        let gl = context(es);
        let mut core = Core::new(gl.clone()).unwrap();
        let still: Vec<u8> = cover.pixels.iter().flat_map(|c| c.to_array()).collect();
        core.render(&cover, &Motion::default(), [SIDE; 2], at(3.0, 1.0));
        assert!(
            apart(&pixels(&core), &still, |_| true) <= 1,
            "cover, es {es}"
        );

        // an effect whose mask is gone is not drawn
        let mut lost = one(Kind::Fog(Fog::default()), None);
        lost.effects[0].mask = Some(9);
        core.render(&cover, &lost, [SIDE; 2], at(3.0, 1.0));
        assert!(apart(&pixels(&core), &still, |_| true) <= 1);

        let left = mask(1, |x, _| x < MASK_SIDE / 2);
        for (name, kind) in kinds() {
            core.render(
                &cover,
                &one(kind.clone(), Some(&left)),
                [SIDE; 2],
                at(40.0, 0.0),
            );
            let got = pixels(&core);
            assert!(apart(&got, &still, |_| true) > 3, "{name} draws nothing");
            assert!(got.chunks(4).all(|p| p[3] == 255), "{name} is not opaque");
            if !matches!(kind, Kind::Bloom(_) | Kind::Glow(_)) {
                let right = |i: usize| i % SIDE as usize > SIDE as usize / 2 + 1;
                assert!(apart(&got, &still, right) <= 1, "{name} leaves its mask");
            }
            // nothing jumps where the time wraps, at once or after hours
            for when in [PERIOD, PERIOD * 40.0, 37.0 * 3600.0] {
                let motion = one(kind.clone(), None);
                core.render(&cover, &motion, [SIDE; 2], at(when - 1e-5, 0.0));
                let a = pixels(&core);
                core.render(&cover, &motion, [SIDE; 2], at(when + 1e-5, 0.0));
                let jump = apart(&a, &pixels(&core), |_| true);
                assert!(jump <= 6, "{name} jumps by {jump} at {when}, es {es}");
            }
        }
        // coloured light shows on white, where there is no room to add any, and with the beat
        let white = Arc::new(egui::ColorImage::filled([64, 64], egui::Color32::WHITE));
        let red = Bloom {
            color: [255, 0, 0],
            pulse: 0.0,
            ..Bloom::default()
        };
        let mut motion = one(Kind::Bloom(red), Some(&left));
        motion.effects[0].beat = 1.0;
        let mut green = |beat| {
            core.render(&white, &motion, [SIDE; 2], at(0.0, beat));
            // just outside the mask
            pixels(&core)[((SIDE / 2 * SIDE + SIDE / 2 + 4) * 4) as usize..][..2].to_vec()
        };
        let (quiet, loud) = (green(0.0), green(1.0));
        assert!(
            quiet[0] > 250 && loud[0] > 250,
            "{quiet:?} {loud:?}, es {es}"
        );
        assert!(
            loud[1] < 180 && loud[1] + 30 < quiet[1],
            "{quiet:?} {loud:?}, es {es}"
        );
        // a dark red blooms at the usual threshold, alone or picked beside something white
        for white in [false, true] {
            let dark = Arc::new(egui::ColorImage::new(
                [64, 64],
                (0..64 * 64)
                    .map(|i| match i % 64 {
                        40.. if white => egui::Color32::WHITE,
                        _ => egui::Color32::from_rgb(150, 0, 0),
                    })
                    .collect(),
            ));
            let bloom = Bloom {
                threshold: 0.58,
                ..Bloom::default()
            };
            let mut area = mask(1, |_, _| true);
            area.color = white.then_some([150, 0, 0]);
            core.render(
                &dark,
                &one(Kind::Bloom(bloom), Some(&area)),
                [SIDE; 2],
                at(0.0, 0.5),
            );
            let red = pixels(&core)[((SIDE / 2 * SIDE + SIDE / 4) * 4) as usize];
            assert!(red > 180, "{red}, white {white}, es {es}");
        }
        // every effect at once, two of them swaying, and a change of size
        let mut all = Motion::default();
        for (_, kind) in kinds().into_iter().chain(kinds().pop()) {
            all.effects.push(one(kind, None).effects.remove(0));
        }
        for size in [
            [SIDE; 2],
            [100; 2],
            [513; 2],
            [320, 180],
            [181, 322],
            [1, 1],
        ] {
            core.render(&cover, &all, size, at(12.0, 1.0));
            assert_eq!(pixels(&core).len(), (size[0] * size[1] * 4) as usize);
        }
        unsafe {
            // what egui might have set is as it was afterwards
            gl.enable(glow::SCISSOR_TEST);
            gl.viewport(3, 4, 5, 6);
            let before = Saved::take(&gl);
            core.render(&cover, &all, [SIDE; 2], at(13.0, 1.0));
            assert!(!core.failed);
            let after = Saved::take(&gl);
            assert_eq!(after.viewport, before.viewport);
            assert!(after.scissor && after.program == before.program);
            assert!(after.draw == before.draw && after.vao == before.vao);
            assert!(after.textures == before.textures && after.active == before.active);
            assert_eq!(gl.get_error(), glow::NO_ERROR);
        }
        core.destroy();
        core.destroy();
        unsafe { assert_eq!(gl.get_error(), glow::NO_ERROR) };
    }
}

include!("golden.rs");

#[test]
#[ignore = "needs a graphics card and SKORCH_GOLDEN"]
fn same_as_skratch() {
    let folder = std::env::var("SKORCH_GOLDEN").expect(
        "SKIPPED, nothing was compared: set SKORCH_GOLDEN to Skratch's reference frames \
         (engine/tests/make_golden.sh makes them)",
    );
    let mut bad = Vec::new();
    let mut checked = 0;
    for es in [false, true] {
        let mut core = Core::new(context(es)).unwrap();
        for (name, cover, motion, side, time, beat) in golden_cases() {
            let want = std::fs::read(format!("{folder}/{es}-{name}")).unwrap();
            core.render(&cover, &motion, [side; 2], at(time, beat));
            let got = pixels(&core);
            assert_eq!(got.len(), want.len());
            checked += 1;
            if got != want {
                let count = got.iter().zip(&want).filter(|(a, b)| a != b).count();
                bad.push(format!(
                    "{es}-{name}: {count} bytes differ, by up to {}",
                    apart(&got, &want, |_| true)
                ));
            }
        }
        core.destroy();
    }
    assert!(
        bad.is_empty(),
        "{} of {checked}:\n{}",
        bad.len(),
        bad.join("\n")
    );
    println!("{checked} frames are byte for byte Skratch's");
}

/// A core to draw with, and a black picture of a shape.
fn black(size: [usize; 2]) -> Arc<egui::ColorImage> {
    Arc::new(egui::ColorImage::filled(size, egui::Color32::BLACK))
}

fn frame(
    core: &mut Core,
    cover: &Arc<egui::ColorImage>,
    motion: &Motion,
    time: f64,
    l: Option<f64>,
) -> Vec<u8> {
    let size = cover.size.map(|v| v as u32);
    let moment = Moment {
        time,
        beat: 0.0,
        loop_secs: l,
    };
    core.render(cover, motion, size, moment);
    pixels(core)
}

/// The bounding boxes of the separate bright spots that don't touch the edge.
fn spots(image: &[u8], [w, h]: [usize; 2], bright: u8) -> Vec<[usize; 2]> {
    let mut lit: Vec<bool> = image.chunks_exact(4).map(|p| p[0] > bright).collect();
    let mut found = Vec::new();
    for start in 0..w * h {
        if !lit[start] {
            continue;
        }
        let (mut low, mut high) = ([w, h], [0, 0]);
        let mut stack = vec![start];
        lit[start] = false;
        while let Some(i) = stack.pop() {
            let at = [i % w, i / w];
            for axis in 0..2 {
                low[axis] = low[axis].min(at[axis]);
                high[axis] = high[axis].max(at[axis]);
            }
            let near = [
                (at[0] > 0).then(|| i - 1),
                (at[0] + 1 < w).then(|| i + 1),
                (at[1] > 0).then(|| i - w),
                (at[1] + 1 < h).then(|| i + w),
            ];
            for next in near.into_iter().flatten() {
                if std::mem::replace(&mut lit[next], false) {
                    stack.push(next);
                }
            }
        }
        if low[0] > 0 && low[1] > 0 && high[0] < w - 1 && high[1] < h - 1 {
            found.push([high[0] - low[0] + 1, high[1] - low[1] + 1]);
        }
    }
    found
}

#[test]
#[ignore = "needs a graphics card"]
fn round_and_as_dense_on_any_shape() {
    let mut core = Core::new(context(false)).unwrap();
    let flakes = one(
        Kind::Snow(Snow {
            density: 0.15,
            size: 0.03,
            drift: 0.0,
            opacity: 1.0,
            ..Snow::default()
        }),
        None,
    );
    let motes = one(
        Kind::Dust(Dust {
            density: 0.15,
            size: 0.015,
            opacity: 1.0,
            ..Dust::default()
        }),
        None,
    );
    let shapes = [[512, 512], [910, 512], [512, 910], [1536, 384]];
    for l in [None, Some(6.0)] {
        for (name, motion) in [("snow", &flakes), ("dust", &motes)] {
            let mut square = 0.0;
            for size in shapes {
                let cover = black(size);
                let (mut width, mut height, mut lit) = (0, 0, 0.0);
                for t in 0..12 {
                    let image = frame(&mut core, &cover, motion, f64::from(t) * 7.3, l);
                    for [w, h] in spots(&image, size, 60) {
                        width += w;
                        height += h;
                    }
                    lit += image.chunks_exact(4).map(|p| f64::from(p[0])).sum::<f64>()
                        / (size[0] * size[1]) as f64;
                }
                let round = width as f64 / height as f64;
                assert!(
                    (0.93..1.07).contains(&round),
                    "{name} {size:?} {l:?}: {round}"
                );
                if size[0] == size[1] {
                    square = lit;
                }
                let dense = lit / square;
                println!(
                    "{name} {size:?} loop {l:?}: round {round:.3}, density {dense:.2} of square"
                );
                assert!(
                    (0.75..1.3).contains(&dense),
                    "{name} {size:?} {l:?}: {dense}"
                );
            }
        }
    }
    // a round selection glows and blooms round
    for size in [[910usize, 512], [512, 910]] {
        let cover = black(size);
        let mask_size = mask_size(size);
        let mut motion = Motion {
            mask_size,
            ..Motion::default()
        };
        let mask = motion.new_mask("Dot".into());
        mask.drawn = Arc::new(brush(mask_size, &[[0.5, 0.5]], 0.4, 1.0, 1.0));
        mask.reshape();
        let id = mask.id;
        motion.effects.push(Effect {
            on: true,
            mask: Some(id),
            filter: None,
            beat: 0.0,
            kind: Kind::Glow(Glow {
                spread: 0.05,
                intensity: 1.0,
                softness: 1.0,
                speed: 0.0,
                color: [255; 3],
            }),
        });
        let image = frame(&mut core, &cover, &motion, 0.0, None);
        for bright in [10, 30] {
            let [w, h] = spots(&image, size, bright)[0];
            println!("glow {size:?} over {bright}: {w} by {h}");
            assert!(w.abs_diff(h) <= w / 20 + 1, "glow {size:?}: {w} by {h}");
        }
    }
    core.destroy();
}

/// Each effect as it comes, then slow and fast, which is where a loop has trouble.
fn loop_cases() -> Vec<(String, Motion)> {
    let mut cases = Vec::new();
    for (name, kind) in kinds() {
        cases.push((name.to_string(), one(kind.clone(), None)));
        for (tag, end) in [("slow", false), ("fast", true)] {
            let mut other = kind.clone();
            for (label, value, range, _, _) in other.settings() {
                if matches!(label, "Speed" | "Period" | "Lifetime" | "Wind") {
                    // a long period or life is a slow effect
                    let long = matches!(label, "Period" | "Lifetime");
                    *value = if end != long {
                        *range.end()
                    } else {
                        *range.start()
                    };
                }
            }
            if other != kind {
                cases.push((format!("{name} {tag}"), one(other, None)));
            }
        }
    }
    cases
}

#[test]
#[ignore = "needs a graphics card"]
fn loops_come_round_exactly() {
    let gl = context(false);
    let mut core = Core::new(gl).unwrap();
    let covers = [
        golden_cover(192),
        Arc::new(egui::ColorImage::filled(
            [256, 144],
            egui::Color32::from_gray(60),
        )),
    ];
    for (name, motion) in loop_cases() {
        for l in [1.0, 2.5, 6.0, 17.0, 60.0] {
            for cover in &covers {
                for t in [0.0, 1.0 / 30.0, l / 2.0, l - 1.0 / 30.0, 0.7 * l] {
                    let first = frame(&mut core, cover, &motion, t, Some(l));
                    for later in [t + l, t + 7.0 * l, t + 3600.0 * l, t - l] {
                        let again = frame(&mut core, cover, &motion, later, Some(l));
                        assert!(
                            first == again,
                            "{name}: {t} and {later} of a loop of {l} differ"
                        );
                    }
                }
            }
        }
    }
    core.destroy();
}

/// The mean difference of two frames, and the share of pixels that changed a lot.
fn step(a: &[u8], b: &[u8]) -> (f64, f64) {
    let mut sum = 0u64;
    let mut far = 0u64;
    for (p, q) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        let d = (0..3).map(|i| p[i].abs_diff(q[i])).max().unwrap_or(0);
        sum += u64::from(d);
        far += u64::from(d > 24);
    }
    let n = (a.len() / 4) as f64;
    (sum as f64 / n, far as f64 / n)
}

#[test]
#[ignore = "needs a graphics card"]
fn no_step_at_the_seam_is_larger_than_elsewhere() {
    let gl = context(false);
    let mut core = Core::new(gl).unwrap();
    let cover = golden_cover(192);
    let mut failed = Vec::new();
    println!(
        "effect, loop: seam step / largest other (mean, share of pixels far off); looped / live motion"
    );
    for (name, motion) in loop_cases() {
        for l in [1.0, 6.0, 20.0] {
            let count = (l * 30.0) as usize;
            let frames: Vec<Vec<u8>> = (0..count)
                .map(|i| frame(&mut core, &cover, &motion, i as f64 / 30.0, Some(l)))
                .collect();
            let steps: Vec<(f64, f64)> = (0..count)
                .map(|i| step(&frames[i], &frames[(i + 1) % count]))
                .collect();
            let seam = steps[count - 1];
            let most = steps[..count - 1]
                .iter()
                .fold((0.0f64, 0.0f64), |m, s| (m.0.max(s.0), m.1.max(s.1)));
            let mean = steps.iter().map(|s| s.0).sum::<f64>() / count as f64;
            let live = (0..count.min(90))
                .map(|i| {
                    let t = 100.0 + i as f64 * 0.37;
                    let a = frame(&mut core, &cover, &motion, t, None);
                    step(&a, &frame(&mut core, &cover, &motion, t + 1.0 / 30.0, None)).0
                })
                .sum::<f64>()
                / count.min(90) as f64;
            println!(
                "{name}, {l}: {:.3} / {:.3}, {:.4} / {:.4}; {:.2}",
                seam.0,
                most.0,
                seam.1,
                most.1,
                mean / live.max(1e-9)
            );
            if seam.0 > most.0 * 1.02 + 0.02 || seam.1 > most.1 * 1.05 + 0.0005 {
                failed.push(format!("{name}, {l}"));
            }
        }
    }
    assert!(failed.is_empty(), "a larger step at the seam: {failed:?}");
    core.destroy();
}

/// How far a picture moved between two frames, across, in pixels.
fn shift(a: &[u8], b: &[u8], [w, h]: [usize; 2], most: isize) -> isize {
    let value = |image: &[u8], x: usize, y: usize| f64::from(image[(y * w + x) * 4]);
    (-most..=most)
        .map(|by| {
            let mut off = 0.0;
            for y in (0..h).step_by(3) {
                for x in (most as usize..w - most as usize).step_by(3) {
                    let d = value(b, x, y) - value(a, (x as isize - by) as usize, y);
                    off += d * d;
                }
            }
            (by, off)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0, |best| best.0)
}

/// The spread of a picture's brightness.
fn contrast(image: &[u8]) -> f64 {
    let n = (image.len() / 4) as f64;
    let mean = image.chunks_exact(4).map(|p| f64::from(p[0])).sum::<f64>() / n;
    let square = image
        .chunks_exact(4)
        .map(|p| (f64::from(p[0]) - mean).powi(2))
        .sum::<f64>();
    (square / n).sqrt()
}

/// Fog in a short loop keeps drifting at its speed, and is no paler halfway through a change.
#[test]
#[ignore = "needs a graphics card"]
fn looped_fog_drifts_and_keeps_its_contrast() {
    let gl = context(false);
    let mut core = Core::new(gl).unwrap();
    const SIDE: usize = 384;
    let cover = black([SIDE; 2]);
    let fog = one(
        Kind::Fog(Fog {
            density: 0.5,
            direction: 0.0,
            speed: 0.03,
            scale: 0.5,
            turbulence: 0.0,
            opacity: 1.0,
            color: [255; 3],
        }),
        None,
    );
    // 0.03 of the side a second, over two thirds of a second: 7.7 pixels (finer octaves faster)
    for l in [4.0, 6.0, 12.0] {
        let moved: Vec<isize> = (0..8)
            .map(|i| {
                let t = l * f64::from(i) / 8.0 + 0.13;
                let a = frame(&mut core, &cover, &fog, t, Some(l));
                let b = frame(&mut core, &cover, &fog, t + 2.0 / 3.0, Some(l));
                shift(&a, &b, [SIDE; 2], 24)
            })
            .collect();
        println!("fog, loop {l}: moved {moved:?} pixels in 2/3 s (live: 8)");
        // (as in Skratch, the pattern goes against the direction set)
        assert!(
            moved.iter().all(|&m| (6..=12).contains(&m.abs())),
            "{l}: {moved:?}"
        );
    }
    // over many places in the cloud, live fog's contrast varies; a loop's should vary no more
    let spread = |core: &mut Core, l: Option<f64>| {
        let all: Vec<f64> = (0..48)
            .map(|i| {
                let t = f64::from(i) * l.unwrap_or(400.0) / 48.0;
                contrast(&frame(core, &cover, &fog, t, l))
            })
            .collect();
        let mean = all.iter().sum::<f64>() / 48.0;
        let low = all.iter().copied().fold(f64::MAX, f64::min);
        (mean, low)
    };
    let (live, live_low) = spread(&mut core, None);
    println!("fog contrast, live: {live:.1}, lowest {live_low:.1}");
    for l in [1.0, 6.0, 60.0] {
        let (mean, low) = spread(&mut core, Some(l));
        println!("fog contrast, loop {l}: {mean:.1}, lowest {low:.1}");
        assert!(
            mean > live * 0.85 && mean < live * 1.15 && low > live_low * 0.85,
            "{l}"
        );
    }
    core.destroy();
}

/// A night scene with lights to bloom and dark places for fog and snow to show on.
fn scene([w, h]: [usize; 2]) -> Arc<egui::ColorImage> {
    let short = w.min(h) as f32;
    Arc::new(egui::ColorImage::new(
        [w, h],
        (0..w * h)
            .map(|i| {
                let (px, py) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                // shorter sides from the middle
                let x = (px - w as f32 / 2.0) / short;
                let y = (py - h as f32 / 2.0) / short;
                let down = py / h as f32;
                let mut c = [14.0 + 40.0 * down, 20.0 + 45.0 * down, 48.0 + 60.0 * down];
                if (x + 0.22).hypot(y + 0.2) < 0.11 {
                    c = [250.0, 244.0, 215.0];
                }
                if y > 0.2 + 0.07 * (x * 7.0).sin() + 0.03 * (x * 19.0).sin() {
                    c = [12.0, 30.0, 24.0];
                }
                let house = (0.05..0.4).contains(&x) && (0.02..0.36).contains(&y);
                if house {
                    c = [52.0, 34.0, 40.0];
                    let pane = |v: f32| (v / 0.09).fract() > 0.45;
                    if pane(x) && pane(y + 0.02) && y < 0.3 {
                        c = [255.0, 196.0, 90.0];
                    }
                }
                if (x + 0.3).abs() < 0.1 && (y - 0.32).abs() < 0.012 {
                    c = [235.0, 30.0, 40.0];
                }
                egui::Color32::from_rgb(c[0] as u8, c[1] as u8, c[2] as u8)
            })
            .collect(),
    ))
}

/// Contact sheets to be looked at. Each row is one effect, in the order of `kinds`, with a last
/// row of the low fog preset over a swaying picture; each column a shape and a moment.
#[test]
#[ignore = "needs a graphics card and SKORCH_SHEETS"]
fn sheets() {
    let Ok(folder) = std::env::var("SKORCH_SHEETS") else {
        return;
    };
    let tall: u32 = std::env::var("SKORCH_SHEET_HEIGHT").map_or(240, |v| v.parse().unwrap());
    let mut core = Core::new(context(false)).unwrap();
    let shapes = [[tall, tall], [tall * 16 / 9, tall], [tall * 9 / 16, tall]];
    let covers = shapes.map(|s| scene(s.map(|v| v as usize)));
    let mut rows: Vec<Motion> = kinds().into_iter().map(|(_, k)| one(k, None)).collect();
    let mut both = Motion {
        effects: low_fog(),
        ..Motion::default()
    };
    both.effects.extend(gentle_sway());
    rows.push(both);
    for row in &mut rows {
        row.effects[0].beat = 0.0;
    }
    const GAP: u32 = 4;
    let width: u32 = shapes.iter().map(|s| 2 * (s[0] + GAP)).sum();
    for (name, l, times) in [
        ("live", None, [3.0, 40.0]),
        ("loop-1s", Some(1.0), [0.25, 0.75]),
        ("loop-6s", Some(6.0), [1.2, 4.2]),
        ("loop-60s", Some(60.0), [12.0, 42.0]),
    ] {
        let mut sheet = image::RgbImage::from_pixel(
            width,
            rows.len() as u32 * (tall + GAP),
            image::Rgb([255, 0, 255]),
        );
        for (row, motion) in rows.iter().enumerate() {
            let mut left = 0;
            for (size, cover) in shapes.iter().zip(&covers) {
                for time in times {
                    let got = frame(&mut core, cover, motion, time, l);
                    for (i, p) in got.chunks_exact(4).enumerate() {
                        let (x, y) = (i as u32 % size[0], i as u32 / size[0]);
                        sheet.put_pixel(
                            left + x,
                            row as u32 * (tall + GAP) + y,
                            image::Rgb([p[0], p[1], p[2]]),
                        );
                    }
                    left += size[0] + GAP;
                }
            }
        }
        sheet.save(format!("{folder}/{name}.png")).unwrap();
    }
    // fog frame by frame over the seam, a tenth of a second apart, and across the loop
    let cover = scene([tall as usize; 2]);
    let fog = one(
        Kind::Fog(Fog {
            opacity: 0.6,
            ..Fog::default()
        }),
        None,
    );
    let mut sheet = image::RgbImage::new(8 * (tall + GAP), 4 * (tall + GAP));
    for (row, (l, times)) in [
        (1.0, [0.7, 0.8, 0.9, 0.0, 0.1, 0.2, 0.3, 0.4]),
        (6.0, [5.7, 5.8, 5.9, 0.0, 0.1, 0.2, 0.3, 0.4]),
        (6.0, [0.0, 0.75, 1.5, 2.25, 3.0, 3.75, 4.5, 5.25]),
        (20.0, [0.0, 2.5, 5.0, 7.5, 10.0, 12.5, 15.0, 17.5]),
    ]
    .into_iter()
    .enumerate()
    {
        for (column, time) in times.into_iter().enumerate() {
            let got = frame(&mut core, &cover, &fog, time, Some(l));
            for (i, p) in got.chunks_exact(4).enumerate() {
                let (x, y) = (i as u32 % tall, i as u32 / tall);
                sheet.put_pixel(
                    column as u32 * (tall + GAP) + x,
                    row as u32 * (tall + GAP) + y,
                    image::Rgb([p[0], p[1], p[2]]),
                );
            }
        }
    }
    sheet.save(format!("{folder}/fog-loop.png")).unwrap();
    core.destroy();
}

#[test]
fn a_sliver_of_a_picture_cannot_ask_for_millions_of_particles() {
    assert_eq!(count(1.0, 900.0 * 16384.0), 20_000);
    assert_eq!(count(0.5, 900.0), 450);
}
