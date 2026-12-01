//! The details pane's Tools tab: the Hermes features a bot gets — toolsets, thinking level,
//! skills, the user's own MCP connections and messaging channels (Telegram, Discord, Slack).

use egui::{RichText, Ui};

use super::{CrewApp, UiMsg, theme};
use crate::hermes::features::{self, CHANNELS, Channel, ChannelKind, McpServer, REASONING_LEVELS, SkillInfo, Toolset};
use crate::store::{Bot, BotId};

/// What the Tools tab shows for one bot (read once, refreshed after each change).
#[derive(Default)]
pub struct ToolsState {
    pub bot: Option<BotId>,
    pub toolsets: Option<Result<Vec<Toolset>, String>>,
    pub hermes_skills: Vec<(String, String)>,
    pub skills: Vec<SkillInfo>,
    pub connections: Vec<McpServer>,
    pub channels: Vec<(ChannelKind, Channel)>,
    pub reasoning: String,
    pub loaded: bool,
    // forms
    pub new_skill: (String, String, String),
    pub show_new_skill: bool,
    pub new_conn: ConnDraft,
    pub show_new_conn: bool,
    pub editing_channel: Option<(ChannelKind, Channel)>,
}

#[derive(Default, Clone)]
pub struct ConnDraft {
    pub name: String,
    pub remote: bool,
    pub url: String,
    pub headers: String,
    pub command: String,
    pub env: String,
}

impl ConnDraft {
    pub fn to_server(&self) -> McpServer {
        if self.remote {
            McpServer {
                name: self.name.trim().into(),
                url: self.url.trim().into(),
                headers: McpServer::pairs(&self.headers, ':'),
                ..Default::default()
            }
        } else {
            let (command, args) = McpServer::command_line(&self.command);
            McpServer { name: self.name.trim().into(), command, args, env: McpServer::pairs(&self.env, '='), ..Default::default() }
        }
    }
}

/// Toolset labels start with an emoji the default fonts can't draw; keep the words.
fn plain(label: &str) -> String {
    label.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string()
}

impl CrewApp {
    fn load_tools(&mut self, bot: &Bot) {
        let t = &mut self.tools;
        if t.bot != Some(bot.id) {
            *t = ToolsState { bot: Some(bot.id), new_conn: ConnDraft { remote: true, ..Default::default() }, ..Default::default() };
        }
        if t.loaded {
            return;
        }
        t.skills = self.engine.bot_skills(bot, &t.hermes_skills);
        t.connections = self.engine.connections(bot);
        t.channels = CHANNELS.iter().map(|k| (*k, self.engine.channel(bot, *k))).collect();
        t.reasoning = self.engine.reasoning_effort(bot);
        t.loaded = true;
        if t.toolsets.is_none() {
            t.toolsets = Some(Err("Loading…".into()));
            let (e, b, tx) = (self.engine.clone(), bot.clone(), self.tx.clone());
            self.spawn(async move {
                let r = e.toolsets(&b).await.map_err(|e| format!("{e:#}"));
                let skills = e.hermes_skills(&b).await;
                let _ = tx.send(UiMsg::Tools(b.id, r, skills));
            });
        }
    }

    pub(super) fn tools_reload(&mut self) {
        self.tools.loaded = false;
    }

