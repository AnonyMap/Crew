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

// ---------------------------------------------------------------------------- personality

/// How a bot's idle moments come out: each character has two favourites.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quirk {
    /// A little hop on the spot.
    Hop,
    /// A happy side-to-side wiggle.
    Wiggle,
    /// Looks left, then right.
    LookAround,
    /// A long stretch and a yawn.
    Stretch,
    /// Shakes itself off like a wet dog.
    Shake,
}

pub const QUIRKS: [Quirk; 5] = [Quirk::Hop, Quirk::Wiggle, Quirk::LookAround, Quirk::Stretch, Quirk::Shake];

/// The resting mouth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mouth {
    Smile,
    /// `:3`
    Cat,
    /// A small round "o".
    Dot,
}

/// A character's personality, stable per seed: how bouncy and jiggly it is, its pace, its face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Traits {
    /// Height of hops and depth of squashes (0.85–1.3).
    pub bounce: f32,
    /// How much the body jiggles after an impact (0.75–1.35).
    pub jelly: f32,
    /// Animation speed (0.88–1.14).
    pub tempo: f32,
    /// Half the distance between the eyes, in body units (0.26–0.34).
    pub eye_gap: f32,
    /// Eye size (0.9–1.15).
    pub eye_size: f32,
    pub mouth: Mouth,
    pub quirks: [Quirk; 2],
}

pub fn traits(seed: u32) -> Traits {
    let r = |k: u32| hash01(seed, 100 + k);
    let q1 = QUIRKS[(r(5) * 5.0) as usize % 5];
    let mut q2 = QUIRKS[(r(6) * 5.0) as usize % 5];
    if q2 == q1 {
        q2 = QUIRKS[(QUIRKS.iter().position(|q| *q == q1).unwrap_or(0) + 2) % 5];
    }
    Traits {
        bounce: 0.85 + 0.45 * r(0),
        jelly: 0.75 + 0.6 * r(1),
        tempo: 0.88 + 0.26 * r(2),
        eye_gap: 0.26 + 0.08 * r(3),
        eye_size: 0.9 + 0.25 * r(4),
        mouth: match (r(7) * 3.0) as u32 {
            0 => Mouth::Smile,
            1 => Mouth::Cat,
            _ => Mouth::Dot,
        },
        quirks: [q1, q2],
    }
}

/// Seconds per loop of `state` for this character (its tempo applied).
pub fn loop_period(state: PetState, seed: u32) -> f32 {
    state.period() / traits(seed).tempo
}

// ---------------------------------------------------------------------------- poses

/// Per-frame pose, exposed for tests. The body deforms like jelly: squash and stretch are
/// anchored at its base (it stays planted), squashing spreads the bottom (`bulge`), `lean` shears
/// the top sideways, and `wobble` runs a wave up the body that's strongest at the top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub lift: f32,
    pub sx: f32,
    pub sy: f32,
    pub tilt: f32,
    pub lean: f32,
    pub bulge: f32,
    pub wobble: f32,
    pub wobble_phase: f32,
    pub eye_open: f32,
    pub look: (f32, f32),
    pub eye_scale: f32,
    /// `> <` eyes (just got poked).
    pub squint: bool,
    /// Mouth opening for yawns and gasps (0–1).
    pub mouth_open: f32,
    /// Extra blush (0–1).
    pub blush: f32,
}

impl Default for Pose {
    fn default() -> Self {
        Pose {
            lift: 0.0,
            sx: 1.0,
            sy: 1.0,
            tilt: 0.0,
            lean: 0.0,
            bulge: 0.0,
            wobble: 0.0,
            wobble_phase: 0.0,
            eye_open: 1.0,
            look: (0.0, 0.0),
            eye_scale: 1.0,
            squint: false,
            mouth_open: 0.0,
            blush: 0.0,
        }
    }
}

impl Pose {
    fn lerp(a: &Pose, b: &Pose, k: f32) -> Pose {
        let l = |x: f32, y: f32| x + (y - x) * k;
        Pose {
            lift: l(a.lift, b.lift),
            sx: l(a.sx, b.sx),
            sy: l(a.sy, b.sy),
            tilt: l(a.tilt, b.tilt),
            lean: l(a.lean, b.lean),
            bulge: l(a.bulge, b.bulge),
            wobble: l(a.wobble, b.wobble),
            wobble_phase: l(a.wobble_phase, b.wobble_phase),
            eye_open: l(a.eye_open, b.eye_open),
            look: (l(a.look.0, b.look.0), l(a.look.1, b.look.1)),
            eye_scale: l(a.eye_scale, b.eye_scale),
            squint: if k < 0.5 { a.squint } else { b.squint },
            mouth_open: l(a.mouth_open, b.mouth_open),
            blush: l(a.blush, b.blush),
        }
    }

