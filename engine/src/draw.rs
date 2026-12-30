//! Draws a moving picture: the still picture with the effects of `recipe` over it, into a
//! texture egui shows. Nothing is simulated. A particle's place follows from its number and the
//! time, so any moment can be drawn, and the blurs of bloom and glow are made once and kept.
//! Every target holds the picture with its top in row 0, which is how egui reads a texture.
//!
//! Lengths are shares of the output's shorter side, so circles stay round on any shape, and
//! particle counts grow with area. A square picture without a loop is drawn byte for byte as
//! Skratch 0.6.0 drew it.
use crate::recipe::{Effect, Kind, MASK_LONG, Mask, Motion};
use eframe::{egui, egui_glow::ShaderVersion, glow};
use glow::HasContext as _;
use std::sync::Arc;

/// When to draw.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Moment {
    /// Seconds.
    pub time: f64,
    /// The music's beat, 0 to 1.
    pub beat: f32,
    /// With a loop, the picture at `t` and `t + loop_secs` is the same, for every effect.
    pub loop_secs: Option<f64>,
}

/// Seconds after which the particles' paths come round again. Time is wrapped to this before it
/// reaches the GPU, so it keeps its precision after hours.
const PERIOD: f64 = 1024.0;
/// Shorter side of the blurs kept for bloom and glow. They are soft, so this is plenty.
const LIGHT: i32 = 256;
/// Side of the noise tile the fog is made of; also in `motion_fog.frag`.
const NOISE: i32 = 256;
/// The long side of a kept blur goes no further than this, whatever the picture's shape.
const LIGHT_MOST: f32 = 1024.0;
/// A loop is cut into this many steps, so that `t` and `t + loop` come out as the very same.
const STEPS: f64 = 1_048_576.0;
/// How much of its life a particle that fades at both ends is seen, on average.
const FADED: f32 = 0.75;

/// The time as the effects see it.
#[derive(Clone, Copy)]
struct Clock {
    time: f64,
    /// Seconds after which everything comes round, if a loop was asked for.
    loop_secs: Option<f64>,
    /// How far through the loop, or through `PERIOD`, 0 to 1.
    phase: f64,
}

impl Clock {
    fn new(moment: Moment) -> Self {
        let time = if moment.time.is_finite() {
            moment.time
        } else {
            0.0
        };
        match moment.loop_secs.filter(|l| l.is_finite() && *l >= 0.01) {
            Some(l) => {
                let phase = ((time / l).rem_euclid(1.0) * STEPS).round() / STEPS;
                let phase = phase.rem_euclid(1.0);
                Self {
                    time: phase * l,
                    loop_secs: Some(l),
                    phase,
                }
            }
            None => Self {
                time,
                loop_secs: None,
                phase: (time / PERIOD).rem_euclid(1.0),
            },
        }
    }

    /// Where something that happens `rate` times a second is, 0 to 1, and by what to multiply how
    /// far it goes. A loop takes a whole number of turns, so the reach makes up the difference
    /// and it moves as fast as it was set to.
    fn turn(&self, rate: f32) -> (f32, f32) {
        let Some(l) = self.loop_secs else {
            return ((self.time * f64::from(rate)).rem_euclid(1.0) as f32, 1.0);
        };
        let turns = l * f64::from(rate);
        if turns == 0.0 {
            return (0.0, 1.0);
        }
        let whole = turns.round().max(1.0);
        (
            (self.phase * whole).fract() as f32,
            // Half way (geometrically) between keeping the reach and keeping the speed: either
            // alone stalls or races a slow wave in a short loop.
            (turns / whole).sqrt().min(1.25) as f32,
        )
    }
}

/// One output texture each; playback has one, the editor another.
pub struct Renderer {
    core: Core,
    id: egui::TextureId,
}

impl Renderer {
    pub fn new(frame: &mut eframe::Frame) -> Result<Self, String> {
        let gl = frame.gl().ok_or("there is no OpenGL context")?.clone();
        let core = Core::new(gl)?;
        let id = frame.register_native_glow_texture(core.out);
        Ok(Self { core, id })
    }

    /// `picture`: Arc::ptr_eq tells whether it changed. `size`: output pixels, at the picture's
    /// shape (another shape stretches the picture; the effects stay round). Filters are resolved
    /// before this, by `recipe::Filters::apply`.
    pub fn render(
        &mut self,
        _frame: &mut eframe::Frame,
        cover: &Arc<egui::ColorImage>,
        motion: &Motion,
        size: [u32; 2],
        moment: Moment,
    ) -> egui::TextureId {
        self.core.render(cover, motion, size, moment);
        self.id
    }

    /// Whether OpenGL reported an error while the last picture was drawn, which may then be wrong.
    pub fn failed(&self) -> bool {
        self.core.failed
    }

    pub fn id(&self) -> egui::TextureId {
        self.id
    }

    pub fn destroy(&mut self) {
        self.core.destroy();
    }
}

/// Draws frames to be written to a file instead of shown.
pub struct Offscreen {
    core: Core,
}

impl Offscreen {
    pub fn new(frame: &eframe::Frame) -> Result<Self, String> {
        let gl = frame.gl().ok_or("there is no OpenGL context")?.clone();
        Ok(Self {
            core: Core::new(gl)?,
        })
    }

    /// Like `Renderer::render`, with the picture in `out`: rows from the top, four bytes a pixel.
    pub fn render(
        &mut self,
        cover: &Arc<egui::ColorImage>,
        motion: &Motion,
        size: [u32; 2],
        moment: Moment,
        out: &mut Vec<u8>,
    ) {
        self.core.render(cover, motion, size, moment);
        self.core.read(out);
    }

    /// Whether OpenGL reported an error while the last picture was drawn, which may then be wrong.
    pub fn failed(&self) -> bool {
        self.core.failed
    }
}

impl Drop for Offscreen {
    fn drop(&mut self) {
        self.core.destroy();
        // egui never knew this one
        unsafe { self.core.gl.delete_texture(self.core.out) };
    }
}

