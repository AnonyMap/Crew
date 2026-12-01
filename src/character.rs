//! Animated bot characters.
//!
//! A character is drawn from the avatar's shape and colour as a list of simple primitives for a
//! given activity state and time. The GUI paints those primitives every frame; a small software
//! rasterizer paints the same primitives into PNG frames, which is how Crew exports a bot as a
//! Hermes pet (petdex spritesheet) so the same character animates in Hermes's own CLI/TUI/desktop.
//!
//! States follow Hermes's pet taxonomy and priority (agent/pet/state.py), highest first: failed,
//! jump (celebrate), wave (just finished), waiting (blocked on you), run (tool running), review
//! (thinking), idle; plus `Sleep` for "Hermes isn't running".

use std::f32::consts::{PI, TAU};

use serde::{Deserialize, Serialize};

use crate::avatar::Avatar;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PetState {
    #[default]
    Idle,
    /// Working: a tool is running (or the turn is busy).
    Run,
    /// Thinking or writing.
    Review,
    /// Blocked on you (an approval card is open).
    Waiting,
    /// Just finished a turn.
    Wave,
    /// Celebrating (finished a handoff or a routine).
    Jump,
    /// The last turn failed.
    Failed,
    /// Hermes isn't running.
    Sleep,
}

pub const ALL_STATES: [PetState; 8] =
    [PetState::Idle, PetState::Run, PetState::Review, PetState::Waiting, PetState::Wave, PetState::Jump, PetState::Failed, PetState::Sleep];

impl PetState {
    pub fn label(self) -> &'static str {
        match self {
            PetState::Idle => "idle",
            PetState::Run => "working",
            PetState::Review => "thinking",
            PetState::Waiting => "waiting on you",
            PetState::Wave => "done",
            PetState::Jump => "celebrating",
            PetState::Failed => "hit a problem",
            PetState::Sleep => "asleep",
        }
    }

    /// Seconds per animation loop.
    pub fn period(self) -> f32 {
        match self {
            PetState::Idle => 3.2,
            PetState::Run => 0.55,
            PetState::Review => 2.4,
            PetState::Waiting => 1.6,
            PetState::Wave => 1.1,
            PetState::Jump => 0.7,
            PetState::Failed => 2.0,
            PetState::Sleep => 4.5,
        }
    }

    /// Does this state move? (Static states only need occasional repaints for blinking.)
    pub fn busy(self) -> bool {
        !matches!(self, PetState::Idle | PetState::Sleep)
    }
}

/// Activity signals, resolved with Hermes's priority order.
#[derive(Debug, Clone, Copy, Default)]
pub struct Signals {
    pub asleep: bool,
    pub error: bool,
    pub celebrate: bool,
    pub just_completed: bool,
    pub awaiting_input: bool,
    pub tool_running: bool,
    pub reasoning: bool,
    pub busy: bool,
}

pub fn derive_state(s: Signals) -> PetState {
    if s.error {
        PetState::Failed
    } else if s.celebrate {
        PetState::Jump
    } else if s.just_completed {
        PetState::Wave
    } else if s.awaiting_input {
        PetState::Waiting
    } else if s.tool_running {
        PetState::Run
    } else if s.reasoning {
        PetState::Review
    } else if s.busy {
        PetState::Run
    } else if s.asleep {
        PetState::Sleep
    } else {
        PetState::Idle
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    fn rgb(c: u32) -> Self {
        Rgba(((c >> 16) & 0xff) as u8, ((c >> 8) & 0xff) as u8, (c & 0xff) as u8, 255)
    }
    fn scale(self, f: f32) -> Self {
        Rgba((self.0 as f32 * f).min(255.0) as u8, (self.1 as f32 * f).min(255.0) as u8, (self.2 as f32 * f).min(255.0) as u8, self.3)
    }
    fn alpha(self, a: f32) -> Self {
        Rgba(self.0, self.1, self.2, (a.clamp(0.0, 1.0) * 255.0) as u8)
    }
    fn mix(self, o: Rgba, t: f32) -> Self {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
        Rgba(m(self.0, o.0), m(self.1, o.1), m(self.2, o.2), m(self.3, o.3))
    }
}

/// A drawing primitive in unit space: x and y in [-1, 1], y down.
#[derive(Debug, Clone, PartialEq)]
pub enum Prim {
    /// Filled polygon (star-shaped around its first vertex's centroid is fine).
    Poly {
        pts: Vec<(f32, f32)>,
        fill: Rgba,
    },
    Ellipse {
        c: (f32, f32),
        rx: f32,
        ry: f32,
        fill: Rgba,
    },
    /// A stroked polyline.
    Line {
        pts: Vec<(f32, f32)>,
        width: f32,
        color: Rgba,
    },
}

/// Per-frame pose, exposed for tests.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub lift: f32,
    pub sx: f32,
    pub sy: f32,
    pub tilt: f32,
    pub eye_open: f32,
    pub look: (f32, f32),
    pub eye_scale: f32,
}