    /// Keep the jelly believable: volume roughly preserved, nothing inside out.
    fn settle(mut self) -> Pose {
        self.sy = self.sy.clamp(0.62, 1.28);
        // Squash wide, stretch thin.
        self.sx = (self.sx * (1.0 + (1.0 - self.sy) * 0.55)).clamp(0.78, 1.32);
        self.bulge = (self.bulge + (1.0 - self.sy).max(0.0) * 0.45).clamp(-0.1, 0.3);
        // Never wider than the frame.
        if self.sx * (1.0 + self.bulge) > 1.3 {
            self.bulge = (1.3 / self.sx - 1.0).max(0.0);
        }
        self.lift = self.lift.clamp(-0.06, 0.3);
        self.lean = self.lean.clamp(-0.22, 0.22);
        self.wobble = self.wobble.clamp(0.0, 0.14);
        self
    }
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

/// Eye openness from the blink schedule: every 3–6 s (seeded), 140 ms; now and then a double blink.
fn blink(t: f32, seed: u32) -> f32 {
    let gap = 3.0 + 3.0 * hash01(seed, 1);
    let offset = gap * hash01(seed, 2);
    let n = ((t + offset) / gap).floor() as u32;
    let phase = (t + offset).rem_euclid(gap);
    let dur = 0.14;
    let one = |p: f32| if (0.0..dur).contains(&p) { (1.0 - (p / dur * PI).sin()).max(0.05) } else { 1.0 };
    let double = hash01(seed, 1000 + n % 97) < 0.25;
    if double { one(phase).min(one(phase - 0.22)) } else { one(phase) }
}

/// A damped spring kicked at τ = 0: starts at `amp`, rings at `freq` Hz, dies off at `damp`/s.
fn spring(tau: f32, amp: f32, freq: f32, damp: f32) -> f32 {
    if tau < 0.0 { 0.0 } else { amp * (-damp * tau).exp() * (TAU * freq * tau).cos() }
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// A jump inside `[0, 1]` of a phase: crouch, launch (stretched), arc, land (squash and jiggle).
/// Returns (lift, squash/stretch delta, wobble, landed-for seconds).
fn hop(u: f32, dur: f32, height: f32, tr: &Traits) -> (f32, f32, f32) {
    let crouch_end = 0.18;
    let land_at = 0.62;
    if u < crouch_end {
        // Anticipation: sink down before going up.
        let k = smooth(u / crouch_end);
        (0.0, -0.2 * tr.bounce * k, 0.0)
    } else if u < land_at {
        let k = (u - crouch_end) / (land_at - crouch_end);
        let lift = height * tr.bounce * (PI * k).sin();
        // Stretched on take-off, round at the top, a little long on the way down.
        let stretch = 0.16 * (1.0 - k).powi(2) + 0.06 * k.powi(3);
        (lift, stretch, 0.02)
    } else {
        let tau = (u - land_at) * dur;
        let squash = spring(tau, -0.26 * tr.bounce, 2.6, 5.5);
        (0.0, squash, 0.07 * tr.jelly * (-3.5 * tau).exp())
    }
}

/// The pose of `state` at `t` seconds into it.
pub fn pose(state: PetState, t: f32, seed: u32) -> Pose {
    let tr = traits(seed);
    let period = state.period() / tr.tempo;
    let ph = (t / period).rem_euclid(1.0);
    let mut p = Pose { eye_open: blink(t, seed), eye_scale: tr.eye_size, wobble_phase: t * 7.0 * tr.tempo, ..Pose::default() };
    match state {
        PetState::Idle => {
            // Breathing, and the odd glance.
            let b = (TAU * ph).sin();
            p.sy = 1.0 + 0.035 * b;
            p.wobble = 0.008 * tr.jelly;
            let g = (t / 7.0 + hash01(seed, 3)).rem_euclid(1.0);
            if g < 0.12 {
                p.look.0 = if hash01(seed, (t / 7.0) as u32) > 0.5 { 0.09 } else { -0.09 };
            }
            // Every 6–10 s one of its two favourite quirks.
            let every = 6.0 + 4.0 * hash01(seed, 8);
            let shifted = t + every * hash01(seed, 9);
            let n = (shifted / every).floor() as u32;
            let qt = shifted.rem_euclid(every);
            let quirk = tr.quirks[(hash01(seed, 2000 + n % 101) * 2.0) as usize % 2];
            quirk_pose(&mut p, quirk, qt, &tr);
        }
        PetState::Run => {
            // Busy little hops: squash on every landing, leaning into the work.
            let tau = ph * period;
            p.lift = 0.12 * tr.bounce * (PI * ph).sin();
            p.sy = 1.0 + spring(tau, -0.2 * tr.bounce, 3.2, 9.0) * (1.0 - (-40.0 * tau).exp()) + 0.07 * (PI * ph).sin();
            p.lean = 0.07;
            p.wobble = 0.045 * tr.jelly * (-5.0 * tau).exp() + 0.01;
            p.eye_open = p.eye_open.min(0.72);
            p.look = (0.07, 0.0);
        }
        PetState::Review => {
            // Pondering: a slow sway, head tilted, eyes up and to the side.
            p.tilt = 0.07 * (TAU * ph).sin();
            p.lean = 0.04 * (TAU * ph + 1.0).sin();
            p.look = (0.08, -0.08);
            p.sy = 1.0 + 0.02 * (TAU * ph * 2.0).sin();
            p.wobble = 0.01;
            // Every other loop: "hmm!" — a quick perk up.
            if ((t / period) as u32).is_multiple_of(2) {
                p.sy += spring(ph * period - 0.9, 0.07 * tr.jelly, 3.0, 6.0) * (ph * period >= 0.9) as u32 as f32;
            }
        }
        PetState::Waiting => {
            // Bouncing on its toes, wiggling, wide-eyed, looking right at you.
            let tau = (ph * 2.0).fract() * period / 2.0;
            p.lift = 0.045 * tr.bounce * (PI * (ph * 2.0).fract()).sin();
            p.sy = 1.0 + spring(tau, -0.1 * tr.bounce, 4.0, 10.0);
            p.tilt = if ph < 0.35 { 0.11 * (TAU * ph / 0.35 * 2.0).sin() } else { 0.0 };
            p.eye_scale = 1.24 * tr.eye_size;
            p.eye_open = p.eye_open.max(0.9);
            p.look = (0.0, -0.02);
            p.wobble = 0.03 * tr.jelly;
            p.mouth_open = 0.3;
        }
        PetState::Wave => {
            // Done! A happy bounce and a sway like a wave goodbye.
            let (lift, d, w) = hop(ph, period, 0.12, &tr);
            p.lift = lift;
            p.sy = 1.0 + d;
            p.lean = 0.12 * (TAU * ph * 2.0).sin();
            p.wobble = w + 0.02;
            p.blush = 0.4;
        }
        PetState::Jump => {
            // Celebrating: big jumps with a crouch, a stretch, and a jiggly landing.
            let (lift, d, w) = hop(ph, period, 0.24, &tr);
            p.lift = lift;
            p.sy = 1.0 + d;
            p.tilt = 0.06 * (TAU * ph).sin();
            p.wobble = w;
            p.blush = 0.6;
        }
        PetState::Failed => {
            // Deflated into a sad puddle, trembling a little.
            p.sy = 0.86 + 0.015 * (TAU * ph).sin();
            p.bulge = 0.1;
            p.lean = -0.03;
            p.tilt = 0.015 * (TAU * t * 7.0).sin();
            p.wobble = 0.012;
            p.eye_open = p.eye_open.min(0.55);
            p.look = (0.0, 0.07);
        }
        PetState::Sleep => {
            // Deep breaths, melting a little on each exhale.
            let b = (TAU * ph).sin();
            p.sy = 1.0 + 0.06 * b;
            p.bulge = 0.05 * (1.0 - b);
            p.lean = 0.03;
            p.eye_open = 0.0;
            p.wobble = 0.0;
            p.mouth_open = 0.15 + 0.15 * b.max(0.0);
        }
    }
    p.settle()
}

fn quirk_pose(p: &mut Pose, q: Quirk, qt: f32, tr: &Traits) {
    match q {
        Quirk::Hop => {
            let dur = 1.3;
            if qt < dur {
                let (lift, d, w) = hop(qt / dur, dur, 0.14, tr);
                p.lift = lift;
                p.sy += d;
                p.wobble += w;
            }
        }
        Quirk::Wiggle => {
            let dur = 1.2;
            if qt < dur {
                let env = (PI * qt / dur).sin();
                p.lean = 0.13 * env * (TAU * 3.0 * qt).sin();
                p.wobble += 0.05 * env * tr.jelly;
                p.blush = 0.3 * env;
            }
        }
        Quirk::LookAround => {
            let dur = 2.2;
            if qt < dur {
                let k = qt / dur;
                p.look.0 = if k < 0.45 {
                    -0.12
                } else if k < 0.9 {
                    0.12
                } else {
                    0.0
                } * smooth((k * 8.0).min(1.0));
                p.tilt = if k < 0.45 {
                    -0.05
                } else if k < 0.9 {
                    0.05
                } else {
                    0.0
                };
            }
        }
        Quirk::Stretch => {
            let dur = 2.0;
            if qt < dur {
                let up = smooth(qt / 0.8) * (1.0 - smooth((qt - 1.2) / 0.5));
                p.sy += 0.2 * up;
                p.eye_open = p.eye_open.min(1.0 - up);
                p.mouth_open = 0.8 * up;
                p.sy += spring(qt - 1.7, -0.1 * tr.jelly, 3.0, 6.0) * (qt > 1.7) as u32 as f32;
            }
        }
        Quirk::Shake => {
            let dur = 1.0;
            if qt < dur {
                let env = (-3.0 * qt).exp() * (qt / 0.08).min(1.0);
                p.tilt += 0.12 * env * (TAU * 9.0 * qt).sin();
                p.wobble += 0.09 * env * tr.jelly;
                p.wobble_phase = qt * 40.0;
                p.eye_open = p.eye_open.min(0.3 + 0.7 * (1.0 - env));
            }
        }
    }
}

/// What the GUI adds on top of a state's loop: reactions to you and to changes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Live {
    /// Seconds since it was poked (clicked).
    pub poke: Option<f32>,
    /// Seconds since its state changed (a little "boing").
    pub boing: Option<f32>,
    /// Where the pointer is, in body units (it looks that way and leans a little).
    pub look_at: Option<(f32, f32)>,
    /// How much the pointer is over it (0–1): it perks up.
    pub hover: f32,
    /// The previous state, how far into it, and how far the change has blended (0 = old, 1 = new).
    pub from: Option<(PetState, f32, f32)>,
    /// Being carried (dragged): dangles and jiggles.
    pub held: bool,
}

/// `pose` plus reactions: blending from the last state, the boing, pokes, hover and gaze.
pub fn pose_live(state: PetState, t: f32, seed: u32, live: &Live) -> Pose {
    let tr = traits(seed);
    let mut p = pose(state, t, seed);
    if let Some((prev, tp, mix)) = live.from
        && mix < 1.0
    {
        p = Pose::lerp(&pose(prev, tp, seed), &p, smooth(mix));
    }
    if let Some(tau) = live.boing {
        p.sy += spring(tau, -0.13 * tr.jelly, 2.8, 5.0);
        p.wobble += 0.05 * tr.jelly * (-4.0 * tau).exp();
    }
    if live.hover > 0.0 {
        p.sy += 0.05 * live.hover;
        p.eye_scale *= 1.0 + 0.1 * live.hover;
        p.blush = p.blush.max(0.35 * live.hover);
    }
    if let Some((x, y)) = live.look_at {
        let d = (x * x + y * y).sqrt().max(1e-3);
        let k = (d / 1.5).min(1.0);
        let (ux, uy) = (x / d, y / d);
        if p.eye_open > 0.1 && !matches!(state, PetState::Sleep) {
            p.look = (ux * 0.12 * k, uy * 0.09 * k);
        }
        p.lean += ux * 0.05 * k;
    }
    if let Some(tau) = live.poke {
        // Squish! Then a giggly jiggle.
        p.sy += spring(tau, -0.3 * tr.jelly.max(0.9), 2.4, 4.2);
        p.wobble += 0.1 * tr.jelly * (-2.5 * tau).exp();
        p.tilt += 0.08 * (-3.0 * tau).exp() * (TAU * 5.0 * tau).sin();
        p.squint = tau < 0.4;
        p.blush = p.blush.max(0.8 * (-1.5 * tau).exp());
        if tau < 0.4 {
            p.mouth_open = 0.5;
        }
    }
    if live.held {
        p.sy = 1.18 + 0.04 * (TAU * 2.0 * t).sin();
        p.lift = 0.0;
        p.wobble = 0.06 * tr.jelly;
        p.eye_scale *= 1.15;
        p.mouth_open = 0.4;
        p.look = (0.0, 0.05);
    }
    p.settle()
}

// ---------------------------------------------------------------------------- drawing

/// Body radius and where its base sits, in unit space.
const R: f32 = 0.7;
const BASE: f32 = 0.86;

/// Maps body coordinates (x, y in [-1, 1], y down, base at y = 1) through the pose's jelly.
struct Jelly {
    po: Pose,
    cos: f32,
    sin: f32,
}

impl Jelly {
    fn new(po: Pose) -> Self {
        Jelly { po, cos: po.tilt.cos(), sin: po.tilt.sin() }
    }

    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        let po = &self.po;
        let h = ((1.0 - y) / 2.0).clamp(0.0, 1.2); // 0 at the base, 1 at the top
        // Squash anchored at the base; the bottom spreads more than the top.
        let mut bx = x * po.sx * (1.0 + po.bulge * (1.0 - h).max(0.0));
        let mut by = 1.0 - (1.0 - y) * po.sy;
        // Lean: the top shifts sideways.
        bx += po.lean * h * 1.4;
        // Jelly wave climbing the body.
        bx += po.wobble * (po.wobble_phase + h * 2.4).sin() * h * 1.6;
        by += po.wobble * 0.4 * (po.wobble_phase * 1.3 + x * 2.0).sin() * h;
        // Tilt about the base.
        let (rx, ry) = (bx, by - 1.0);
        let (tx, ty) = (rx * self.cos - ry * self.sin, rx * self.sin + ry * self.cos + 1.0);
        ((tx * R).clamp(-1.0, 1.0), (BASE - po.lift + (ty - 1.0) * R).clamp(-1.0, 1.0))
    }

