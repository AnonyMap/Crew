//! Painting bot avatars: animated vector characters, Hermes pet spritesheets, or uploaded images.
//!
//! Every avatar is drawn for a [`PetState`] at the current time, so the same call gives a
//! breathing, blinking idle bot in the sidebar and a bouncing one while it works. With
//! animation off the pose is frozen at the state's first frame (the state still shows).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::epaint::{Mesh, PathShape, PathStroke};
use egui::{Color32, Pos2, Rect, Response, Sense, TextureHandle, Ui, Vec2, pos2, vec2};

use crate::avatar::Avatar;
use crate::character::{self, PetState, Prim, Rgba};
use crate::pets;

/// What one on-screen character remembers between frames: its state and when it started, the
/// state it's blending from, when it was last poked, and how hovered it is.
#[derive(Debug, Clone)]
struct AnimMem {
    state: PetState,
    since: f64,
    prev: Option<(PetState, f64, f64)>,
    poke_at: Option<f64>,
    hover: f32,
    seen: f64,
}

/// How long a state change takes to blend (seconds).
const BLEND: f64 = 0.28;

#[derive(Default)]
pub struct AvatarImages {
    cache: HashMap<String, Option<TextureHandle>>,
    pets: HashMap<String, Option<(TextureHandle, u32, u32)>>,
    mem: HashMap<(u32, i32, i32), AnimMem>,
    /// Characters being carried (org chart drag) dangle.
    pub held: Option<u32>,
    /// Animate characters (Settings → Appearance).
    pub animate: bool,
    /// Where imported Hermes pets live.
    pub pets_dir: PathBuf,
}

impl AvatarImages {
    pub fn get(&mut self, ctx: &egui::Context, dir: &Path, name: &str) -> Option<TextureHandle> {
        self.cache
            .entry(name.to_string())
            .or_insert_with(|| {
                let img = image::open(dir.join(name)).ok()?.to_rgba8();
                let (w, h) = img.dimensions();
                let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
                Some(ctx.load_texture(format!("avatar:{name}"), ci, egui::TextureOptions::LINEAR))
            })
            .clone()
    }

    /// A pet's spritesheet with its grid (cols, rows).
    pub fn pet(&mut self, ctx: &egui::Context, slug: &str) -> Option<(TextureHandle, u32, u32)> {
        let dir = self.pets_dir.join(slug);
        self.pets
            .entry(slug.to_string())
            .or_insert_with(|| {
                let info = pets::load(&dir)?;
                let img = image::open(&info.spritesheet).ok()?.to_rgba8();
                let (w, h) = img.dimensions();
                let (cols, rows) = pets::grid(w, h);
                let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
                Some((ctx.load_texture(format!("pet:{slug}"), ci, egui::TextureOptions::LINEAR), cols, rows))
            })
            .clone()
    }

    /// When a character of this seed was last poked (ui time), if ever.
    pub fn last_poke(&self, seed: u32) -> Option<f64> {
        self.mem.iter().filter(|(k, _)| k.0 == seed).filter_map(|(_, m)| m.poke_at).reduce(f64::max)
    }

    pub fn forget(&mut self, name: &str) {
        self.cache.remove(name);
        self.pets.remove(name);
    }