/// What a kept blur was made from, besides the picture and its shape (which clear them all).
#[derive(Clone, Copy, PartialEq)]
struct LightKey {
    mask: usize,
    /// Below 0 for glow.
    threshold: f32,
    /// Blur width, a share of the shorter side.
    sigma: f32,
    /// The colour that should bloom, if one was picked.
    color: Option<[u8; 3]>,
}

struct Programs {
    copy: glow::Program,
    bright: glow::Program,
    blur: glow::Program,
    light: glow::Program,
    /// Fog, sway and particles are built for a square and for any other shape, and particles
    /// also with and without a loop. See `variant`.
    fog: [glow::Program; 4],
    sway: [glow::Program; 2],
    particle: [glow::Program; 4],
}

/// The lines that make each variant: bit 0 is the shape, bit 1 the loop.
const VARIANTS: [&str; 4] = [
    "",
    "#define SHAPED\n",
    "#define LOOPED\n",
    "#define SHAPED\n#define LOOPED\n",
];

#[derive(Clone, Copy)]
enum Blend {
    Replace,
    Over,
    Screen,
    Add,
}

struct Core {
    gl: Arc<glow::Context>,
    programs: Programs,
    vao: glow::VertexArray,
    fbo: glow::Framebuffer,
    /// Owned by egui once registered.
    out: glow::Texture,
    size: [i32; 2],
    max_side: i32,
    /// The size of the blurs, at the output's shape.
    light: [i32; 2],
    failed: bool,
    /// The other half of the back and forth that Sway needs, and its size.
    scratch: Option<(glow::Texture, [i32; 2])>,
    white: glow::Texture,
    noise: glow::Texture,
    work: [glow::Texture; 2],
    cover: Option<(Arc<egui::ColorImage>, glow::Texture)>,
    /// Holding the `Arc` keeps its address from being given to another mask.
    masks: Vec<(Arc<Vec<u8>>, glow::Texture)>,
    lights: Vec<(LightKey, glow::Texture)>,
    destroyed: bool,
}

impl Core {
    fn new(gl: Arc<glow::Context>) -> Result<Self, String> {
        let header = match ShaderVersion::get(&gl) {
            ShaderVersion::Gl140 => "#version 140\n",
            ShaderVersion::Es300 => {
                "#version 300 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler2D;\n"
            }
            _ => return Err("moving covers need OpenGL 3.1 or OpenGL ES 3.0".into()),
        };
        unsafe {
            let saved = Saved::take(&gl);
            let core = Self::build(gl.clone(), header);
            saved.restore(&gl);
            core
        }
    }

    unsafe fn build(gl: Arc<glow::Context>, header: &str) -> Result<Self, String> {
        macro_rules! shader {
            ($name:literal) => {
                include_str!(concat!("shaders/motion_", $name))
            };
        }
        unsafe {
            let full = shader!("full.vert");
            let make = |variant: &str, vertex: &str, fragment: &str| {
                program(&gl, &format!("{header}{variant}"), vertex, fragment)
            };
            let particle = |v: &str| make(v, shader!("particle.vert"), shader!("particle.frag"));
            let fog = |v: &str| make(v, full, shader!("fog.frag"));
            let [a, b, c, d] = VARIANTS;
            let programs = Programs {
                copy: make(a, full, shader!("copy.frag"))?,
                bright: make(a, full, shader!("bright.frag"))?,
                blur: make(a, full, shader!("blur.frag"))?,
                light: make(a, full, shader!("light.frag"))?,
                fog: [fog(a)?, fog(b)?, fog(c)?, fog(d)?],
                sway: [
                    make(a, full, shader!("sway.frag"))?,
                    make(b, full, shader!("sway.frag"))?,
                ],
                particle: [particle(a)?, particle(b)?, particle(c)?, particle(d)?],
            };
            let vao = gl.create_vertex_array()?;
            let fbo = gl.create_framebuffer()?;
            gl.active_texture(glow::TEXTURE0);
            let out = texture(&gl, glow::LINEAR, glow::CLAMP_TO_EDGE)?;
            storage(&gl, glow::RGBA8, 1, 1, Some(&[0, 0, 0, 255]));
            let white = texture(&gl, glow::LINEAR, glow::CLAMP_TO_EDGE)?;
            storage(&gl, glow::R8, 1, 1, Some(&[255]));
            let noise = texture(&gl, glow::LINEAR, glow::REPEAT)?;
            storage(&gl, glow::R8, NOISE, NOISE, Some(&noise_tile()));
            let mut work = [out; 2];
            for slot in &mut work {
                *slot = texture(&gl, glow::LINEAR_MIPMAP_LINEAR, glow::CLAMP_TO_EDGE)?;
                storage(&gl, glow::RGB10_A2, LIGHT, LIGHT, None);
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            for target in [out, work[0]] {
                gl.framebuffer_texture_2d(
                    glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(target),
                    0,
                );
                let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
                if status != glow::FRAMEBUFFER_COMPLETE {
                    return Err(format!("the framebuffer is incomplete ({status:#x})"));
                }
            }
            let max_side = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE);
            Ok(Self {
                gl,
                programs,
                vao,
                fbo,
                out,
                size: [1, 1],
                max_side,
                light: [LIGHT, LIGHT],
                failed: false,
                scratch: None,
                white,
                noise,
                work,
                cover: None,
                masks: Vec::new(),
                lights: Vec::new(),
                destroyed: false,
            })
        }
    }

    fn render(
        &mut self,
        cover: &Arc<egui::ColorImage>,
        motion: &Motion,
        size: [u32; 2],
        moment: Moment,
    ) {
        if self.destroyed {
            return;
        }
        let gl = self.gl.clone();
        unsafe {
            let saved = Saved::take(&gl);
            // what went wrong before is not ours; a lost context never stops reporting
            for _ in 0..16 {
                if gl.get_error() == glow::NO_ERROR {
                    break;
                }
            }
            self.draw(cover, motion, size, Clock::new(moment), moment.beat);
            self.failed = gl.get_error() != glow::NO_ERROR;
            saved.restore(&gl);
        }
    }

