//! Hermes pets (petdex spritesheets) for bots.
//!
//! Hermes 0.19+ animates "pets": a folder with `pet.json` and a spritesheet of 192×208 frames,
//! one row per activity state, six frames per loop of 1.1 s. Current petdex/Codex sheets are
//! 8 columns × 9 rows (idle, running-right, running-left, waving, jumping, failed, waiting,
//! running, review); older ones are 9 × 8 (idle, wave, run, failed, review, jump, extra, extra).
//!
//! Crew can (a) show any such pet as a bot's picture, animated by what the bot is doing, and
//! (b) export a bot's own character as a pet into its Hermes profile, so the same character
//! animates in Hermes's CLI, TUI and desktop app.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::avatar::Avatar;
use crate::character::{self, PetState};

pub const FRAME_W: u32 = 192;
pub const FRAME_H: u32 = 208;
pub const FRAMES_PER_STATE: u32 = 6;
pub const LOOP_SECS: f32 = 1.1;

pub const CODEX_ROWS: [&str; 9] = ["idle", "running-right", "running-left", "waving", "jumping", "failed", "waiting", "running", "review"];
pub const LEGACY_ROWS: [&str; 8] = ["idle", "wave", "run", "failed", "review", "jump", "extra1", "extra2"];

fn aliases(state: PetState) -> &'static [&'static str] {
    match state {
        PetState::Idle | PetState::Sleep => &["idle"],
        PetState::Wave => &["wave", "waving"],
        PetState::Jump => &["jump", "jumping"],
        PetState::Run => &["run", "running"],
        PetState::Failed => &["failed"],
        PetState::Review => &["review"],
        PetState::Waiting => &["waiting"],
    }
}

/// Row of a state in a sheet with `rows` rows (falls back to idle, like Hermes).
pub fn row_for(state: PetState, rows: u32) -> u32 {
    let names: &[&str] = if rows >= 9 { &CODEX_ROWS } else { &LEGACY_ROWS };
    for a in aliases(state) {
        if let Some(i) = names.iter().position(|n| n == a) {
            return i as u32;
        }
    }
    0
}

/// Grid size of a sheet from its pixel size.
pub fn grid(w: u32, h: u32) -> (u32, u32) {
    let cols = (w / FRAME_W).max(1);
    let rows = (h / FRAME_H).max(1);
    (cols, rows)
}

/// UV rectangle (u0, v0, u1, v1) of the frame to show for `state` at time `t`.
pub fn frame_uv(state: PetState, t: f32, cols: u32, rows: u32) -> (f32, f32, f32, f32) {
    let used = FRAMES_PER_STATE.min(cols);
    let col = (((t / LOOP_SECS).rem_euclid(1.0) * used as f32) as u32).min(used - 1);
    let row = row_for(state, rows).min(rows - 1);
    let (cw, rh) = (1.0 / cols as f32, 1.0 / rows as f32);
    (col as f32 * cw, row as f32 * rh, (col + 1) as f32 * cw, (row + 1) as f32 * rh)
}

#[derive(Debug, Clone, PartialEq)]
pub struct PetInfo {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
    pub spritesheet: PathBuf,
}

fn safe_slug(s: &str) -> String {
    let s: String =
        s.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' }).collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() || s == "." || s == ".." { "pet".into() } else { s }
}

