//! The roster: primary bot, pinned bots, sections, group chats and hidden bots, each with a
//! live status line ("Working · terminal", "1 waiting on your approval", unread).

use egui::{Align, Color32, Layout, RichText, Sense, Ui, pos2, vec2};

use super::dialogs::{Confirm, Dialog, GroupDraft, NewBotDraft};
use super::{CrewApp, View, avatar, theme};
use crate::engine::BackendState;
use crate::store::{Bot, Chat};

enum RowAction {
    Open,
    /// Fold or unfold a manager's team in the roster.
    Fold,
    ReportsTo(i64),
    Role(crate::org::Role),
    Rename,
    Pin(bool),
    Section(String),
    NewSection,
    Primary,
    Hide(bool),
    Read(bool),
    Duplicate,
    Export,
    Delete,
}

impl CrewApp {
    pub(super) fn sidebar(&mut self, ui: &mut Ui) {
        let p = theme::palette(self.dark());
        ui.horizontal(|ui| {
            ui.label(RichText::new("Crew").strong().size(19.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let new = ui.menu_button(RichText::new("+ New").strong(), |ui| {
                    if ui.button("New bot").clicked() {
                        self.dialog = Some(Dialog::NewBot(NewBotDraft::default()));
                        ui.close();
                    }
                    if ui.button("New group chat").clicked() {
                        self.dialog = Some(Dialog::NewGroup(GroupDraft::default()));
                        ui.close();
                    }
                    if ui.button("Import a bot template…").clicked() {
                        self.dialog = Some(Dialog::ImportTemplate(String::new()));
                        ui.close();
                    }
                });
                new.response.on_hover_text("New bot (Ctrl+N) or group chat (Ctrl+Shift+N)");
                if ui.button("Search").on_hover_text("Search bots, chats, messages and settings (Ctrl+K)").clicked() {
                    self.palette = Some(super::dialogs::PaletteState::default());
                }
            });
        });
        // Hermes status chip.
        let (color, text) = match &self.backend {
            BackendState::Ready => (p.ok, "Hermes connected".to_string()),
            BackendState::Starting(s) => (p.warn, if s.is_empty() { "Connecting…".to_string() } else { s.clone() }),
            BackendState::Error(_) => (p.danger, "Hermes not connected".to_string()),
        };
        let hover = match &self.backend {
            BackendState::Error(e) => e.clone(),
            _ => "Settings › Hermes".into(),
        };
        let r = ui.horizontal(|ui| {
            avatar::dot(ui, color, 8.0);
            ui.add(egui::Button::new(RichText::new(crate::engine::one_line(&text)).small().color(p.muted)).frame(false))
        });
        if r.inner.on_hover_text(hover).clicked() {
            self.settings = super::settings::SettingsDraft::from(&self.config());
            self.view = View::Settings(super::Tab::Hermes);
        }
        if self.engine.needs_gateway_restart() {
            ui.label(RichText::new("Restart your Hermes gateway so bots get their team tools.").small().color(p.warn));
        }
        // Roster layout: the reporting tree, or user-made sections; and the org chart.
        let team_view = self.config().ui.team_view;
        ui.horizontal(|ui| {
            let mut tv = team_view;
            if ui.selectable_label(tv, "Team").on_hover_text("Show bots under their managers").clicked() {
                tv = true;
            }
            if ui.selectable_label(!tv, "Sections").on_hover_text("Show bots in your sections").clicked() {
                tv = false;
            }
            if tv != team_view {
                let _ = self.engine.update_config(|c| c.ui.team_view = tv);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .selectable_label(self.view == View::Org, "Org chart")
                    .on_hover_text("Who reports to whom; drag to reorganise")
                    .clicked()
                {
                    self.view = View::Org;
                }
            });
        });
        ui.add_space(4.0);