    /// The picture last drawn.
    fn read(&self, out: &mut Vec<u8>) {
        let gl = &self.gl;
        let [w, h] = self.size;
        out.resize(w as usize * h as usize * 4, 0);
        unsafe {
            let saved = Saved::take(gl);
            self.target(self.out, self.size);
            gl.read_pixels(
                0,
                0,
                w,
                h,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(out)),
            );
            saved.restore(gl);
        }
    }

    /// An output size the graphics card can hold, at the shape asked for.
    fn fit(&self, size: [u32; 2]) -> [i32; 2] {
        let long = size[0].max(size[1]);
        let most = self.max_side.max(1) as u32;
        size.map(|v| {
            let v = if long > most {
                (u64::from(v) * u64::from(most) / u64::from(long)) as u32
            } else {
                v
            };
            v.max(1) as i32
        })
    }

    /// The blurs take the output's shape.
    unsafe fn shape_light(&mut self, extent: [f32; 2]) {
        let unit = (LIGHT_MOST / extent[0].max(extent[1])).min(LIGHT as f32);
        let light = extent.map(|e| ((e * unit).round() as i32).clamp(1, self.max_side));
        if light == self.light {
            return;
        }
        self.light = light;
        unsafe {
            for (_, old) in self.lights.drain(..) {
                self.gl.delete_texture(old);
            }
            for slot in self.work {
                self.gl.bind_texture(glow::TEXTURE_2D, Some(slot));
                storage(&self.gl, glow::RGB10_A2, light[0], light[1], None);
            }
        }
    }

    unsafe fn draw(
        &mut self,
        cover: &Arc<egui::ColorImage>,
        motion: &Motion,
        size: [u32; 2],
        clock: Clock,
        beat: f32,
    ) {
        let gl = self.gl.clone();
        let size = self.fit(size);
        let short = size[0].min(size[1]) as f32;
        let extent = size.map(|v| v as f32 / short);
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.bind_vertex_array(Some(self.vao));
            gl.active_texture(glow::TEXTURE0);
            // masks have rows of any length
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            if size != self.size {
                gl.bind_texture(glow::TEXTURE_2D, Some(self.out));
                storage(&gl, glow::RGBA8, size[0], size[1], None);
                self.size = size;
            }
            self.shape_light(extent);
            self.upload_cover(cover);

            // the effects that are drawn, each with its mask's texture
            let mut drawn: Vec<(&Effect, glow::Texture, Option<&Mask>)> = Vec::new();
            let mut kept = Vec::new();
            for effect in motion.effects.iter().filter(|e| e.on) {
                let Some(id) = effect.mask else {
                    drawn.push((effect, self.white, None));
                    continue;
                };
                let Some(mask) = motion.masks.iter().find(|m| m.id == id) else {
                    continue;
                };
                if let Some(texture) = self.mask_texture(&mask.shaped, mask.size) {
                    kept.push(texture);
                    drawn.push((effect, texture, Some(mask)));
                }
            }
            self.masks.retain(|(_, texture)| {
                let keep = kept.contains(texture);
                if !keep {
                    gl.delete_texture(*texture);
                }
                keep
            });

            let cover_texture = self.cover.as_ref().map_or(self.white, |c| c.1);
            let mut used = Vec::new();
            let lights: Vec<Option<glow::Texture>> = drawn
                .iter()
                .map(|&(effect, texture, mask)| {
                    let key = light_key(&effect.kind, mask)?;
                    let light = match self.lights.iter().find(|(k, _)| *k == key) {
                        Some((_, light)) => *light,
                        None => {
                            let shaped = mask.map(|m| (m.shaped.as_slice(), m.size));
                            let most = match key.color {
                                Some([r, g, b]) => level(egui::Color32::from_rgb(r, g, b)),
                                None => brightest(cover, shaped),
                            };
                            let light = self.build_light(key, cover_texture, texture, most)?;
                            self.lights.push((key, light));
                            light
                        }
                    };
                    used.push(light);
                    Some(light)
                })
                .collect();
            self.lights.retain(|(_, texture)| {
                let keep = used.contains(texture);
                if !keep {
                    gl.delete_texture(*texture);
                }
                keep
            });

            // Sway and light read the picture so far from one texture and write the other, so
            // start on the one that makes the last pass end in the output
            let reads = |kind: &Kind, light: &Option<glow::Texture>| {
                light.is_some() || matches!(kind, Kind::Sway(_))
            };
            let swaps = drawn
                .iter()
                .zip(&lights)
                .filter(|((e, ..), light)| reads(&e.kind, light))
                .count();
            let mut pair = [self.out, self.out];
            if swaps > 0 {
                pair[1] = self.scratch_texture(size);
            }
            let mut at = swaps % 2;

            self.target(pair[at], size);
            self.pass(self.programs.copy, size, Blend::Replace);
            self.bind(0, cover_texture);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            for (&(effect, mask, _), light) in drawn.iter().zip(&lights) {
                let under = pair[at];
                if reads(&effect.kind, light) {
                    at = 1 - at;
                    self.target(pair[at], size);
                }
                let (react, beat) = (limit(effect.beat, 0.0, 1.0), limit(beat, 0.0, 1.0));
                // light also sinks between beats, or a bright one would hardly seem to move
                let swell = if light.is_some() {
                    react * (1.8 * beat - 0.7)
                } else {
                    react * beat
                };
                self.effect(&effect.kind, mask, *light, under, extent, clock, swell);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn effect(
        &self,
        kind: &Kind,
        mask: glow::Texture,
        light: Option<glow::Texture>,
        under: glow::Texture,
        extent: [f32; 2],
        clock: Clock,
        swell: f32,
    ) {
        let gl = &self.gl;
        let size = self.size;
        let rgb = |c: [u8; 3]| c.map(|v| f32::from(v) / 255.0);
        let [ex, ey] = extent;
        // as many particles as cover the same share of the area they start in as on a square:
        // `edge` is how far past the picture that area goes
        let area = |edge: f32| (ex + edge) * (ey + edge) / ((1.0 + edge) * (1.0 + edge));
        // in a short loop particles that fade at both ends are more of the time faint
        let faded = |turns_a_second: f32| match clock.loop_secs {
            Some(l) if l * f64::from(turns_a_second) < 3.5 => 1.0 / FADED,
            _ => 1.0,
        };
        unsafe {
            match kind {
                Kind::Bloom(b) => {
                    let Some(light) = light else { return };
                    let p = self.programs.light;
                    self.pass(p, size, Blend::Replace);
                    let wave = if b.period > 0.05 {
                        let (phase, gain) = clock.turn(1.0 / b.period);
                        (phase * std::f32::consts::TAU).sin() * gain
                    } else {
                        0.0
                    };
                    let strength = limit(b.intensity, 0.0, 4.0)
                        * (1.0 + 0.8 * limit(b.pulse, 0.0, 1.0) * wave).max(0.0)
                        * (1.0 + swell)
                        * 2.2;
                    self.set(p, "u_color", &rgb(b.color));
                    self.set(p, "u_strength", &[strength]);
                    self.set(p, "u_edge", &[-1.0, -1.0]);
                    self.bind(0, light);
                    self.bind(2, under);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
                Kind::Glow(g) => {
                    let Some(light) = light else { return };
                    let p = self.programs.light;
                    self.pass(p, size, Blend::Replace);
                    let (phase, gain) = clock.turn(limit(g.speed, 0.0, 20.0));
                    let strength = limit(g.intensity, 0.0, 4.0)
                        * (0.82 + 0.18 * (phase * std::f32::consts::TAU).cos() * gain)
                        * (1.0 + swell)
                        * 0.65;
                    let soft = limit(g.softness, 0.0, 1.0);
                    self.set(p, "u_color", &rgb(g.color));
                    self.set(p, "u_strength", &[strength]);
                    self.set(p, "u_edge", &[0.14 * (1.0 - soft), 0.2 + 0.75 * soft]);
                    self.bind(0, light);
                    self.bind(1, mask);
                    self.bind(2, under);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
                Kind::Particles(s) => {
                    let (sin, cos) = limit(s.direction, -36000.0, 36000.0).to_radians().sin_cos();
                    self.particles(
                        mask,
                        extent,
                        clock,
                        Cloud {
                            kind: 0,
                            count: count(s.density, 500.0 * area(0.1)),
                            size: limit(s.size, 0.0, 0.2) * 0.5 * (1.0 + 0.35 * swell),
                            speed: limit(s.speed, 0.0, 3.0),
                            dir: [cos, sin],
                            p: [
                                limit(s.variation, 0.0, 1.0),
                                limit(s.turbulence, 0.0, 1.0),
                                limit(s.lifetime, 0.2, 120.0),
                                0.0,
                            ],
                            color: rgb(s.color),
                            opacity: limit(s.opacity, 0.0, 1.0) * (1.0 + 0.6 * swell),
                            blend: Blend::Over,
                        },
                    );
                }
                Kind::Rain(r) => self.particles(
                    mask,
                    extent,
                    clock,
                    Cloud {
                        kind: 1,
                        count: {
                            // the same box the shader starts them in
                            let slope = limit(r.angle, -70.0, 70.0).to_radians().tan().abs();
                            let span = 1.16 + limit(r.streak, 0.0, 0.4) * 1.6;
                            // the height adds to the reach and the fall, the width to the box
                            let reach = |e: f32| slope * (0.8 + 0.5 * e) + 0.05;
                            let area = (1.0 + 2.0 * reach(ey - 1.0) + (ex - 1.0))
                                * (span + (ey - 1.0))
                                / ((1.0 + 2.0 * reach(0.0)) * span);
                            let area = area.min(16.0);
                            count(
                                r.density,
                                900.0 * area * faded(limit(r.speed, 0.0, 6.0) / span),
                            )
                        },
                        size: 0.0,
                        speed: limit(r.speed, 0.0, 6.0),
                        dir: [limit(r.angle, -70.0, 70.0).to_radians().tan(), 0.0],
                        p: [
                            limit(r.streak, 0.0, 0.4),
                            limit(r.depth, 0.0, 1.0),
                            0.0,
                            0.0,
                        ],
                        color: rgb(r.color),
                        opacity: limit(r.opacity, 0.0, 1.0) * (1.0 + 0.8 * swell),
                        blend: Blend::Over,
                    },
                ),
                Kind::Snow(s) => self.particles(
                    mask,
                    extent,
                    clock,
                    Cloud {
                        kind: 2,
                        count: count(
                            s.density,
                            700.0 * area(0.3) * faded(limit(s.speed, 0.0, 3.0) / (ey + 0.3)),
                        ),
                        size: limit(s.size, 0.0, 0.04) * 0.5 * (1.0 + 0.3 * swell),
                        speed: limit(s.speed, 0.0, 3.0),
                        dir: [limit(s.wind, -2.0, 2.0), 0.0],
                        p: [limit(s.drift, 0.0, 1.0), 0.0, 0.0, 0.0],
                        color: rgb(s.color),
                        opacity: limit(s.opacity, 0.0, 1.0) * (1.0 + 0.3 * swell),
                        blend: Blend::Over,
                    },
                ),
                Kind::Embers(e) => self.particles(
                    mask,
                    extent,
                    clock,
                    Cloud {
                        kind: 3,
                        count: count(e.density, 360.0 * (ex + 0.2) / 1.2 * ey),
                        size: limit(e.size, 0.0, 0.1) * 0.5 * (1.0 + 0.3 * swell),
                        speed: limit(e.speed, 0.0, 3.0),
                        dir: [0.0, 0.0],
                        p: [
                            limit(e.turbulence, 0.0, 1.0),
                            limit(e.lifetime, 0.2, 120.0),
                            limit(e.flicker, 0.0, 1.0),
                            limit(e.brightness, 0.0, 2.0) * (1.0 + 0.8 * swell),
                        ],
                        color: rgb(e.color),
                        opacity: 1.0,
                        blend: Blend::Screen,
                    },
                ),
                Kind::Dust(d) => self.particles(
                    mask,
                    extent,
                    clock,
                    Cloud {
                        kind: 4,
                        count: count(
                            d.density,
                            550.0 * area(0.2) * faded(limit(d.speed, 0.0, 1.0) / (ey + 0.2)),
                        ),
                        size: limit(d.size, 0.0, 0.02) * 0.5 * (1.0 + 0.3 * swell),
                        speed: limit(d.speed, 0.0, 1.0),
                        dir: [0.0, 0.0],
                        p: [0.0; 4],
                        color: rgb(d.color),
                        opacity: limit(d.opacity, 0.0, 1.0) * (1.0 + 0.9 * swell),
                        blend: Blend::Screen,
                    },
                ),
                Kind::Fog(f) => {
                    let freq = 2.2 / limit(f.scale, 0.05, 4.0);
                    let density = limit(f.density, 0.0, 1.0);
                    let turbulence = limit(f.turbulence, 0.0, 1.0);
                    let speed = f64::from(limit(f.speed, 0.0, 2.0));
                    let (sin, cos) = f64::from(limit(f.direction, -36000.0, 36000.0))
                        .to_radians()
                        .sin_cos();
                    let drift = [cos * speed, sin * speed];
                    let churn = (0.008 + speed * 0.5) * f64::from(turbulence);
                    // shorter sides a second to tiles of noise
                    let tiles = [
                        f64::from(freq) / f64::from(NOISE),
                        1.7 * f64::from(freq) / f64::from(NOISE),
                    ];
                    let octaves = |velocity: [f64; 2], time: f64, out: &mut [f32]| {
                        let (mut x, mut y) =
                            (velocity[0] * tiles[0] * time, velocity[1] * tiles[1] * time);
                        for (i, o) in out.chunks_mut(2).enumerate() {
                            // finer clouds move a little faster, so the shapes keep changing
                            let quick = 1.0 + 0.11 * i as f64;
                            o[0] = (x * quick).rem_euclid(1.0) as f32;
                            o[1] = (y * quick).rem_euclid(1.0) as f32;
                            // the same turn and doubling as the shader's next octave
                            (x, y) = (2.0 * (0.8 * x - 0.6 * y), 2.0 * (0.6 * x + 0.8 * y));
                        }
                    };
                    let field = |time: f64, off: &mut [f32]| {
                        octaves(drift, time, &mut off[..10]);
                        let warp = [drift[0] + churn * 0.7, drift[1] - churn];
                        octaves(warp, time, &mut off[10..16]);
                        let warp = [drift[0] - churn, drift[1] - churn * 0.5];
                        octaves(warp, time, &mut off[16..]);
                    };
                    let mut off = [0.0f32; 66];
                    let (first, rest) = off.split_at_mut(22);
                    let (second, still) = rest.split_at_mut(22);
                    // the weights of the fields of a loop
                    let mut mix = None;
                    match clock.loop_secs {
                        // fog that stands still has nothing to come round
                        Some(l) if speed > 0.0 || churn > 0.0 => {
                            field((clock.phase - 0.5) * l, first);
                            field(((clock.phase + 0.5).fract() - 0.5) * l, second);
                            field(0.0, still);
                            // far from each other on the tile
                            for (field, by) in [(second, [0.5, 0.37]), (still, [0.23, 0.71])] {
                                for o in field.chunks_exact_mut(2) {
                                    o[0] += by[0];
                                    o[1] += by[1];
                                }
                            }
                            // how much of the fog changes: all of it, unless it hardly moves
                            let moving = ((speed + churn) / 0.02).clamp(0.25, 1.0) as f32;
                            let (sin, cos) = (clock.phase as f32 * std::f32::consts::PI).sin_cos();
                            let still = (1.0 - moving * moving).max(0.0).sqrt();
                            mix = Some([sin * moving, cos.abs() * moving, still]);
                        }
                        _ => field(clock.time, first),
                    }
                    let variant = usize::from(extent != [1.0; 2]) + 2 * usize::from(mix.is_some());
                    let p = self.programs.fog[variant];
                    self.pass(p, size, Blend::Over);
                    let at = gl.get_uniform_location(p, "u_off");
                    let used = if mix.is_some() { 66 } else { 22 };
                    gl.uniform_2_f32_slice(at.as_ref(), &off[..used]);
                    let edge = 0.72 - 0.38 * density;
                    if let Some(mix) = mix {
                        self.set(p, "u_mix", &mix);
                    }
                    self.set(p, "u_extent", &extent);
                    self.set(p, "u_freq", &[freq]);
                    self.set(p, "u_turb", &[turbulence]);
                    self.set(p, "u_cover", &[edge - 0.26, edge + 0.3]);
                    let [r, g, b] = rgb(f.color);
                    let opacity = limit(f.opacity, 0.0, 1.0) * (1.0 + 0.6 * swell);
                    self.set(p, "u_color", &[r, g, b, opacity.min(1.0)]);
                    self.bind(1, mask);
                    self.bind(2, self.noise);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
                Kind::Sway(s) => {
                    self.bind(0, under);
                    let p = self.programs.sway[usize::from(extent != [1.0; 2])];
                    self.pass(p, size, Blend::Replace);
                    let (sin, cos) = limit(s.direction, -36000.0, 36000.0).to_radians().sin_cos();
                    let speed = limit(s.speed, 0.0, 10.0);
                    let waves = [speed, speed * 0.618, speed * 1.29].map(|rate| clock.turn(rate));
                    self.set(p, "u_dir", &[cos, sin]);
                    self.set(p, "u_extent", &extent);
                    self.set(p, "u_amount", &[limit(s.amount, 0.0, 0.1) * (1.0 + swell)]);
                    self.set(p, "u_length", &[limit(s.scale, 0.02, 4.0)]);
                    self.set(p, "u_phase", &waves.map(|w| w.0));
                    self.set(p, "u_gain", &waves.map(|w| w.1));
                    self.bind(1, mask);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }
        }
    }

    unsafe fn particles(&self, mask: glow::Texture, extent: [f32; 2], clock: Clock, cloud: Cloud) {
        let gl = &self.gl;
        if cloud.count == 0 {
            return;
        }
        unsafe {
            let variant =
                usize::from(extent != [1.0; 2]) + 2 * usize::from(clock.loop_secs.is_some());
            let p = self.programs.particle[variant];
            self.pass(p, self.size, cloud.blend);
            let kind = gl.get_uniform_location(p, "u_kind");
            gl.uniform_1_i32(kind.as_ref(), cloud.kind);
            self.set(p, "u_u", &[clock.phase as f32]);
            self.set(p, "u_period", &[clock.loop_secs.unwrap_or(PERIOD) as f32]);
            self.set(p, "u_side", &[self.size[0].min(self.size[1]) as f32]);
            self.set(p, "u_extent", &extent);
            self.set(p, "u_size", &[cloud.size]);
            self.set(p, "u_speed", &[cloud.speed]);
            self.set(p, "u_dir", &cloud.dir);
            self.set(p, "u_p", &cloud.p);
            let [r, g, b] = cloud.color;
            self.set(p, "u_color", &[r, g, b, cloud.opacity.min(1.0)]);
            self.bind(1, mask);
            gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, cloud.count);
        }
    }

    /// The blur of what gives off light, made once for one cover, mask and setting.
    unsafe fn build_light(
        &self,
        key: LightKey,
        cover: glow::Texture,
        mask: glow::Texture,
        most: f32,
    ) -> Option<glow::Texture> {
        let gl = &self.gl;
        let p = &self.programs;
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            let result = texture(gl, glow::LINEAR, glow::CLAMP_TO_EDGE).ok()?;
            let size = self.light;
            storage(gl, glow::RGB10_A2, size[0], size[1], None);

            self.target(self.work[0], size);
            self.pass(p.bright, size, Blend::Replace);
            self.set(p.bright, "u_threshold", &[key.threshold]);
            self.set(p.bright, "u_level", &[most]);
            self.bind(0, cover);
            self.bind(1, mask);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            self.bind(0, self.work[0]);
            gl.generate_mipmap(glow::TEXTURE_2D);

            let sigma = key.sigma * size[0].min(size[1]) as f32;
            // bloom is a tight halo and a wide one together
            let blurs: &[(f32, f32)] = if key.threshold < 0.0 {
                &[(1.0, 1.0)]
            } else {
                &[(0.3, 0.55), (1.0, 0.45)]
            };
            for (i, &(width, weight)) in blurs.iter().enumerate() {
                let sigma = (sigma * width).max(0.6);
                self.target(self.work[1], size);
                self.pass(p.blur, size, Blend::Replace);
                self.set(p.blur, "u_sigma", &[sigma]);
                self.set(p.blur, "u_axis", &[1.0, 0.0]);
                self.set(p.blur, "u_weight", &[1.0]);
                self.bind(0, self.work[0]);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                self.bind(0, self.work[1]);
                gl.generate_mipmap(glow::TEXTURE_2D);

                self.target(result, size);
                let blend = if i == 0 { Blend::Replace } else { Blend::Add };
                self.pass(p.blur, size, blend);
                self.set(p.blur, "u_axis", &[0.0, 1.0]);
                self.set(p.blur, "u_weight", &[weight]);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }
            Some(result)
        }
    }

    unsafe fn upload_cover(&mut self, cover: &Arc<egui::ColorImage>) {
        if let Some((have, _)) = &self.cover
            && Arc::ptr_eq(have, cover)
        {
            return;
        }
        let gl = self.gl.clone();
        unsafe {
            for (_, light) in self.lights.drain(..) {
                gl.delete_texture(light);
            }
            if let Some((_, old)) = self.cover.take() {
                gl.delete_texture(old);
            }
            let [w, h] = cover.size;
            if w == 0 || h == 0 || cover.pixels.len() != w * h {
                return;
            }
            let Ok(t) = texture(&gl, glow::LINEAR_MIPMAP_LINEAR, glow::CLAMP_TO_EDGE) else {
                return;
            };
            let mut bytes: Vec<u8> = cover.pixels.iter().flat_map(|c| c.to_array()).collect();
            let (mut w, mut h) = (w as u32, h as u32);
            // a picture wider than the card can hold is drawn from a smaller one
            let [tw, th] = self.fit([w, h]).map(|v| v as u32);
            if (tw, th) != (w, h) {
                let Some(full) = image::RgbaImage::from_raw(w, h, bytes) else {
                    return;
                };
                let filter = image::imageops::FilterType::Triangle;
                bytes = image::imageops::resize(&full, tw, th, filter).into_raw();
                (w, h) = (tw, th);
            }
            storage(&gl, glow::RGBA8, w as i32, h as i32, Some(&bytes));
            gl.generate_mipmap(glow::TEXTURE_2D);
            self.cover = Some((cover.clone(), t));
        }
    }

    /// The texture of a shaped mask, made when it is new. None for one that is not filled in.
    unsafe fn mask_texture(
        &mut self,
        shaped: &Arc<Vec<u8>>,
        [w, h]: [usize; 2],
    ) -> Option<glow::Texture> {
        if let Some((_, t)) = self.masks.iter().find(|(m, _)| Arc::ptr_eq(m, shaped)) {
            return Some(*t);
        }
        if w == 0 || h == 0 || w.max(h) > self.max_side as usize || shaped.len() != w * h {
            return None;
        }
        unsafe {
            let t = texture(&self.gl, glow::LINEAR, glow::CLAMP_TO_EDGE).ok()?;
            storage(&self.gl, glow::R8, w as i32, h as i32, Some(shaped));
            self.masks.push((shaped.clone(), t));
            Some(t)
        }
    }

    unsafe fn scratch_texture(&mut self, size: [i32; 2]) -> glow::Texture {
        unsafe {
            self.gl.active_texture(glow::TEXTURE0);
            if let Some((t, have)) = self.scratch {
                if have != size {
                    self.gl.bind_texture(glow::TEXTURE_2D, Some(t));
                    storage(&self.gl, glow::RGBA8, size[0], size[1], None);
                    self.scratch = Some((t, size));
                }
                return t;
            }
            // without one, Sway reads what it writes: wrong, but harmless
            let Ok(t) = texture(&self.gl, glow::LINEAR, glow::CLAMP_TO_EDGE) else {
                return self.out;
            };
            storage(&self.gl, glow::RGBA8, size[0], size[1], None);
            self.scratch = Some((t, size));
            t
        }
    }

    unsafe fn target(&self, texture: glow::Texture, [w, h]: [i32; 2]) {
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            self.gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            self.gl.viewport(0, 0, w, h);
        }
    }

    /// The program, how it lands on the target, and the target's size.
    unsafe fn pass(&self, program: glow::Program, size: [i32; 2], blend: Blend) {
        let gl = &self.gl;
        unsafe {
            gl.use_program(Some(program));
            self.set(program, "u_res", &size.map(|v| v as f32));
            let (source, rest) = match blend {
                Blend::Replace => {
                    gl.disable(glow::BLEND);
                    return;
                }
                Blend::Over => (glow::ONE, glow::ONE_MINUS_SRC_ALPHA),
                Blend::Screen => (glow::ONE, glow::ONE_MINUS_SRC_COLOR),
                Blend::Add => (glow::ONE, glow::ONE),
            };
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            // the target's alpha is left as it is: the picture stays opaque
            gl.blend_func_separate(source, rest, glow::ZERO, glow::ONE);
        }
    }

    unsafe fn set(&self, program: glow::Program, name: &str, v: &[f32]) {
        let gl = &self.gl;
        unsafe {
            // a uniform a shader does not use has no location, and setting None does nothing
            let at = gl.get_uniform_location(program, name);
            match *v {
                [x] => gl.uniform_1_f32(at.as_ref(), x),
                [x, y] => gl.uniform_2_f32(at.as_ref(), x, y),
                [x, y, z] => gl.uniform_3_f32(at.as_ref(), x, y, z),
                [x, y, z, w] => gl.uniform_4_f32(at.as_ref(), x, y, z, w),
                _ => unreachable!(),
            }
        }
    }

    unsafe fn bind(&self, unit: u32, texture: glow::Texture) {
        unsafe {
            self.gl.active_texture(glow::TEXTURE0 + unit);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            self.gl.active_texture(glow::TEXTURE0);
        }
    }

    fn destroy(&mut self) {
        if std::mem::replace(&mut self.destroyed, true) {
            return;
        }
        let gl = &self.gl;
        unsafe {
            let p = &self.programs;
            let one = [p.copy, p.bright, p.blur, p.light];
            for program in one.into_iter().chain(p.fog).chain(p.sway).chain(p.particle) {
                gl.delete_program(program);
            }
            gl.delete_vertex_array(self.vao);
            gl.delete_framebuffer(self.fbo);
            let textures = [self.white, self.noise, self.work[0], self.work[1]]
                .into_iter()
                .chain(self.scratch.take().map(|s| s.0))
                .chain(self.cover.take().map(|c| c.1))
                .chain(self.masks.drain(..).map(|m| m.1))
                .chain(self.lights.drain(..).map(|l| l.1));
            for t in textures {
                gl.delete_texture(t);
            }
            // egui owns the output and frees it with its painter; until then it holds nothing
            let bound = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.out));
            storage(gl, glow::RGBA8, 1, 1, Some(&[0, 0, 0, 255]));
            gl.bind_texture(glow::TEXTURE_2D, bound);
        }
    }
}

