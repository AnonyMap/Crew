//! Dialogs (new bot, new group, avatar editor, renames, confirmations), the Ctrl+K search
//! palette, and first-run onboarding.

use egui::{RichText, Ui, vec2};

use super::{CrewApp, Tab, View, avatar, theme};
use crate::avatar::{Avatar, COLORS, SHAPES};
use crate::config::{BackendMode, Config, PRESETS};
use crate::store::{BotId, ChatId};
use crate::templates::BotTemplate;

#[derive(Clone, Debug, Default)]
pub struct NewBotDraft {
    pub name: String,
    pub label: String,
    pub description: String,
    pub avatar: Avatar,
    pub primary: bool,
    pub routines: Vec<crate::templates::RoutineTemplate>,
    /// Role and manager; None picks the defaults (reports to the Chief of Staff).
    pub role: Option<crate::org::Role>,
    pub reports_to: Option<BotId>,
}

impl NewBotDraft {
    pub fn from_template(t: &BotTemplate, primary: bool) -> Self {
        Self {
            name: t.name.clone(),
            label: t.label.clone(),
            description: t.description.clone(),
            avatar: t.avatar.clone(),
            primary,
            routines: t.routines.clone(),
            role: None,
            reports_to: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GroupDraft {
    pub title: String,
    pub members: Vec<BotId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum AvatarTab {
    #[default]
    Bot,
    /// A Hermes pet (petdex spritesheet).
    Pet,
    Upload,
}

#[derive(Clone, Debug, Default)]
pub struct AvatarDraft {
    pub tab: AvatarTab,
    pub avatar: Avatar,
    pub path: String,
    /// Which animation the preview plays.
    pub preview: crate::character::PetState,
    /// The pet picked on the Pet tab.
    pub pet: Option<String>,
    pub pet_path: String,
}

impl AvatarDraft {
    pub fn from(a: &Avatar) -> Self {
        Self {
            tab: if a.pet.is_some() { AvatarTab::Pet } else { AvatarTab::Bot },
            avatar: Avatar { image: None, pet: None, ..a.clone() },
            path: String::new(),
            preview: crate::character::PetState::Idle,
            pet: a.pet.clone(),
            pet_path: String::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Confirm {
    DeleteBot(BotId, String),
    DeleteGroup(ChatId, String),
    Reset(ChatId),
}

#[derive(Clone, Debug)]
pub enum Dialog {
    NewBot(NewBotDraft),
    NewGroup(GroupDraft),
    Avatar(BotId, AvatarDraft),
    RenameBot(BotId, String),
    RenameGroup(ChatId, String),
    NewSection(BotId, String),
    Members(ChatId, Vec<BotId>),
    ChoosePrimary(Option<BotId>),
    ImportTemplate(String),
    Confirm(Confirm),
    /// A Hermes session's transcript (title, lines once loaded).
    Transcript(String, Option<Result<Vec<(String, String)>, String>>),
}

#[derive(Default)]
pub struct PaletteState {
    pub query: String,
    pub selected: usize,
}

#[derive(Clone)]
enum PalAction {
    Bot(BotId),
    Chat(ChatId),
    NewBot,
    NewGroup,
    Settings(Tab),
    ToggleTheme,
    CheckIn,
}

pub struct Onboarding {
    pub step: usize,
    pub backend: BackendMode,
    pub existing_url: String,
    pub existing_key: String,
    pub existing_home: String,
    pub hermes_bin: String,
    pub preset: usize,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub user_name: String,
    pub add: Vec<bool>,
    pub test: Option<Result<String, String>>,
}

impl Onboarding {
    pub fn new(cfg: &Config) -> Self {
        let runtime = crate::hermes::launcher::detect_runtime(&cfg.container).is_some();
        let local = crate::hermes::launcher::which("hermes").is_some();
        let backend = if runtime {
            BackendMode::Container
        } else if local {
            BackendMode::LocalProcess
        } else {
            BackendMode::Existing
        };
        Self {
            step: 0,
            backend,
            existing_url: "http://127.0.0.1:8642".into(),
            existing_key: String::new(),
            existing_home: String::new(),
            hermes_bin: String::new(),
            preset: 0,
            base_url: PRESETS[0].base_url.into(),
            api_key: String::new(),
            model: PRESETS[0].model.into(),
            user_name: String::new(),
            add: vec![false; crate::templates::suggested().len()],
            test: None,
        }
    }
}

fn modal(ctx: &egui::Context, title: &str, width: f32, add: impl FnOnce(&mut Ui)) -> bool {
    let mut open = true;
    egui::Window::new(title)
        .id(egui::Id::unique(("dialog", title)))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(width)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, -40.0))
        .show(ctx, add);
    open
}

impl CrewApp {
    pub(super) fn draw_dialogs(&mut self, ui: &mut Ui) {
        let Some(mut d) = self.dialog.take() else { return };
        let p = theme::palette(self.dark());
        let ctx = ui.ctx().clone();
        let dir = self.paths.avatars();
        let mut close = false;
        let mut err: Option<String> = None;
        let open = match &mut d {
            Dialog::NewBot(nb) => modal(&ctx, "Create a bot", 520.0, |ui| {
                ui.horizontal(|ui| {
                    avatar::show(ui, &nb.avatar, 64.0, &mut self.images, &dir);
                    ui.vertical(|ui| {
                        let r = ui.add(egui::TextEdit::singleline(&mut nb.name).hint_text("Name").desired_width(300.0));
                        super::a11y_label(&r, "New bot name");
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut nb.label).hint_text("Label, e.g. Expenses (optional)").desired_width(300.0),
                        );
                        super::a11y_label(&r, "New bot label");
                    });
                });
                shape_color_picker(ui, &mut nb.avatar);
                ui.label(RichText::new("Job").strong());
                ui.label(
                    RichText::new("Write it like a job, not a personality: what it owns, its sources, what needs your approval.")
                        .small()
                        .color(p.muted),
                );
                let r = ui.add(egui::TextEdit::multiline(&mut nb.description).desired_rows(4).desired_width(f32::INFINITY));
                super::a11y_label(&r, "New bot job");
                if !nb.routines.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "Comes with {} routine(s): {}",
                            nb.routines.len(),
                            nb.routines.iter().map(|r| format!("{} ({})", r.name, r.schedule)).collect::<Vec<_>>().join(", ")
                        ))
                        .small()
                        .color(p.muted),
                    );
                }
                {
                    use crate::org::Role;
                    let role = if nb.primary { Role::Chief } else { nb.role.unwrap_or_default() };
                    let chief = self.bots.iter().find(|b| b.primary).map(|b| b.name.clone());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Role").small().color(p.muted));
                        let r = egui::ComboBox::from_id_salt("new-bot-role").selected_text(role.label()).show_ui(ui, |ui| {
                            for r in crate::org::ROLES {
                                if ui.selectable_label(role == r, r.label()).on_hover_text(r.duties()).clicked() {
                                    nb.primary = r == Role::Chief;
                                    nb.role = Some(r);
                                }
                            }
                        });
                        super::a11y_label(&r.response, "New bot role");
                        if !nb.primary && !self.bots.is_empty() {
                            ui.label(RichText::new("Reports to").small().color(p.muted));
                            let current = nb
                                .reports_to
                                .and_then(|m| self.bot(m))
                                .map(|m| m.name.clone())
                                .or(chief.clone())
                                .unwrap_or_else(|| "Nobody".into());
                            let choices: Vec<(BotId, String)> = {
                                let org = crate::org::Org::new(&self.bots);
                                org.tree().into_iter().map(|(d, b)| (b.id, format!("{}{}", "  ".repeat(d), b.name))).collect()
                            };
                            let r = egui::ComboBox::from_id_salt("new-bot-manager").selected_text(current).show_ui(ui, |ui| {
                                for (id, name) in &choices {
                                    if ui.selectable_label(nb.reports_to == Some(*id), name).clicked() {
                                        nb.reports_to = Some(*id);
                                    }
                                }
                            });
                            super::a11y_label(&r.response, "New bot manager");
                        }
                    });
                    if role == Role::Chief && chief.is_some() {
                        ui.label(
                            RichText::new(format!("{} becomes a Lead reporting to this bot.", chief.unwrap_or_default()))
                                .small()
                                .color(p.warn),
                        );
                    }
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(!nb.name.trim().is_empty(), egui::Button::new(RichText::new("Create").strong())).clicked() {
                        let t = BotTemplate {
                            kind: "crew.bot-template.v1".into(),
                            name: nb.name.clone(),
                            label: nb.label.clone(),
                            description: nb.description.clone(),
                            avatar: nb.avatar.clone(),
                            routines: nb.routines.clone(),
                        };
                        match self.engine.import_template(&t) {
                            Ok(b) => {
                                if nb.primary {
                                    let _ = self.engine.set_primary(b.id);
                                } else if nb.role.is_some() || nb.reports_to.is_some() {
                                    let mut nbot = b.clone();
                                    if let Some(r) = nb.role {
                                        nbot.role = r;
                                    }
                                    if nb.reports_to.is_some() {
                                        nbot.reports_to = nb.reports_to;
                                    }
                                    if let Err(e) = self.engine.update_bot(&nbot) {
                                        self.toast(format!("{e:#}"));
                                    }
                                }
                                self.refresh(true);
                                self.open_bot(b.id);
                                close = true;
                            }
                            Err(e) => err = Some(format!("{e:#}")),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            }),
            Dialog::NewGroup(g) => modal(&ctx, "New group chat", 460.0, |ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut g.title).hint_text("Group name (optional)").desired_width(f32::INFINITY));
                super::a11y_label(&r, "Group name");
                ui.label(RichText::new("Pick two to six bots").small().color(p.muted));
                for b in self.bots.clone() {
                    let mut on = g.members.contains(&b.id);
                    if ui
                        .checkbox(&mut on, format!("{} · {}", b.name, if b.label.is_empty() { b.summary() } else { b.label.clone() }))
                        .changed()
                    {
                        if on {
                            g.members.push(b.id);
                        } else {
                            g.members.retain(|m| *m != b.id);
                        }
                    }
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled((2..=6).contains(&g.members.len()), egui::Button::new(RichText::new("Create group").strong()))
                        .clicked()
                    {
                        let created = self.engine.store().create_group(&g.title, &g.members);
                        match created {
                            Ok(c) => {
                                self.engine.bump();
                                self.open_chat(c.id);
                                close = true;
                            }
                            Err(e) => err = Some(format!("{e:#}")),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            }),
            Dialog::Avatar(bot, ad) => modal(&ctx, "Picture", 460.0, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut ad.tab, AvatarTab::Bot, "Bot");
                    ui.selectable_value(&mut ad.tab, AvatarTab::Pet, "Hermes pet");
                    ui.selectable_value(&mut ad.tab, AvatarTab::Upload, "Upload");
                });
                match ad.tab {
                    AvatarTab::Bot => {
                        ui.vertical_centered(|ui| {
                            avatar::show_state(ui, &ad.avatar, 112.0, ad.preview, &mut self.images, &dir);
                        });
                        preview_picker(ui, &mut ad.preview);
                        shape_color_picker(ui, &mut ad.avatar);
                        ui.checkbox(&mut ad.avatar.face, "Face");
                        ui.checkbox(&mut ad.avatar.hermes_pet, "Also use it as this bot's pet in Hermes")
                            .on_hover_text("Crew renders a petdex spritesheet into the bot's Hermes profile and turns on display.pet");
                    }
                    AvatarTab::Pet => {
                        let crew_pets = crate::pets::list(&self.paths.pets());
                        let hermes_pets: Vec<crate::pets::PetInfo> = self
                            .engine
                            .config()
                            .hermes_home(&self.paths)
                            .map(|h| crate::pets::hermes_pets(&h))
                            .unwrap_or_default()
                            .into_iter()
                            .filter(|hp| !hp.slug.starts_with("crew-") && !crew_pets.iter().any(|c| c.slug == hp.slug))
                            .collect();
                        if let Some(slug) = &ad.pet {
                            let preview = Avatar { pet: Some(slug.clone()), ..ad.avatar.clone() };
                            ui.vertical_centered(|ui| {
                                avatar::show_state(ui, &preview, 112.0, ad.preview, &mut self.images, &dir);
                            });
                            preview_picker(ui, &mut ad.preview);
                        }
                        ui.label(RichText::new("Your pets").strong());
                        if crew_pets.is_empty() {
                            ui.label(RichText::new("None yet. Import one from Hermes or a petdex folder below.").small().color(p.muted));
                        }
                        ui.horizontal_wrapped(|ui| {
                            for pet in &crew_pets {
                                let a = Avatar { pet: Some(pet.slug.clone()), ..ad.avatar.clone() };
                                let sel = ad.pet.as_deref() == Some(pet.slug.as_str());
                                ui.vertical(|ui| {
                                    let r = avatar::show_state(ui, &a, 56.0, crate::character::PetState::Idle, &mut self.images, &dir);
                                    if sel {
                                        ui.painter().rect_stroke(
                                            r.rect.expand(2.0),
                                            8.0,
                                            egui::Stroke::new(2.0, p.accent),
                                            egui::StrokeKind::Outside,
                                        );
                                    }
                                    if r.on_hover_text(&pet.description).clicked() {
                                        ad.pet = Some(pet.slug.clone());
                                    }
                                    ui.label(RichText::new(&pet.name).small());
                                });
                            }
                        });
                        if !hermes_pets.is_empty() {
                            ui.add_space(6.0);
                            ui.label(RichText::new("In your Hermes home").strong());
                            for hp in &hermes_pets {
                                ui.horizontal(|ui| {
                                    ui.label(&hp.name);
                                    if ui.small_button(format!("Import {}", hp.name)).clicked() {
                                        match crate::pets::import(&hp.dir, &self.paths.pets()) {
                                            Ok(slug) => ad.pet = Some(slug),
                                            Err(e) => err = Some(format!("{e:#}")),
                                        }
                                    }
                                });
                            }
                        }
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Import a petdex pet: a folder with pet.json and a spritesheet, or a spritesheet image (192×208 frames).",
                            )
                            .small()
                            .color(p.muted),
                        );
                        ui.horizontal(|ui| {
                            let r = ui.add(egui::TextEdit::singleline(&mut ad.pet_path).hint_text("/path/to/pet").desired_width(300.0));
                            super::a11y_label(&r, "Pet folder");
                            if ui.add_enabled(!ad.pet_path.trim().is_empty(), egui::Button::new("Import")).clicked() {
                                match crate::pets::import(&crate::config::expand_path(&ad.pet_path), &self.paths.pets()) {
                                    Ok(slug) => {
                                        self.images.forget(&slug);
                                        ad.pet = Some(slug);
                                        ad.pet_path.clear();
                                    }
                                    Err(e) => err = Some(format!("{e:#}")),
                                }
                            }
                        });
                    }
                    AvatarTab::Upload => {
                        ui.label(
                            RichText::new("An image file of yours (PNG, JPEG, WebP, GIF, BMP; up to 25 MB). Paste or drop its path.")
                                .small()
                                .color(p.muted),
                        );
                        let r =
                            ui.add(egui::TextEdit::singleline(&mut ad.path).hint_text("/path/to/picture.png").desired_width(f32::INFINITY));
                        super::a11y_label(&r, "Picture file");
                    }
                }
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Set avatar").strong()).clicked() {
                        match self.set_avatar(*bot, ad) {
                            Ok(()) => close = true,
                            Err(e) => err = Some(format!("{e:#}")),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            }),
            Dialog::RenameBot(id, name) => modal(&ctx, "Rename bot", 380.0, |ui| {
                let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                super::a11y_label(&r, "Rename to");
                r.request_focus();
                if ui.button("Save").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    if let Some(mut b) = self.bot(*id).cloned() {
                        b.name = name.trim().to_string();
                        if let Err(e) = self.engine.update_bot(&b) {
                            err = Some(format!("{e:#}"));
                        }
                    }
                    close = err.is_none();
                }
            }),
            Dialog::RenameGroup(id, name) => modal(&ctx, "Rename group", 380.0, |ui| {
                let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                super::a11y_label(&r, "Rename to");
                if ui.button("Save").clicked() {
                    let _ = self.engine.store().rename_chat(*id, name);
                    self.engine.bump();
                    close = true;
                }
            }),
            Dialog::NewSection(id, name) => modal(&ctx, "Move to new section", 380.0, |ui| {
                ui.label(RichText::new("Group bots by project, client or business.").small().color(p.muted));
                let r = ui.add(egui::TextEdit::singleline(name).hint_text("Section name").desired_width(f32::INFINITY));
                super::a11y_label(&r, "Section name");
                if ui.add_enabled(!name.trim().is_empty(), egui::Button::new("Move")).clicked()
                    && let Some(mut b) = self.bot(*id).cloned()
                {
                    b.section = name.trim().to_string();
                    let _ = self.engine.update_bot(&b);
                    close = true;
                }
            }),
            Dialog::Transcript(title, lines) => modal(&ctx, "Hermes session", 620.0, |ui| {
                ui.label(RichText::new(title.as_str()).strong());
                egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| match lines {
                    None => {
                        ui.label(RichText::new("Loading…").color(p.muted));
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e.as_str()).color(p.danger));
                    }
                    Some(Ok(v)) => {
                        if v.is_empty() {
                            ui.label(RichText::new("No messages.").color(p.muted));
                        }
                        for (role, text) in v {
                            let (who, color) = match role.as_str() {
                                "user" => ("Person", p.accent),
                                "assistant" => ("Bot", p.text),
                                _ => ("Tool", p.muted),
                            };
                            ui.label(RichText::new(who).small().strong().color(color));
                            ui.add(
                                egui::Label::new(RichText::new(text.as_str()).color(if role == "tool" { p.muted } else { p.text })).wrap(),
                            );
                            ui.add_space(6.0);
                        }
                    }
                });
                if ui.button("Close").clicked() {
                    close = true;
                }
            }),
            Dialog::Members(chat, members) => modal(&ctx, "Group members", 420.0, |ui| {
                for b in self.bots.clone() {
                    let mut on = members.contains(&b.id);
                    if ui.checkbox(&mut on, &b.name).changed() {
                        if on {
                            members.push(b.id);
                        } else {
                            members.retain(|m| *m != b.id);
                        }
                    }
                }
                if ui.add_enabled((2..=6).contains(&members.len()), egui::Button::new("Save")).clicked() {
                    match self.engine.store().set_group_members(*chat, members) {
                        Ok(()) => {
                            self.engine.bump();
                            close = true;
                        }
                        Err(e) => err = Some(format!("{e:#}")),
                    }
                }
            }),
            Dialog::ChoosePrimary(sel) => modal(&ctx, "Choose your primary bot", 420.0, |ui| {
                ui.label(RichText::new("It checks in on its own and coordinates the others.").small().color(p.muted));
                for b in self.bots.clone() {
                    ui.radio_value(sel, Some(b.id), &b.name);
                }
                if ui.add_enabled(sel.is_some(), egui::Button::new("Confirm")).clicked()
                    && let Some(id) = sel
                {
                    let _ = self.engine.set_primary(*id);
                    close = true;
                }
            }),
            Dialog::ImportTemplate(path) => modal(&ctx, "Import a bot template", 460.0, |ui| {
                ui.label(
                    RichText::new("A template brings a bot's identity, job and routines, never its chats, memory or logins.")
                        .small()
                        .color(p.muted),
                );
                let r = ui.add(egui::TextEdit::singleline(path).hint_text("/path/to/template.json").desired_width(f32::INFINITY));
                super::a11y_label(&r, "Template file");
                if ui.button("Import").clicked() {
                    let res = std::fs::read_to_string(crate::config::expand_path(path))
                        .map_err(anyhow::Error::from)
                        .and_then(|s| BotTemplate::from_json(&s))
                        .and_then(|t| self.engine.import_template(&t));
                    match res {
                        Ok(b) => {
                            self.open_bot(b.id);
                            close = true;
                        }
                        Err(e) => err = Some(format!("{e:#}")),
                    }
                }
            }),
            Dialog::Confirm(c) => {
                let (title, body, button) = match c {
                    Confirm::DeleteBot(id, n) => {
                        let team = {
                            let org = crate::org::Org::new(&self.bots);
                            let reports = org.reports(*id).len();
                            let chief = org.get(*id).is_some_and(|b| b.primary);
                            match (chief, reports) {
                                (true, _) => " It's your Chief of Staff: pick a new one afterwards (right-click a bot › Make Chief of Staff).".to_string(),
                                (false, 0) => String::new(),
                                (false, n) => format!(" Its {n} direct report(s) move up to its manager."),
                            }
                        };
                        (
                            format!("Delete {n}?"),
                            format!("This erases its profile, conversations, memory, routines and Hermes profile folder. Files and sign-ins on the shared computer stay. This can't be undone; Hide from sidebar keeps everything instead.{team}"),
                            "Delete bot",
                        )
                    }
                    Confirm::DeleteGroup(_, n) => (format!("Delete {n}?"), "The group's messages are deleted. The bots and their own chats stay.".into(), "Delete group"),
                    Confirm::Reset(_) => ("Reset this conversation?".into(), "Clears what's sent to the bot as history and starts a new Hermes session. Memory, files, routines and settings are kept.".into(), "Reset"),
                };
                let c = c.clone();
                modal(&ctx, &title, 420.0, |ui| {
                    ui.add(egui::Label::new(RichText::new(body).color(p.muted)).wrap());
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new(button).color(p.danger)).clicked() {
                            let r = match c {
                                Confirm::DeleteBot(id, _) => self.engine.delete_bot(id).map(|_| self.view = View::Home),
                                Confirm::DeleteGroup(id, _) => self.engine.store().delete_chat(id).map(|_| {
                                    self.engine.bump();
                                    self.view = View::Home;
                                }),
                                Confirm::Reset(chat) => self.engine.reset_chat(chat),
                            };
                            if let Err(e) = r {
                                err = Some(format!("{e:#}"));
                            }
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                })
            }
        };
        if let Some(e) = err {
            self.toast(e);
        }
        if open && !close {
            self.dialog = Some(d);
        }
    }

    fn set_avatar(&mut self, bot: BotId, ad: &AvatarDraft) -> anyhow::Result<()> {
        let mut b = self.bot(bot).cloned().ok_or_else(|| anyhow::anyhow!("no such bot"))?;
        match ad.tab {
            AvatarTab::Bot => b.avatar = Avatar { image: None, pet: None, ..ad.avatar.clone() },
            AvatarTab::Pet => {
                let slug = ad.pet.clone().ok_or_else(|| anyhow::anyhow!("pick a pet first"))?;
                b.avatar = Avatar { image: None, pet: Some(slug), hermes_pet: false, ..ad.avatar.clone() };
            }
            AvatarTab::Upload => {
                let src = crate::config::expand_path(&ad.path);
                let meta = std::fs::metadata(&src).map_err(|e| anyhow::anyhow!("{}: {e}", src.display()))?;
                anyhow::ensure!(meta.len() <= 25 * 1024 * 1024, "pictures are limited to 25 MB");
                let img = image::open(&src).map_err(|e| anyhow::anyhow!("not a picture Crew can read: {e}"))?;
                // Square-crop and store a 256 px PNG copy so the original can move.
                let side = img.width().min(img.height());
                let x = (img.width() - side) / 2;
                let y = (img.height() - side) / 2;
                let sq = img.crop_imm(x, y, side, side).resize_exact(256, 256, image::imageops::FilterType::Lanczos3);
                let name = format!("{}-{}.png", b.slug, chrono::Utc::now().timestamp());
                std::fs::create_dir_all(self.paths.avatars())?;
                sq.save(self.paths.avatars().join(&name))?;
                if let Some(old) = &b.avatar.image {
                    self.images.forget(old);
                }
                b.avatar.image = Some(name);
                b.avatar.pet = None;
            }
        }
        self.engine.update_bot(&b)
    }

    pub(super) fn draw_palette(&mut self, ui: &mut Ui) {
        let Some(mut pal) = self.palette.take() else { return };
        let p = theme::palette(self.dark());
        let mut run: Option<PalAction> = None;
        let mut open = true;
        let q = pal.query.trim().to_lowercase();
        let mut items: Vec<(String, String, PalAction)> = vec![];
        for b in &self.bots {
            if q.is_empty() || b.name.to_lowercase().contains(&q) || b.slug.contains(&q) || b.label.to_lowercase().contains(&q) {
                items.push((b.name.clone(), if b.label.is_empty() { "Bot".into() } else { b.label.clone() }, PalAction::Bot(b.id)));
            }
        }
        for g in &self.groups {
            if q.is_empty() || g.title.to_lowercase().contains(&q) {
                items.push((g.title.clone(), "Group chat".into(), PalAction::Chat(g.id)));
            }
        }
        let actions = [
            ("New bot", "Ctrl+N", PalAction::NewBot),
            ("New group chat", "Ctrl+Shift+N", PalAction::NewGroup),
            ("Settings", "Ctrl+,", PalAction::Settings(Tab::General)),
            ("Hermes connection", "Settings", PalAction::Settings(Tab::Hermes)),
            ("Model provider", "Settings", PalAction::Settings(Tab::Provider)),
            ("Auto-review rules", "Settings", PalAction::Settings(Tab::AutoReview)),
            ("Toggle light/dark", "Appearance", PalAction::ToggleTheme),
            ("Primary bot check-in now", "Action", PalAction::CheckIn),
        ];
        for (l, h, a) in actions {
            if q.is_empty() || l.to_lowercase().contains(&q) {
                items.push((l.into(), h.into(), a));
            }
        }
        if q.len() >= 2 {
            for m in self.engine.store().search(&q, 12).unwrap_or_default() {
                items.push((crate::engine::one_line(&m.text), "Message".into(), PalAction::Chat(m.chat_id)));
            }
        }
        if pal.selected >= items.len() {
            pal.selected = items.len().saturating_sub(1);
        }
        egui::Window::new("Search")
            .id(egui::Id::unique("palette"))
            .open(&mut open)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .default_width(560.0)
            .anchor(egui::Align2::CENTER_TOP, vec2(0.0, 70.0))
            .show(ui.ctx(), |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut pal.query)
                        .hint_text("Search bots, chats, messages, settings…")
                        .desired_width(f32::INFINITY),
                );
                super::a11y_label(&r, "Search");
                r.request_focus();
                let (up, down, enter) =
                    ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter)));
                if down {
                    pal.selected = (pal.selected + 1).min(items.len().saturating_sub(1));
                }
                if up {
                    pal.selected = pal.selected.saturating_sub(1);
                }
                if enter && let Some(it) = items.get(pal.selected) {
                    run = Some(it.2.clone());
                }
                egui::ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
                    if items.is_empty() {
                        ui.label(RichText::new("No matches").color(p.muted));
                    }
                    for (i, (label, hint, a)) in items.iter().enumerate() {
                        let sel = i == pal.selected;
                        ui.horizontal(|ui| {
                            if ui.selectable_label(sel, label).clicked() {
                                run = Some(a.clone());
                            }
                            ui.label(RichText::new(hint).small().color(p.muted));
                        });
                    }
                });
            });
        match run {
            Some(a) => match a {
                PalAction::Bot(b) => self.open_bot(b),
                PalAction::Chat(c) => self.open_chat(c),
                PalAction::NewBot => self.dialog = Some(Dialog::NewBot(NewBotDraft::default())),
                PalAction::NewGroup => self.dialog = Some(Dialog::NewGroup(GroupDraft::default())),
                PalAction::Settings(t) => {
                    self.settings = super::settings::SettingsDraft::from(&self.config());
                    self.view = View::Settings(t);
                }
                PalAction::ToggleTheme => {
                    let _ = self.engine.update_config(|c| {
                        c.ui.theme = if c.ui.theme == crate::config::ThemePref::Dark {
                            crate::config::ThemePref::Light
                        } else {
                            crate::config::ThemePref::Dark
                        }
                    });
                }
                PalAction::CheckIn => {
                    if !self.engine.maybe_check_in(true) {
                        self.toast("No primary bot, or it's busy.");
                    }
                }
            },
            None if open => self.palette = Some(pal),
            None => {}
        }
    }

    /// First run: where Hermes runs, which model, and the first teammates.
    pub(super) fn onboarding_view(&mut self, ui: &mut Ui) {
        let p = theme::palette(self.dark());
        egui::ScrollArea::vertical().id_salt("onboarding").auto_shrink(false).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.set_max_width(680.0);
                ui.add_space(24.0);
                ui.label(RichText::new("Welcome to Crew").size(30.0).strong());
                ui.label(RichText::new("A team of always-on bots, each with one job and its own memory, running on Hermes Agent.").color(p.muted));
                ui.add_space(16.0);
                ui.label(RichText::new(format!("Step {} of 3", self.onboarding.step + 1)).small().color(p.muted));
            });
            ui.add_space(8.0);
            let o = &mut self.onboarding;
            let mut finish = false;
            let avail = ui.available_width();
            let col = avail.min(680.0);
            ui.horizontal(|ui| {
            ui.add_space(((avail - col) / 2.0).max(0.0));
            ui.vertical(|ui| {
                ui.set_width(col);
                match o.step {
                    0 => {
                        ui.label(RichText::new("Where should Hermes run?").strong().size(18.0));
                        for (mode, body) in [
                            (BackendMode::Container, "Crew runs the official Hermes image in Docker or Podman, with its own data folder. Bots keep working while Crew is closed."),
                            (BackendMode::LocalProcess, "Use the Hermes you installed (pip / uv). Crew starts its gateway with Crew's own HERMES_HOME."),
                            (BackendMode::Existing, "Plug into a Hermes gateway you already run, on this machine or another one."),
                        ] {
                            egui::Frame::new().fill(p.surface).stroke(egui::Stroke::new(1.0, if o.backend == mode { p.accent } else { p.border })).corner_radius(12).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.radio_value(&mut o.backend, mode, RichText::new(mode.label()).strong());
                                ui.label(RichText::new(body).small().color(p.muted));
                            });
                            ui.add_space(4.0);
                        }
                        match o.backend {
                            BackendMode::Container => {
                                let rt = crate::hermes::launcher::detect_runtime(&Default::default());
                                ui.label(RichText::new(match rt {
                                    Some(r) => format!("Found {r}. The image is downloaded on first start (about 1 GB)."),
                                    None => "Docker or Podman isn't installed: install one, or pick another option.".into(),
                                }).small().color(p.muted));
                            }
                            BackendMode::LocalProcess => {
                                let r = ui.add(egui::TextEdit::singleline(&mut o.hermes_bin).hint_text("hermes executable (blank = from PATH)").desired_width(f32::INFINITY));
                                super::a11y_label(&r, "Hermes executable");
                            }
                            BackendMode::Existing => {
                                let r = ui.add(egui::TextEdit::singleline(&mut o.existing_url).hint_text("http://127.0.0.1:8642").desired_width(f32::INFINITY));
                                super::a11y_label(&r, "Hermes URL");
                                let r = ui.add(egui::TextEdit::singleline(&mut o.existing_key).hint_text("API_SERVER_KEY").password(true).desired_width(f32::INFINITY));
                                super::a11y_label(&r, "Hermes API key");
                                let r = ui.add(egui::TextEdit::singleline(&mut o.existing_home).hint_text("Its HERMES_HOME on this machine, e.g. ~/.hermes (optional: lets each bot have its own profile)").desired_width(f32::INFINITY));
                                super::a11y_label(&r, "Hermes home folder");
                            }
                        }
                    }
                    1 => {
                        ui.label(RichText::new("Which model?").strong().size(18.0));
                        ui.label(RichText::new("Any OpenAI-compatible API: DeepInfra, OpenRouter, a local llama.cpp or Ollama… Crew writes it into Hermes for every bot.").small().color(p.muted));
                        if o.backend == BackendMode::Existing {
                            ui.label(RichText::new("Optional for an existing gateway: leave blank to use the model it already has.").small().color(p.muted));
                        }
                        let r = egui::ComboBox::from_id_salt("preset").selected_text(PRESETS[o.preset].label).show_ui(ui, |ui| {
                            for (i, pr) in PRESETS.iter().enumerate() {
                                if ui.selectable_value(&mut o.preset, i, pr.label).clicked() {
                                    o.base_url = pr.base_url.into();
                                    o.model = pr.model.into();
                                }
                            }
                        });
                        super::a11y_label(&r.response, "Provider preset");
                        let r = ui.add(egui::TextEdit::singleline(&mut o.base_url).hint_text("Base URL (ends in /v1)").desired_width(f32::INFINITY));
                        super::a11y_label(&r, "Base URL");
                        let r = ui.add(egui::TextEdit::singleline(&mut o.api_key).hint_text("API key").password(true).desired_width(f32::INFINITY));
                        super::a11y_label(&r, "API key");
                        let r = ui.add(egui::TextEdit::singleline(&mut o.model).hint_text("Model").desired_width(f32::INFINITY));
                        super::a11y_label(&r, "Model");
                        if ui.button("Test connection").clicked() {
                            let ps = crate::config::ProviderSettings { label: PRESETS[o.preset].label.into(), base_url: o.base_url.clone(), api_key: o.api_key.clone(), model: o.model.clone() };
                            let tx = self.tx.clone();
                            self.rt.spawn(async move {
                                let _ = tx.send(super::UiMsg::ProviderTest(crate::provider::test(&ps).await));
                            });
                        }
                        match &o.test {
                            Some(Ok(s)) => {
                                ui.label(RichText::new(s).small().color(p.ok));
                            }
                            Some(Err(e)) => {
                                ui.label(RichText::new(e).small().color(p.danger));
                            }
                            None => {}
                        }
                    }
                    _ => {
                        ui.label(RichText::new("Your team").strong().size(18.0));
                        let r = ui.add(egui::TextEdit::singleline(&mut o.user_name).hint_text("Your name (shared with every bot)").desired_width(f32::INFINITY));
                        super::a11y_label(&r, "Your name");
                        ui.label(RichText::new("Crew creates your primary bot, Chief. Add teammates now or later.").small().color(p.muted));
                        for (i, t) in crate::templates::suggested().iter().enumerate().skip(1) {
                            ui.checkbox(&mut o.add[i], format!("{} · {}", t.name, t.label));
                        }
                    }
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if o.step > 0 && ui.button("Back").clicked() {
                        o.step -= 1;
                    }
                    if o.step < 2 {
                        if ui.button(RichText::new("Continue").strong()).clicked() {
                            o.step += 1;
                        }
                    } else if ui.button(RichText::new("Start my team").strong()).clicked() {
                        finish = true;
                    }
                });
            });
            });
            if finish {
                self.finish_onboarding();
            }
        });
    }

    fn finish_onboarding(&mut self) {
        let o = &self.onboarding;
        let (backend, url, key, home, bin, user) =
            (o.backend, o.existing_url.clone(), o.existing_key.clone(), o.existing_home.clone(), o.hermes_bin.clone(), o.user_name.clone());
        let provider = crate::config::ProviderSettings {
            label: PRESETS[o.preset].label.into(),
            base_url: o.base_url.trim().into(),
            api_key: o.api_key.trim().into(),
            model: o.model.trim().into(),
        };
        let add = o.add.clone();
        let res = self.engine.update_config(|c| {
            c.onboarded = true;
            c.backend = backend;
            c.existing.url = url;
            c.existing.api_key = key;
            c.existing.hermes_home = home;
            c.existing.apply_provider = true;
            c.local.hermes_bin = bin;
            if provider.is_set() {
                c.provider = provider;
            }
            c.about.name = user;
        });
        if let Err(e) = res {
            self.toast(format!("{e:#}"));
            return;
        }
        let templates = crate::templates::suggested();
        let mut first = None;
        if self.engine.store().primary_bot().ok().flatten().is_none() {
            match self.engine.import_template(&templates[0]) {
                Ok(b) => {
                    let _ = self.engine.set_primary(b.id);
                    first = Some(b.id);
                }
                Err(e) => self.toast(format!("{e:#}")),
            }
        }
        for (i, t) in templates.iter().enumerate().skip(1) {
            if add.get(i).copied().unwrap_or(false)
                && let Err(e) = self.engine.import_template(t)
            {
                self.toast(format!("{e:#}"));
            }
        }
        self.settings = super::settings::SettingsDraft::from(&self.config());
        self.view = View::Home;
        self.refresh(true);
        if let Some(b) = first.or_else(|| self.bots.iter().find(|b| b.primary).map(|b| b.id)) {
            self.open_bot(b);
        }
        self.reconnect();
    }
}

fn shape_color_picker(ui: &mut Ui, a: &mut Avatar) {
    ui.horizontal_wrapped(|ui| {
        for s in SHAPES {
            if ui.selectable_label(a.shape == s, s.label()).clicked() {
                a.shape = s;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (i, c) in COLORS.iter().enumerate() {
            let (rect, r) = ui.allocate_exact_size(vec2(22.0, 22.0), egui::Sense::click());
            let r = r.on_hover_text(format!("Colour {}", i + 1));
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Colour {}", i + 1)));
            ui.painter().circle_filled(rect.center(), 10.0, theme::rgb(*c));
            if a.color == *c {
                ui.painter().circle_stroke(rect.center(), 11.5, egui::Stroke::new(2.0, ui.visuals().text_color()));
            }
            if r.clicked() {
                a.color = *c;
            }
        }
    });
}

/// Chips to preview each animation.
fn preview_picker(ui: &mut Ui, state: &mut crate::character::PetState) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Preview").small());
        for st in crate::character::ALL_STATES {
            ui.selectable_value(state, st, RichText::new(st.label()).small());
        }
    });
}