        let bots = self.bots.clone();
        let groups = self.groups.clone();
        let mut actions: Vec<(i64, bool, RowAction)> = vec![];
        let footer_h = 70.0;
        egui::ScrollArea::vertical().id_salt("roster").auto_shrink(false).max_height(ui.available_height() - footer_h).show(ui, |ui| {
            let visible: Vec<&Bot> = bots.iter().filter(|b| !b.hidden).collect();
            if visible.is_empty() && groups.is_empty() {
                ui.add_space(20.0);
                ui.label(RichText::new("No bots yet. Create one with + New, or pick a suggested teammate.").color(p.muted));
            }
            if team_view {
                let tree: Vec<(usize, Bot)> = {
                    let org = crate::org::Org::new(&bots);
                    org.tree().into_iter().filter(|(_, b)| !b.hidden).map(|(d, b)| (d, b.clone())).collect()
                };
                // Collapse a manager's team by clicking its fold marker (shared with sections).
                let mut skip_below: Option<usize> = None;
                for (depth, b) in &tree {
                    if let Some(d) = skip_below {
                        if *depth > d {
                            continue;
                        }
                        skip_below = None;
                    }
                    let key = format!("team:{}", b.id);
                    let has_reports = bots.iter().any(|x| x.reports_to == Some(b.id) && !x.hidden);
                    let collapsed = self.collapsed_sections.contains(&key);
                    if let Some(a) = self.bot_row_at(ui, b, (*depth).min(4) as f32 * 14.0, has_reports.then_some(collapsed)) {
                        if matches!(a, RowAction::Fold) {
                            if collapsed {
                                self.collapsed_sections.remove(&key);
                            } else {
                                self.collapsed_sections.insert(key);
                            }
                        } else {
                            actions.push((b.id, false, a));
                        }
                    }
                    if has_reports && collapsed {
                        skip_below = Some(*depth);
                    }
                }
            }
            let top: Vec<&Bot> = if team_view {
                vec![]
            } else {
                visible.iter().copied().filter(|b| b.primary || (b.pinned && b.section.is_empty())).collect()
            };
            for b in &top {
                if let Some(a) = self.bot_row(ui, b) {
                    actions.push((b.id, false, a));
                }
            }
            let rest: Vec<&Bot> = if team_view {
                vec![]
            } else {
                visible.iter().copied().filter(|b| !b.primary && !(b.pinned && b.section.is_empty()) && b.section.is_empty()).collect()
            };
            for b in &rest {
                if let Some(a) = self.bot_row(ui, b) {
                    actions.push((b.id, false, a));
                }
            }
            let mut sections: Vec<String> = if team_view {
                vec![]
            } else {
                visible.iter().filter(|b| !b.primary && !b.section.is_empty()).map(|b| b.section.clone()).collect()
            };
            sections.sort();
            sections.dedup();
            for sec in sections {
                ui.add_space(6.0);
                let collapsed = self.collapsed_sections.contains(&sec);
                if ui
                    .add(
                        egui::Button::new(RichText::new(format!("{} {sec}", if collapsed { "+" } else { "–" })).small().color(p.muted))
                            .frame(false),
                    )
                    .clicked()
                {
                    if collapsed {
                        self.collapsed_sections.remove(&sec);
                    } else {
                        self.collapsed_sections.insert(sec.clone());
                    }
                }
                if !collapsed {
                    let mut in_sec: Vec<&Bot> = visible.iter().copied().filter(|b| !b.primary && b.section == sec).collect();
                    in_sec.sort_by_key(|b| (!b.pinned, b.sort));
                    for b in in_sec {
                        if let Some(a) = self.bot_row(ui, b) {
                            actions.push((b.id, false, a));
                        }
                    }
                }
            }
            if !groups.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("Group chats").small().color(p.muted));
                for g in &groups {
                    if let Some(a) = self.group_row(ui, g) {
                        actions.push((g.id, true, a));
                    }
                }
            }
            let hidden: Vec<&Bot> = bots.iter().filter(|b| b.hidden).collect();
            if !hidden.is_empty() {
                ui.add_space(8.0);
                let label = format!("{} Hidden bots ({})", if self.show_hidden { "–" } else { "+" }, hidden.len());
                if ui.add(egui::Button::new(RichText::new(label).small().color(p.muted)).frame(false)).clicked() {
                    self.show_hidden = !self.show_hidden;
                }
                if self.show_hidden {
                    for b in hidden {
                        if let Some(a) = self.bot_row(ui, b) {
                            actions.push((b.id, false, a));
                        }
                    }
                }
            }
        });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.horizontal(|ui| {
                if ui.button("Settings").on_hover_text("Ctrl+,").clicked() {
                    self.settings = super::settings::SettingsDraft::from(&self.config());
                    self.view = View::Settings(super::Tab::General);
                }
                if ui.button("Team tools").on_hover_text("Skills, rules and the Hermes connection").clicked() {
                    self.settings = super::settings::SettingsDraft::from(&self.config());
                    self.view = View::Settings(super::Tab::AutoReview);
                }
            });
            // Text size, on its own row so it never collides with the buttons at large sizes.
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Text {:.0}%", self.config().ui.scale * 100.0)).small().color(p.muted));
                if ui.small_button("A-").on_hover_text("Smaller text (Ctrl+-); Ctrl+0 resets").clicked() {
                    self.bump_text_size(Some(-super::TEXT_STEP));
                }
                if ui.small_button("A+").on_hover_text("Larger text (Ctrl+=)").clicked() {
                    self.bump_text_size(Some(super::TEXT_STEP));
                }
            });
        });
        for (id, group, a) in actions {
            if group {
                self.group_action(id, a);
            } else {
                self.bot_action(id, a);
            }
        }
    }

    fn row_frame(
        &mut self,
        ui: &mut Ui,
        selected: bool,
        unread: bool,
        height: f32,
        label: &str,
        paint: impl FnOnce(&mut Self, &Ui, egui::Rect),
    ) -> egui::Response {
        let p = theme::palette(self.dark());
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(vec2(w, height), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        let bg = if selected {
            p.raised
        } else if resp.hovered() {
            p.surface
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 10.0, bg);
        paint(self, ui, rect);
        if unread {
            ui.painter().circle_filled(pos2(rect.right() - 10.0, rect.center().y), 4.0, p.accent);
        }
        resp
    }

    fn bot_row(&mut self, ui: &mut Ui, b: &Bot) -> Option<RowAction> {
        self.bot_row_at(ui, b, 0.0, None)
    }

    /// A roster row indented by `indent`; `fold` is Some(collapsed) for managers in the team view.
    fn bot_row_at(&mut self, ui: &mut Ui, b: &Bot, indent: f32, fold: Option<bool>) -> Option<RowAction> {
        let p = theme::palette(self.dark());
        let state = self.pet_state(b.id);
        let dm_id = match self.dm_of.get(&b.id) {
            Some(c) => *c,
            None => self.engine.store().dm_chat(b.id).ok()?.id,
        };
        let selected = self.view == View::Chat(dm_id);
        let unread = self.unread.get(&dm_id).copied().unwrap_or(false);
        let status = self.status.get(&b.id).cloned().unwrap_or_default();
        let working = status.starts_with("Working");
        let attention = status.contains("approval") || status == "Needs attention";
        let dir = self.paths.avatars();
        let mut fold_rect = None;
        let resp = self.row_frame(ui, selected, unread, 50.0, &b.name, |app, ui, rect| {
            if indent > 0.0 {
                // A guide line back to the manager.
                let gx = rect.left() + indent - 6.0;
                ui.painter().line_segment([pos2(gx, rect.top()), pos2(gx, rect.center().y)], egui::Stroke::new(1.0, p.border));
                ui.painter().line_segment([pos2(gx, rect.center().y), pos2(gx + 5.0, rect.center().y)], egui::Stroke::new(1.0, p.border));
            }
            let av = egui::Rect::from_center_size(pos2(rect.left() + indent + 24.0, rect.center().y), vec2(36.0, 36.0));
            avatar::paint_state(ui, av, &b.avatar, state, &mut app.images, &dir);
            if working {
                ui.painter().circle_filled(pos2(av.right() - 2.0, av.bottom() - 2.0), 5.0, p.ok);
            }
            if let Some(collapsed) = fold {
                let fr = egui::Rect::from_center_size(pos2(rect.right() - 24.0, rect.center().y), vec2(16.0, 16.0));
                ui.painter().text(
                    fr.center(),
                    egui::Align2::CENTER_CENTER,
                    if collapsed { "›" } else { "–" },
                    egui::FontId::proportional(14.0),
                    p.muted,
                );
                fold_rect = Some(fr);
            }
            let x = rect.left() + indent + 50.0;
            let max_w = rect.width() - 72.0 - indent;
            let mut name = b.name.clone();
            if b.primary {
                name = format!("★ {name}");
            }
            if b.role == crate::org::Role::Lead {
                name = format!("{name} · Lead");
            }
            let name_g = one_line(ui, &name, 15.0, p.text, max_w, unread);
            ui.painter().galley(pos2(x, rect.top() + 7.0), name_g, p.text);
            let st_color = if attention { p.warn } else { p.muted };
            let st = one_line(ui, &status, 12.5, st_color, max_w, false);
            ui.painter().galley(pos2(x, rect.top() + 28.0), st, st_color);
        });
        let resp = resp.on_hover_text(if b.label.is_empty() { b.summary() } else { format!("{} — {}", b.label, b.summary()) });
        let mut action = None;
        if resp.clicked() {
            let on_fold = fold_rect.zip(resp.interact_pointer_pos()).is_some_and(|(r, p)| r.expand(4.0).contains(p));
            action = Some(if on_fold { RowAction::Fold } else { RowAction::Open });
        }
        if resp.double_clicked() {
            action = Some(RowAction::Rename);
        }
        let sections: Vec<String> = {
            let mut s: Vec<String> = self.bots.iter().map(|b| b.section.clone()).filter(|s| !s.is_empty()).collect();
            s.sort();
            s.dedup();
            s
        };
        // Who this bot could report to: anyone but itself and its own reports.
        let managers: Vec<(i64, String)> = {
            let org = crate::org::Org::new(&self.bots);
            let below = org.descendants(b.id);
            org.tree()
                .into_iter()
                .filter(|(_, m)| m.id != b.id && !below.contains(&m.id))
                .map(|(d, m)| (m.id, format!("{}{}", "  ".repeat(d), m.name)))
                .collect()
        };
        resp.context_menu(|ui| {
            let mut pick = |a: RowAction, ui: &mut Ui| {
                action = Some(a);
                ui.close();
            };
            if ui.button("Rename bot").clicked() {
                pick(RowAction::Rename, ui);
            }
            if ui.button(if b.pinned { "Unpin" } else { "Pin to top" }).clicked() {
                pick(RowAction::Pin(!b.pinned), ui);
            }
            ui.menu_button("Move to", |ui| {
                if ui.button("New section…").clicked() {
                    pick(RowAction::NewSection, ui);
                }
                for s in &sections {
                    if *s != b.section && ui.button(s).clicked() {
                        pick(RowAction::Section(s.clone()), ui);
                    }
                }
                if !b.section.is_empty() && ui.button("No section").clicked() {
                    pick(RowAction::Section(String::new()), ui);
                }
            });
            if !b.primary && ui.button("Make Chief of Staff").on_hover_text("Your primary bot: it coordinates the team").clicked() {
                pick(RowAction::Primary, ui);
            }
            if !b.primary {
                ui.menu_button("Reports to", |ui| {
                    for (m, name) in &managers {
                        if ui.radio(b.reports_to == Some(*m), name).clicked() {
                            pick(RowAction::ReportsTo(*m), ui);
                        }
                    }
                });
                ui.menu_button("Role", |ui| {
                    for r in [crate::org::Role::Lead, crate::org::Role::Specialist] {
                        if ui.radio(b.role == r, r.label()).on_hover_text(r.duties()).clicked() {
                            pick(RowAction::Role(r), ui);
                        }
                    }
                });
            }
            if ui.button(if b.hidden { "Show in sidebar" } else { "Hide from sidebar" }).clicked() {
                pick(RowAction::Hide(!b.hidden), ui);
            }
            if ui.button(if unread { "Mark as read" } else { "Mark as unread" }).clicked() {
                pick(RowAction::Read(unread), ui);
            }
            ui.separator();
            if ui.button("Duplicate").clicked() {
                pick(RowAction::Duplicate, ui);
            }
            if ui.button("Share as template").clicked() {
                pick(RowAction::Export, ui);
            }
            ui.separator();
            if ui.button(RichText::new("Delete…").color(p.danger)).clicked() {
                pick(RowAction::Delete, ui);
            }
        });
        action
    }

    fn group_row(&mut self, ui: &mut Ui, g: &Chat) -> Option<RowAction> {
        let p = theme::palette(self.dark());
        let selected = self.view == View::Chat(g.id);
        let unread = self.unread.get(&g.id).copied().unwrap_or(false);
        let members: Vec<Bot> = g.members.iter().filter_map(|m| self.bot(*m).cloned()).collect();
        let dir = self.paths.avatars();
        let last = self.group_last.get(&g.id).cloned().unwrap_or_else(|| format!("{} bots", members.len()));
        let resp = self.row_frame(ui, selected, unread, 50.0, &g.title, |app, ui, rect| {
            // Overlapping mini avatars.
            for (i, m) in members.iter().take(3).enumerate() {
                let c = pos2(rect.left() + 14.0 + i as f32 * 9.0, rect.center().y + if i % 2 == 0 { -5.0 } else { 5.0 });
                avatar::paint(ui, egui::Rect::from_center_size(c, vec2(20.0, 20.0)), &m.avatar, &mut app.images, &dir);
            }
            let x = rect.left() + 48.0;
            let max_w = rect.width() - 64.0;
            let name = one_line(ui, &g.title, 15.0, p.text, max_w, unread);
            ui.painter().galley(pos2(x, rect.top() + 7.0), name, p.text);
            let st = one_line(ui, &last, 12.5, p.muted, max_w, false);
            ui.painter().galley(pos2(x, rect.top() + 28.0), st, p.muted);
        });
        let mut action = None;
        if resp.clicked() {
            action = Some(RowAction::Open);
        }
        resp.context_menu(|ui| {
            if ui.button("Rename group").clicked() {
                action = Some(RowAction::Rename);
                ui.close();
            }
            if ui.button(if g.pinned { "Unpin" } else { "Pin to top" }).clicked() {
                action = Some(RowAction::Pin(!g.pinned));
                ui.close();
            }
            if ui.button(if unread { "Mark as read" } else { "Mark as unread" }).clicked() {
                action = Some(RowAction::Read(unread));
                ui.close();
            }
            if ui.button(RichText::new("Delete group…").color(p.danger)).clicked() {
                action = Some(RowAction::Delete);
                ui.close();
            }
        });
        action
    }

    fn bot_action(&mut self, id: i64, a: RowAction) {
        let Some(mut b) = self.bot(id).cloned() else { return };
        let res: anyhow::Result<()> = (|| {
            match a {
                RowAction::Open => self.open_bot(id),
                RowAction::Rename => self.dialog = Some(Dialog::RenameBot(id, b.name.clone())),
                RowAction::Pin(v) => {
                    b.pinned = v;
                    self.engine.update_bot(&b)?;
                }
                RowAction::Section(s) => {
                    b.section = s;
                    self.engine.update_bot(&b)?;
                }
                RowAction::NewSection => self.dialog = Some(Dialog::NewSection(id, String::new())),
                RowAction::Primary => self.engine.set_primary(id)?,
                RowAction::Hide(v) => {
                    b.hidden = v;
                    self.engine.update_bot(&b)?;
                }
                RowAction::Read(was_unread) => {
                    let c = self.engine.store().dm_chat(id)?;
                    self.engine.store().set_unread(c.id, !was_unread)?;
                    self.engine.bump();
                }
                RowAction::Duplicate => {
                    let c = self.engine.duplicate_bot(id)?;
                    self.toast(format!("Duplicated as {}: rename it and set its scope before assigning work.", c.name));
                }
                RowAction::Export => {
                    let t = self.engine.export_template(id)?;
                    let dir = self.paths.workspace().join("templates");
                    std::fs::create_dir_all(&dir)?;
                    let path = dir.join(format!("{}.json", b.slug));
                    std::fs::write(&path, t.to_json())?;
                    self.toast(format!("Template saved to {} (no chats, memory or logins).", path.display()));
                }
                RowAction::Delete => self.dialog = Some(Dialog::Confirm(Confirm::DeleteBot(id, b.name.clone()))),
                RowAction::ReportsTo(m) => {
                    b.reports_to = Some(m);
                    self.engine.update_bot(&b)?;
                }
                RowAction::Role(r) => {
                    b.role = r;
                    self.engine.update_bot(&b)?;
                }
                RowAction::Fold => {}
            }
            Ok(())
        })();
        if let Err(e) = res {
            self.toast(format!("{e:#}"));
        }
    }

    fn group_action(&mut self, id: i64, a: RowAction) {
        let title = self.groups.iter().find(|g| g.id == id).map(|g| g.title.clone()).unwrap_or_default();
        let res: anyhow::Result<()> = (|| {
            match a {
                RowAction::Open => self.open_chat(id),
                RowAction::Rename => self.dialog = Some(Dialog::RenameGroup(id, title)),
                RowAction::Pin(v) => {
                    self.engine.store().set_chat_pinned(id, v)?;
                    self.engine.bump();
                }
                RowAction::Read(was) => {
                    self.engine.store().set_unread(id, !was)?;
                    self.engine.bump();
                }
                RowAction::Delete => self.dialog = Some(Dialog::Confirm(Confirm::DeleteGroup(id, title))),
                _ => {}
            }
            Ok(())
        })();
        if let Err(e) = res {
            self.toast(format!("{e:#}"));
        }
    }
}

/// One line of text, ellipsised to `max_w`.
fn one_line(ui: &Ui, text: &str, size: f32, color: Color32, max_w: f32, strong: bool) -> std::sync::Arc<egui::Galley> {
    let mut fmt = egui::TextFormat::simple(egui::FontId::proportional(size), color);
    if strong {
        fmt.underline = egui::Stroke::NONE;
        fmt.color = color;
    }
    let mut job = egui::text::LayoutJob::single_section(crate::engine::one_line(text), fmt);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(20.0));
    ui.painter().layout_job(job)
}