/// One family of particles, ready to draw. What `p` and `dir` mean is in the vertex shader.
struct Cloud {
    kind: i32,
    count: i32,
    size: f32,
    speed: f32,
    dir: [f32; 2],
    p: [f32; 4],
    color: [f32; 3],
    opacity: f32,
    blend: Blend,
}

/// A setting from a file, kept in range. Anything that is not a number becomes `lo`.
fn limit(v: f32, lo: f32, hi: f32) -> f32 {
    if v.is_nan() { lo } else { v.clamp(lo, hi) }
}

/// Counts grow with the picture's area, so a sliver of a picture 1000 times as wide as it is tall
/// would ask for millions: stop at more than any usual shape reaches.
fn count(density: f32, most: f32) -> i32 {
    (limit(density, 0.0, 1.0) * most).round().min(20_000.0) as i32
}

/// How bright a colour is for bloom, 0 to 1. The same as in motion_bright.frag.
fn level(c: egui::Color32) -> f32 {
    let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0);
    0.6 * r.max(g).max(b) + 0.4 * (0.2126 * r + 0.7152 * g + 0.0722 * b)
}

/// How bright the brightest part of a picture inside a mask is, leaving out a few stray pixels.
fn brightest(cover: &egui::ColorImage, mask: Option<(&[u8], [usize; 2])>) -> f32 {
    const STEP: usize = 4;
    let [w, h] = cover.size;
    let [mw, mh] = mask.map_or([MASK_LONG; 2], |m| m.1);
    let mut found = [0usize; 256];
    for y in (0..mh).step_by(STEP) {
        for x in (0..mw).step_by(STEP) {
            if mask.is_none_or(|(m, _)| m.get(y * mw + x).is_some_and(|&v| v > 127))
                && let Some(c) = (cover.pixels).get(y * h / mh * w + x * w / mw)
            {
                found[(level(*c) * 255.0) as usize] += 1;
            }
        }
    }
    let stray = found.iter().sum::<usize>() / 200;
    let mut above = 0;
    let at = (0..256).rev().find(|&i| {
        above += found[i];
        above > stray
    });
    at.map_or(1.0, |i| i as f32 / 255.0)
}

