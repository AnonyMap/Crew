//! Settings: you (shared facts, time zone), appearance, the Hermes backend, the model
//! provider, Auto-review rules, importing memory, and about.

use egui::{RichText, Ui};

use super::{CrewApp, UiMsg, View, theme};
use crate::config::{BackendMode, Config, NetworkMode, PRESETS, ThemePref};
use crate::store::RuleKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    General,
    Hermes,
    Provider,
    AutoReview,
    About,
}

pub struct SettingsDraft {
    pub cfg: Config,
    pub models: Option<Result<Vec<String>, String>>,
    pub test: Option<Result<String, String>>,
    pub logs: Option<String>,
    pub new_rule: String,
    pub new_rule_kind: RuleKind,
    pub editing_rule: Option<(i64, String, RuleKind)>,
    pub import_text: String,
}

impl SettingsDraft {
    pub fn from(c: &Config) -> Self {
        Self {
            cfg: c.clone(),
            models: None,
            test: None,
            logs: None,
            new_rule: String::new(),
            new_rule_kind: RuleKind::Allow,
            editing_rule: None,
            import_text: String::new(),
        }
    }
}

fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str, password: bool) -> egui::Response {
    ui.label(RichText::new(label).small());
    let r = ui.add(egui::TextEdit::singleline(value).hint_text(hint).password(password).desired_width(f32::INFINITY));
    super::a11y_label(&r, label);
    r
}