    /// Time into the current state and the live reactions for the character drawn in `rect`.
    /// Characters are told apart by seed, size and column, so the same bot in the sidebar and in
    /// the header each keep their own bounce.
    fn live(&mut self, ui: &Ui, rect: Rect, seed: u32, state: PetState) -> (f32, character::Live) {
        if !self.animate {
            return (0.0, character::Live::default());
        }
        let now = ui.input(|i| i.time);
        let key = (seed, rect.width().round() as i32, (rect.center().x / 6.0).round() as i32);
        let m = self.mem.entry(key).or_insert(AnimMem { state, since: now, prev: None, poke_at: None, hover: 0.0, seen: now });
        if m.state != state {
            m.prev = Some((m.state, m.since, now));
            m.state = state;
            m.since = now;
        }
        m.seen = now;
        let (pointer, pressed, dt) = ui.input(|i| (i.pointer.hover_pos(), i.pointer.primary_pressed(), i.stable_dt.min(0.1)));
        let inside = pointer.is_some_and(|p| rect.contains(p));
        if pressed && inside {
            m.poke_at = Some(now);
        }
        let target = if inside { 1.0 } else { 0.0 };
        m.hover += (target - m.hover) * (dt * 10.0).min(1.0);
        let r = rect.width().min(rect.height()) / 2.0;
        // Look at the pointer when it's near (a few body-widths away).
        let look_at =
            pointer.filter(|p| rect.expand(r * 5.0).contains(*p)).map(|p| ((p.x - rect.center().x) / r, (p.y - rect.center().y) / r));
        let mut live = character::Live {
            poke: m.poke_at.map(|p| (now - p) as f32).filter(|t| *t < 3.0),
            boing: m.prev.map(|(_, _, at)| (now - at) as f32).filter(|t| *t < 2.0),
            look_at,
            hover: m.hover,
            from: m.prev.and_then(|(st, since, at)| {
                let mix = ((now - at) / BLEND) as f32;
                (mix < 1.0).then_some((st, (now - since) as f32, mix))
            }),
            held: self.held == Some(seed),
        };
        if live.boing.is_none() && live.from.is_none() {
            m.prev = None;
        }
        if live.held {
            live.look_at = None;
        }
        // Forget characters that left the screen a while ago.
        if self.mem.len() > 400 {
            self.mem.retain(|_, m| now - m.seen < 30.0);
        }
        let since = self.mem.get(&key).map(|m| m.since).unwrap_or(now);
        ((now - since) as f32, live)
    }
}

fn c32(c: Rgba) -> Color32 {
    Color32::from_rgba_unmultiplied(c.0, c.1, c.2, c.3)
}

fn is_convex(pts: &[Pos2]) -> bool {
    let n = pts.len();
    if n < 4 {
        return true;
    }
    let mut sign = 0.0f32;
    for i in 0..n {
        let (a, b, c) = (pts[i], pts[(i + 1) % n], pts[(i + 2) % n]);
        let z = (b - a).x * (c - b).y - (b - a).y * (c - b).x;
        if z.abs() > 1e-4 {
            if sign == 0.0 {
                sign = z.signum();
            } else if z.signum() != sign {
                return false;
            }
        }
    }
    true
}

/// Draw character primitives (unit space, y down) into `rect`.
pub fn paint_prims(painter: &egui::Painter, rect: Rect, prims: &[Prim]) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) / 2.0;
    let map = |(x, y): (f32, f32)| pos2(c.x + x * r, c.y + y * r);
    for p in prims {
        match p {
            Prim::Poly { pts, fill } => {
                let pts: Vec<Pos2> = pts.iter().copied().map(map).collect();
                let fill = c32(*fill);
                if is_convex(&pts) {
                    painter.add(egui::Shape::convex_polygon(pts, fill, egui::Stroke::NONE));
                } else {
                    // Star-shaped outlines: a fan from the centroid, edged for anti-aliasing.
                    let n = pts.len() as f32;
                    let centroid = pts.iter().fold(Vec2::ZERO, |s, p| s + p.to_vec2()) / n;
                    let mut mesh = Mesh::default();
                    mesh.colored_vertex(centroid.to_pos2(), fill);
                    for p in &pts {
                        mesh.colored_vertex(*p, fill);
                    }
                    let n = pts.len() as u32;
                    for i in 0..n {
                        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
                    }
                    painter.add(egui::Shape::mesh(mesh));
                    painter.add(PathShape::closed_line(pts, PathStroke::new(0.8, fill)));
                }
            }
            Prim::Ellipse { c: e, rx, ry, fill } => {
                let (rx, ry) = (rx * r, ry * r);
                if rx < 0.2 || ry < 0.2 {
                    continue;
                }
                let n = ((rx.max(ry) * 1.2) as usize).clamp(10, 48);
                let ctr = map(*e);
                let pts: Vec<Pos2> = (0..n)
                    .map(|i| {
                        let a = std::f32::consts::TAU * i as f32 / n as f32;
                        pos2(ctr.x + a.cos() * rx, ctr.y + a.sin() * ry)
                    })
                    .collect();
                painter.add(egui::Shape::convex_polygon(pts, c32(*fill), egui::Stroke::NONE));
            }
            Prim::Line { pts, width, color } => {
                let pts: Vec<Pos2> = pts.iter().copied().map(map).collect();
                painter.add(PathShape::line(pts, PathStroke::new((width * r).max(0.8), c32(*color))));
            }
        }
    }
}

