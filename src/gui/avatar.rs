//! Painting bot avatars: the shape + colour characters (vector, any size) or an uploaded image.

use std::collections::HashMap;
use std::path::Path;

use egui::epaint::{Mesh, PathShape, PathStroke};
use egui::{Color32, Pos2, Rect, Response, Sense, Stroke, TextureHandle, Ui, Vec2, pos2, vec2};

use crate::avatar::{Avatar, Shape};

use super::theme::rgb;

#[derive(Default)]
pub struct AvatarImages {
    cache: HashMap<String, Option<TextureHandle>>,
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
    pub fn forget(&mut self, name: &str) {
        self.cache.remove(name);
    }
}

fn darker(c: Color32, f: f32) -> Color32 {
    Color32::from_rgb((c.r() as f32 * f) as u8, (c.g() as f32 * f) as u8, (c.b() as f32 * f) as u8)
}

/// Paint `a` into `rect` (no interaction).
pub fn paint(ui: &Ui, rect: Rect, a: &Avatar, images: &mut AvatarImages, dir: &Path) {
    let painter = ui.painter_at(rect.expand(2.0));
    let c = rect.center();
    let r = rect.width().min(rect.height()) / 2.0;
    if let Some(name) = &a.image
        && let Some(tex) = images.get(ui.ctx(), dir, name)
    {
        let img = egui::Image::new(&tex).corner_radius(r).fit_to_exact_size(rect.size());
        img.paint_at(ui, rect);
        return;
    }
    let fill = rgb(a.color);
    let pts: Vec<Pos2> = a.shape.outline().into_iter().map(|(x, y)| pos2(c.x + x * r * 0.96, c.y + y * r * 0.96)).collect();
    let convex = !matches!(a.shape, Shape::Star | Shape::Cloud | Shape::Shield);
    if convex {
        painter.add(egui::Shape::convex_polygon(pts.clone(), fill, Stroke::NONE));
    } else {
        // Star-shaped outlines: triangle fan from the centre.
        let mut mesh = Mesh::default();
        mesh.colored_vertex(c, fill);
        for p in &pts {
            mesh.colored_vertex(*p, fill);
        }
        let n = pts.len() as u32;
        for i in 0..n {
            mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
        }
        painter.add(egui::Shape::mesh(mesh));
    }
    painter.add(PathShape::closed_line(pts, PathStroke::new((r * 0.05).max(1.0), darker(fill, 0.8))));
    if a.face {
        let ink = Color32::from_rgb(0x1b, 0x1d, 0x22);
        let eye_y = c.y - r * 0.08;
        let eye_dx = r * 0.3;
        let eye_r = (r * 0.11).max(1.2);
        painter.circle_filled(pos2(c.x - eye_dx, eye_y), eye_r, ink);
        painter.circle_filled(pos2(c.x + eye_dx, eye_y), eye_r, ink);
        if r >= 9.0 {
            // A small smile.
            let mut smile = vec![];
            for i in 0..=8 {
                let t = std::f32::consts::PI * (0.2 + 0.6 * i as f32 / 8.0);
                smile.push(pos2(c.x + t.cos() * r * 0.26, c.y + r * 0.16 + t.sin() * r * 0.14));
            }
            painter.add(PathShape::line(smile, PathStroke::new((r * 0.07).max(1.0), ink)));
            // Highlight.
            painter.circle_filled(pos2(c.x - eye_dx + eye_r * 0.35, eye_y - eye_r * 0.35), eye_r * 0.35, Color32::from_white_alpha(200));
            painter.circle_filled(pos2(c.x + eye_dx + eye_r * 0.35, eye_y - eye_r * 0.35), eye_r * 0.35, Color32::from_white_alpha(200));
        }
    }
}

/// An avatar widget of `size` points; clickable.
pub fn show(ui: &mut Ui, a: &Avatar, size: f32, images: &mut AvatarImages, dir: &Path) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    paint(ui, rect, a, images, dir);
    resp
}

/// Small coloured dot (status, unread).
pub fn dot(ui: &mut Ui, color: Color32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    ui.painter().circle_filled(rect.center(), size / 2.0, color);
}