impl CrewApp {
    pub(super) fn settings_view(&mut self, ui: &mut Ui, tab: Tab) {
        let p = theme::palette(self.dark());
        ui.horizontal(|ui| {
            if ui.button("‹ Back").clicked() {
                self.view = View::Home;
                if let Some(b) = self.bots.iter().find(|b| b.primary).map(|b| b.id) {
                    self.open_bot(b);
                }
            }
            ui.label(RichText::new("Settings").size(20.0).strong());
        });
        ui.horizontal(|ui| {
            for (t, l) in [
                (Tab::General, "General"),
                (Tab::Hermes, "Hermes"),
                (Tab::Provider, "Model provider"),
                (Tab::AutoReview, "Auto-review"),
                (Tab::About, "About"),
            ] {
                if ui.selectable_label(tab == t, l).clicked() {
                    self.view = View::Settings(t);
                }
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().id_salt("settings").auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(720.0);
            match tab {
                Tab::General => self.settings_general(ui),
                Tab::Hermes => self.settings_hermes(ui),
                Tab::Provider => self.settings_provider(ui),
                Tab::AutoReview => self.settings_rules(ui),
                Tab::About => {
                    ui.label(RichText::new(format!("Crew {}", env!("CARGO_PKG_VERSION"))).strong());
                    ui.label(RichText::new("Grok-Bot-style bots on Hermes Agent profiles. Each bot is a Hermes profile; Crew adds the team: roster, group chats, handoffs, routines and approvals.").color(p.muted));
                    ui.label(RichText::new(format!("Data: {}", self.paths.root.display())).small().color(p.muted));
                    if ui.button("Open data folder").clicked() {
                        let _ = open::that(&self.paths.root);
                    }
                }
            }
        });
    }

    fn save_settings(&mut self, reconnect: bool) {
        let new = self.settings.cfg.clone();
        let res = self.engine.update_config(|c| {
            let ui_keep = c.ui.clone();
            *c = new;
            c.ui.show_details = ui_keep.show_details;
            c.ui.team_view = ui_keep.team_view;
        });
        match res {
            Ok(()) => {
                let _ = self.engine.write_all_profiles();
                self.toast("Saved.");
                if reconnect {
                    self.reconnect();
                }
            }
            Err(e) => self.toast(format!("{e:#}")),
        }
    }

    fn settings_general(&mut self, ui: &mut Ui) {
        let p = theme::palette(self.dark());
        let d = &mut self.settings;
        ui.label(RichText::new("You").strong());
        field(ui, "Your name", &mut d.cfg.about.name, "shared with every bot", false);
        field(ui, "Time zone", &mut d.cfg.about.timezone, "e.g. America/New_York (blank = this computer's)", false);
        if !d.cfg.about.timezone.trim().is_empty() && d.cfg.about.timezone.trim().parse::<chrono_tz::Tz>().is_err() {
            ui.label(RichText::new("Unknown time zone name").small().color(p.danger));
        }
        ui.add_space(8.0);
        ui.label(RichText::new("Appearance").strong());
        ui.horizontal(|ui| {
            ui.radio_value(&mut d.cfg.ui.theme, ThemePref::Dark, "Dark");
            ui.radio_value(&mut d.cfg.ui.theme, ThemePref::Light, "Light");
        });
        ui.horizontal(|ui| {
            ui.label("Text size");
            ui.add(egui::Slider::new(&mut d.cfg.ui.scale, super::TEXT_MIN..=super::TEXT_MAX).step_by(0.05));
            ui.label(RichText::new("Ctrl+= / Ctrl+- / Ctrl+0 anywhere").small().color(p.muted));
        });
        ui.checkbox(&mut d.cfg.ui.animate, "Animate bots")
            .on_hover_text("Bots breathe, blink, bounce while they work and celebrate when they finish. Off: still pictures (less CPU).");
        ui.add_space(8.0);
        ui.label(RichText::new("Bots").strong());
        field(ui, "Primary bot check-in time", &mut d.cfg.behaviour.checkin_time, "HH:MM, blank = off", false);
        ui.checkbox(
            &mut d.cfg.behaviour.chain_of_command,
            "Chain of command: bots message their manager, reports and teammates, and escalate the rest",
        )
        .on_hover_text("Off: any bot can message any other bot");
        ui.checkbox(&mut d.cfg.behaviour.follow_up_handoffs, "When a handoff comes back, give the bot that asked a turn to act on it");
        ui.horizontal(|ui| {
            ui.label("Nudge stalled handoffs after (minutes, 0 = never)");
            ui.add(egui::DragValue::new(&mut d.cfg.behaviour.nudge_after_minutes).range(0..=1440));
        });
        ui.checkbox(&mut d.cfg.behaviour.model_routing, "Use the model to decide who answers unaddressed group messages");
        ui.checkbox(&mut d.cfg.behaviour.desktop_notifications, "Desktop notifications (while Crew isn't focused)");
        ui.horizontal(|ui| {
            ui.label("Messages of history per turn");
            ui.add(egui::DragValue::new(&mut d.cfg.behaviour.history_messages).range(4..=200));
        });
        ui.add_space(10.0);
        if ui.button(RichText::new("Save").strong()).clicked() {
            self.save_settings(false);
        }
        ui.add_space(16.0);
        ui.label(RichText::new("Import memory").strong());
        ui.label(RichText::new("Ask your other assistant: \"List everything you remember about me, one fact per line.\" Paste its answer here; it goes to your primary bot's memory.").small().color(p.muted));
        let r = ui.add(egui::TextEdit::multiline(&mut self.settings.import_text).desired_rows(4).desired_width(f32::INFINITY));
        super::a11y_label(&r, "Memory to import");
        if ui.button("Add to memory").clicked() {
            match self.engine.import_memory(&self.settings.import_text) {
                Ok(n) => {
                    self.toast(format!("Added {n} memories to your primary bot."));
                    self.settings.import_text.clear();
                }
                Err(e) => self.toast(format!("{e:#}")),
            }
        }
    }

    fn settings_hermes(&mut self, ui: &mut Ui) {
        let p = theme::palette(self.dark());
        let state = self.engine.backend_state();
        ui.label(
            RichText::new(match &state {
                crate::engine::BackendState::Ready => "Connected".to_string(),
                crate::engine::BackendState::Starting(s) => s.clone(),
                crate::engine::BackendState::Error(e) => format!("Not connected: {e}"),
            })
            .color(match state {
                crate::engine::BackendState::Ready => p.ok,
                crate::engine::BackendState::Starting(_) => p.warn,
                _ => p.danger,
            }),
        );
        if let Some(t) = self.engine.bridge_seen() {
            ui.label(RichText::new(format!("Team tools: Hermes last talked to Crew's bridge {}s ago", t.as_secs())).small().color(p.muted));
        }
        if state == crate::engine::BackendState::Ready {
            let generation = if self.engine.hermes_is_modern() {
                "Hermes 0.21 or newer: steering, connections and channels apply without a restart"
            } else {
                "Hermes 0.19/0.20: new connections and channels need a gateway restart; no steering"
            };
            ui.label(RichText::new(generation).small().color(p.muted));
        }
        ui.add_space(6.0);
        let d = &mut self.settings;
        for m in [BackendMode::Container, BackendMode::LocalProcess, BackendMode::Existing] {
            ui.radio_value(&mut d.cfg.backend, m, m.label());
        }
        ui.add_space(6.0);
        match d.cfg.backend {
            BackendMode::Container => {
                field(ui, "Runtime", &mut d.cfg.container.runtime, "docker or podman (blank = detect)", false);
                field(ui, "Image", &mut d.cfg.container.image, "nousresearch/hermes-agent:latest", false);
                field(ui, "Container name", &mut d.cfg.container.name, "crew-hermes", false);
                ui.horizontal(|ui| {
                    ui.label("Port");
                    ui.add(egui::DragValue::new(&mut d.cfg.container.port).range(1024..=65535));
                    ui.radio_value(&mut d.cfg.container.network, NetworkMode::Host, "Host network");
                    ui.radio_value(&mut d.cfg.container.network, NetworkMode::Bridge, "Bridge network");
                });
                field(ui, "Extra docker run arguments", &mut d.cfg.container.extra_args, "e.g. --memory 4g", false);
                ui.label(
                    RichText::new(format!(
                        "Data volume: {} is /opt/data; the shared workspace is /workspace",
                        self.paths.managed_hermes_home().display()
                    ))
                    .small()
                    .color(p.muted),
                );
            }
            BackendMode::LocalProcess => {
                field(ui, "hermes executable", &mut d.cfg.local.hermes_bin, "blank = from PATH", false);
                ui.horizontal(|ui| {
                    ui.label("Port");
                    ui.add(egui::DragValue::new(&mut d.cfg.local.port).range(1024..=65535));
                });
                ui.label(RichText::new(format!("HERMES_HOME: {}", self.paths.managed_hermes_home().display())).small().color(p.muted));
            }
            BackendMode::Existing => {
                field(ui, "Gateway URL", &mut d.cfg.existing.url, "http://127.0.0.1:8642", false);
                field(ui, "API key (API_SERVER_KEY)", &mut d.cfg.existing.api_key, "", true);
                field(ui, "Its HERMES_HOME on this machine (optional)", &mut d.cfg.existing.hermes_home, "~/.hermes", false);
                ui.label(RichText::new("With the folder, each bot gets its own Hermes profile (needs gateway.multiplex_profiles). Without it, bots share the gateway's default profile and memory.").small().color(p.muted));
                ui.checkbox(&mut d.cfg.existing.apply_provider, "Write Crew's model provider into the bot profiles");
            }
        }
        ui.add_space(8.0);
        let mut save = false;
        let mut start = false;
        let mut stop = false;
        let mut logs = false;
        let mut multiplex = false;
        ui.horizontal(|ui| {
            save = ui.button(RichText::new("Save and connect").strong()).clicked();
            if d.cfg.backend.is_managed() {
                start = ui.button("Start").clicked();
                stop = ui.button("Stop").clicked();
            }
            logs = ui.button("Show logs").clicked();
            if d.cfg.backend == BackendMode::Existing && !d.cfg.existing.hermes_home.trim().is_empty() {
                multiplex = ui
                    .button("Enable multiplex_profiles")
                    .on_hover_text("Edits that gateway's config.yaml; restart it afterwards")
                    .clicked();
            }
        });
        if save || start {
            self.save_settings(true);
        }
        if stop {
            let e = self.engine.clone();
            let tx = self.tx.clone();
            self.spawn(async move {
                if let Err(err) = e.stop_backend().await {
                    let _ = tx.send(UiMsg::Toast(format!("{err:#}")));
                }
            });
        }
        if logs {
            let e = self.engine.clone();
            let tx = self.tx.clone();
            self.spawn(async move {
                let _ = tx.send(UiMsg::Logs(e.backend_logs().await));
            });
        }
        if multiplex {
            let home = crate::config::expand_path(&self.settings.cfg.existing.hermes_home);
            match crate::hermes::home::HomeWriter::new(home).enable_multiplex() {
                Ok(()) => self.toast("Turned on gateway.multiplex_profiles. Restart that Hermes gateway, then Save and connect."),
                Err(e) => self.toast(format!("{e:#}")),
            }
        }
        if let Some(l) = &self.settings.logs {
            egui::ScrollArea::vertical().id_salt("logs").max_height(260.0).stick_to_bottom(true).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(l).monospace().small()).wrap());
            });
        }
    }

    fn settings_provider(&mut self, ui: &mut Ui) {
        let p = theme::palette(self.dark());
        ui.label(RichText::new("Any OpenAI-compatible endpoint. Crew writes it into Hermes as a custom provider for every bot (each bot can override the model in its details).").small().color(p.muted));
        let d = &mut self.settings;
        let r = egui::ComboBox::from_id_salt("settings_preset")
            .selected_text(if d.cfg.provider.label.is_empty() { "Preset…" } else { &d.cfg.provider.label })
            .show_ui(ui, |ui| {
                for pr in PRESETS {
                    if ui.selectable_label(false, pr.label).clicked() {
                        d.cfg.provider.label = pr.label.into();
                        d.cfg.provider.base_url = pr.base_url.into();
                        if !pr.model.is_empty() {
                            d.cfg.provider.model = pr.model.into();
                        }
                    }
                }
            });
        super::a11y_label(&r.response, "Provider preset");
        field(ui, "Label", &mut d.cfg.provider.label, "DeepInfra", false);
        field(ui, "Base URL", &mut d.cfg.provider.base_url, "https://api.deepinfra.com/v1/openai", false);
        field(ui, "API key", &mut d.cfg.provider.api_key, "", true);
        field(ui, "Model", &mut d.cfg.provider.model, "model id", false);
        let mut test = false;
        let mut list = false;
        let mut save = false;
        ui.horizontal(|ui| {
            save = ui.button(RichText::new("Save").strong()).clicked();
            test = ui.button("Test connection").clicked();
            list = ui.button("List models").clicked();
        });
        if test {
            let ps = d.cfg.provider.clone();
            let tx = self.tx.clone();
            self.rt.spawn(async move {
                let _ = tx.send(UiMsg::ProviderTest(crate::provider::test(&ps).await));
            });
        }
        if list {
            let ps = d.cfg.provider.clone();
            let tx = self.tx.clone();
            self.rt.spawn(async move {
                let _ = tx.send(UiMsg::Models(crate::provider::list_models(&ps).await.map_err(|e| format!("{e:#}"))));
            });
        }
        match &self.settings.test {
            Some(Ok(s)) => {
                ui.label(RichText::new(s).small().color(p.ok));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).small().color(p.danger));
            }
            None => {}
        }
        if let Some(m) = self.settings.models.clone() {
            match m {
                Ok(list) => {
                    ui.label(RichText::new(format!("{} chat models", list.len())).small().color(p.muted));
                    egui::ScrollArea::vertical().id_salt("models").max_height(220.0).show(ui, |ui| {
                        for id in list {
                            if ui.selectable_label(self.settings.cfg.provider.model == id, &id).clicked() {
                                self.settings.cfg.provider.model = id;
                            }
                        }
                    });
                }
                Err(e) => {
                    ui.label(RichText::new(e).small().color(p.danger));
                }
            }
        }
        if save {
            // The model lives in every profile's config.yaml: rewrite them, and the gateway's.
            self.save_settings(true);
        }
    }

    fn settings_rules(&mut self, ui: &mut Ui) {
        let p = theme::palette(self.dark());
        ui.label(RichText::new("Auto-review").strong());
        ui.label(
            RichText::new("Hermes reviews every command and tool call and asks before risky ones (its smart approvals). Crew shows those as approval cards. Rules answer them for you: Ask first always stops, Allow automatically skips the card, and Ask first wins when both match.")
                .small()
                .color(p.muted),
        );
        let mut on = self.settings.cfg.behaviour.auto_review;
        if ui.checkbox(&mut on, "Auto-review on").changed() {
            self.settings.cfg.behaviour.auto_review = on;
            self.save_settings(false);
        }
        if !on {
            ui.label(RichText::new("Off: actions run unchecked. Your rules are kept for when you turn it back on.").small().color(p.warn));
        }
        ui.add_space(8.0);
        ui.label(RichText::new("Custom rules").strong());
        let rules = self.engine.store().rules().unwrap_or_default();
        let mut delete = None;
        let mut start_edit = None;
        for r in &rules {
            ui.horizontal_wrapped(|ui| {
                let (k, c) = if r.kind == RuleKind::Allow { ("Allow automatically", p.ok) } else { ("Ask first", p.warn) };
                ui.label(RichText::new(k).small().color(c));
                ui.label(&r.text);
                if ui.small_button("Edit").clicked() {
                    start_edit = Some((r.id, r.text.clone(), r.kind));
                }
                if ui.small_button("Delete Rule").clicked() {
                    delete = Some(r.id);
                }
            });
        }
        if let Some(id) = delete {
            let _ = self.engine.store().delete_rule(id);
            self.engine.bump();
        }
        if start_edit.is_some() {
            self.settings.editing_rule = start_edit;
        }
        if let Some((id, mut text, mut kind)) = self.settings.editing_rule.clone() {
            let mut done = false;
            egui::Frame::new().fill(p.surface).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.text_edit_singleline(&mut text);
                ui.horizontal(|ui| {
                    ui.radio_value(&mut kind, RuleKind::Allow, "Allow automatically");
                    ui.radio_value(&mut kind, RuleKind::AskFirst, "Ask first");
                    if ui.button("Save Rule").clicked() {
                        if let Err(e) = self.engine.store().update_rule(id, kind, &text) {
                            self.toasts.push((format!("{e:#}"), std::time::Instant::now()));
                        }
                        self.engine.bump();
                        done = true;
                    }
                    if ui.button("Cancel").clicked() {
                        done = true;
                    }
                });
            });
            self.settings.editing_rule = if done { None } else { Some((id, text, kind)) };
        }
        ui.add_space(6.0);
        ui.label(RichText::new("Describe the action in plain words (\"git push to staging\") or as a command glob (\"rm -rf /tmp/*\"). Keep rules short and narrow.").small().color(p.muted));
        let r =
            ui.add(egui::TextEdit::singleline(&mut self.settings.new_rule).hint_text("Describe the action").desired_width(f32::INFINITY));
        super::a11y_label(&r, "New rule");
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.settings.new_rule_kind, RuleKind::Allow, "Allow automatically");
            ui.radio_value(&mut self.settings.new_rule_kind, RuleKind::AskFirst, "Ask first");
            if ui.button("Add Rule").clicked() {
                match self.engine.store().add_rule(self.settings.new_rule_kind, &self.settings.new_rule) {
                    Ok(_) => {
                        self.settings.new_rule.clear();
                        self.engine.bump();
                    }
                    Err(e) => self.toasts.push((format!("{e:#}"), std::time::Instant::now())),
                }
            }
        });
        ui.label(
            RichText::new("Limits: 20 Allow rules (Always allow replaces the oldest), 20 Ask first rules, 1,000 characters each.")
                .small()
                .color(p.muted),
        );
    }
}
