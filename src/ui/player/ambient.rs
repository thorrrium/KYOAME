use std::collections::{HashMap, VecDeque};
use std::f32::consts::{PI, TAU};
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, Color32, Galley, Painter, Pos2, Rect, Stroke, pos2, vec2};

use crate::{
    persist::{AmbientColorMode, AmbientMode, LibraryRain, PlayerState, RainSet},
    ui::theme::{self, Palette, RAIN_POOLS},
};

const TELEGRAPH_GLYPHS: &[&str] = &["蟻", "雪", "霧", "波", "静", "光", "影", "灯", "切", "·", ":", "—"];
const TAPESTRY_GLYPHS: &[&str] = &["·", ":", "-", "+", "蟻", "雪", "切", "0", "1"];
const SNOW_GLYPHS: &[&str] = &["·", "·", "°", "·", "雪"];
const RELIEF_ATTRACTORS: [(f32, f32); 4] = [
    (0.22, 0.34),
    (0.74, 0.30),
    (0.66, 0.74),
    (0.26, 0.72),
];
const MAX_RELIEF_TRAILS: usize = 600;
const MAX_ANT_TRAIL: usize = 26;

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1_u64 << 24) as f32)
    }

    fn usize(&mut self, max: usize) -> usize {
        if max == 0 {
            0
        } else {
            (self.next_u64() as usize) % max
        }
    }
}

struct Footprint {
    x: f32,
    y: f32,
    life: f32,
}

struct Ant {
    x: f32,
    y: f32,
    base_y: f32,
    angle: f32,
    target_angle: f32,
    dir: f32,
    depth: f32,
    size_off: f32,
    alpha: f32,
    speed: f32,
    phase: f32,
    stride_dist: f32,
    step_frame: usize,
    pause_timer: f32,
    trail: VecDeque<Footprint>,
    trail_dist: f32,
    acc: bool,
}

struct Flake {
    x: f32,
    y: f32,
    depth: f32,
    vy: f32,
    vx: f32,
    phase: f32,
    ch: &'static str,
}

struct SignalPulse {
    x: f32,
    y: f32,
    horizontal: bool,
    speed: f32,
    len: f32,
}

struct TelegraphStream {
    y: f32,
    speed: f32,
    depth: f32,
    len: usize,
    seed: usize,
}

struct Scout {
    x: f32,
    y: f32,
    angle: f32,
    target: usize,
    phase: f32,
    accent: bool,
}

struct TrailDot {
    x: f32,
    y: f32,
    life: f32,
    accent: bool,
}

struct ColorCtx {
    mode: AmbientColorMode,
    contrast: f32,
    master_alpha: f32,
    ink: Color32,
    accent: Color32,
    accent2: Color32,
}

impl ColorCtx {
    fn clamp_a(&self, a: f32) -> f32 {
        (a * self.contrast * self.master_alpha).clamp(0.0, 0.95)
    }

    fn pick(&self, is_primary: bool, is_secondary: bool) -> Color32 {
        match self.mode {
            AmbientColorMode::Mono => self.ink,
            AmbientColorMode::Accent => {
                if is_primary {
                    self.accent
                } else if is_secondary {
                    self.accent2
                } else {
                    self.ink
                }
            }
            AmbientColorMode::Duotone => {
                if is_primary {
                    self.accent
                } else if is_secondary {
                    self.accent2
                } else {
                    self.ink
                }
            }
        }
    }

    fn primary_stroke(&self, alt: bool) -> Color32 {
        match self.mode {
            AmbientColorMode::Mono => self.ink,
            AmbientColorMode::Duotone => {
                if alt {
                    self.accent2
                } else {
                    self.accent
                }
            }
            AmbientColorMode::Accent => {
                if alt {
                    self.accent
                } else {
                    self.ink
                }
            }
        }
    }
}