    pub(super) fn details_tab_tools(&mut self, ui: &mut Ui, bot: &Bot) {
        let p = theme::palette(self.dark());
        if self.engine.profile_dir(bot).is_none() {
            ui.label(
                RichText::new("Bots share the gateway's default profile here, so they can't have their own tools. Set the gateway's HERMES_HOME in Settings › Hermes.")
                    .small()
                    .color(p.muted),
            );
            return;
        }
        self.load_tools(bot);
        if let Some(why) = self.engine.pending_restart() {
            egui::Frame::new().fill(p.surface).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.label(RichText::new(&why).small().color(p.warn));
                if self.config().backend.is_managed() {
                    if ui.button("Restart Hermes").clicked() {
                        let (e, tx) = (self.engine.clone(), self.tx.clone());
                        self.spawn(async move {
                            let r = e.restart_gateway().await.map(|_| "Hermes restarted.".to_string()).unwrap_or_else(|e| format!("{e:#}"));
                            let _ = tx.send(UiMsg::Toast(r));
                        });
                    }
                } else {
                    ui.label(RichText::new("Restart your Hermes gateway (hermes gateway restart).").small().color(p.muted));
                }
            });
            ui.add_space(6.0);
        }
        let mut changed = false;

        // ---- toolsets
        let summary = match &self.tools.toolsets {
            Some(Ok(list)) => format!("Toolsets · {} of {} on", list.iter().filter(|t| t.enabled).count(), list.len()),
            _ => "Toolsets".to_string(),
        };
        let mut new_list: Option<Option<Vec<String>>> = None;
        egui::CollapsingHeader::new(RichText::new(summary).strong()).id_salt(("toolsets", bot.id)).show(ui, |ui| {
            ui.label(
                RichText::new(format!("The Hermes tool families {} can use. Changes apply from its next message.", bot.name))
                    .small()
                    .color(p.muted),
            );
            match self.tools.toolsets.clone() {
                Some(Ok(list)) => {
                    for t in &list {
                        let mut on = t.enabled;
                        ui.horizontal(|ui| {
                            let r = ui.checkbox(&mut on, plain(&t.label)).on_hover_text(format!(
                                "{}\nTools: {}",
                                t.description,
                                t.tools.join(", ")
                            ));
                            if !t.configured {
                                ui.label(RichText::new("needs setup in Hermes").small().color(p.warn));
                            }
                            if r.changed() {
                                let names: Vec<String> =
                                    list.iter().filter(|x| if x.name == t.name { on } else { x.enabled }).map(|x| x.name.clone()).collect();
                                new_list = Some(Some(names));
                            }
                        });
                    }
                    if features::toolsets(&self.engine.profile_dir(bot).unwrap_or_default()).is_some()
                        && ui.small_button("Use Hermes's defaults").clicked()
                    {
                        new_list = Some(None);
                    }
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(if e == "Loading…" { e } else { format!("Couldn't ask Hermes: {e}") }).small().color(p.muted));
                }
                None => {}
            }
        });
        if let Some(list) = new_list {
            match self.engine.set_toolsets(bot, list.as_deref()) {
                Ok(()) => {
                    self.tools.toolsets = None; // re-read what Hermes now reports
                    changed = true;
                }
                Err(e) => self.toast(format!("{e:#}")),
            }
        }

        // ---- thinking
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Thinking").strong());
            let cur = if self.tools.reasoning.is_empty() { "Model default".to_string() } else { self.tools.reasoning.clone() };
            let r = egui::ComboBox::from_id_salt(("reasoning", bot.id)).selected_text(cur).show_ui(ui, |ui| {
                for l in REASONING_LEVELS {
                    let label = if l.is_empty() { "Model default" } else { l };
                    if ui.selectable_label(self.tools.reasoning == l, label).clicked() && self.tools.reasoning != l {
                        match self.engine.set_reasoning_effort(bot, l) {
                            Ok(()) => changed = true,
                            Err(e) => self.toast(format!("{e:#}")),
                        }
                    }
                }
            });
            super::a11y_label(&r.response, "Thinking level");
        });
        ui.label(RichText::new("How hard the model thinks before answering (models that support it).").small().color(p.muted));

        // ---- skills
        ui.add_space(10.0);
        ui.label(RichText::new("Skills").strong());
        ui.label(RichText::new("Saved procedures Hermes loads when they fit the task. Bots also write their own when you ask them to remember how to do something.").small().color(p.muted));
        let skills = self.tools.skills.clone();
        if skills.is_empty() {
            ui.label(RichText::new("None yet.").small().color(p.muted));
        }
        let others: Vec<Bot> = self.bots.iter().filter(|b| b.id != bot.id).cloned().collect();
        for sk in &skills {
            ui.horizontal(|ui| {
                let mut on = sk.enabled;
                if ui.checkbox(&mut on, &sk.name).on_hover_text(&sk.description).changed() {
                    match self.engine.set_skill_enabled(bot, &sk.name, on) {
                        Ok(()) => changed = true,
                        Err(e) => self.toast(format!("{e:#}")),
                    }
                }
                if let Some(dir) = &sk.dir {
                    if ui.small_button("Open").clicked() {
                        let _ = open::that(dir.join("SKILL.md"));
                    }
                    ui.menu_button(RichText::new("Copy to").small(), |ui| {
                        for o in &others {
                            if ui.button(&o.name).clicked() {
                                match self.engine.copy_skill(dir, o) {
                                    Ok(_) => self.toast(format!("Copied {} to {}.", sk.name, o.name)),
                                    Err(e) => self.toast(format!("{e:#}")),
                                }
                                ui.close();
                            }
                        }
                    });
                    if ui.small_button("Delete").clicked() {
                        match features::delete_skill(dir) {
                            Ok(()) => changed = true,
                            Err(e) => self.toast(format!("{e:#}")),
                        }
                    }
                } else {
                    ui.label(RichText::new("from Hermes").small().color(p.muted));
                }
            });
        }
        if !self.tools.show_new_skill {
            if ui.small_button("+ New skill").clicked() {
                self.tools.show_new_skill = true;
            }
        } else {
            let (n, d, steps) = &mut self.tools.new_skill;
            let r = ui.add(egui::TextEdit::singleline(n).hint_text("Name, e.g. Weekly expense report").desired_width(f32::INFINITY));
            super::a11y_label(&r, "Skill name");
            let r = ui.add(egui::TextEdit::singleline(d).hint_text("When to use it").desired_width(f32::INFINITY));
            super::a11y_label(&r, "Skill description");
            let r = ui.add(
                egui::TextEdit::multiline(steps).hint_text("The steps, sources and checks").desired_rows(4).desired_width(f32::INFINITY),
            );
            super::a11y_label(&r, "Skill steps");
            ui.horizontal(|ui| {
                if ui.button("Save skill").clicked() {
                    let (n, d, s) = self.tools.new_skill.clone();
                    match self.engine.write_skill(bot, &n, &d, &s) {
                        Ok(_) => {
                            self.tools.new_skill = Default::default();
                            self.tools.show_new_skill = false;
                            changed = true;
                        }
                        Err(e) => self.toast(format!("{e:#}")),
                    }
                }
                if ui.button("Cancel").clicked() {
                    self.tools.show_new_skill = false;
                }
            });
        }

        // ---- connections
        ui.add_space(10.0);
        ui.label(RichText::new("Connections").strong());
        ui.label(
            RichText::new(format!(
                "MCP servers only {} uses: a remote URL, or a command Hermes runs (it runs where Hermes runs).",
                bot.name
            ))
            .small()
            .color(p.muted),
        );
        let conns = self.tools.connections.clone();
        for c in &conns {
            ui.horizontal(|ui| {
                let mut on = c.enabled;
                let what = if c.url.is_empty() { format!("{} {}", c.command, c.args.join(" ")) } else { c.url.clone() };
                if ui.checkbox(&mut on, &c.name).on_hover_text(&what).changed() {
                    let s = McpServer { enabled: on, ..c.clone() };
                    match self.engine.add_connection(bot, &s) {
                        Ok(()) => changed = true,
                        Err(e) => self.toast(format!("{e:#}")),
                    }
                }
                ui.label(RichText::new(crate::engine::one_line(&what).chars().take(42).collect::<String>()).small().color(p.muted));
                if ui.small_button("Remove").clicked() {
                    match self.engine.remove_connection(bot, &c.name) {
                        Ok(()) => changed = true,
                        Err(e) => self.toast(format!("{e:#}")),
                    }
                }
            });
        }
        if !self.tools.show_new_conn {
            if ui.small_button("+ Add connection").clicked() {
                self.tools.show_new_conn = true;
            }
        } else {
            let d = &mut self.tools.new_conn;
            let r = ui.add(egui::TextEdit::singleline(&mut d.name).hint_text("Name, e.g. github").desired_width(f32::INFINITY));
            super::a11y_label(&r, "Connection name");
            ui.horizontal(|ui| {
                ui.radio_value(&mut d.remote, true, "Remote URL");
                ui.radio_value(&mut d.remote, false, "Local command");
            });
            if d.remote {
                let r = ui.add(egui::TextEdit::singleline(&mut d.url).hint_text("https://…/mcp").desired_width(f32::INFINITY));
                super::a11y_label(&r, "Connection URL");
                let r = ui.add(
                    egui::TextEdit::multiline(&mut d.headers)
                        .hint_text("Headers, one per line: Authorization: Bearer …")
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
                super::a11y_label(&r, "Connection headers");
            } else {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut d.command)
                        .hint_text("npx -y @modelcontextprotocol/server-github")
                        .desired_width(f32::INFINITY),
                );
                super::a11y_label(&r, "Connection command");
                let r = ui.add(
                    egui::TextEdit::multiline(&mut d.env)
                        .hint_text("Environment, one per line: GITHUB_TOKEN=…")
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
                super::a11y_label(&r, "Connection environment");
            }
            ui.horizontal(|ui| {
                if ui.button("Save connection").clicked() {
                    let s = self.tools.new_conn.to_server();
                    match self.engine.add_connection(bot, &s) {
                        Ok(()) => {
                            self.tools.new_conn = ConnDraft { remote: true, ..Default::default() };
                            self.tools.show_new_conn = false;
                            changed = true;
                            if self.engine.hermes_is_modern() {
                                self.toast(format!("{} connects within a minute; its tools are named mcp__{}__….", s.name, s.name));
                            }
                        }
                        Err(e) => self.toast(format!("{e:#}")),
                    }
                }
                if ui.button("Cancel").clicked() {
                    self.tools.show_new_conn = false;
                }
            });
        }

        // ---- channels
        ui.add_space(10.0);
        ui.label(RichText::new("Channels").strong());
        ui.label(
            RichText::new(format!(
                "Reach {} from your phone. Hermes answers there itself (those chats stay in Hermes); people not on the allow-list get a pairing code you approve with `hermes pairing`.",
                bot.name
            ))
            .small()
            .color(p.muted),
        );
        let channels = self.tools.channels.clone();
        for (kind, ch) in &channels {
            let editing = self.tools.editing_channel.as_ref().is_some_and(|(k, _)| k == kind);
            ui.horizontal(|ui| {
                ui.label(RichText::new(kind.label()).small().strong());
                if ch.is_set() {
                    ui.label(RichText::new(format!("connected · {}", features::mask(&ch.token))).small().color(p.ok));
                    if !ch.allowed.is_empty() {
                        ui.label(RichText::new(format!("allowed: {}", ch.allowed)).small().color(p.muted));
                    }
                } else {
                    ui.label(RichText::new("not connected").small().color(p.muted));
                }
                if !editing && ui.small_button(if ch.is_set() { "Edit" } else { "Connect" }).on_hover_text(kind.help()).clicked() {
                    self.tools.editing_channel = Some((*kind, ch.clone()));
                }
                if ch.is_set() && !editing && ui.small_button("Disconnect").clicked() {
                    match self.engine.set_channel(bot, *kind, &Channel::default()) {
                        Ok(()) => changed = true,
                        Err(e) => self.toast(format!("{e:#}")),
                    }
                }
            });
            if editing && let Some((k, draft)) = self.tools.editing_channel.as_mut() {
                ui.label(RichText::new(k.help()).small().color(p.muted));
                let r =
                    ui.add(egui::TextEdit::singleline(&mut draft.token).hint_text("Bot token").password(true).desired_width(f32::INFINITY));
                super::a11y_label(&r, &format!("{} token", k.label()));
                if k.app_token_var().is_some() {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut draft.app_token)
                            .hint_text("App-level token (xapp-…)")
                            .password(true)
                            .desired_width(f32::INFINITY),
                    );
                    super::a11y_label(&r, "Slack app token");
                }
                let r = ui.add(
                    egui::TextEdit::singleline(&mut draft.allowed)
                        .hint_text("Allowed user IDs, comma separated")
                        .desired_width(f32::INFINITY),
                );
                super::a11y_label(&r, &format!("{} allowed users", k.label()));
                let (save, cancel) = ui.horizontal(|ui| (ui.button("Save").clicked(), ui.button("Cancel").clicked())).inner;
                if save {
                    let (k, d) = (*k, draft.clone());
                    match self.engine.set_channel(bot, k, &d) {
                        Ok(()) => {
                            self.tools.editing_channel = None;
                            changed = true;
                        }
                        Err(e) => self.toast(format!("{e:#}")),
                    }
                } else if cancel {
                    self.tools.editing_channel = None;
                }
            }
        }
        if changed {
            self.tools_reload();
        }
    }

    pub(super) fn on_tools_loaded(&mut self, bot: BotId, r: Result<Vec<Toolset>, String>, skills: Vec<(String, String)>) {
        if self.tools.bot == Some(bot) {
            self.tools.toolsets = Some(r);
            self.tools.hermes_skills = skills;
            self.tools.loaded = false;
        }
    }
}