/// Read a pet folder (`pet.json` + spritesheet), the way Hermes resolves it.
pub fn load(dir: &Path) -> Option<PetInfo> {
    if !dir.is_dir() {
        return None;
    }
    let meta: Value = std::fs::read_to_string(dir.join("pet.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let declared = meta.get("spritesheetPath").and_then(Value::as_str).unwrap_or("").trim();
    let mut sheet = None;
    if !declared.is_empty() && !declared.contains("..") && dir.join(declared).is_file() {
        sheet = Some(dir.join(declared));
    }
    if sheet.is_none() {
        sheet = ["spritesheet.webp", "spritesheet.png", "sprite.webp", "sprite.png"].iter().map(|n| dir.join(n)).find(|p| p.is_file());
    }
    let slug = dir.file_name()?.to_string_lossy().to_string();
    Some(PetInfo {
        name: meta.get("displayName").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(&slug).to_string(),
        description: meta.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
        slug,
        dir: dir.to_path_buf(),
        spritesheet: sheet?,
    })
}

/// Pets in a `pets/` folder.
pub fn list(pets_dir: &Path) -> Vec<PetInfo> {
    let mut v: Vec<PetInfo> =
        std::fs::read_dir(pets_dir).map(|rd| rd.flatten().filter_map(|e| load(&e.path())).collect()).unwrap_or_default();
    v.sort_by_key(|a| a.name.to_lowercase());
    v
}

/// Pets installed in a HERMES_HOME (root and every profile), e.g. with `hermes pets install`.
pub fn hermes_pets(home: &Path) -> Vec<PetInfo> {
    let mut v = list(&home.join("pets"));
    if let Ok(rd) = std::fs::read_dir(home.join("profiles")) {
        for e in rd.flatten() {
            v.extend(list(&e.path().join("pets")));
        }
    }
    v.sort_by(|a, b| a.slug.cmp(&b.slug));
    v.dedup_by(|a, b| a.slug == b.slug);
    v
}

/// Copy a pet (a pet folder, or a bare spritesheet image) into Crew's pets folder.
pub fn import(src: &Path, crew_pets: &Path) -> Result<String> {
    let (info, bare_sheet) = if src.is_dir() {
        (load(src).with_context(|| format!("{} has no spritesheet", src.display()))?, false)
    } else if src.is_file() {
        let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "pet".into());
        (
            PetInfo {
                slug: safe_slug(&stem),
                name: stem,
                description: String::new(),
                dir: src.parent().unwrap_or(Path::new(".")).to_path_buf(),
                spritesheet: src.to_path_buf(),
            },
            true,
        )
    } else {
        bail!("{} doesn't exist", src.display());
    };
    let img = image::image_dimensions(&info.spritesheet)
        .with_context(|| format!("{} isn't an image Crew can read", info.spritesheet.display()))?;
    if img.0 < FRAME_W || img.1 < FRAME_H {
        bail!("{}×{} is too small for a pet spritesheet ({FRAME_W}×{FRAME_H} frames)", img.0, img.1);
    }
    let slug = safe_slug(&info.slug);
    let dest = crew_pets.join(&slug);
    std::fs::create_dir_all(&dest)?;
    let ext = info.spritesheet.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "png".into());
    let sheet_name = format!("spritesheet.{ext}");
    std::fs::copy(&info.spritesheet, dest.join(&sheet_name))?;
    let meta = json!({"id": slug, "displayName": info.name, "description": info.description, "spritesheetPath": sheet_name, "importedFrom": if bare_sheet { "image" } else { "pet" }});
    std::fs::write(dest.join("pet.json"), serde_json::to_string_pretty(&meta)?)?;
    Ok(slug)
}

/// Render a character as a petdex sheet (8 columns × 9 rows of 192×208, RGBA).
pub fn render_sheet(a: &Avatar, seed: u32, frame_w: u32, frame_h: u32) -> image::RgbaImage {
    let cols = 8;
    let mut sheet = image::RgbaImage::new(frame_w * cols, frame_h * CODEX_ROWS.len() as u32);
    for (row, name) in CODEX_ROWS.iter().enumerate() {
        let (state, mirror) = match *name {
            "idle" => (PetState::Idle, false),
            "running-right" | "running" => (PetState::Run, false),
            "running-left" => (PetState::Run, true),
            "waving" => (PetState::Wave, false),
            "jumping" => (PetState::Jump, false),
            "failed" => (PetState::Failed, false),
            "waiting" => (PetState::Waiting, false),
            _ => (PetState::Review, false),
        };
        for col in 0..cols {
            // Six frames span one loop of the character's own animation; the spare columns repeat.
            let f = col % FRAMES_PER_STATE;
            let t =
                f as f32 / FRAMES_PER_STATE as f32 * character::loop_period(state, seed) + if state == PetState::Idle { 10.0 } else { 0.0 };
            let mut prims = character::frame(a, state, t, seed);
            if mirror {
                for p in &mut prims {
                    match p {
                        character::Prim::Poly { pts, .. } | character::Prim::Line { pts, .. } => pts.iter_mut().for_each(|q| q.0 = -q.0),
                        character::Prim::Ellipse { c, .. } => c.0 = -c.0,
                    }
                }
            }
            let px = character::rasterize(&prims, frame_w, frame_h);
            let img = image::RgbaImage::from_raw(frame_w, frame_h, px).expect("frame size");
            image::imageops::overlay(&mut sheet, &img, (col * frame_w) as i64, (row as u32 * frame_h) as i64);
        }
    }
    sheet
}