/// A stable seed for an avatar (so bots don't blink in unison).
pub fn seed_of(a: &Avatar) -> u32 {
    character::seed_for(&format!("{:06x}{:?}{:?}", a.color, a.shape, a.image))
}

/// Paint `a` in `state` into `rect` (no interaction).
pub fn paint_state(ui: &Ui, rect: Rect, a: &Avatar, state: PetState, images: &mut AvatarImages, dir: &Path) {
    let seed = seed_of(a);
    let (t, live) = images.live(ui, rect, seed, state);
    let painter = ui.painter_at(rect.expand(3.0));
    // A Hermes pet spritesheet.
    if let Some(slug) = &a.pet
        && let Some((tex, cols, rows)) = images.pet(ui.ctx(), slug)
    {
        let (u0, v0, u1, v1) = pets::frame_uv(state, t, cols, rows);
        let aspect = pets::FRAME_W as f32 / pets::FRAME_H as f32;
        let h = rect.height();
        let size = if rect.width() / h > aspect { vec2(h * aspect, h) } else { vec2(rect.width(), rect.width() / aspect) };
        // Pokes, boings and dangling squish the sprite too (anchored at its feet).
        let po = character::pose_live(state, t, seed, &character::Live { look_at: None, from: None, ..live });
        let squish = vec2(po.sx.min(1.15) / 1.0, po.sy.min(1.15));
        let size = vec2(size.x * squish.x, size.y * squish.y).min(rect.size());
        let r = Rect::from_min_size(pos2(rect.center().x - size.x / 2.0, rect.bottom() - size.y), size);
        painter.image(tex.id(), r, Rect::from_min_max(pos2(u0, v0), pos2(u1, v1)), Color32::WHITE);
        return;
    }
    // An uploaded picture: round crop, with the character's bounce.
    if let Some(name) = &a.image
        && let Some(tex) = images.get(ui.ctx(), dir, name)
    {
        let po = character::pose_live(state, t, seed, &live);
        let r0 = rect.width().min(rect.height()) / 2.0;
        // Squash anchored at the bottom, like the characters.
        let size = vec2(rect.width() * po.sx * (1.0 + po.bulge * 0.5), rect.height() * po.sy) * 0.94;
        let center = rect.center() + vec2(po.lean * r0 * 0.6, (rect.height() * 0.97 - size.y) / 2.0 - po.lift * r0 * 0.9);
        let img_rect = Rect::from_center_size(center, size);
        let tint = match state {
            PetState::Sleep => Color32::from_gray(150),
            PetState::Failed => Color32::from_rgb(255, 190, 190),
            _ => Color32::WHITE,
        };
        egui::Image::new(&tex).corner_radius(size.x.min(size.y) / 2.0).tint(tint).paint_at(ui, img_rect);
        return;
    }
    paint_prims(&painter, rect, &character::frame_live(a, state, t, seed, &live));
}

/// Paint `a` idling (message avatars, pickers).
pub fn paint(ui: &Ui, rect: Rect, a: &Avatar, images: &mut AvatarImages, dir: &Path) {
    paint_state(ui, rect, a, PetState::Idle, images, dir);
}

/// An avatar widget of `size` points in `state`; clickable.
pub fn show_state(ui: &mut Ui, a: &Avatar, size: f32, state: PetState, images: &mut AvatarImages, dir: &Path) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    paint_state(ui, rect, a, state, images, dir);
    resp
}

/// An idling avatar widget of `size` points; clickable.
pub fn show(ui: &mut Ui, a: &Avatar, size: f32, images: &mut AvatarImages, dir: &Path) -> Response {
    show_state(ui, a, size, PetState::Idle, images, dir)
}

/// Small coloured dot (status, unread).
pub fn dot(ui: &mut Ui, color: Color32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    ui.painter().circle_filled(rect.center(), size / 2.0, color);
}