    /// Local horizontal and vertical stretch at a body point (for sizing features).
    fn scale_at(&self, y: f32) -> (f32, f32) {
        let h = ((1.0 - y) / 2.0).clamp(0.0, 1.0);
        (self.po.sx * (1.0 + self.po.bulge * (1.0 - h)) * R, self.po.sy * R)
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

/// Densify an outline so the jelly can bend its straight edges.
fn densify(pts: &[(f32, f32)], max_seg: f32) -> Vec<(f32, f32)> {
    let mut out = vec![];
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        let n = (len / max_seg).ceil().max(1.0) as usize;
        for k in 0..n {
            let f = k as f32 / n as f32;
            out.push((a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f));
        }
    }
    out
}

/// The primitives for one frame. `t` is seconds since the state started (any monotonic clock
/// works for looping states).
pub fn frame(a: &Avatar, state: PetState, t: f32, seed: u32) -> Vec<Prim> {
    frame_live(a, state, t, seed, &Live::default())
}

/// [`frame`] with the GUI's reactions (pokes, gaze, transitions).
pub fn frame_live(a: &Avatar, state: PetState, t: f32, seed: u32, live: &Live) -> Vec<Prim> {
    let po = pose_live(state, t, seed, live);
    let tr = traits(seed);
    let j = Jelly::new(po);
    let fill = Rgba::rgb(a.color);
    let mut v = vec![];

    // Ground shadow: shrinks while airborne, spreads when squashed.
    let air = (po.lift.max(0.0) / 0.25).min(1.0);
    v.push(Prim::Ellipse {
        c: (0.0, BASE + 0.05),
        rx: R * 0.62 * po.sx * (1.0 + po.bulge) * (1.0 - 0.45 * air),
        ry: 0.06 * (1.0 - 0.3 * air),
        fill: Rgba(0, 0, 0, (60.0 * (1.0 - 0.5 * air)) as u8),
    });

    // Body, a slightly darker rim, and a soft highlight.
    let shape = densify(&a.shape.outline(), 0.12);
    let outline: Vec<(f32, f32)> = shape.iter().map(|&(x, y)| j.p(x, y)).collect();
    let rim: Vec<(f32, f32)> = shape.iter().map(|&(x, y)| j.p(x * 1.05, y * 1.05)).collect();
    let body_fill = if state == PetState::Failed { fill.mix(Rgba(0x8e, 0x99, 0xc8, 255), 0.25) } else { fill };
    v.push(Prim::Poly { pts: rim, fill: body_fill.scale(0.78) });
    v.push(Prim::Poly { pts: outline, fill: body_fill });
    let (hx, hy) = j.p(-0.36, -0.42);
    let (hsx, hsy) = j.scale_at(-0.42);
    v.push(Prim::Ellipse { c: (hx, hy), rx: 0.17 * hsx, ry: 0.1 * hsy, fill: WHITE.alpha(0.28) });

    if !a.face {
        return v;
    }

    let (fsx, fsy) = j.scale_at(-0.1);
    let fs = (fsx + fsy) / 2.0;

    // Cheeks.
    let mut cheek_a: f32 = match state {
        PetState::Wave | PetState::Jump => 0.6,
        PetState::Failed | PetState::Sleep => 0.2,
        _ => 0.38,
    };
    cheek_a = cheek_a.max(po.blush.min(0.9));
    for side in [-1.0, 1.0] {
        let (x, y) = j.p(side * (tr.eye_gap + 0.22), 0.16);
        v.push(Prim::Ellipse { c: (x, y), rx: 0.12 * fsx * (1.0 + 0.2 * po.blush), ry: 0.07 * fsy, fill: CHEEK.alpha(cheek_a) });
    }

    // Eyes.
    let er = 0.125 * fs * po.eye_scale;
    let lw = 0.05 * R;
    let happy = matches!(state, PetState::Wave | PetState::Jump);
    for side in [-1.0f32, 1.0] {
        let (ex, ey) = j.p(side * tr.eye_gap + po.look.0, -0.1 + po.look.1);
        if po.squint {
            // > <
            let w = er * 0.9;
            let d = -side; // points toward the middle
            v.push(Prim::Line {
                pts: vec![(ex - d * w, ey - w * 0.8), (ex + d * w * 0.6, ey), (ex - d * w, ey + w * 0.8)],
                width: lw,
                color: INK,
            });
        } else if happy {
            v.push(Prim::Line { pts: arc(ex, ey + er * 0.4, er * 1.05, er * 1.0, PI * 1.1, PI * 1.9, 10), width: lw * 1.1, color: INK });
        } else if po.eye_open < 0.15 {
            // Closed: a gentle downward curve.
            v.push(Prim::Line { pts: arc(ex, ey - er * 0.3, er, er * 0.6, PI * 0.15, PI * 0.85, 10), width: lw, color: INK });
        } else {
            v.push(Prim::Ellipse { c: (ex, ey), rx: er * (fsx / fs).sqrt(), ry: er * po.eye_open * (fsy / fs).sqrt(), fill: INK });
            if po.eye_open > 0.4 {
                v.push(Prim::Ellipse {
                    c: (ex - er * 0.35, ey - er * 0.38 * po.eye_open),
                    rx: er * 0.36,
                    ry: er * 0.36 * po.eye_open,
                    fill: WHITE.alpha(0.92),
                });
                // A second, tiny sparkle for big eyes.
                if po.eye_scale > 1.15 {
                    v.push(Prim::Ellipse {
                        c: (ex + er * 0.3, ey + er * 0.3 * po.eye_open),
                        rx: er * 0.14,
                        ry: er * 0.14,
                        fill: WHITE.alpha(0.8),
                    });
                }
            }
        }
        // Brows: worried when failing, determined while working, one raised while thinking.
        let brow = match state {
            PetState::Failed => Some(((side * 0.42, -0.36), (side * 0.18, -0.42))),
            PetState::Run => Some(((side * 0.44, -0.4), (side * 0.18, -0.34))),
            PetState::Review if side > 0.0 => Some(((side * 0.16, -0.42), (side * 0.42, -0.48))),
            _ => None,
        };
        if let Some(((x0, y0), (x1, y1))) = brow
            && !po.squint
        {
            let a0 = j.p(x0 + po.look.0 * 0.5, y0);
            let a1 = j.p(x1 + po.look.0 * 0.5, y1);
            v.push(Prim::Line { pts: vec![a0, a1], width: lw * 0.8, color: INK });
        }
    }

    // Mouth.
    let (mx, my) = j.p(po.look.0 * 0.4, 0.2);
    let ms = fs;
    if po.mouth_open > 0.05 {
        // Yawn, gasp or "o".
        v.push(Prim::Ellipse {
            c: (mx, my + 0.03 * ms),
            rx: (0.05 + 0.05 * po.mouth_open) * ms,
            ry: (0.04 + 0.11 * po.mouth_open) * ms,
            fill: INK,
        });
        if po.mouth_open > 0.4 {
            v.push(Prim::Ellipse { c: (mx, my + (0.03 + 0.07 * po.mouth_open) * ms), rx: 0.05 * ms, ry: 0.03 * ms, fill: CHEEK });
        }
    } else {
        match state {
            PetState::Idle => match tr.mouth {
                Mouth::Smile => {
                    v.push(Prim::Line { pts: arc(mx, my - 0.04 * ms, 0.16 * ms, 0.11 * ms, PI * 0.2, PI * 0.8, 10), width: lw, color: INK })
                }
                Mouth::Cat => {
                    for side in [-1.0, 1.0] {
                        v.push(Prim::Line {
                            pts: arc(mx + side * 0.065 * ms, my - 0.01 * ms, 0.065 * ms, 0.06 * ms, PI * 0.05, PI * 0.95, 8),
                            width: lw * 0.9,
                            color: INK,
                        });
                    }
                }
                Mouth::Dot => v.push(Prim::Ellipse { c: (mx, my + 0.02 * ms), rx: 0.045 * ms, ry: 0.04 * ms, fill: INK }),
            },
            PetState::Review => v.push(Prim::Ellipse { c: (mx + 0.05 * ms, my + 0.02 * ms), rx: 0.045 * ms, ry: 0.05 * ms, fill: INK }),
            PetState::Run => {
                // A determined little wiggly line.
                let pts = (0..=8).map(|i| {
                    let f = i as f32 / 8.0;
                    (mx - 0.09 * ms + 0.18 * ms * f, my + 0.02 * ms + 0.015 * ms * (f * TAU * 1.5 + t * 20.0).sin())
                });
                v.push(Prim::Line { pts: pts.collect(), width: lw, color: INK })
            }
            PetState::Waiting => v.push(Prim::Ellipse { c: (mx, my + 0.03 * ms), rx: 0.07 * ms, ry: 0.09 * ms, fill: INK }),
            PetState::Wave | PetState::Jump => {
                let mut pts = arc(mx, my - 0.03 * ms, 0.17 * ms, 0.16 * ms, 0.0, PI, 14);
                pts.push((mx + 0.17 * ms, my - 0.03 * ms));
                v.push(Prim::Poly { pts, fill: INK });
                v.push(Prim::Ellipse { c: (mx, my + 0.07 * ms), rx: 0.08 * ms, ry: 0.04 * ms, fill: CHEEK });
            }
            PetState::Failed => {
                v.push(Prim::Line { pts: arc(mx, my + 0.1 * ms, 0.13 * ms, 0.08 * ms, PI * 1.2, PI * 1.8, 10), width: lw, color: INK })
            }
            PetState::Sleep => v.push(Prim::Ellipse { c: (mx, my + 0.02 * ms), rx: 0.04 * ms, ry: 0.035 * ms, fill: INK }),
        }
    }

    // Effects.
    let period = state.period() / tr.tempo;
    let ph = (t / period).rem_euclid(1.0);
    let top = j.p(0.0, -1.0).1;
    match state {
        PetState::Review => {
            for i in 0..3 {
                let on = (ph * 3.0 - i as f32).clamp(0.0, 1.0);
                if on > 0.0 {
                    let (x, y) = (0.5 + 0.17 * i as f32, (top - 0.08 - 0.12 * i as f32).max(-0.92));
                    let rr = (0.045 + 0.012 * i as f32) * (0.6 + 0.4 * smooth(on * 2.0));
                    v.push(Prim::Ellipse { c: (x, y), rx: rr, ry: rr, fill: WHITE.alpha(0.85 * on) });
                }
            }
        }
        PetState::Waiting => {
            // The "!" bubble bobs with a little spring.
            let s = 1.0 + 0.14 * (TAU * ph * 2.0).sin().max(0.0) - 0.05 * (TAU * ph * 2.0).sin().min(0.0);
            let (bx, by, br) = (0.68, (top + 0.05).clamp(-0.78, -0.55), 0.19 * s);
            v.push(Prim::Ellipse { c: (bx, by), rx: br, ry: br, fill: Rgba(0xff, 0xc8, 0x57, 255) });
            v.push(Prim::Line { pts: vec![(bx, by - br * 0.55), (bx, by + br * 0.12)], width: br * 0.24, color: INK });
            v.push(Prim::Ellipse { c: (bx, by + br * 0.45), rx: br * 0.13, ry: br * 0.13, fill: INK });
        }
        PetState::Run => {
            // A sweat drop that slides off now and then, and dust puffs on landing.
            let d = (t / 1.4 + hash01(seed, 4)).rem_euclid(1.0);
            if d < 0.6 {
                let (x, y) = j.p(0.72, -0.4 + d * 0.5);
                let a = 1.0 - d / 0.6;
                v.push(Prim::Ellipse { c: (x, y), rx: 0.05, ry: 0.07, fill: Rgba(0x9a, 0xd8, 0xff, (220.0 * a) as u8) });
            }
            if ph < 0.35 {
                let k = ph / 0.35;
                for side in [-1.0, 1.0] {
                    let x = side * (0.5 + 0.3 * k);
                    let rr = 0.05 + 0.05 * k;
                    v.push(Prim::Ellipse { c: (x, BASE + 0.02 - 0.06 * k), rx: rr, ry: rr * 0.8, fill: WHITE.alpha(0.35 * (1.0 - k)) });
                }
            }
            for i in 0..2 {
                let y = BASE - po.lift - 0.7 + 0.2 * i as f32;
                let x0 = -0.95 + 0.08 * (TAU * (ph + i as f32 * 0.5)).sin();
                v.push(Prim::Line { pts: vec![(x0, y), (x0 + 0.16, y)], width: 0.035, color: WHITE.alpha(0.45) });
            }
        }
        PetState::Wave | PetState::Jump => {
            let n = if state == PetState::Jump { 4 } else { 2 };
            for i in 0..n {
                let a = TAU * (i as f32 / n as f32) + t * 1.5;
                let rr = 0.8 + 0.06 * (TAU * ph + i as f32).sin();
                let c = (rr * a.cos(), -0.15 + rr * 0.72 * a.sin());
                let s = 0.09 + 0.04 * (TAU * (ph * 2.0 + i as f32 * 0.3)).sin().abs();
                v.push(sparkle(c, s, Rgba(0xff, 0xe0, 0x6a, 235)));
            }
            if state == PetState::Jump && ph < 0.5 {
                // Confetti bits flying up.
                for i in 0..5 {
                    let k = (ph * 2.0 + hash01(seed, 300 + i) * 0.4).fract();
                    let x = -0.6 + 1.2 * hash01(seed, 310 + i);
                    let y = 0.3 - 1.1 * k;
                    let col = [Rgba(0xff, 0x7e, 0xa0, 230), Rgba(0x8a, 0xd0, 0xff, 230), Rgba(0xa6, 0xe8, 0x7a, 230)][i as usize % 3];
                    v.push(Prim::Ellipse { c: (x, y.max(-0.95)), rx: 0.03, ry: 0.045, fill: col.alpha(0.9 * (1.0 - k)) });
                }
            }
        }
        PetState::Failed => {
            let d = (t / 1.8).rem_euclid(1.0);
            let (x, y) = j.p(0.66, -0.35 + d * 0.3);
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
    if live.poke.is_some_and(|tau| tau < 0.6) {
        // A little "boing" star where it was poked.
        let tau = live.poke.unwrap_or(0.0);
        let k = tau / 0.6;
        v.push(sparkle((-0.62, (top - 0.02).max(-0.85)), 0.1 * (1.0 - k) + 0.04, Rgba(0xff, 0xe0, 0x6a, (235.0 * (1.0 - k)) as u8)));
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
            // (Thinking perks up every other loop, so compare two loops apart.)
            let a = pose(st, 0.13 + loop_period(st, s) * 4.0, s);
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
        // An eye is dark (where the jelly puts it).
        let j = Jelly::new(pose_live(PetState::Idle, 0.0, 1, &Live::default()));
        let (ex, ey) = j.p(-traits(1).eye_gap, -0.1);
        let eye = at((32.0 + ex * 32.0) as u32, (32.0 + ey * 32.0) as u32);
        assert!(eye[0] < 80, "{eye:?}");
        // Non-square canvases centre the character.
        let wide = rasterize(&frame(&a, PetState::Idle, 0.0, 1), 80, 40);
        assert_eq!(wide.len(), 80 * 40 * 4);
        assert_eq!(wide[3], 0);
    }

    #[test]
    fn squishy_and_bouncy() {
        let s = 11;
        let tr = traits(s);
        let per = loop_period(PetState::Jump, s);
        // Anticipation: a crouch on the ground before the jump.
        let crouch = pose(PetState::Jump, per * 0.15, s);
        assert!(crouch.lift == 0.0 && crouch.sy < 0.9, "{crouch:?}");
        // Take-off: in the air and stretched.
        let up = pose(PetState::Jump, per * 0.22, s);
        assert!(up.lift > 0.03 && up.sy > 1.05, "{up:?}");
        // Landing: squashes, then springs past round (jiggle).
        let after: Vec<f32> = (0..40).map(|i| pose(PetState::Jump, per * (0.63 + 0.37 * i as f32 / 40.0), s).sy).collect();
        assert!(after.iter().cloned().fold(2.0, f32::min) < 0.85, "{after:?}");
        assert!(after.iter().cloned().fold(0.0, f32::max) > 1.02, "overshoots: {after:?}");
        // Squashing keeps the base planted and spreads it.
        let lowest = |po: Pose| {
            let j = Jelly::new(po);
            Shape::Circle.outline().iter().map(|&(x, y)| j.p(x, y).1).fold(-2.0, f32::max)
        };
        let round = Pose::default().settle();
        assert!((lowest(crouch) - lowest(round)).abs() < 0.02);
        let width = |po: Pose| {
            let j = Jelly::new(po);
            let xs: Vec<f32> = Shape::Circle.outline().iter().map(|&(x, y)| j.p(x, y).0).collect();
            xs.iter().cloned().fold(-2.0, f32::max) - xs.iter().cloned().fold(2.0, f32::min)
        };
        assert!(width(crouch) > width(round) * 1.05);
        // Personality: stable per seed, different between seeds.
        assert_eq!(traits(s), tr);
        let all: Vec<Traits> = (0..40).map(traits).collect();
        assert!(all.iter().any(|t| t.bounce > 1.15) && all.iter().any(|t| t.bounce < 0.95));
        assert!(all.iter().any(|t| t.mouth == Mouth::Cat) && all.iter().any(|t| t.mouth == Mouth::Dot));
        assert!(all.iter().all(|t| t.quirks[0] != t.quirks[1]));
        for q in QUIRKS {
            assert!(all.iter().any(|t| t.quirks.contains(&q)), "{q:?} shows up");
        }
        // Idle isn't just breathing: within half a minute a quirk does something bigger.
        let busy = (0..3000)
            .map(|i| {
                let p = pose(PetState::Idle, i as f32 * 0.01, s);
                p.lift + p.lean.abs() + (p.sy - 1.0).abs() + p.tilt.abs() + p.look.0.abs()
            })
            .fold(0.0, f32::max);
        assert!(busy > 0.08, "{busy}");
    }

    #[test]
    fn reacts_to_you() {
        let s = 5;
        let idle = pose_live(PetState::Idle, 1.0, s, &Live::default());
        // Poked: squish, > < eyes, then back to normal.
        let poked = pose_live(PetState::Idle, 1.0, s, &Live { poke: Some(0.02), ..Default::default() });
        assert!(poked.sy < 0.8 && poked.squint && poked.blush > 0.5, "{poked:?}");
        let later = pose_live(PetState::Idle, 1.0, s, &Live { poke: Some(3.0), ..Default::default() });
        assert!((later.sy - idle.sy).abs() < 0.02 && !later.squint);
        // Eyes follow the pointer; hovering perks it up.
        let right = pose_live(PetState::Idle, 1.0, s, &Live { look_at: Some((2.0, 0.0)), ..Default::default() });
        let left = pose_live(PetState::Idle, 1.0, s, &Live { look_at: Some((-2.0, 0.5)), ..Default::default() });
        assert!(right.look.0 > 0.08 && left.look.0 < -0.08 && left.look.1 > 0.0);
        assert!(right.lean > idle.lean);
        let hov = pose_live(PetState::Idle, 1.0, s, &Live { hover: 1.0, ..Default::default() });
        assert!(hov.sy > idle.sy && hov.eye_scale > idle.eye_scale);
        // A sleeping bot doesn't look at you.
        let zz = pose_live(PetState::Sleep, 1.0, s, &Live { look_at: Some((2.0, 0.0)), ..Default::default() });
        assert_eq!(zz.look, (0.0, 0.0));
        // State changes blend and boing.
        let from = Live { from: Some((PetState::Jump, 0.3, 0.0)), ..Default::default() };
        assert_eq!(pose_live(PetState::Idle, 0.0, s, &from).lift, pose(PetState::Jump, 0.3, s).lift);
        let boing = pose_live(PetState::Idle, 0.0, s, &Live { boing: Some(0.0), ..Default::default() });
        assert!(boing.sy < pose(PetState::Idle, 0.0, s).sy - 0.05);
        // Carried: stretched out.
        assert!(pose_live(PetState::Run, 0.4, s, &Live { held: true, ..Default::default() }).sy > 1.1);
        // Squinting draws > < instead of round eyes; the poke star appears.
        let a = Avatar::default();
        let n_poke = frame_live(&a, PetState::Idle, 1.0, s, &Live { poke: Some(0.1), ..Default::default() });
        assert!(n_poke.iter().any(|p| matches!(p, Prim::Line { pts, .. } if pts.len() == 3)));
        // Everything stays in the frame, whatever happens.
        for st in ALL_STATES {
            for i in 0..30 {
                let t = i as f32 * 0.21;
                for live in [
                    Live { poke: Some(t * 0.1), look_at: Some((1.5, -1.0)), hover: 1.0, ..Default::default() },
                    Live { boing: Some(t * 0.05), from: Some((PetState::Jump, t, 0.5)), ..Default::default() },
                    Live { held: true, ..Default::default() },
                ] {
                    for shape in SHAPES {
                        for p in frame_live(&Avatar { shape, ..Avatar::default() }, st, t, s, &live) {
                            let (x0, y0, x1, y1) = bbox(&p);
                            assert!(x0 >= -1.05 && y0 >= -1.05 && x1 <= 1.05 && y1 <= 1.05, "{shape:?} {st:?} {live:?} {p:?}");
                        }
                    }
                }
            }
        }
    }
}