/// Write a bot's character as a Hermes pet folder (`pet.json` + `spritesheet.png`).
pub fn export(a: &Avatar, seed: u32, slug: &str, name: &str, description: &str, dest_pets: &Path) -> Result<PathBuf> {
    let dir = dest_pets.join(safe_slug(slug));
    std::fs::create_dir_all(&dir)?;
    let sheet = render_sheet(a, seed, FRAME_W, FRAME_H);
    sheet.save(dir.join("spritesheet.png")).context("writing the spritesheet")?;
    let meta = json!({"id": safe_slug(slug), "displayName": name, "description": description, "spritesheetPath": "spritesheet.png", "createdBy": "crew"});
    std::fs::write(dir.join("pet.json"), serde_json::to_string_pretty(&meta)?)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_follow_hermes_taxonomy() {
        assert_eq!(row_for(PetState::Idle, 9), 0);
        assert_eq!(row_for(PetState::Wave, 9), 3);
        assert_eq!(row_for(PetState::Jump, 9), 4);
        assert_eq!(row_for(PetState::Failed, 9), 5);
        assert_eq!(row_for(PetState::Waiting, 9), 6);
        assert_eq!(row_for(PetState::Run, 9), 7);
        assert_eq!(row_for(PetState::Review, 9), 8);
        // Legacy 8-row sheets
        assert_eq!(row_for(PetState::Wave, 8), 1);
        assert_eq!(row_for(PetState::Run, 8), 2);
        assert_eq!(row_for(PetState::Review, 8), 4);
        assert_eq!(row_for(PetState::Waiting, 8), 0, "no waiting row: idle");
        assert_eq!(row_for(PetState::Sleep, 9), 0);
        assert_eq!(grid(1536, 1872), (8, 9));
        assert_eq!(grid(1728, 1664), (9, 8));
    }

    #[test]
    fn frames_step_through_six_columns() {
        let cols: Vec<f32> = (0..12).map(|i| frame_uv(PetState::Run, i as f32 * LOOP_SECS / 12.0, 8, 9).0).collect();
        assert_eq!(cols[0], 0.0);
        assert!((cols[11] - 5.0 / 8.0).abs() < 1e-6, "last frame is column 5 of 8");
        let (_, v0, _, v1) = frame_uv(PetState::Review, 0.0, 8, 9);
        assert!((v0 - 8.0 / 9.0).abs() < 1e-6 && (v1 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn export_import_and_discover() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("hermes");
        let pets = home.join("profiles/ledger/pets");
        let a = Avatar::default();
        // Small frames keep the debug-mode test fast; geometry is the same.
        let sheet = render_sheet(&a, 1, 48, 52);
        assert_eq!(sheet.dimensions(), (48 * 8, 52 * 9));
        // Different rows show different poses.
        let row = |r: u32| image::imageops::crop_imm(&sheet, 0, r * 52, 48, 52).to_image().into_raw();
        assert_ne!(row(0), row(6), "idle and waiting differ");
        assert_ne!(row(1), row(2), "running-left is mirrored");
        // A full-size export Hermes can load.
        let out = export(&a, 1, "crew-ledger", "Ledger", "Receipts", &pets).unwrap();
        let info = load(&out).unwrap();
        assert_eq!(info.name, "Ledger");
        assert_eq!(image::image_dimensions(&info.spritesheet).unwrap(), (1536, 1872));
        let meta: Value = serde_json::from_str(&std::fs::read_to_string(out.join("pet.json")).unwrap()).unwrap();
        assert_eq!(meta["spritesheetPath"], "spritesheet.png");
        assert_eq!(hermes_pets(&home).len(), 1);
        // Import into Crew, from the folder and from a bare sheet.
        let crew_pets = dir.path().join("crew-pets");
        assert_eq!(import(&out, &crew_pets).unwrap(), "crew-ledger");
        let bare = dir.path().join("My Blob.png");
        sheet.save(&bare).unwrap();
        assert_eq!(import(&bare, &crew_pets).unwrap(), "my-blob");
        assert_eq!(list(&crew_pets).len(), 2);
        let tiny = dir.path().join("tiny.png");
        image::RgbaImage::new(10, 10).save(&tiny).unwrap();
        assert!(import(&tiny, &crew_pets).is_err());
        assert!(import(&dir.path().join("missing"), &crew_pets).is_err());
    }
}