const INK: Rgba = Rgba(0x1b, 0x1d, 0x22, 255);
const WHITE: Rgba = Rgba(255, 255, 255, 255);
const CHEEK: Rgba = Rgba(0xff, 0x7e, 0xa0, 255);

fn hash01(seed: u32, k: u32) -> f32 {
    let mut h = seed.wrapping_mul(0x9E37_79B9) ^ k.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 13;
    (h & 0xffff) as f32 / 65535.0
}

/// A stable per-bot seed so bots don't blink in unison.
pub fn seed_for(name: &str) -> u32 {
    name.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619))
}

/// Eye openness from the blink schedule: every 3–6 s (seeded), 140 ms.
fn blink(t: f32, seed: u32) -> f32 {
    let gap = 3.0 + 3.0 * hash01(seed, 1);
    let offset = gap * hash01(seed, 2);
    let phase = (t + offset).rem_euclid(gap);
    let dur = 0.14;
    if phase < dur { (1.0 - (phase / dur * PI).sin()).max(0.05) } else { 1.0 }
}

pub fn pose(state: PetState, t: f32, seed: u32) -> Pose {
    let p = state.period();
    let ph = (t / p).rem_euclid(1.0);
    let mut pose = Pose { lift: 0.0, sx: 1.0, sy: 1.0, tilt: 0.0, eye_open: blink(t, seed), look: (0.0, 0.0), eye_scale: 1.0 };
    match state {
        PetState::Idle => {
            let b = (TAU * ph).sin();
            pose.sy = 1.0 + 0.03 * b;
            pose.sx = 1.0 - 0.018 * b;
            // Glance left or right now and then.
            let g = (t / 7.0 + hash01(seed, 3)).rem_euclid(1.0);
            if g < 0.12 {
                pose.look.0 = if hash01(seed, (t / 7.0) as u32) > 0.5 { 0.08 } else { -0.08 };
            }
        }
        PetState::Run => {
            let h = (PI * ph).sin();
            pose.lift = 0.13 * h;
            let land = 1.0 - h;
            pose.sy = 1.0 - 0.09 * land.powi(4) + 0.04 * h;
            pose.sx = 1.0 + 0.07 * land.powi(4) - 0.02 * h;
            pose.eye_open = pose.eye_open.min(0.72);
            pose.look = (0.06, 0.0);
        }
        PetState::Review => {
            pose.tilt = 0.07 * (TAU * ph).sin();
            pose.look = (0.07, -0.07);
            pose.sy = 1.0 + 0.015 * (TAU * ph * 2.0).sin();
        }
        PetState::Waiting => {
            // A short wiggle, then a pause.
            pose.tilt = if ph < 0.35 { 0.1 * (TAU * ph / 0.35 * 2.0).sin() } else { 0.0 };
            pose.eye_scale = 1.22;
            pose.eye_open = pose.eye_open.max(0.9);
            pose.lift = 0.03 * (TAU * ph).sin().max(0.0);
        }
        PetState::Wave => {
            let h = (PI * (ph / 0.5).min(1.0)).sin();
            pose.lift = 0.12 * h;
            pose.tilt = 0.06 * (TAU * ph).sin();
        }
        PetState::Jump => {
            let h = (PI * ph).sin();
            pose.lift = 0.22 * h;
            let land = 1.0 - h;
            pose.sy = 1.0 - 0.1 * land.powi(5) + 0.06 * h;
            pose.sx = 1.0 + 0.08 * land.powi(5) - 0.03 * h;
        }
        PetState::Failed => {
            pose.sy = 0.9;
            pose.sx = 1.05;
            pose.lift = -0.04;
            pose.tilt = 0.015 * (TAU * t * 7.0).sin();
            pose.eye_open = pose.eye_open.min(0.55);
            pose.look = (0.0, 0.06);
        }
        PetState::Sleep => {
            let b = (TAU * ph).sin();
            pose.sy = 1.0 + 0.04 * b;
            pose.sx = 1.0 - 0.02 * b;
            pose.eye_open = 0.0;
        }
    }
    pose
}