fn light_key(kind: &Kind, mask: Option<&Mask>) -> Option<LightKey> {
    let (threshold, sigma) = match kind {
        Kind::Bloom(b) => (limit(b.threshold, 0.0, 1.0), limit(b.radius, 0.0, 0.5)),
        Kind::Glow(g) => (
            -1.0,
            limit(g.spread, 0.0, 0.5)
                .max(limit(g.softness, 0.0, 1.0) * 0.05)
                .max(0.004),
        ),
        _ => return None,
    };
    Some(LightKey {
        mask: mask.map_or(0, |m| Arc::as_ptr(&m.shaped) as usize),
        threshold,
        sigma,
        color: mask.and_then(|m| m.color).filter(|_| threshold >= 0.0),
    })
}

/// The same random tile every time.
fn noise_tile() -> Vec<u8> {
    let mut state = 0x2545_f491_u32;
    (0..NOISE * NOISE)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 24) as u8
        })
        .collect()
}

unsafe fn program(
    gl: &glow::Context,
    header: &str,
    vertex: &str,
    fragment: &str,
) -> Result<glow::Program, String> {
    unsafe {
        let program = gl.create_program()?;
        let mut shaders = Vec::new();
        for (stage, source) in [
            (glow::VERTEX_SHADER, vertex),
            (glow::FRAGMENT_SHADER, fragment),
        ] {
            let shader = gl.create_shader(stage)?;
            gl.shader_source(shader, &format!("{header}{source}"));
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                let log = gl.get_shader_info_log(shader);
                return Err(format!("a shader did not compile: {log}"));
            }
            gl.attach_shader(program, shader);
            shaders.push(shader);
        }
        gl.link_program(program);
        for shader in shaders {
            gl.detach_shader(program, shader);
            gl.delete_shader(shader);
        }
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            return Err(format!("a shader did not link: {log}"));
        }
        // which unit each sampler reads never changes
        gl.use_program(Some(program));
        for (name, unit) in [
            ("u_tex", 0),
            ("u_mask", 1),
            ("u_noise", 2),
            ("u_picture", 2),
        ] {
            let at = gl.get_uniform_location(program, name);
            gl.uniform_1_i32(at.as_ref(), unit);
        }
        Ok(program)
    }
}

