//! The details pane: the bot's profile (name, label, picture, job = SOUL.md), routines with
//! run history and webhooks, its Library, its Hermes memory and its handoffs.

use egui::{RichText, Ui};

use super::dialogs::{AvatarDraft, Dialog};
use super::{CrewApp, DetailsTab, avatar, theme};
use crate::store::{Bot, BotId, ChatKind, HandoffStatus, RunStatus};

#[derive(Default)]
pub struct DetailsDraft {
    pub bot: Option<BotId>,
    pub name: String,
    pub label: String,
    pub description: String,
    pub model: String,
    pub r_name: String,
    pub r_when: String,
    pub r_what: String,
    pub editing_routine: Option<i64>,
    pub open_runs: Option<i64>,
    pub memory: Option<(Vec<String>, Vec<String>)>,
    pub new_note: String,
    pub new_fact: String,
}

impl DetailsDraft {
    fn load(b: &Bot) -> Self {
        Self {
            bot: Some(b.id),
            name: b.name.clone(),
            label: b.label.clone(),
            description: b.description.clone(),
            model: b.model.clone(),
            ..Default::default()
        }
    }
}

impl CrewApp {
    fn load_jobs(&mut self, bot: &Bot) {
        let (e, b, tx) = (self.engine.clone(), bot.clone(), self.tx.clone());
        self.spawn(async move {
            let r = e.hermes_jobs(&b).await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(super::UiMsg::Jobs(b.id, r));
        });
    }

    pub(super) fn details_pane(&mut self, ui: &mut Ui) {
        let p = theme::palette(self.dark());
        let Some(chat) = self.current_chat() else { return };
        if chat.kind == ChatKind::Group {
            self.group_details(ui, &chat);
            return;
        }
        let Some(bot) = self.current_bot() else { return };
        if self.details.bot != Some(bot.id) {
            self.details = DetailsDraft::load(&bot);
        }
        ui.horizontal(|ui| {
            for (t, label) in [
                (DetailsTab::Details, "Details"),
                (DetailsTab::Library, "Library"),
                (DetailsTab::Tools, "Tools"),
                (DetailsTab::Memory, "Memory"),
                (DetailsTab::Handoffs, "Handoffs"),
            ] {
                if ui.selectable_label(self.details_tab == t, label).clicked() {
                    self.details_tab = t;
                }
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().id_salt("details_scroll").auto_shrink(false).show(ui, |ui| match self.details_tab {
            DetailsTab::Details => self.details_tab_profile(ui, &bot),
            DetailsTab::Library => self.details_tab_library(ui, &bot),
            DetailsTab::Tools => self.details_tab_tools(ui, &bot),
            DetailsTab::Memory => self.details_tab_memory(ui, &bot),
            DetailsTab::Handoffs => self.details_tab_handoffs(ui, &bot),
        });
        let _ = p;
    }

    /// Role, manager and direct reports.
    fn details_team(&mut self, ui: &mut Ui, bot: &Bot) {
        use crate::org::{Org, Role};
        let p = theme::palette(self.dark());
        let (manager_choices, reports): (Vec<(i64, String)>, Vec<Bot>) = {
            let org = Org::new(&self.bots);
            let below = org.descendants(bot.id);
            (
                org.tree()
                    .into_iter()
                    .filter(|(_, m)| m.id != bot.id && !below.contains(&m.id))
                    .map(|(d, m)| (m.id, format!("{}{}", "  ".repeat(d), m.name)))
                    .collect(),
                org.reports(bot.id).into_iter().cloned().collect(),
            )
        };
        let mut next: Option<Bot> = None;
        egui::Grid::new(("team-grid", bot.id)).num_columns(2).spacing(egui::vec2(8.0, 4.0)).show(ui, |ui| {
            ui.label(RichText::new("Role").small().color(p.muted));
            let r = egui::ComboBox::from_id_salt(("role", bot.id)).selected_text(bot.role.label()).show_ui(ui, |ui| {
                for r in crate::org::ROLES {
                    // The Chief steps down by another bot becoming Chief.
                    if bot.primary && r != Role::Chief {
                        continue;
                    }
                    if ui.selectable_label(bot.role == r, r.label()).on_hover_text(r.duties()).clicked() && bot.role != r {
                        let mut b = bot.clone();
                        b.role = r;
                        next = Some(b);
                    }
                }
            });
            super::a11y_label(&r.response, "Choose role");
            ui.end_row();
            if bot.role != Role::Chief {
                ui.label(RichText::new("Reports to").small().color(p.muted));
                let current = bot.reports_to.and_then(|m| self.bot(m)).map(|m| m.name.clone()).unwrap_or_else(|| "Nobody".into());
                let r = egui::ComboBox::from_id_salt(("reports_to", bot.id)).selected_text(current).show_ui(ui, |ui| {
                    for (id, name) in &manager_choices {
                        if ui.selectable_label(bot.reports_to == Some(*id), name).clicked() && bot.reports_to != Some(*id) {
                            let mut b = bot.clone();
                            b.reports_to = Some(*id);
                            next = Some(b);
                        }
                    }
                });
                super::a11y_label(&r.response, "Choose manager");
                ui.end_row();
            }
        });
        egui::CollapsingHeader::new(RichText::new(format!("What a {} does", bot.role.label())).small().color(p.muted))
            .id_salt(("duties", bot.id))
            .show(ui, |ui| ui.label(RichText::new(bot.role.duties()).small().color(p.muted)));
        if !reports.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Direct reports:").small().color(p.muted));
                for r in &reports {
                    if ui.link(RichText::new(&r.name).small()).clicked() {
                        self.open_bot(r.id);
                    }
                }
            });
        }
        if let Some(b) = next
            && let Err(e) = self.engine.update_bot(&b)
        {
            self.toast(format!("{e:#}"));
        }
        ui.add_space(4.0);
    }