struct Xf {
    cx: f32,
    cy: f32,
    sx: f32,
    sy: f32,
    cos: f32,
    sin: f32,
}

impl Xf {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = (x * self.sx, y * self.sy);
        (self.cx + x * self.cos - y * self.sin, self.cy + x * self.sin + y * self.cos)
    }
}

fn arc(cx: f32, cy: f32, rx: f32, ry: f32, a0: f32, a1: f32, n: usize) -> Vec<(f32, f32)> {
    (0..=n)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            (cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect()
}

fn sparkle(c: (f32, f32), r: f32, color: Rgba) -> Prim {
    let pts = (0..8)
        .map(|i| {
            let rr = if i % 2 == 0 { r } else { r * 0.32 };
            let a = -PI / 2.0 + TAU * i as f32 / 8.0;
            (c.0 + rr * a.cos(), c.1 + rr * a.sin())
        })
        .collect();
    Prim::Poly { pts, fill: color }
}

/// The primitives for one frame. `t` is seconds since the state started (any monotonic clock
/// works for looping states).
pub fn frame(a: &Avatar, state: PetState, t: f32, seed: u32) -> Vec<Prim> {
    let po = pose(state, t, seed);
    let r = 0.74;
    let base_y = 0.1;
    let cy = base_y - po.lift;
    let xf = Xf { cx: 0.0, cy, sx: po.sx * r, sy: po.sy * r, cos: po.tilt.cos(), sin: po.tilt.sin() };
    let fill = Rgba::rgb(a.color);
    let mut v = vec![];

    // Ground shadow shrinks while airborne.
    let air = (po.lift.max(0.0) / 0.22).min(1.0);
    v.push(Prim::Ellipse {
        c: (0.0, base_y + r * 0.98 + 0.04),
        rx: r * 0.62 * (1.0 - 0.45 * air),
        ry: 0.06 * (1.0 - 0.3 * air),
        fill: Rgba(0, 0, 0, (60.0 * (1.0 - 0.5 * air)) as u8),
    });

    // Body, a slightly darker rim, and a soft highlight.
    let outline: Vec<(f32, f32)> = a.shape.outline().into_iter().map(|(x, y)| xf.p(x, y)).collect();
    let rim: Vec<(f32, f32)> = a.shape.outline().into_iter().map(|(x, y)| xf.p(x * 1.05, y * 1.05)).collect();
    let body_fill = if state == PetState::Failed { fill.mix(Rgba(0x8e, 0x99, 0xc8, 255), 0.25) } else { fill };
    v.push(Prim::Poly { pts: rim, fill: body_fill.scale(0.78) });
    v.push(Prim::Poly { pts: outline, fill: body_fill });
    let (hx, hy) = xf.p(-0.36, -0.42);
    v.push(Prim::Ellipse { c: (hx, hy), rx: 0.17 * po.sx * r, ry: 0.1 * po.sy * r, fill: WHITE.alpha(0.28) });

    if !a.face {
        return v;
    }

    // Cheeks.
    let cheek_a = match state {
        PetState::Wave | PetState::Jump => 0.6,
        PetState::Failed | PetState::Sleep => 0.2,
        _ => 0.38,
    };
    for side in [-1.0, 1.0] {
        let (x, y) = xf.p(side * 0.52, 0.16);
        v.push(Prim::Ellipse { c: (x, y), rx: 0.12 * r, ry: 0.07 * r, fill: CHEEK.alpha(cheek_a) });
    }

    // Eyes.
    let er = 0.125 * r * po.eye_scale;
    let lw = 0.05 * r;
    let happy = matches!(state, PetState::Wave | PetState::Jump);
    for side in [-1.0, 1.0] {
        let (ex, ey) = xf.p(side * 0.3 + po.look.0, -0.08 + po.look.1);
        if happy {
            v.push(Prim::Line { pts: arc(ex, ey + er * 0.4, er * 1.05, er * 1.0, PI * 1.1, PI * 1.9, 10), width: lw * 1.1, color: INK });
        } else if po.eye_open < 0.15 {
            // Closed: a gentle downward curve.
            v.push(Prim::Line { pts: arc(ex, ey - er * 0.3, er, er * 0.6, PI * 0.15, PI * 0.85, 10), width: lw, color: INK });
        } else {
            v.push(Prim::Ellipse { c: (ex, ey), rx: er, ry: er * po.eye_open, fill: INK });
            if po.eye_open > 0.4 {
                v.push(Prim::Ellipse {
                    c: (ex - er * 0.35, ey - er * 0.38 * po.eye_open),
                    rx: er * 0.36,
                    ry: er * 0.36 * po.eye_open,
                    fill: WHITE.alpha(0.92),
                });
            }
            if state == PetState::Failed {
                // Worried brows.
                let (bx0, by0) = xf.p(side * 0.42, -0.3);
                let (bx1, by1) = xf.p(side * 0.18, -0.36);
                v.push(Prim::Line { pts: vec![(bx0, by0), (bx1, by1)], width: lw * 0.8, color: INK });
            }
        }
    }

    // Mouth.
    let (mx, my) = xf.p(0.0, 0.2);
    match state {
        PetState::Idle => {
            v.push(Prim::Line { pts: arc(mx, my - 0.04 * r, 0.16 * r, 0.11 * r, PI * 0.2, PI * 0.8, 10), width: lw, color: INK });
        }
        PetState::Review => v.push(Prim::Ellipse { c: (mx + 0.05 * r, my + 0.02 * r), rx: 0.045 * r, ry: 0.05 * r, fill: INK }),
        PetState::Run => {
            v.push(Prim::Line { pts: vec![(mx - 0.08 * r, my + 0.02 * r), (mx + 0.08 * r, my + 0.02 * r)], width: lw, color: INK })
        }
        PetState::Waiting => v.push(Prim::Ellipse { c: (mx, my + 0.03 * r), rx: 0.07 * r, ry: 0.09 * r, fill: INK }),
        PetState::Wave | PetState::Jump => {
            let mut pts = arc(mx, my - 0.03 * r, 0.17 * r, 0.16 * r, 0.0, PI, 14);
            pts.push((mx + 0.17 * r, my - 0.03 * r));
            v.push(Prim::Poly { pts, fill: INK });
            v.push(Prim::Ellipse { c: (mx, my + 0.07 * r), rx: 0.08 * r, ry: 0.04 * r, fill: CHEEK });
        }
        PetState::Failed => {
            v.push(Prim::Line { pts: arc(mx, my + 0.1 * r, 0.13 * r, 0.08 * r, PI * 1.2, PI * 1.8, 10), width: lw, color: INK })
        }
        PetState::Sleep => v.push(Prim::Ellipse { c: (mx, my + 0.02 * r), rx: 0.04 * r, ry: 0.035 * r, fill: INK }),
    }

    // Effects.
    let ph = (t / state.period()).rem_euclid(1.0);
    match state {
        PetState::Review => {
            for i in 0..3 {
                let on = (ph * 3.0 - i as f32).clamp(0.0, 1.0);
                if on > 0.0 {
                    let (x, y) = (0.52 + 0.17 * i as f32, -0.62 - 0.12 * i as f32);
                    v.push(Prim::Ellipse {
                        c: (x, y),
                        rx: 0.045 + 0.012 * i as f32,
                        ry: 0.045 + 0.012 * i as f32,
                        fill: WHITE.alpha(0.85 * on),
                    });
                }
            }
        }
        PetState::Waiting => {
            let s = 1.0 + 0.12 * (TAU * ph * 2.0).sin();
            let (bx, by, br) = (0.68, -0.7, 0.2 * s);
            v.push(Prim::Ellipse { c: (bx, by), rx: br, ry: br, fill: Rgba(0xff, 0xc8, 0x57, 255) });
            v.push(Prim::Line { pts: vec![(bx, by - br * 0.55), (bx, by + br * 0.12)], width: br * 0.24, color: INK });
            v.push(Prim::Ellipse { c: (bx, by + br * 0.45), rx: br * 0.13, ry: br * 0.13, fill: INK });
        }
        PetState::Run => {
            // A sweat drop that slides off now and then.
            let d = (t / 1.4 + hash01(seed, 4)).rem_euclid(1.0);
            if d < 0.6 {
                let (x, y) = xf.p(0.66, -0.4 + d * 0.5);
                let a = 1.0 - d / 0.6;
                v.push(Prim::Ellipse { c: (x, y), rx: 0.05, ry: 0.07, fill: Rgba(0x9a, 0xd8, 0xff, (220.0 * a) as u8) });
            }
            for i in 0..2 {
                let y = cy + 0.15 + 0.2 * i as f32;
                let x0 = -0.95 + 0.08 * (TAU * (ph + i as f32 * 0.5)).sin();
                v.push(Prim::Line { pts: vec![(x0, y), (x0 + 0.16, y)], width: 0.035, color: WHITE.alpha(0.45) });
            }
        }
        PetState::Wave | PetState::Jump => {
            let n = if state == PetState::Jump { 4 } else { 2 };
            for i in 0..n {
                let a = TAU * (i as f32 / n as f32) + t * 1.5;
                let rr = 0.82 + 0.06 * (TAU * ph + i as f32).sin();
                let c = (rr * a.cos(), -0.15 + rr * 0.75 * a.sin());
                let s = 0.09 + 0.04 * (TAU * (ph * 2.0 + i as f32 * 0.3)).sin().abs();
                v.push(sparkle(c, s, Rgba(0xff, 0xe0, 0x6a, 235)));
            }
        }
        PetState::Failed => {
            let d = (t / 1.8).rem_euclid(1.0);
            let (x, y) = xf.p(0.6, -0.35 + d * 0.3);
            v.push(Prim::Ellipse { c: (x, y), rx: 0.055, ry: 0.075, fill: Rgba(0x9a, 0xd8, 0xff, (230.0 * (1.0 - d)) as u8) });
        }
        PetState::Sleep => {
            for i in 0..2 {
                let k = (ph + i as f32 * 0.5).rem_euclid(1.0);
                let s = 0.08 + 0.06 * k;
                let (x, y) = (0.45 + 0.32 * k, -0.42 - 0.4 * k);
                let c = WHITE.alpha(0.9 * (1.0 - k));
                v.push(Prim::Line { pts: vec![(x - s, y - s), (x + s, y - s), (x - s, y + s), (x + s, y + s)], width: 0.035, color: c });
            }
        }
        PetState::Idle => {}
    }
    v
}

// ---------------------------------------------------------------------------- software raster

fn point_in_poly(x: f32, y: f32, pts: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (xi, yi) = pts[i];
        let (xj, yj) = pts[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn seg_dist(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 { (((px - a.0) * dx + (py - a.1) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    let (qx, qy) = (a.0 + t * dx, a.1 + t * dy);
    ((px - qx).powi(2) + (py - qy).powi(2)).sqrt()
}

fn bbox(p: &Prim) -> (f32, f32, f32, f32) {
    let pts_box = |pts: &[(f32, f32)], pad: f32| {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (x, y) in pts {
            x0 = x0.min(*x);
            y0 = y0.min(*y);
            x1 = x1.max(*x);
            y1 = y1.max(*y);
        }
        (x0 - pad, y0 - pad, x1 + pad, y1 + pad)
    };
    match p {
        Prim::Poly { pts, .. } => pts_box(pts, 0.0),
        Prim::Ellipse { c, rx, ry, .. } => (c.0 - rx, c.1 - ry, c.0 + rx, c.1 + ry),
        Prim::Line { pts, width, .. } => pts_box(pts, width / 2.0),
    }
}

fn covers(p: &Prim, x: f32, y: f32) -> bool {
    match p {
        Prim::Poly { pts, .. } => pts.len() >= 3 && point_in_poly(x, y, pts),
        Prim::Ellipse { c, rx, ry, .. } => *rx > 0.0 && *ry > 0.0 && ((x - c.0) / rx).powi(2) + ((y - c.1) / ry).powi(2) <= 1.0,
        Prim::Line { pts, width, .. } => pts.windows(2).any(|w| seg_dist(x, y, w[0], w[1]) <= width / 2.0),
    }
}

/// Rasterize primitives into a `w`×`h` RGBA image (transparent background, 4× supersampled).
/// The unit square maps onto the largest centred square.
pub fn rasterize(prims: &[Prim], w: u32, h: u32) -> Vec<u8> {
    let mut acc = vec![[0f32; 4]; (w * h) as usize]; // premultiplied
    let side = w.min(h) as f32;
    let (ox, oy) = ((w as f32 - side) / 2.0, (h as f32 - side) / 2.0);
    let to_px = |u: f32, o: f32| o + (u + 1.0) / 2.0 * side;
    const SS: [(f32, f32); 4] = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];
    for p in prims {
        let col = match p {
            Prim::Poly { fill, .. } | Prim::Ellipse { fill, .. } => *fill,
            Prim::Line { color, .. } => *color,
        };
        let a = col.3 as f32 / 255.0;
        if a <= 0.0 {
            continue;
        }
        let (x0, y0, x1, y1) = bbox(p);
        let px0 = to_px(x0, ox).floor().max(0.0) as u32;
        let py0 = to_px(y0, oy).floor().max(0.0) as u32;
        let px1 = (to_px(x1, ox).ceil() as u32).min(w);
        let py1 = (to_px(y1, oy).ceil() as u32).min(h);
        for py in py0..py1 {
            for px in px0..px1 {
                let mut hits = 0;
                for (sx, sy) in SS {
                    let ux = (px as f32 + sx - ox) / side * 2.0 - 1.0;
                    let uy = (py as f32 + sy - oy) / side * 2.0 - 1.0;
                    if covers(p, ux, uy) {
                        hits += 1;
                    }
                }
                if hits == 0 {
                    continue;
                }
                let ca = a * hits as f32 / 4.0;
                let d = &mut acc[(py * w + px) as usize];
                let src = [col.0 as f32 / 255.0 * ca, col.1 as f32 / 255.0 * ca, col.2 as f32 / 255.0 * ca, ca];
                for k in 0..4 {
                    d[k] = src[k] + d[k] * (1.0 - ca);
                }
            }
        }
    }
    let mut out = vec![0u8; (w * h * 4) as usize];
    for (i, d) in acc.iter().enumerate() {
        let a = d[3];
        if a > 0.0 {
            out[i * 4] = (d[0] / a * 255.0).round().min(255.0) as u8;
            out[i * 4 + 1] = (d[1] / a * 255.0).round().min(255.0) as u8;
            out[i * 4 + 2] = (d[2] / a * 255.0).round().min(255.0) as u8;
            out[i * 4 + 3] = (a * 255.0).round() as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avatar::{SHAPES, Shape};

    #[test]
    fn hermes_priority_order() {
        let all = Signals {
            asleep: true,
            error: true,
            celebrate: true,
            just_completed: true,
            awaiting_input: true,
            tool_running: true,
            reasoning: true,
            busy: true,
        };
        assert_eq!(derive_state(all), PetState::Failed);
        assert_eq!(derive_state(Signals { error: false, ..all }), PetState::Jump);
        assert_eq!(derive_state(Signals { error: false, celebrate: false, ..all }), PetState::Wave);
        assert_eq!(derive_state(Signals { awaiting_input: true, tool_running: true, ..Default::default() }), PetState::Waiting);
        assert_eq!(derive_state(Signals { tool_running: true, reasoning: true, ..Default::default() }), PetState::Run);
        assert_eq!(derive_state(Signals { reasoning: true, busy: true, ..Default::default() }), PetState::Review);
        assert_eq!(derive_state(Signals { busy: true, asleep: true, ..Default::default() }), PetState::Run);
        assert_eq!(derive_state(Signals { asleep: true, ..Default::default() }), PetState::Sleep);
        assert_eq!(derive_state(Signals::default()), PetState::Idle);
    }

    #[test]
    fn blinks_happen_and_are_short() {
        let seed = seed_for("Ledger");
        let samples: Vec<f32> = (0..2000).map(|i| blink(i as f32 * 0.005, seed)).collect();
        let closed = samples.iter().filter(|e| **e < 0.5).count();
        assert!(closed > 0, "blinks at least once in 10 s");
        assert!(closed < 200, "eyes are mostly open");
        assert_ne!(seed_for("Ledger"), seed_for("Scout"));
    }

    #[test]
    fn poses_move_the_way_each_state_should() {
        let s = 7;
        // Working hops; sleeping doesn't.
        let lifts: Vec<f32> = (0..20).map(|i| pose(PetState::Run, i as f32 * 0.03, s).lift).collect();
        assert!(lifts.iter().cloned().fold(0.0, f32::max) > 0.1);
        assert!((0..20).all(|i| pose(PetState::Sleep, i as f32 * 0.1, s).lift == 0.0));
        assert_eq!(pose(PetState::Sleep, 1.0, s).eye_open, 0.0);
        // Jumping goes higher than waving.
        let max = |st: PetState| (0..60).map(|i| pose(st, i as f32 * 0.02, s).lift).fold(0.0, f32::max);
        assert!(max(PetState::Jump) > max(PetState::Wave));
        // Waiting widens the eyes; thinking looks up.
        assert!(pose(PetState::Waiting, 0.3, s).eye_scale > 1.1);
        assert!(pose(PetState::Review, 0.3, s).look.1 < 0.0);
        // Loops repeat.
        for st in ALL_STATES {
            if st == PetState::Idle || st == PetState::Run || st == PetState::Failed {
                continue; // idle glances, the sweat drop and shivers run on their own clocks
            }
            let a = pose(st, 0.13 + st.period() * 3.0, s);
            let b = pose(st, 0.13, s);
            assert!((a.lift - b.lift).abs() < 1e-3 && (a.tilt - b.tilt).abs() < 1e-3, "{st:?}");
        }
    }

    #[test]
    fn frames_have_state_specific_effects() {
        let a = Avatar::default();
        let count = |st: PetState, t: f32| frame(&a, st, t, 1).len();
        // The approval bubble and the thought dots add primitives.
        assert!(count(PetState::Waiting, 0.2) > count(PetState::Idle, 0.2));
        assert!(count(PetState::Review, 2.3) > count(PetState::Idle, 0.2));
        assert!(count(PetState::Jump, 0.2) > count(PetState::Idle, 0.2));
        // No face: just shadow, rim, body, highlight.
        let plain = Avatar { face: false, ..Avatar::default() };
        assert_eq!(frame(&plain, PetState::Idle, 0.0, 1).len(), 4);
        // Everything stays in the unit box.
        for shape in SHAPES {
            for st in ALL_STATES {
                for i in 0..12 {
                    let f = frame(&Avatar { shape, ..Avatar::default() }, st, i as f32 * 0.37, 3);
                    for p in &f {
                        let (x0, y0, x1, y1) = bbox(p);
                        assert!(x0 >= -1.05 && y0 >= -1.05 && x1 <= 1.05 && y1 <= 1.05, "{shape:?} {st:?} {p:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn rasterizer_draws_the_character() {
        let a = Avatar { shape: Shape::Squircle, color: 0x5ec8d8, face: true, image: None, pet: None, hermes_pet: false };
        let px = rasterize(&frame(&a, PetState::Idle, 0.0, 1), 64, 64);
        let at = |x: u32, y: u32| &px[((y * 64 + x) * 4) as usize..((y * 64 + x) * 4 + 4) as usize];
        assert_eq!(at(0, 0)[3], 0, "transparent corner");
        let centre = at(32, 40);
        assert_eq!(centre[3], 255);
        assert!(centre[2] > 150, "body colour around the centre: {centre:?}");
        // An eye is dark.
        let eye = at((32.0 - 0.3 * 0.74 * 32.0) as u32, (32.0 + (0.1 - 0.08 * 0.74) * 32.0) as u32);
        assert!(eye[0] < 80, "{eye:?}");
        // Non-square canvases centre the character.
        let wide = rasterize(&frame(&a, PetState::Idle, 0.0, 1), 80, 40);
        assert_eq!(wide.len(), 80 * 40 * 4);
        assert_eq!(wide[3], 0);
    }
}