/// A new texture, left bound to the active unit.
unsafe fn texture(gl: &glow::Context, shrink: u32, wrap: u32) -> Result<glow::Texture, String> {
    unsafe {
        let t = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        for (name, value) in [
            (glow::TEXTURE_MIN_FILTER, shrink),
            (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
            (glow::TEXTURE_WRAP_S, wrap),
            (glow::TEXTURE_WRAP_T, wrap),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
        }
        Ok(t)
    }
}

/// Room, and perhaps pixels, for the bound texture.
unsafe fn storage(gl: &glow::Context, inner: u32, w: i32, h: i32, pixels: Option<&[u8]>) {
    let (format, kind) = match inner {
        glow::R8 => (glow::RED, glow::UNSIGNED_BYTE),
        glow::RGB10_A2 => (glow::RGBA, glow::UNSIGNED_INT_2_10_10_10_REV),
        _ => (glow::RGBA, glow::UNSIGNED_BYTE),
    };
    unsafe {
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            inner as i32,
            w,
            h,
            0,
            format,
            kind,
            glow::PixelUnpackData::Slice(pixels),
        );
    }
}

/// What is changed here and egui, or whatever else draws, may count on.
struct Saved {
    draw: Option<glow::Framebuffer>,
    read: Option<glow::Framebuffer>,
    viewport: [i32; 4],
    program: Option<glow::Program>,
    vao: Option<glow::VertexArray>,
    active: u32,
    textures: [Option<glow::Texture>; 3],
    scissor: bool,
    blend: bool,
    depth: bool,
    cull: bool,
    funcs: [u32; 4],
    equations: [u32; 2],
    alignment: i32,
}

