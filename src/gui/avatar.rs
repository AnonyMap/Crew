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

#[derive(Default)]
pub struct AvatarImages {
    cache: HashMap<String, Option<TextureHandle>>,
    pets: HashMap<String, Option<(TextureHandle, u32, u32)>>,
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

    pub fn forget(&mut self, name: &str) {
        self.cache.remove(name);
        self.pets.remove(name);
    }

    fn time(&self, ui: &Ui) -> f32 {
        if self.animate { ui.input(|i| i.time) as f32 } else { 0.0 }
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
    let t = images.time(ui);
    let seed = seed_of(a);
    let painter = ui.painter_at(rect.expand(3.0));
    // A Hermes pet spritesheet.
    if let Some(slug) = &a.pet
        && let Some((tex, cols, rows)) = images.pet(ui.ctx(), slug)
    {
        let (u0, v0, u1, v1) = pets::frame_uv(state, t, cols, rows);
        let aspect = pets::FRAME_W as f32 / pets::FRAME_H as f32;
        let h = rect.height();
        let size = if rect.width() / h > aspect { vec2(h * aspect, h) } else { vec2(rect.width(), rect.width() / aspect) };
        let r = Rect::from_center_size(rect.center(), size);
        painter.image(tex.id(), r, Rect::from_min_max(pos2(u0, v0), pos2(u1, v1)), Color32::WHITE);
        return;
    }
    // An uploaded picture: round crop, with the character's bounce.
    if let Some(name) = &a.image
        && let Some(tex) = images.get(ui.ctx(), dir, name)
    {
        let po = character::pose(state, t, seed);
        let r0 = rect.width().min(rect.height()) / 2.0;
        let size = vec2(rect.width() * po.sx, rect.height() * po.sy) * 0.94;
        let center = rect.center() + vec2(0.0, (rect.height() - size.y) / 2.0 - po.lift * r0 * 0.9);
        let img_rect = Rect::from_center_size(center, size);
        let tint = match state {
            PetState::Sleep => Color32::from_gray(150),
            PetState::Failed => Color32::from_rgb(255, 190, 190),
            _ => Color32::WHITE,
        };
        egui::Image::new(&tex).corner_radius(size.x.min(size.y) / 2.0).tint(tint).paint_at(ui, img_rect);
        return;
    }
    paint_prims(&painter, rect, &character::frame(a, state, t, seed));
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