pub(super) struct AmbientField {
    rng: Rng,
    time: f32,
    last_tick: Option<Instant>,
    light_cur: Option<Pos2>,
    last_size: egui::Vec2,
    ants: Vec<Ant>,
    flakes: Vec<Flake>,
    pulses: Vec<SignalPulse>,
    streams: Vec<TelegraphStream>,
    scouts: Vec<Scout>,
    trails: VecDeque<TrailDot>,
    cached_glyphs: Vec<String>,
    cached_rain_set: RainSet,
    static_glyph_cache: HashMap<(u16, &'static str), Arc<Galley>>,
    pool_glyph_cache: HashMap<(u16, usize), Arc<Galley>>,
    wave_points: Vec<Pos2>,
}

impl Default for AmbientField {
    fn default() -> Self {
        let mut rng = Rng::new(0x9E37_79B9_7F4A_7C15);
        let pulses = (0..14)
            .map(|_| SignalPulse {
                x: rng.f32(),
                y: rng.f32(),
                horizontal: rng.f32() > 0.5,
                speed: 0.0008 + rng.f32() * 0.0014,
                len: 42.0 + rng.f32() * 88.0,
            })
            .collect();
        Self {
            rng,
            time: 0.0,
            last_tick: None,
            light_cur: None,
            last_size: egui::Vec2::ZERO,
            ants: Vec::new(),
            flakes: Vec::new(),
            pulses,
            streams: Vec::new(),
            scouts: Vec::new(),
            trails: VecDeque::new(),
            cached_glyphs: Vec::new(),
            cached_rain_set: RainSet::Mixed,
            static_glyph_cache: HashMap::new(),
            pool_glyph_cache: HashMap::new(),
            wave_points: Vec::new(),
        }
    }
}

impl AmbientField {
    pub(super) fn smoothed_cursor(&mut self, rect: Rect, pointer: Option<Pos2>) -> Pos2 {
        let fallback = pos2(rect.left() + rect.width() * 0.5, rect.top() + rect.height() * 0.3);
        let target = pointer
            .filter(|pos| pos.x.is_finite() && pos.y.is_finite())
            .unwrap_or(fallback);
        let current = self.light_cur.unwrap_or(fallback);
        let next = pos2(
            current.x + (target.x - current.x) * 0.14,
            current.y + (target.y - current.y) * 0.14,
        );
        self.light_cur = Some(next);
        next
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_and_paint(
        &mut self,
        painter: &Painter,
        rect: Rect,
        state: &PlayerState,
        palette: Palette,
        now_playing: bool,
        pointer: Option<Pos2>,
        audio_energy: f32,
    ) {
        let w = rect.width();
        let h = rect.height();
        if w <= 1.0 || h <= 1.0 {
            return;
        }
        let now = Instant::now();
        let dt = self
            .last_tick
            .map_or(1.0 / 60.0, |prev| now.duration_since(prev).as_secs_f32())
            .clamp(0.0, 0.05);
        self.last_tick = Some(now);
        let ticks = dt * 60.0;
        self.step_with_dt(painter, rect, state, palette, now_playing, pointer, audio_energy, ticks);
    }

    #[allow(clippy::too_many_arguments)]
    fn step_with_dt(
        &mut self,
        painter: &Painter,
        rect: Rect,
        state: &PlayerState,
        palette: Palette,
        now_playing: bool,
        pointer: Option<Pos2>,
        audio_energy: f32,
        ticks: f32,
    ) {
        let optics = &state.optics;
        let library_factor = if now_playing {
            1.0
        } else {
            match state.library_rain {
                LibraryRain::Full => 1.0,
                LibraryRain::Quiet => 0.72,
                LibraryRain::Off => 0.0,
            }
        };
        let master_alpha = (f32::from(optics.ambient_opacity) / 100.0) * library_factor;
        if optics.ambient_mode == AmbientMode::Static || master_alpha <= 0.0 {
            return;
        }

        let w = rect.width();
        let h = rect.height();
        if (self.last_size - rect.size()).length() > 1.0 {
            self.last_size = rect.size();
            self.ants.clear();
            self.flakes.clear();
            self.streams.clear();
        }

        let energy = audio_energy.clamp(0.0, 1.5);
        self.time += (0.012 + energy * 0.028) * ticks;

        let weight = optics.ambient_weight.clamp(0.6, 3.0);
        let density = (f32::from(optics.ambient_density) / 100.0).clamp(0.3, 2.0);
        let speed = optics.ambient_speed.clamp(0.2, 2.5);
        let base_font = (9.0 + weight * 1.6).round();
        let colors = ColorCtx {
            mode: optics.ambient_color,
            contrast: f32::from(optics.ambient_contrast) / 100.0,
            master_alpha,
            ink: palette.fg,
            accent: palette.acc,
            accent2: palette.ac2,
        };

        let mx = pointer.map_or(-9999.0, |p| p.x - rect.left());
        let my = pointer.map_or(-9999.0, |p| p.y - rect.top());
        let par_x = if mx > -500.0 {
            (mx / w.max(1.0) - 0.5) * 34.0
        } else {
            0.0
        };
        let par_y = if my > -500.0 {
            (my / h.max(1.0) - 0.5) * 26.0
        } else {
            0.0
        };

        let clipped = painter.with_clip_rect(rect);

        match optics.ambient_mode {
            AmbientMode::Ant => {
                self.draw_ants(&clipped, rect, &colors, base_font, density, speed, mx, my, par_x, par_y, ticks);
            }
            AmbientMode::Relief | AmbientMode::Isolines | AmbientMode::Caravan => {
                self.draw_relief(
                    &clipped,
                    rect,
                    &colors,
                    optics.ambient_mode,
                    base_font,
                    weight,
                    density,
                    speed,
                    energy,
                    mx,
                    my,
                    par_x,
                    par_y,
                    ticks,
                );
            }
            AmbientMode::Depth => {
                self.draw_depth(&clipped, rect, &colors, base_font, weight, density, energy, par_x, par_y);
            }
            AmbientMode::Joints => {
                self.draw_joints(&clipped, rect, &colors, base_font, weight, density, energy, mx, my, ticks);
            }
            AmbientMode::Waves => {
                self.draw_waves(&clipped, rect, &colors, weight, density, energy, mx, my);
            }
            AmbientMode::Tapestry => {
                self.draw_tapestry(&clipped, rect, &colors, base_font, density, energy, mx, my);
            }
            AmbientMode::Rain => {
                self.draw_telegraph(
                    &clipped,
                    rect,
                    &colors,
                    optics.grid_pitch,
                    optics.rain_set,
                    density,
                    speed,
                    energy,
                    mx,
                    my,
                    ticks,
                );
            }
            AmbientMode::Static => {}
        }

        if optics.glyph_drift && optics.ambient_mode != AmbientMode::Rain {
            self.draw_glyph_drift(&clipped, rect, &colors, optics.grid_pitch, optics.rain_set, speed, ticks);
        }
    }

    fn glyph_pool(&mut self, set: RainSet) -> &[String] {
        if self.cached_glyphs.is_empty() || self.cached_rain_set != set {
            self.cached_rain_set = set;
            self.pool_glyph_cache.clear();
            self.cached_glyphs = match set {
                RainSet::Mixed => TELEGRAPH_GLYPHS.iter().map(|s| (*s).to_owned()).collect(),
                RainSet::Kana => RAIN_POOLS[0].1.chars().map(|c| c.to_string()).collect(),
                RainSet::Kanji => RAIN_POOLS[1].1.chars().map(|c| c.to_string()).collect(),
                RainSet::Latin => RAIN_POOLS[2].1.chars().map(|c| c.to_string()).collect(),
            };
        }
        &self.cached_glyphs
    }

    fn ensure_streams(&mut self, count: usize, h: f32) {
        if self.streams.len() == count {
            return;
        }
        self.streams = (0..count)
            .map(|i| {
                let depth = match i % 3 {
                    0 => 0.45,
                    1 => 0.78,
                    _ => 1.0,
                };
                TelegraphStream {
                    y: self.rng.f32() * h,
                    speed: (0.28 + self.rng.f32() * 0.42) * depth,
                    depth,
                    len: (3.0 + depth * 5.0).round() as usize,
                    seed: i * 17 + self.rng.usize(40),
                }
            })
            .collect();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_ants(
        &mut self,
        painter: &Painter,
        rect: Rect,
        c: &ColorCtx,
        base_font: f32,
        density: f32,
        speed: f32,
        mx: f32,
        my: f32,
        par_x: f32,
        par_y: f32,
        ticks: f32,
    ) {
        let w = rect.width();
        let h = rect.height();
        let target_ants = (3.2 * density.sqrt()).round().clamp(2.0, 6.0) as usize;
        let target_flakes = (32.0 * density).round().clamp(14.0, 80.0) as usize;

        if self.ants.len() != target_ants {
            const PLANES: [(f32, f32, f32, f32, f32, f32); 3] = [
                (0.55, -2.0, 0.42, 0.24, 0.16, 0.34),
                (0.90, 0.0, 0.68, 0.34, 0.44, 0.66),
                (1.35, 2.0, 0.92, 0.44, 0.74, 0.90),
            ];
            self.ants = (0..target_ants)
                .map(|i| {
                    let (depth, size_off, alpha, spd, y0, y1) = PLANES[i % PLANES.len()];
                    let dir = if i % 2 == 0 { 1.0 } else { -1.0 };
                    let angle = if dir > 0.0 { 0.0 } else { PI };
                    let base_y = h * (y0 + self.rng.f32() * (y1 - y0));
                    Ant {
                        x: self.rng.f32() * w,
                        y: base_y,
                        base_y,
                        angle,
                        target_angle: angle,
                        dir,
                        depth,
                        size_off,
                        alpha,
                        speed: spd,
                        phase: self.rng.f32() * TAU,
                        stride_dist: 0.0,
                        step_frame: 0,
                        pause_timer: 0.0,
                        trail: VecDeque::new(),
                        trail_dist: 0.0,
                        acc: i % 2 == 0,
                    }
                })
                .collect();
        }

        if self.flakes.len() != target_flakes {
            self.flakes = (0..target_flakes)
                .map(|i| Flake {
                    x: self.rng.f32() * w,
                    y: self.rng.f32() * h,
                    depth: 0.5 + self.rng.f32() * 0.9,
                    vy: 0.16 + self.rng.f32() * 0.32,
                    vx: -0.14 - self.rng.f32() * 0.16,
                    phase: self.rng.f32() * TAU,
                    ch: SNOW_GLYPHS[i % SNOW_GLYPHS.len()],
                })
                .collect();
        }

        // 1. Quiet, sparse drifting snow.
        for f in &mut self.flakes {
            f.x += (f.vx + (self.time * 0.45 + f.phase).sin() * 0.14) * speed * ticks;
            f.y += f.vy * speed * ticks;
            if f.y > h + 14.0 {
                f.y = -14.0;
                f.x = self.rng.f32() * w;
            }
            if f.x < -14.0 {
                f.x = w + 14.0;
            } else if f.x > w + 14.0 {
                f.x = -14.0;
            }
            let pos = rect.min + vec2(f.x - par_x * f.depth, f.y - par_y * f.depth);
            let fs = ((base_font - 2.0) * (0.75 + f.depth * 0.25)).round().max(8.0);
            let col = if c.mode == AmbientColorMode::Duotone && f.ch == "雪" {
                c.accent2
            } else {
                c.ink
            };
            let base_a = if f.ch == "雪" { 0.16 } else { 0.12 };
            let galley = cached_static(&mut self.static_glyph_cache, painter, f.ch, fs);
            paint_centered(painter, pos, galley, col.gamma_multiply(c.clamp_a(base_a * f.depth)));
        }

        // 2. Unhurried ASCII ants + fading dotted snow footprints.
        let step_scale = speed.clamp(0.25, 2.2) * ticks;
        for a in &mut self.ants {
            let draw_x = a.x - par_x * a.depth;
            let draw_y = a.y - par_y * a.depth;
            let dist_mouse = if mx > -500.0 {
                (draw_x - mx).hypot(draw_y - my)
            } else {
                9999.0
            };

            if dist_mouse < 92.0 {
                if a.pause_timer <= 0.0 {
                    a.pause_timer = 36.0;
                }
                a.target_angle = (draw_y - my).atan2(draw_x - mx);
            } else {
                let drift = (self.time * 0.35 + a.phase).sin() * 0.18;
                a.target_angle = (if a.dir > 0.0 { 0.0 } else { PI }) + drift;
            }

            let mut diff = a.target_angle - a.angle;
            while diff > PI {
                diff -= TAU;
            }
            while diff < -PI {
                diff += TAU;
            }
            a.angle += diff * (0.035 * ticks).min(0.4);

            if a.pause_timer > 0.0 {
                a.pause_timer = (a.pause_timer - ticks).max(0.0);
            } else {
                let step = a.speed * step_scale;
                a.x += a.angle.cos() * step;
                a.y += a.angle.sin() * step;
                a.stride_dist += step;
                a.trail_dist += step;
                if a.stride_dist > 11.0 {
                    a.stride_dist = 0.0;
                    a.step_frame = 1 - a.step_frame;
                }
                if a.trail_dist > 19.0 {
                    a.trail_dist = 0.0;
                    a.trail.push_back(Footprint {
                        x: a.x,
                        y: a.y,
                        life: 1.0,
                    });
                    if a.trail.len() > MAX_ANT_TRAIL {
                        a.trail.pop_front();
                    }
                }
            }

            if a.x > w + 70.0 {
                a.x = -60.0;
                a.y = a.base_y;
                a.trail.clear();
            } else if a.x < -70.0 {
                a.x = w + 60.0;
                a.y = a.base_y;
                a.trail.clear();
            }
            a.y = a.y.clamp(48.0_f32.min(h * 0.5), (h - 36.0).max(h * 0.5));

            let trail_fs = (base_font - 2.0 + a.size_off).max(8.0);
            let trail_galley = cached_static(&mut self.static_glyph_cache, painter, "·", trail_fs);
            let mut idx = 0usize;
            a.trail.retain_mut(|pt| {
                pt.life -= 0.0024 * ticks;
                if pt.life <= 0.0 {
                    return false;
                }
                let pos = rect.min + vec2(pt.x - par_x * a.depth, pt.y - par_y * a.depth);
                let col = if c.mode == AmbientColorMode::Duotone && idx.is_multiple_of(3) {
                    c.accent2
                } else {
                    c.ink
                };
                paint_centered(
                    painter,
                    pos,
                    Arc::clone(&trail_galley),
                    col.gamma_multiply(c.clamp_a(pt.life * 0.22 * a.alpha)),
                );
                idx += 1;
                true
            });

            let ant_glyph = if a.step_frame == 0 {
                "::o8o>"
            } else {
                "..o8o~"
            };
            let leg_glyph = if a.step_frame == 0 {
                " / \\ / "
            } else {
                " \\ / \\ "
            };
            let fs = (base_font + a.size_off).max(10.0);
            let center = rect.min + vec2(a.x - par_x * a.depth, a.y - par_y * a.depth);
            let body_col = match c.mode {
                AmbientColorMode::Mono => c.ink,
                AmbientColorMode::Accent => {
                    if a.acc {
                        c.accent
                    } else {
                        c.ink
                    }
                }
                AmbientColorMode::Duotone => {
                    if a.acc {
                        c.accent
                    } else {
                        c.accent2
                    }
                }
            };

            draw_rotated_text(
                painter,
                center + vec2(3.0 * a.depth, 4.0 * a.depth),
                ant_glyph,
                theme::ambient_glyph_font(fs),
                c.ink.gamma_multiply(c.clamp_a(0.08 * a.alpha)),
                a.angle,
            );
            draw_rotated_text(
                painter,
                center,
                ant_glyph,
                theme::ambient_glyph_font(fs),
                body_col.gamma_multiply(c.clamp_a(0.54 * a.alpha)),
                a.angle,
            );
            let leg_offset = vec2(-a.angle.sin(), a.angle.cos()) * (fs * 0.56);
            draw_rotated_text(
                painter,
                center + leg_offset,
                leg_glyph,
                theme::ambient_glyph_font((fs - 4.0).max(7.0)),
                body_col.gamma_multiply(c.clamp_a(0.32 * a.alpha)),
                a.angle,
            );
            if a.pause_timer > 0.0 {
                let mark_col = if c.mode == AmbientColorMode::Mono {
                    c.ink
                } else {
                    c.accent
                };
                let galley = cached_static(&mut self.static_glyph_cache, painter, "蟻", 10.0);
                paint_centered(
                    painter,
                    center - vec2(0.0, fs + 4.0),
                    galley,
                    mark_col.gamma_multiply(c.clamp_a(0.55)),
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_relief(
        &mut self,
        painter: &Painter,
        rect: Rect,
        c: &ColorCtx,
        mode: AmbientMode,
        base_font: f32,
        weight: f32,
        density: f32,
        speed: f32,
        energy: f32,
        mx: f32,
        my: f32,
        par_x: f32,
        par_y: f32,
        ticks: f32,
    ) {
        let w = rect.width();
        let h = rect.height();
        let target_scouts = (18.0 * density).round().clamp(8.0, 36.0) as usize;
        if self.scouts.len() != target_scouts {
            self.scouts = (0..target_scouts)
                .map(|i| Scout {
                    x: self.rng.f32(),
                    y: self.rng.f32(),
                    angle: self.rng.f32() * TAU,
                    target: i % RELIEF_ATTRACTORS.len(),
                    phase: self.rng.f32() * 10.0,
                    accent: i.is_multiple_of(5),
                })
                .collect();
        }

        let t = self.time;
        let terrain_h = |nx: f32, ny: f32| {
            (nx * 5.2 + t * 0.14).sin() * (ny * 4.4 - t * 0.09).cos() * 0.55
                + ((nx * 9.5 - ny * 7.2) + t * 0.07).sin() * 0.28
                + (nx * 3.1 + ny * 8.4).cos() * 0.17
        };
        let lx = if mx > -500.0 {
            (mx / w.max(1.0) - 0.5) * 2.2
        } else {
            (t * 0.3).cos() * 1.1
        };
        let ly = if my > -500.0 {
            (my / h.max(1.0) - 0.5) * 2.2
        } else {
            (t * 0.25).sin() * 1.1
        };

        let step = if mode == AmbientMode::Isolines {
            (24.0 / density.sqrt()).round().max(18.0)
        } else {
            (30.0 / density.sqrt()).round().max(22.0)
        };
        let eps = 0.018;
        let glyph_fs = (base_font - 1.0).max(9.0);
        let mut y = step * 0.5;
        while y < h {
            let ny = y / h.max(1.0);
            let mut x = step * 0.5;
            while x < w {
                let nx = x / w.max(1.0);
                let hv = terrain_h(nx, ny);
                let hx = (terrain_h(nx + eps, ny) - hv) / eps;
                let hy = (terrain_h(nx, ny + eps) - hv) / eps;
                let shade = (hx * lx + hy * ly) * 0.22;
                let pos = rect.min + vec2(x, y);
                if mode == AmbientMode::Isolines {
                    let band = ((hv * 3.6).rem_euclid(1.0) - 0.5).abs();
                    if band < 0.09 {
                        let col = if c.mode == AmbientColorMode::Duotone && shade > 0.15 {
                            c.accent2
                        } else {
                            c.ink
                        };
                        let ch = if shade > 0.12 { "─" } else { "·" };
                        let a = (0.14 + shade * 0.3).clamp(0.05, 0.36);
                        let galley = cached_static(&mut self.static_glyph_cache, painter, ch, glyph_fs);
                        paint_centered(painter, pos, galley, col.gamma_multiply(c.clamp_a(a)));
                    }
                } else {
                    let lum = 0.5 + shade;
                    if lum > 0.54 || lum < 0.42 {
                        let ch = if lum > 0.72 {
                            ":"
                        } else if lum > 0.54 {
                            "·"
                        } else {
                            "."
                        };
                        let col = if lum > 0.68 || c.mode == AmbientColorMode::Mono {
                            c.ink
                        } else {
                            c.accent
                        };
                        let a = (shade.abs() * 0.55).min(0.28);
                        let galley = cached_static(&mut self.static_glyph_cache, painter, ch, glyph_fs);
                        paint_centered(painter, pos, galley, col.gamma_multiply(c.clamp_a(a)));
                    }
                }
                x += step;
            }
            y += step;
        }

        // Decay & draw pheromone trails.
        let dot_sz = weight.max(1.5);
        self.trails.retain_mut(|tr| {
            tr.life -= 0.0045 * speed * ticks;
            if tr.life <= 0.0 {
                return false;
            }
            let tx = tr.x * w;
            let ty = tr.y * h;
            let rev_boost = if mx > -500.0 {
                let d = (tx - mx).hypot(ty - my);
                if d < 210.0 {
                    1.85 - (d / 210.0) * 1.15
                } else {
                    0.45
                }
            } else {
                1.0
            };
            let col = if mx > -500.0 && rev_boost > 1.0 {
                if tr.accent { c.accent2 } else { c.accent }
            } else if tr.accent {
                c.primary_stroke(true)
            } else {
                c.ink
            };
            let a = (tr.life * 0.38 * rev_boost).min(0.85);
            painter.rect_filled(
                Rect::from_min_size(rect.min + vec2(tx, ty), vec2(dot_sz, dot_sz)),
                0.0,
                col.gamma_multiply(c.clamp_a(a)),
            );
            true
        });

        // Subtle attractor crosshairs.
        let cross_stroke = Stroke::new(
            (weight * 0.7).max(1.0),
            c.primary_stroke(true).gamma_multiply(c.clamp_a(0.22)),
        );
        for &(ax, ay) in &RELIEF_ATTRACTORS {
            let center = rect.min + vec2(ax * w + par_x * 0.3, ay * h + par_y * 0.3);
            painter.hline(center.x - 6.0..=center.x + 6.0, center.y, cross_stroke);
            painter.vline(center.x, center.y - 6.0..=center.y + 6.0, cross_stroke);
        }

        // Move & draw scouts.
        let scout_galley = cached_static(&mut self.static_glyph_cache, painter, "蟻", 10.0);
        let prev_positions: Vec<(f32, f32)> = self.scouts.iter().map(|s| (s.x, s.y)).collect();
        for (idx, sc) in self.scouts.iter_mut().enumerate() {
            let (tx, ty) = if mode == AmbientMode::Caravan && idx > 0 {
                prev_positions[idx - 1]
            } else {
                RELIEF_ATTRACTORS[sc.target % RELIEF_ATTRACTORS.len()]
            };
            let dx = tx - sc.x;
            let dy = ty - sc.y;
            let dist = dx.hypot(dy);
            if mode == AmbientMode::Caravan {
                if idx == 0 && dist < 0.03 {
                    sc.target = (sc.target + 1) % RELIEF_ATTRACTORS.len();
                }
                let desired = dy.atan2(dx);
                let steer = (desired - sc.angle).sin().atan2((desired - sc.angle).cos());
                sc.angle += (steer * 0.08 + (t * 1.3 + sc.phase).sin() * 0.02) * ticks;
            } else {
                if dist < 0.035 {
                    sc.target = (sc.target + 1 + (idx % 2)) % RELIEF_ATTRACTORS.len();
                }
                let desired = dy.atan2(dx);
                let steer = (desired - sc.angle).sin().atan2((desired - sc.angle).cos());
                sc.angle += (steer * 0.055 + (t * 1.1 + sc.phase).sin() * 0.028) * ticks;
            }
            let spd = (0.00065 + energy * 0.0005) * speed * (0.8 + (idx % 3) as f32 * 0.16) * ticks;
            sc.x = (sc.x + sc.angle.cos() * spd).rem_euclid(1.0);
            sc.y = (sc.y + sc.angle.sin() * spd).rem_euclid(1.0);
            if self.rng.f32() < 0.4 * ticks.min(2.0) {
                self.trails.push_back(TrailDot {
                    x: sc.x,
                    y: sc.y,
                    life: 1.0,
                    accent: sc.accent,
                });
                if self.trails.len() > MAX_RELIEF_TRAILS {
                    self.trails.pop_front();
                }
            }
            let center = rect.min + vec2(sc.x * w, sc.y * h);
            let col = if sc.accent {
                c.primary_stroke(true)
            } else if c.mode == AmbientColorMode::Duotone && idx.is_multiple_of(6) {
                c.accent2
            } else {
                c.ink
            };
            let sz = (weight * 1.7).max(2.5);
            painter.rect_filled(
                Rect::from_center_size(center, vec2(sz, sz)),
                0.0,
                col.gamma_multiply(c.clamp_a(if sc.accent { 0.78 } else { 0.46 })),
            );
            if sc.accent {
                paint_centered(
                    painter,
                    center + vec2(8.0, 2.0),
                    Arc::clone(&scout_galley),
                    col.gamma_multiply(c.clamp_a(0.78)),
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_depth(
        &mut self,
        painter: &Painter,
        rect: Rect,
        c: &ColorCtx,
        base_font: f32,
        weight: f32,
        density: f32,
        energy: f32,
        par_x: f32,
        par_y: f32,
    ) {
        let w = rect.width();
        let h = rect.height();
        let cx = w * 0.5 - par_x * 1.4;
        let cy = h * 0.42 - par_y * 1.1;
        let max_r = w.max(h);

        let ray_count = (16.0 * density).round().max(8.0) as usize;
        for i in 0..ray_count {
            let angle = (i as f32 / ray_count as f32) * TAU + (self.time * 0.18).sin() * 0.04;
            let is_acc = i.is_multiple_of(3);
            let a = if is_acc {
                0.14 + energy * 0.14
            } else {
                0.065
            };
            let stroke = Stroke::new(
                weight,
                c.primary_stroke(is_acc).gamma_multiply(c.clamp_a(a)),
            );
            let start = rect.min + vec2(cx + angle.cos() * 44.0, cy + angle.sin() * 44.0);
            let end = rect.min + vec2(cx + angle.cos() * max_r, cy + angle.sin() * max_r);
            painter.line_segment([start, end], stroke);
        }

        let rings = (7.0 * density.sqrt()).round().max(4.0) as usize;
        for i in 0..rings {
            let phase = (i as f32 / rings as f32 + self.time * 0.045).rem_euclid(1.0);
            let scale = phase.powf(1.85);
            let rw = w * (0.12 + scale * 1.15);
            let rh = h * (0.12 + scale * 1.15);
            let ox = cx - rw * 0.5 - par_x * scale * 1.6;
            let oy = cy - rh * 0.5 - par_y * scale * 1.4;
            let a = (phase * PI).sin() * (0.20 + energy * 0.16);
            let stroke = Stroke::new(
                weight,
                c.primary_stroke(i.is_multiple_of(2)).gamma_multiply(c.clamp_a(a)),
            );
            painter.rect_stroke(
                Rect::from_min_size(rect.min + vec2(ox, oy), vec2(rw, rh)),
                0.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }

        let step = (118.0 / density.sqrt()).round().max(54.0);
        let cols = (w / step).ceil() as i32 + 2;
        let rows = (h / step).ceil() as i32 + 2;
        for r in -1..rows {
            for col_i in -1..cols {
                let layer = if ((r * 3 + col_i * 5) & 1) != 0 {
                    1.45
                } else {
                    0.65
                };
                let x = col_i as f32 * step - par_x * layer;
                let y = r as f32 * step - par_y * layer;
                let wave = (self.time * 1.1 + col_i as f32 * 0.7 + r as f32 * 0.5).sin() * 0.5 + 0.5;
                let idx = (r * 7 + col_i * 3).unsigned_abs() as usize % TAPESTRY_GLYPHS.len();
                let ch = TAPESTRY_GLYPHS[idx];
                let pos = rect.min + vec2(x, y);
                let galley = cached_static(&mut self.static_glyph_cache, painter, ch, base_font);
                paint_centered(
                    painter,
                    pos + vec2(5.0 * layer, 5.0 * layer),
                    Arc::clone(&galley),
                    c.ink.gamma_multiply(c.clamp_a(0.07 * layer)),
                );
                let glyph_col = c.pick(
                    wave > 0.68 || (c.mode == AmbientColorMode::Duotone && layer > 1.0),
                    c.mode == AmbientColorMode::Duotone && layer <= 1.0,
                );
                let a = (0.10 + wave * 0.18) * if layer > 1.0 { 1.15 } else { 0.75 };
                paint_centered(painter, pos, galley, glyph_col.gamma_multiply(c.clamp_a(a)));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_joints(
        &mut self,
        painter: &Painter,
        rect: Rect,
        c: &ColorCtx,
        base_font: f32,
        weight: f32,
        density: f32,
        energy: f32,
        mx: f32,
        my: f32,
        ticks: f32,
    ) {
        let w = rect.width();
        let h = rect.height();
        let step = (76.0 / density.sqrt()).round().max(42.0);
        let cols = (w / step).ceil() as usize + 1;
        let rows = (h / step).ceil() as usize + 1;

        let pulse_count = (10.0 * density)
            .round()
            .clamp(4.0, self.pulses.len() as f32) as usize;
        for (idx, p) in self.pulses.iter_mut().take(pulse_count).enumerate() {
            let pcol = match c.mode {
                AmbientColorMode::Mono => c.ink,
                AmbientColorMode::Duotone => {
                    if idx.is_multiple_of(3) {
                        c.accent2
                    } else {
                        c.accent
                    }
                }
                AmbientColorMode::Accent => {
                    if idx.is_multiple_of(3) {
                        c.accent2
                    } else {
                        c.accent
                    }
                }
            };
            if p.horizontal {
                p.x += p.speed * (1.0 + energy * 2.5) * ticks;
                if p.x > 1.15 {
                    p.x = -0.15;
                    p.y = (self.rng.usize(rows.max(1)) as f32 * step) / h.max(1.0);
                }
                let px = p.x * w;
                let py = ((p.y * h) / step).round() * step;
                let stroke = Stroke::new(weight, pcol.gamma_multiply(c.clamp_a(0.26 + energy * 0.3)));
                painter.line_segment([rect.min + vec2(px - p.len, py), rect.min + vec2(px, py)], stroke);
                painter.rect_filled(
                    Rect::from_center_size(rect.min + vec2(px, py), vec2(weight * 2.2, weight * 2.2)),
                    0.0,
                    pcol.gamma_multiply(c.clamp_a(0.6)),
                );
            } else {
                p.y += p.speed * (1.0 + energy * 2.5) * ticks;
                if p.y > 1.15 {
                    p.y = -0.15;
                    p.x = (self.rng.usize(cols.max(1)) as f32 * step) / w.max(1.0);
                }
                let px = ((p.x * w) / step).round() * step;
                let py = p.y * h;
                let stroke = Stroke::new(weight, pcol.gamma_multiply(c.clamp_a(0.24 + energy * 0.28)));
                painter.line_segment([rect.min + vec2(px, py - p.len), rect.min + vec2(px, py)], stroke);
                painter.rect_filled(
                    Rect::from_center_size(rect.min + vec2(px, py), vec2(weight * 2.2, weight * 2.2)),
                    0.0,
                    pcol.gamma_multiply(c.clamp_a(0.55)),
                );
            }
        }

        let node_galley = cached_static(&mut self.static_glyph_cache, painter, "節", base_font);
        let arm = 5.0 + weight * 1.5;
        for r in 0..rows {
            let y = r as f32 * step;
            for col_i in 0..cols {
                let x = col_i as f32 * step;
                let wave = (self.time * 1.4 + col_i as f32 * 0.45 + r as f32 * 0.32).sin() * 0.5 + 0.5;
                let dist = if mx > -500.0 {
                    (x - mx).hypot(y - my)
                } else {
                    9999.0
                };
                let near = if dist < 170.0 { 1.0 - dist / 170.0 } else { 0.0 };
                let center = rect.min + vec2(x, y);
                if near > 0.08 {
                    let col = if c.mode == AmbientColorMode::Mono {
                        c.ink
                    } else {
                        c.accent
                    };
                    let stroke = Stroke::new(weight, col.gamma_multiply(c.clamp_a(near * 0.42)));
                    painter.hline(center.x - arm..=center.x + arm, center.y, stroke);
                    painter.vline(center.x, center.y - arm..=center.y + arm, stroke);
                } else {
                    let col = c.pick(wave > 0.72, c.mode == AmbientColorMode::Duotone && (r + col_i).is_multiple_of(2));
                    let a = 0.08 + wave * 0.16 + energy * 0.12;
                    if (r + col_i).is_multiple_of(4) && wave > 0.55 {
                        paint_centered(
                            painter,
                            center,
                            Arc::clone(&node_galley),
                            col.gamma_multiply(c.clamp_a(a)),
                        );
                    } else {
                        painter.rect_filled(
                            Rect::from_center_size(center, vec2(weight * 1.35, weight * 1.35)),
                            0.0,
                            col.gamma_multiply(c.clamp_a(a)),
                        );
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_waves(
        &mut self,
        painter: &Painter,
        rect: Rect,
        c: &ColorCtx,
        weight: f32,
        density: f32,
        energy: f32,
        mx: f32,
        my: f32,
    ) {
        let w = rect.width();
        let h = rect.height();
        let count = (14.0 * density).round().max(6.0) as usize;
        for i in 0..count {
            let base_y = ((i as f32 + 0.5) / count as f32) * h;
            let is_acc = i.is_multiple_of(3);
            let is_alt = i % 3 == 1;
            let col = match c.mode {
                AmbientColorMode::Mono => c.ink,
                AmbientColorMode::Accent => {
                    if is_acc {
                        c.accent
                    } else {
                        c.ink
                    }
                }
                AmbientColorMode::Duotone => {
                    if is_acc {
                        c.accent
                    } else if is_alt {
                        c.accent2
                    } else {
                        c.ink
                    }
                }
            };
            let a = (if is_acc { 0.24 } else { 0.11 }) + energy * 0.18;
            let stroke = Stroke::new(weight, col.gamma_multiply(c.clamp_a(a)));
            self.wave_points.clear();
            let mut x = 0.0_f32;
            while x <= w + 22.0 {
                let px = x.min(w);
                let pull = if mx > -500.0 {
                    let dx = px - mx;
                    let dy = base_y - my;
                    (-(dx * dx + dy * dy) / 28_000.0).exp() * 26.0
                } else {
                    0.0
                };
                let y = base_y
                    + (px * 0.0055 + self.time * 1.3 + i as f32 * 0.7).sin() * (10.0 + energy * 16.0)
                    + (px * 0.011 - self.time * 0.8 + i as f32).cos() * 4.0
                    + pull;
                self.wave_points.push(rect.min + vec2(px, y));
                x += 22.0;
            }
            painter.add(egui::Shape::line(self.wave_points.clone(), stroke));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_tapestry(
        &mut self,
        painter: &Painter,
        rect: Rect,
        c: &ColorCtx,
        base_font: f32,
        density: f32,
        energy: f32,
        mx: f32,
        my: f32,
    ) {
        let w = rect.width();
        let h = rect.height();
        let cell_x = (36.0 / density.sqrt()).round().max(20.0);
        let cell_y = (34.0 / density.sqrt()).round().max(20.0);
        let cols = (w / cell_x).ceil() as usize;
        let rows = (h / cell_y).ceil() as usize;
        let t_step = (self.time * 0.5).floor() as usize;

        for r in 0..rows {
            let y = r as f32 * cell_y + 14.0;
            for col_i in 0..cols {
                let x = col_i as f32 * cell_x + 16.0;
                let v = (col_i as f32 * 0.32 + self.time * 0.9).sin()
                    * (r as f32 * 0.28 - self.time * 0.7).cos()
                    * 0.5
                    + 0.5;
                let dist = if mx > -500.0 {
                    (x - mx).hypot(y - my)
                } else {
                    9999.0
                };
                let near = if dist < 150.0 { 1.0 - dist / 150.0 } else { 0.0 };
                let e = (v * 0.78 + near * 0.8 + energy * 0.4).min(1.0);
                if e < 0.24 {
                    continue;
                }
                let idx = (r * 7 + col_i * 3 + t_step) % TAPESTRY_GLYPHS.len();
                let col = c.pick(
                    near > 0.3 || e > 0.72,
                    c.mode == AmbientColorMode::Duotone && e > 0.48,
                );
                let galley = cached_static(
                    &mut self.static_glyph_cache,
                    painter,
                    TAPESTRY_GLYPHS[idx],
                    base_font,
                );
                paint_centered(
                    painter,
                    rect.min + vec2(x, y),
                    galley,
                    col.gamma_multiply(c.clamp_a(0.06 + e * 0.26)),
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_telegraph(
        &mut self,
        painter: &Painter,
        rect: Rect,
        c: &ColorCtx,
        grid_pitch: u16,
        rain_set: RainSet,
        density: f32,
        speed: f32,
        energy: f32,
        mx: f32,
        my: f32,
        ticks: f32,
    ) {
        let w = rect.width();
        let h = rect.height();
        let pitch = f32::from(grid_pitch.max(32));
        let col_step = (pitch / density.sqrt().max(0.7)).round().max(32.0);
        let needed = (w / col_step).ceil().max(8.0) as usize;
        self.ensure_streams(needed, h);
        let pool_len = self.glyph_pool(rain_set).len().max(1);
        let time_step = (self.time * 0.9).floor() as usize;

        for i in 0..self.streams.len() {
            if density < 1.2 && i % 3 == 2 {
                continue;
            }
            let s = &mut self.streams[i];
            let mut base_x = i as f32 * col_step + (col_step * 0.5).round();
            if mx > -500.0 {
                let dx = base_x - mx;
                let dy = s.y - my;
                let dist = dx.hypot(dy);
                if dist < 140.0 && dist > 1.0 {
                    base_x += (dx / dist) * (1.0 - dist / 140.0) * 18.0 * s.depth;
                }
            }
            let row_step = (15.0 + s.depth * 7.0).round();
            let fs = (10.0 + s.depth * 5.0).round();
            let guide_col = if c.mode == AmbientColorMode::Mono {
                c.ink
            } else {
                c.accent
            };
            let guide_top = (s.y - s.len as f32 * row_step - 12.0).max(0.0);
            let guide_bot = (s.y + 8.0).min(h);
            if guide_bot > guide_top {
                painter.vline(
                    rect.left() + base_x + 4.0,
                    (rect.top() + guide_top)..=(rect.top() + guide_bot),
                    Stroke::new(1.0, guide_col.gamma_multiply(c.clamp_a(0.07 * s.depth))),
                );
            }
            for t in 0..s.len {
                let ty = s.y - t as f32 * row_step;
                if ty < -20.0 || ty > h + 20.0 {
                    continue;
                }
                let idx = (s.seed + t * 5 + time_step) % pool_len;
                let fade = ((s.len - t) as f32 / s.len as f32).powf(1.45);
                let col = match c.mode {
                    AmbientColorMode::Mono => c.ink,
                    AmbientColorMode::Accent => {
                        if t == 0 {
                            c.accent
                        } else {
                            c.ink
                        }
                    }
                    AmbientColorMode::Duotone => {
                        if t == 0 {
                            c.accent
                        } else if t == 1 {
                            c.accent2
                        } else {
                            c.ink
                        }
                    }
                };
                let a = fade * if t == 0 { 0.62 } else { 0.30 } * s.depth;
                let galley = cached_pool(
                    &mut self.pool_glyph_cache,
                    &self.cached_glyphs,
                    painter,
                    idx,
                    fs,
                );
                painter.galley(
                    rect.min + vec2(base_x, ty),
                    galley,
                    col.gamma_multiply(c.clamp_a(a)),
                );
                if t == 0 && s.depth > 0.7 {
                    painter.rect_filled(
                        Rect::from_min_size(rect.min + vec2(base_x - 8.0, ty + 4.0), vec2(5.0, 1.0)),
                        0.0,
                        col.gamma_multiply(c.clamp_a(a)),
                    );
                }
            }
            s.y += (s.speed + energy * 1.1) * speed * ticks;
            if s.y - s.len as f32 * row_step > h + 24.0 {
                s.y = -self.rng.f32() * 140.0;
                s.seed = (s.seed + 7) % 997;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_glyph_drift(
        &mut self,
        painter: &Painter,
        rect: Rect,
        c: &ColorCtx,
        grid_pitch: u16,
        rain_set: RainSet,
        speed: f32,
        ticks: f32,
    ) {
        let w = rect.width();
        let h = rect.height();
        let pitch = f32::from(grid_pitch.max(32));
        let sparse_step = pitch * 2.0;
        let needed = (w / sparse_step).ceil().max(5.0) as usize;
        self.ensure_streams(needed, h);
        let pool_len = self.glyph_pool(rain_set).len().max(1);
        let time_step = (self.time * 0.6).floor() as usize;

        for i in 0..self.streams.len() {
            let s = &mut self.streams[i];
            let bx = i as f32 * sparse_step + (pitch * 0.5).round();
            for t in 0..4usize {
                let ty = s.y - t as f32 * 19.0;
                if ty < -20.0 || ty > h + 20.0 {
                    continue;
                }
                let idx = (s.seed + t * 3 + time_step) % pool_len;
                let fade = (4 - t) as f32 / 4.0;
                let col = if t == 0 { c.accent } else { c.ink };
                let a = fade * if t == 0 { 0.24 } else { 0.11 };
                let galley = cached_pool(
                    &mut self.pool_glyph_cache,
                    &self.cached_glyphs,
                    painter,
                    idx,
                    12.0,
                );
                painter.galley(
                    rect.min + vec2(bx, ty),
                    galley,
                    col.gamma_multiply(c.clamp_a(a)),
                );
            }
            s.y += s.speed * 0.62 * speed * ticks;
            if s.y - 80.0 > h + 20.0 {
                s.y = -self.rng.f32() * 180.0;
                s.seed = (s.seed + 11) % 997;
            }
        }
    }
}

fn cached_static(
    cache: &mut HashMap<(u16, &'static str), Arc<Galley>>,
    painter: &Painter,
    text: &'static str,
    font_size: f32,
) -> Arc<Galley> {
    let key = (font_size.round().clamp(6.0, 64.0) as u16, text);
    if let Some(galley) = cache.get(&key) {
        return Arc::clone(galley);
    }
    if cache.len() > 256 {
        cache.clear();
    }
    let galley = painter.layout_no_wrap(
        text.to_owned(),
        theme::ambient_glyph_font(f32::from(key.0)),
        Color32::PLACEHOLDER,
    );
    cache.insert(key, Arc::clone(&galley));
    galley
}

fn cached_pool(
    cache: &mut HashMap<(u16, usize), Arc<Galley>>,
    pool: &[String],
    painter: &Painter,
    idx: usize,
    font_size: f32,
) -> Arc<Galley> {
    let key = (font_size.round().clamp(6.0, 64.0) as u16, idx);
    if let Some(galley) = cache.get(&key) {
        return Arc::clone(galley);
    }
    if cache.len() > 256 {
        cache.clear();
    }
    let galley = painter.layout_no_wrap(
        pool[idx].clone(),
        theme::ambient_glyph_font(f32::from(key.0)),
        Color32::PLACEHOLDER,
    );
    cache.insert(key, Arc::clone(&galley));
    galley
}

fn paint_centered(painter: &Painter, center: Pos2, galley: Arc<Galley>, color: Color32) {
    let pos = center - galley.size() * 0.5;
    painter.galley(pos, galley, color);
}

fn draw_rotated_text(
    painter: &Painter,
    center: Pos2,
    text: &str,
    font: egui::FontId,
    color: Color32,
    angle: f32,
) {
    let galley = painter.layout_no_wrap(text.to_owned(), font, color);
    let half = galley.size() * 0.5;
    let cos = angle.cos();
    let sin = angle.sin();
    let offset = vec2(half.x * cos - half.y * sin, half.x * sin + half.y * cos);
    let mut shape = egui::epaint::TextShape::new(center - offset, galley, color);
    shape.angle = angle;
    painter.add(egui::Shape::Text(shape));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_ambient_modes_step_cleanly_and_cap_trails() {
        let modes = [
            AmbientMode::Ant,
            AmbientMode::Relief,
            AmbientMode::Isolines,
            AmbientMode::Caravan,
            AmbientMode::Depth,
            AmbientMode::Joints,
            AmbientMode::Waves,
            AmbientMode::Tapestry,
            AmbientMode::Rain,
            AmbientMode::Static,
        ];
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts());
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let mut field = AmbientField::default();
        let mut state = PlayerState::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let painter = ui.painter();
            for mode in modes {
                state.optics.ambient_mode = mode;
                for _ in 0..8 {
                    let _ = field.smoothed_cursor(rect, Some(pos2(320.0, 240.0)));
                    field.step_with_dt(
                        painter,
                        rect,
                        &state,
                        theme::PALETTES[0],
                        true,
                        Some(pos2(320.0, 240.0)),
                        0.45,
                        1.0,
                    );
                }
                assert!(field.time.is_finite());
                assert!(field.trails.len() <= MAX_RELIEF_TRAILS);
                assert!(field.ants.iter().all(|a| a.trail.len() <= MAX_ANT_TRAIL));
            }
        });
        output.textures_delta.clear();
    }

    #[test]
    fn all_non_static_ambient_modes_emit_shapes() {
        let modes = [
            AmbientMode::Ant,
            AmbientMode::Relief,
            AmbientMode::Isolines,
            AmbientMode::Caravan,
            AmbientMode::Depth,
            AmbientMode::Joints,
            AmbientMode::Waves,
            AmbientMode::Tapestry,
            AmbientMode::Rain,
        ];
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts());
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(640.0, 170.0));
        for mode in modes {
            let mut field = AmbientField::default();
            let mut state = PlayerState::default();
            state.optics.ambient_mode = mode;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    ..Default::default()
                },
                |ui| {
                    let painter = ui.painter();
                    for _ in 0..3 {
                        field.step_with_dt(
                            painter,
                            rect,
                            &state,
                            theme::PALETTES[0],
                            true,
                            Some(pos2(200.0, 80.0)),
                            0.4,
                            1.0,
                        );
                    }
                },
            );
            let shape_count = output.shapes.len();
            output.textures_delta.clear();
            assert!(
                shape_count > 0,
                "ambient mode {mode:?} emitted no painter shapes"
            );
        }
        let mut field = AmbientField::default();
        let mut state = PlayerState::default();
        state.optics.ambient_mode = AmbientMode::Static;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                field.step_with_dt(
                    ui.painter(),
                    rect,
                    &state,
                    theme::PALETTES[0],
                    true,
                    None,
                    0.4,
                    1.0,
                );
            },
        );
        let static_shapes = output.shapes.len();
        output.textures_delta.clear();
        assert_eq!(static_shapes, 0, "Static mode should emit no ambient shapes");
    }
}