impl Saved {
    unsafe fn take(gl: &glow::Context) -> Self {
        unsafe {
            let int = |name| gl.get_parameter_i32(name) as u32;
            let mut viewport = [0; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
            let active = int(glow::ACTIVE_TEXTURE);
            let textures = [0, 1, 2].map(|unit| {
                gl.active_texture(glow::TEXTURE0 + unit);
                gl.get_parameter_texture(glow::TEXTURE_BINDING_2D)
            });
            gl.active_texture(active);
            Self {
                draw: gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING),
                read: gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING),
                viewport,
                program: gl.get_parameter_program(glow::CURRENT_PROGRAM),
                vao: gl.get_parameter_vertex_array(glow::VERTEX_ARRAY_BINDING),
                active,
                textures,
                scissor: gl.is_enabled(glow::SCISSOR_TEST),
                blend: gl.is_enabled(glow::BLEND),
                depth: gl.is_enabled(glow::DEPTH_TEST),
                cull: gl.is_enabled(glow::CULL_FACE),
                funcs: [
                    int(glow::BLEND_SRC_RGB),
                    int(glow::BLEND_DST_RGB),
                    int(glow::BLEND_SRC_ALPHA),
                    int(glow::BLEND_DST_ALPHA),
                ],
                equations: [
                    int(glow::BLEND_EQUATION_RGB),
                    int(glow::BLEND_EQUATION_ALPHA),
                ],
                alignment: gl.get_parameter_i32(glow::UNPACK_ALIGNMENT),
            }
        }
    }

    unsafe fn restore(&self, gl: &glow::Context) {
        unsafe {
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, self.draw);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, self.read);
            let [x, y, w, h] = self.viewport;
            gl.viewport(x, y, w, h);
            gl.use_program(self.program);
            gl.bind_vertex_array(self.vao);
            for (unit, texture) in (0..).zip(self.textures) {
                gl.active_texture(glow::TEXTURE0 + unit);
                gl.bind_texture(glow::TEXTURE_2D, texture);
            }
            gl.active_texture(self.active);
            for (on, what) in [
                (self.scissor, glow::SCISSOR_TEST),
                (self.blend, glow::BLEND),
                (self.depth, glow::DEPTH_TEST),
                (self.cull, glow::CULL_FACE),
            ] {
                if on {
                    gl.enable(what);
                } else {
                    gl.disable(what);
                }
            }
            let [a, b, c, d] = self.funcs;
            gl.blend_func_separate(a, b, c, d);
            gl.blend_equation_separate(self.equations[0], self.equations[1]);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, self.alignment);
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "draw_tests.rs"]
mod tests;