    fn details_tab_profile(&mut self, ui: &mut Ui, bot: &Bot) {
        let p = theme::palette(self.dark());
        let dir = self.paths.avatars();
        ui.vertical_centered(|ui| {
            let st = self.pet_state(bot.id);
            if avatar::show_state(ui, &bot.avatar, 92.0, st, &mut self.images, &dir)
                .on_hover_text(format!("{} · Change picture", st.label()))
                .clicked()
            {
                self.dialog = Some(Dialog::Avatar(bot.id, AvatarDraft::from(&bot.avatar)));
            }
        });
        ui.add_space(6.0);
        let mut changed = false;
        ui.label(RichText::new("Name").small().color(p.muted));
        let r = ui.add(egui::TextEdit::singleline(&mut self.details.name).desired_width(f32::INFINITY));
        super::a11y_label(&r, "Bot name");
        changed |= r.lost_focus() && self.details.name.trim() != bot.name;
        ui.label(RichText::new("Label").small().color(p.muted));
        let r = ui.add(egui::TextEdit::singleline(&mut self.details.label).hint_text("Add a label").desired_width(f32::INFINITY));
        super::a11y_label(&r, "Bot label");
        changed |= r.lost_focus() && self.details.label.trim() != bot.label;
        if changed {
            let mut b = bot.clone();
            b.name = self.details.name.trim().to_string();
            b.label = self.details.label.trim().to_string();
            if let Err(e) = self.engine.update_bot(&b) {
                self.toast(format!("{e:#}"));
            }
        }
        self.details_team(ui, bot);
        ui.horizontal(|ui| {
            let mut n = bot.notifications;
            if ui.checkbox(&mut n, "Notifications").on_hover_text("Alerts when it finishes or needs you").changed() {
                let mut b = bot.clone();
                b.notifications = n;
                let _ = self.engine.update_bot(&b);
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new("Job").strong());
        ui.label(
            RichText::new("What this bot owns, its sources, and what needs your approval. Saved as its Hermes SOUL.md.")
                .small()
                .color(p.muted),
        );
        let r = ui.add(egui::TextEdit::multiline(&mut self.details.description).desired_rows(5).desired_width(f32::INFINITY));
        super::a11y_label(&r, "Job description");
        let job_dirty = self.details.description != bot.description || self.details.model.trim() != bot.model;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Model").small().color(p.muted));
            let models = self.settings.models.clone();
            let m = ui.menu_button("Pick", |ui| match &models {
                Some(Ok(list)) => {
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        if ui.button("Provider default").clicked() {
                            self.details.model.clear();
                            ui.close();
                        }
                        for m in list {
                            if ui.button(m).clicked() {
                                self.details.model = m.clone();
                                ui.close();
                            }
                        }
                    });
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).small());
                }
                None => {
                    ui.label(RichText::new("Loading models…").small());
                }
            });
            if m.response.clicked() && !matches!(self.settings.models, Some(Ok(_))) {
                let (ps, tx) = (self.config().provider.clone(), self.tx.clone());
                self.settings.models = None;
                self.spawn(async move {
                    let _ = tx.send(super::UiMsg::Models(crate::provider::list_models(&ps).await.map_err(|e| format!("{e:#}"))));
                });
            }
            let r = ui.add(egui::TextEdit::singleline(&mut self.details.model).hint_text("provider default").desired_width(f32::INFINITY));
            super::a11y_label(&r, "Model override");
        });
        if ui.add_enabled(job_dirty, egui::Button::new("Save job")).clicked() {
            let mut b = bot.clone();
            b.description = self.details.description.clone();
            b.model = self.details.model.trim().to_string();
            match self.engine.update_bot(&b) {
                Ok(()) => self.toast(format!("Saved {}'s job.", b.name)),
                Err(e) => self.toast(format!("{e:#}")),
            }
        }

        ui.add_space(12.0);
        ui.label(RichText::new("Routines").strong());
        let routines = self.engine.store().routines(Some(bot.id)).unwrap_or_default();
        if routines.is_empty() {
            ui.label(RichText::new("Ask in chat to set a routine, or add one below.").small().color(p.muted));
        }
        let mut act: Option<(i64, &str)> = None;
        for r in &routines {
            egui::Frame::new()
                .fill(p.surface)
                .stroke(egui::Stroke::new(1.0, p.border))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let when = crate::schedule::Schedule::parse(&r.schedule).map(|s| s.describe()).unwrap_or_else(|_| r.schedule.clone());
                    ui.horizontal(|ui| {
                        let mut active = !r.paused;
                        if ui.checkbox(&mut active, RichText::new(&r.name).strong()).on_hover_text("Active").changed() {
                            act = Some((r.id, if active { "resume" } else { "pause" }));
                        }
                    });
                    let next = if r.paused {
                        "Paused".to_string()
                    } else {
                        r.next_run
                            .map(|t| format!("next {}", t.with_timezone(&chrono::Local).format("%a %d %b %H:%M")))
                            .unwrap_or_else(|| "on webhook".into())
                    };
                    ui.label(RichText::new(format!("{when} · {next}")).small().color(p.muted));
                    ui.add(egui::Label::new(RichText::new(&r.instruction).small()).wrap());
                    ui.horizontal(|ui| {
                        if ui.small_button("Test").on_hover_text("Run it now (real actions)").clicked() {
                            act = Some((r.id, "test"));
                        }
                        if ui.small_button("Edit").clicked() {
                            act = Some((r.id, "edit"));
                        }
                        if ui.small_button("History").clicked() {
                            act = Some((r.id, "history"));
                        }
                        if ui.small_button("Delete").clicked() {
                            act = Some((r.id, "delete"));
                        }
                    });
                    if r.schedule.trim().eq_ignore_ascii_case("webhook") {
                        let url = crate::bridge::webhook_url(&self.engine, r.id);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("POST to").small().color(p.muted));
                            if ui.small_button(&url).on_hover_text("Copy").clicked() {
                                ui.ctx().copy_text(url.clone());
                            }
                        });
                        if ui.small_button("Copy Authorization header").clicked() {
                            ui.ctx().copy_text(format!("Authorization: Bearer {}", r.webhook_key));
                        }
                    }
                    if self.details.open_runs == Some(r.id) {
                        let runs = self.engine.store().routine_runs(r.id).unwrap_or_default();
                        if runs.is_empty() {
                            ui.label(RichText::new("No runs yet").small().color(p.muted));
                        }
                        for run in runs {
                            let (s, c) = match run.status {
                                RunStatus::Running => ("Running", p.accent),
                                RunStatus::Succeeded => ("Succeeded", p.ok),
                                RunStatus::Failed => ("Failed", p.danger),
                            };
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(s).small().color(c));
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {}",
                                        run.started_at.with_timezone(&chrono::Local).format("%d %b %H:%M"),
                                        run.trigger
                                    ))
                                    .small()
                                    .color(p.muted),
                                );
                                if run.status == RunStatus::Failed {
                                    ui.label(RichText::new(crate::engine::one_line(&run.detail)).small().color(p.danger));
                                }
                            });
                        }
                    }
                });
            ui.add_space(4.0);
        }
        if let Some((id, what)) = act {
            let res = match what {
                "pause" => self.engine.set_routine_paused(id, true),
                "resume" => self.engine.set_routine_paused(id, false),
                "test" => self.engine.run_routine(id, "test", None).map(|_| ()),
                "delete" => self.engine.delete_routine(id),
                "history" => {
                    self.details.open_runs = if self.details.open_runs == Some(id) { None } else { Some(id) };
                    Ok(())
                }
                "edit" => {
                    if let Some(r) = routines.iter().find(|r| r.id == id) {
                        self.details.editing_routine = Some(id);
                        self.details.r_name = r.name.clone();
                        self.details.r_when = r.schedule.clone();
                        self.details.r_what = r.instruction.clone();
                    }
                    Ok(())
                }
                _ => Ok(()),
            };
            if let Err(e) = res {
                self.toast(format!("{e:#}"));
            }
        }
        egui::CollapsingHeader::new(if self.details.editing_routine.is_some() { "Edit routine" } else { "Add routine" })
            .id_salt("routine_form")
            .default_open(self.details.editing_routine.is_some())
            .show(ui, |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.details.r_name).hint_text("Name, e.g. Morning brief").desired_width(f32::INFINITY),
                );
                super::a11y_label(&r, "Routine name");
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.details.r_when)
                        .hint_text("When: weekdays at 8:30, every 2 hours, webhook…")
                        .desired_width(f32::INFINITY),
                );
                super::a11y_label(&r, "Routine schedule");
                if !self.details.r_when.trim().is_empty() {
                    match crate::schedule::Schedule::parse(&self.details.r_when) {
                        Ok(s) => ui.label(RichText::new(s.describe()).small().color(p.ok)),
                        Err(e) => ui.label(RichText::new(e.to_string()).small().color(p.danger)),
                    };
                }
                let r = ui.add(
                    egui::TextEdit::multiline(&mut self.details.r_what)
                        .hint_text("What each run does, where results go, what needs approval")
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                );
                super::a11y_label(&r, "Routine instruction");
                ui.horizontal(|ui| {
                    let label = if self.details.editing_routine.is_some() { "Save routine" } else { "Create routine" };
                    if ui.button(label).clicked() {
                        let res = match self.details.editing_routine {
                            Some(id) => self.engine.store().routine(id).and_then(|mut r| {
                                r.name = self.details.r_name.trim().to_string();
                                r.schedule = self.details.r_when.trim().to_string();
                                r.instruction = self.details.r_what.trim().to_string();
                                self.engine.update_routine(&r)
                            }),
                            None => self
                                .engine
                                .create_routine(bot.id, &self.details.r_name, &self.details.r_when, &self.details.r_what)
                                .map(|_| ()),
                        };
                        match res {
                            Ok(()) => {
                                self.details.r_name.clear();
                                self.details.r_when.clear();
                                self.details.r_what.clear();
                                self.details.editing_routine = None;
                            }
                            Err(e) => self.toast(format!("{e:#}")),
                        }
                    }
                    if self.details.editing_routine.is_some() && ui.button("Cancel").clicked() {
                        self.details.editing_routine = None;
                    }
                });
            });

        // Jobs the bot scheduled itself with Hermes's cronjob tool (not Crew routines).
        ui.add_space(6.0);
        let loaded = self.jobs.as_ref().filter(|(b, _)| *b == bot.id).map(|(_, r)| r.clone());
        ui.horizontal(|ui| {
            ui.label(RichText::new("Scheduled in Hermes").small().strong());
            if ui
                .small_button(if loaded.is_some() { "Refresh" } else { "Show" })
                .on_hover_text("Jobs the bot set up with Hermes's own scheduler")
                .clicked()
            {
                self.load_jobs(bot);
            }
        });
        match loaded {
            Some(Ok(jobs)) if jobs.is_empty() => {
                ui.label(RichText::new("None.").small().color(p.muted));
            }
            Some(Ok(jobs)) => {
                for j in jobs {
                    let title = if j.name.is_empty() { j.prompt.clone() } else { j.name.clone() };
                    ui.label(RichText::new(format!("{title} · {}{}", j.schedule, if j.enabled { "" } else { " · paused" })).small())
                        .on_hover_text(format!("{}\nNext: {}\nLast: {}", j.prompt, j.next_run, j.last_status));
                    ui.horizontal(|ui| {
                        let mut act = None;
                        if ui.small_button(if j.enabled { "Pause" } else { "Resume" }).clicked() {
                            act = Some(if j.enabled { "pause" } else { "resume" });
                        }
                        if ui.small_button("Run now").clicked() {
                            act = Some("run");
                        }
                        if ui.small_button("Delete").clicked() {
                            act = Some("delete");
                        }
                        if let Some(a) = act {
                            let (e, b, tx, id) = (self.engine.clone(), bot.clone(), self.tx.clone(), j.id.clone());
                            self.spawn(async move {
                                let r = e.hermes_job_action(&b, &id, a).await;
                                if let Err(err) = r {
                                    let _ = tx.send(super::UiMsg::Toast(format!("{err:#}")));
                                }
                                let jobs = e.hermes_jobs(&b).await.map_err(|e| format!("{e:#}"));
                                let _ = tx.send(super::UiMsg::Jobs(b.id, jobs));
                            });
                        }
                    });
                }
            }
            Some(Err(e)) => {
                ui.label(RichText::new(format!("Couldn't ask Hermes: {e}")).small().color(p.muted));
            }
            None => {}
        }

        ui.add_space(12.0);
        ui.label(RichText::new("Hermes profile").strong());
        let profile = if self.engine.per_bot_profiles() { bot.profile().to_string() } else { "default (shared)".into() };
        ui.label(RichText::new(format!("{profile} · {} in, {} out tokens", bot.tokens_in, bot.tokens_out)).small().color(p.muted));
        if let Some(dir) = self.engine.profile_dir(bot) {
            if ui.small_button("Open profile folder").clicked() {
                let _ = open::that(&dir);
            }
            if ui.small_button("Toolsets, skills, connections and channels…").clicked() {
                self.details_tab = DetailsTab::Tools;
            }
        }
    }

    fn details_tab_library(&mut self, ui: &mut Ui, bot: &Bot) {
        let p = theme::palette(self.dark());
        ui.label(RichText::new("Shared computer").strong());
        let ws = self.paths.workspace();
        ui.label(
            RichText::new(format!("Every bot works in {}. Files there are visible to all bots.", ws.display())).small().color(p.muted),
        );
        if ui.small_button("Open workspace").clicked() {
            let _ = open::that(&ws);
        }
        let stale =
            self.library_cache.as_ref().is_none_or(|(b, at, _, _)| *b != bot.id || at.elapsed() > std::time::Duration::from_secs(3));
        if stale {
            let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = vec![];
            let mut stack = vec![(ws.clone(), 0)];
            while let Some((d, depth)) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else { continue };
                for e in rd.flatten() {
                    let path = e.path();
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') || name == "node_modules" || name == "target" {
                        continue;
                    }
                    if path.is_dir() {
                        if depth < 4 {
                            stack.push((path, depth + 1));
                        }
                    } else if let Ok(m) = e.metadata() {
                        files.push((m.modified().unwrap_or(std::time::UNIX_EPOCH), path));
                    }
                }
                if files.len() > 2000 {
                    break;
                }
            }
            files.sort_by_key(|f| std::cmp::Reverse(f.0));
            files.truncate(30);
            let re = regex::Regex::new(r"https?://[^\s)>\]]+").expect("regex");
            let dm = self.dm_of.get(&bot.id).copied().unwrap_or_default();
            let msgs = self.engine.store().messages(dm, 400).unwrap_or_default();
            let mut links: Vec<String> = msgs
                .iter()
                .filter(|m| m.author == crate::store::Author::Bot(bot.id))
                .flat_map(|m| re.find_iter(&m.text).map(|x| x.as_str().trim_end_matches(['.', ',']).to_string()).collect::<Vec<_>>())
                .collect();
            links.reverse();
            let mut seen = std::collections::HashSet::new();
            links.retain(|l| seen.insert(l.clone()));
            self.library_cache = Some((bot.id, std::time::Instant::now(), files, links));
        }
        let (files, links) = self.library_cache.as_ref().map(|(_, _, f, l)| (f.clone(), l.clone())).unwrap_or_default();

        ui.add_space(4.0);
        if files.is_empty() {
            ui.label(RichText::new("No files yet.").small().color(p.muted));
        }
        for (_, f) in files.iter().take(30) {
            let rel = f.strip_prefix(&ws).unwrap_or(f).display().to_string();
            if ui.add(egui::Button::new(RichText::new(rel).small()).frame(false)).on_hover_text("Open").clicked() {
                let _ = open::that(f);
            }
        }
        ui.add_space(10.0);
        ui.label(RichText::new("Hermes sessions").strong());
        ui.label(
            RichText::new("Hermes's own record of this bot's conversations, including ones from its channels (Telegram, Discord, Slack).")
                .small()
                .color(p.muted),
        );
        let loaded = self.sessions.as_ref().filter(|(b, _)| *b == bot.id).map(|(_, r)| r.clone());
        if ui.small_button(if loaded.is_some() { "Refresh" } else { "Show sessions" }).clicked() {
            let (e, b, tx) = (self.engine.clone(), bot.clone(), self.tx.clone());
            self.spawn(async move {
                let r = e.hermes_sessions(&b).await.map_err(|e| format!("{e:#}"));
                let _ = tx.send(super::UiMsg::Sessions(b.id, r));
            });
        }
        match loaded {
            Some(Ok(list)) => {
                if list.is_empty() {
                    ui.label(RichText::new("None yet.").small().color(p.muted));
                }
                let cost: f64 = list.iter().filter_map(|s| s.cost).sum();
                if cost > 0.0 {
                    ui.label(RichText::new(format!("Estimated cost of these sessions: ${cost:.4}")).small().color(p.muted));
                }
                for sess in list.iter().take(25) {
                    let src = match sess.source.as_str() {
                        "api_server" | "" => "Crew".to_string(),
                        s => {
                            let mut c = s.chars();
                            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                        }
                    };
                    let when =
                        sess.last_active.map(|t| t.with_timezone(&chrono::Local).format("%b %d %H:%M").to_string()).unwrap_or_default();
                    let label = format!(
                        "{src} · {when} · {} msgs · {}",
                        sess.messages,
                        if sess.title.is_empty() { "(untitled)" } else { &sess.title }
                    );
                    if ui
                        .add(egui::Button::new(RichText::new(label).small()).frame(false))
                        .on_hover_text(format!("{} · {} tool calls · {} tokens", sess.id, sess.tool_calls, sess.tokens))
                        .clicked()
                    {
                        let title = format!("{} · {}", src, sess.id);
                        self.dialog = Some(super::Dialog::Transcript(title.clone(), None));
                        let (e, b, tx, id) = (self.engine.clone(), bot.clone(), self.tx.clone(), sess.id.clone());
                        self.spawn(async move {
                            let r = e.session_messages(&b, &id).await.map_err(|e| format!("{e:#}"));
                            let _ = tx.send(super::UiMsg::Transcript(title, r));
                        });
                    }
                }
            }
            Some(Err(e)) => {
                ui.label(RichText::new(format!("Couldn't ask Hermes: {e}")).small().color(p.muted));
            }
            None => {}
        }
        ui.add_space(10.0);
        ui.label(RichText::new("Links this bot sent").strong());
        if links.is_empty() {
            ui.label(RichText::new("None yet.").small().color(p.muted));
        }
        for l in links.iter().take(30) {
            ui.hyperlink_to(RichText::new(l).small(), l);
        }
    }

    fn details_tab_memory(&mut self, ui: &mut Ui, bot: &Bot) {
        let p = theme::palette(self.dark());
        if self.details.memory.is_none() {
            self.details.memory = self.engine.memory(bot);
        }
        ui.label(RichText::new(format!("{}'s memory", bot.name)).strong());
        ui.label(RichText::new("Stable preferences, rules you asked it to keep, and a work log: the bot decides what to save. Logins and cards don't belong here.").small().color(p.muted));
        let mut save = false;
        match self.details.memory.as_mut() {
            None => {
                ui.label(
                    RichText::new("Crew can't read this Hermes's files; ask the bot in chat to show, correct or forget a memory.")
                        .small()
                        .color(p.muted),
                );
            }
            Some((notes, user)) => {
                let mut remove: Option<(bool, usize)> = None;
                ui.label(RichText::new("Notes").small().strong());
                if notes.is_empty() {
                    ui.label(RichText::new("Nothing saved yet.").small().color(p.muted));
                }
                for (i, n) in notes.iter().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("✖").on_hover_text("Forget").clicked() {
                            remove = Some((true, i));
                        }
                        ui.label(RichText::new(n).small());
                    });
                }
                ui.label(RichText::new("About you").small().strong());
                for (i, n) in user.iter().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("✖").on_hover_text("Forget").clicked() {
                            remove = Some((false, i));
                        }
                        ui.label(RichText::new(n).small());
                    });
                }
                if let Some((is_note, i)) = remove {
                    if is_note {
                        notes.remove(i);
                    } else {
                        user.remove(i);
                    }
                    save = true;
                }
                ui.horizontal(|ui| {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.details.new_note)
                            .hint_text("Add a note")
                            .desired_width(ui.available_width() - 60.0),
                    );
                    super::a11y_label(&r, "New memory note");
                    if ui.button("Add").clicked() && !self.details.new_note.trim().is_empty() {
                        notes.push(std::mem::take(&mut self.details.new_note).trim().to_string());
                        save = true;
                    }
                });
            }
        }
        if save
            && let Some((n, u)) = self.details.memory.clone()
            && let Err(e) = self.engine.set_memory(bot, &n, &u)
        {
            self.toast(format!("{e:#}"));
        }
        ui.add_space(12.0);
        ui.label(RichText::new("Shared with every bot").strong());
        let facts = self.engine.store().facts().unwrap_or_default();
        let mut del = None;
        for (id, f) in &facts {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("✖").clicked() {
                    del = Some(*id);
                }
                ui.label(RichText::new(f).small());
            });
        }
        if let Some(id) = del {
            let _ = self.engine.store().delete_fact(id);
            self.engine.bump();
        }
        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.details.new_fact)
                    .hint_text("A fact every bot should know")
                    .desired_width(ui.available_width() - 60.0),
            );
            super::a11y_label(&r, "New shared fact");
            if ui.button("Add").clicked() {
                let f = std::mem::take(&mut self.details.new_fact);
                let _ = self.engine.store().add_fact(&f, None);
                self.engine.bump();
            }
        });
    }

    fn details_tab_handoffs(&mut self, ui: &mut Ui, bot: &Bot) {
        let p = theme::palette(self.dark());
        let hs: Vec<_> = self
            .engine
            .store()
            .handoffs(false)
            .unwrap_or_default()
            .into_iter()
            .filter(|h| h.from_bot == bot.id || h.to_bot == bot.id)
            .collect();
        if hs.is_empty() {
            ui.label(
                RichText::new("No handoffs yet. Bots hand work to each other with message_bot, or ask quick questions with ask_bot.")
                    .small()
                    .color(p.muted),
            );
        }
        for h in hs.iter().take(50) {
            let name = |id: BotId| self.bot(id).map(|b| b.name.clone()).unwrap_or_else(|| "?".into());
            let (s, c) = match h.status {
                HandoffStatus::Open => ("open", p.warn),
                HandoffStatus::Answered => ("answered", p.ok),
                HandoffStatus::Failed => ("failed", p.danger),
            };
            egui::Frame::new().fill(p.surface).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("#{} {} › {}", h.id, name(h.from_bot), name(h.to_bot))).small().strong());
                    ui.label(RichText::new(s).small().color(c));
                });
                ui.add(egui::Label::new(RichText::new(&h.task).small()).wrap());
                if !h.result.is_empty() {
                    ui.add(egui::Label::new(RichText::new(crate::engine::one_line(&h.result)).small().color(p.muted)).wrap());
                }
            });
            ui.add_space(4.0);
        }
    }

    fn group_details(&mut self, ui: &mut Ui, chat: &crate::store::Chat) {
        let p = theme::palette(self.dark());
        let dir = self.paths.avatars();
        ui.label(RichText::new(&chat.title).strong().size(17.0));
        ui.label(
            RichText::new(format!("{} bots · everyone in the group reads what each bot says", chat.members.len())).small().color(p.muted),
        );
        ui.add_space(8.0);
        let mut open = None;
        for m in &chat.members {
            if let Some(b) = self.bot(*m).cloned() {
                ui.horizontal(|ui| {
                    avatar::show(ui, &b.avatar, 26.0, &mut self.images, &dir);
                    if ui
                        .add(egui::Button::new(RichText::new(format!("{} · @{}", b.name, b.slug))).frame(false))
                        .on_hover_text("Open their chat")
                        .clicked()
                    {
                        open = Some(b.id);
                    }
                });
            }
        }
        if let Some(b) = open {
            self.open_bot(b);
        }
        ui.add_space(8.0);
        if ui.button("Edit members").clicked() {
            self.dialog = Some(Dialog::Members(chat.id, chat.members.clone()));
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new("Tips: give each bot one clear stage and owner. Approvals still appear here, and only you can answer them.")
                .small()
                .color(p.muted),
        );
    }
}
