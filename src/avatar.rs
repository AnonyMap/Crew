//! Bot pictures. Grok Bot gives each Bot a little character built from a shape and a colour, or an
//! uploaded image. Crew's are drawn procedurally from the same two choices (plus an optional face)
//! so they are small, original and resolution independent. A full "cute bot" character system
//! (animated sprites, e.g. Hermes's petdex pets) can slot in later behind `AvatarStyle`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    #[default]
    Circle,
    Squircle,
    Hexagon,
    Diamond,
    Star,
    Cloud,
    Triangle,
    Shield,
}

pub const SHAPES: [Shape; 8] =
    [Shape::Circle, Shape::Squircle, Shape::Hexagon, Shape::Diamond, Shape::Star, Shape::Cloud, Shape::Triangle, Shape::Shield];

impl Shape {
    pub fn label(self) -> &'static str {
        match self {
            Shape::Circle => "Circle",
            Shape::Squircle => "Squircle",
            Shape::Hexagon => "Hexagon",
            Shape::Diamond => "Diamond",
            Shape::Star => "Star",
            Shape::Cloud => "Cloud",
            Shape::Triangle => "Triangle",
            Shape::Shield => "Shield",
        }
    }

    /// Outline as points on a unit square centred at (0,0), radius ≈ 1. Convex except Star/Cloud,
    /// which painters triangulate as a fan from the centre (fine for star-shaped polygons).
    pub fn outline(self) -> Vec<(f32, f32)> {
        use std::f32::consts::{FRAC_PI_2, TAU};
        let ring = |n: usize, r: f32, rot: f32| -> Vec<(f32, f32)> {
            (0..n)
                .map(|i| {
                    let a = rot + TAU * i as f32 / n as f32;
                    (r * a.cos(), r * a.sin())
                })
                .collect()
        };
        match self {
            Shape::Circle => ring(48, 1.0, 0.0),
            Shape::Hexagon => ring(6, 1.0, 0.0),
            Shape::Diamond => vec![(0.0, -1.0), (0.85, 0.0), (0.0, 1.0), (-0.85, 0.0)],
            Shape::Triangle => vec![(0.0, -0.95), (1.0, 0.8), (-1.0, 0.8)],
            Shape::Squircle => (0..64)
                .map(|i| {
                    let a = TAU * i as f32 / 64.0;
                    let (c, s) = (a.cos(), a.sin());
                    // superellipse n=4
                    (c.signum() * c.abs().sqrt() * 0.95, s.signum() * s.abs().sqrt() * 0.95)
                })
                .collect(),
            Shape::Star => (0..10)
                .map(|i| {
                    let r = if i % 2 == 0 { 1.0 } else { 0.55 };
                    let a = -FRAC_PI_2 + TAU * i as f32 / 10.0;
                    (r * a.cos(), r * a.sin())
                })
                .collect(),
            Shape::Cloud => (0..72)
                .map(|i| {
                    let a = TAU * i as f32 / 72.0;
                    let r = 0.86 + 0.12 * (5.0 * a).cos().abs();
                    (r * a.cos(), r * a.sin())
                })
                .collect(),
            Shape::Shield => {
                let mut v = vec![(-0.85, -0.85), (0.85, -0.85), (0.85, 0.1)];
                for i in 1..12 {
                    let t = i as f32 / 12.0;
                    let a = t * std::f32::consts::PI;
                    v.push((0.85 * a.cos(), 0.1 + 0.9 * a.sin()));
                }
                v.push((-0.85, 0.1));
                v
            }
        }
    }
}

/// A small palette of friendly colours (RGB).
pub const COLORS: [u32; 12] =
    [0x5ec8d8, 0x7c9cff, 0xb48cff, 0xff7eb6, 0xff8a65, 0xffc857, 0x9be564, 0x4fd1a5, 0x56b4f0, 0xe0e0e0, 0xa0826d, 0x8e99a8];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Avatar {
    pub shape: Shape,
    pub color: u32,
    /// Draw two eyes and a smile on the shape.
    pub face: bool,
    /// File name under the avatars folder for an uploaded picture (takes precedence).
    pub image: Option<String>,
    /// A Hermes/petdex pet (slug under Crew's pets folder), animated by what the bot is doing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pet: Option<String>,
    /// Also install this character as the bot's pet in its Hermes profile.
    #[serde(default)]
    pub hermes_pet: bool,
}

impl Default for Avatar {
    fn default() -> Self {
        Self { shape: Shape::Circle, color: COLORS[0], face: true, image: None, pet: None, hermes_pet: false }
    }
}

impl Avatar {
    /// A deterministic pick for a new bot, so a roster doesn't come out all the same.
    pub fn for_name(name: &str) -> Self {
        let h = name.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
        Self {
            shape: SHAPES[(h as usize) % SHAPES.len()],
            color: COLORS[((h >> 8) as usize) % COLORS.len()],
            face: true,
            ..Self::default()
        }
    }
    pub fn rgb(&self) -> (u8, u8, u8) {
        (((self.color >> 16) & 0xff) as u8, ((self.color >> 8) & 0xff) as u8, (self.color & 0xff) as u8)
    }
}

/// Rasterise an avatar into RGBA (used for exports and the window icon; the GUI paints vectors).
pub fn rasterize(a: &Avatar, size: u32) -> Vec<u8> {
    let pts = a.shape.outline();
    let (r, g, b) = a.rgb();
    let mut out = vec![0u8; (size * size * 4) as usize];
    let s = size as f32;
    for y in 0..size {
        for x in 0..size {
            let px = (x as f32 + 0.5) / s * 2.2 - 1.1;
            let py = (y as f32 + 0.5) / s * 2.2 - 1.1;
            if point_in_poly(px, py, &pts) {
                let i = ((y * size + x) * 4) as usize;
                out[i..i + 4].copy_from_slice(&[r, g, b, 255]);
                if a.face {
                    let eye = |ex: f32| ((px - ex).powi(2) + (py + 0.12).powi(2)).sqrt() < 0.11;
                    if eye(-0.3) || eye(0.3) {
                        out[i..i + 4].copy_from_slice(&[25, 28, 34, 255]);
                    }
                }
            }
        }
    }
    out
}

fn point_in_poly(x: f32, y: f32, pts: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let n = pts.len();
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = pts[i];
        let (xj, yj) = pts[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shape_has_an_outline_that_contains_the_centre() {
        for s in SHAPES {
            let o = s.outline();
            assert!(o.len() >= 3, "{s:?}");
            assert!(point_in_poly(0.0, 0.05, &o), "{s:?}");
            assert!(!point_in_poly(1.09, 1.09, &o), "{s:?}");
        }
    }

    #[test]
    fn deterministic_defaults_and_raster() {
        assert_eq!(Avatar::for_name("Expenses"), Avatar::for_name("Expenses"));
        let px = rasterize(&Avatar::default(), 32);
        assert_eq!(px.len(), 32 * 32 * 4);
        let centre = ((16 * 32 + 16) * 4) as usize;
        assert_eq!(px[centre + 3], 255);
        assert_eq!(px[3], 0, "corner is transparent");
    }
}
