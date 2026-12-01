//! The conversation: a centred column of messages and cards (tool activity, approvals,
//! handoffs, routines), the bot's live reply while it works, and the composer.

use egui::{Align, Key, KeyboardShortcut, Layout, Modifiers, RichText, Ui, vec2};
use egui_commonmark::CommonMarkViewer;
use serde_json::Value;

use super::dialogs::{Confirm, Dialog};
use super::{CrewApp, avatar, theme};
use crate::engine::{ApprovalChoice, friendly_tool, one_line};
use crate::store::{Author, Bot, ChatId, ChatKind, Message, MsgKind};

const COLUMN: f32 = 780.0;

impl CrewApp {
    pub(super) fn chat_view(&mut self, ui: &mut Ui, chat_id: ChatId) {
        let p = theme::palette(self.dark());
        let Ok(chat) = self.engine.store().chat(chat_id) else {
            self.view = super::View::Home;
            return;
        };
        let members: Vec<Bot> = chat.members.iter().filter_map(|m| self.bot(*m).cloned()).collect();
        let dir = self.paths.avatars();

        // ---- header
        egui::Panel::top("chat_header")
            .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 0, right: 0, top: 2, bottom: 8 }))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    match chat.kind {
                        ChatKind::Dm => {
                            if let Some(b) = members.first() {
                                let st = self.pet_state(b.id);
                                if avatar::show_state(ui, &b.avatar, 38.0, st, &mut self.images, &dir)
                                    .on_hover_text(format!("{} · Change picture", st.label()))
                                    .clicked()
                                {
                                    self.dialog = Some(Dialog::Avatar(b.id, super::dialogs::AvatarDraft::from(&b.avatar)));
                                }
                                ui.vertical(|ui| {
                                    let title = if b.primary { format!("★ {}", b.name) } else { b.name.clone() };
                                    if ui
                                        .add(egui::Button::new(RichText::new(title).strong().size(16.0)).frame(false))
                                        .on_hover_text("Bot details")
                                        .clicked()
                                    {
                                        let _ = self.engine.update_config(|c| c.ui.show_details = true);
                                    }
                                    let st = self.status.get(&b.id).cloned().unwrap_or_default();
                                    // Only live states belong in the header; previews are for the sidebar.
                                    let live_state = st.starts_with("Working") || st.contains("approval") || st == "Needs attention";
                                    let sub = match (b.label.is_empty(), live_state) {
                                        (true, true) => st,
                                        (true, false) => format!("@{}", b.slug),
                                        (false, true) => format!("{} · {}", b.label, st),
                                        (false, false) => format!("{} · @{}", b.label, b.slug),
                                    };
                                    ui.label(RichText::new(one_line(&sub)).small().color(p.muted));
                                });
                            }
                        }
                        ChatKind::Group => {
                            for m in members.iter().take(4) {
                                let st = self.pet_state(m.id);
                                avatar::show_state(ui, &m.avatar, 28.0, st, &mut self.images, &dir);
                            }
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&chat.title).strong().size(16.0));
                                ui.label(
                                    RichText::new(members.iter().map(|m| m.name.clone()).collect::<Vec<_>>().join(", "))
                                        .small()
                                        .color(p.muted),
                                );
                            });
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let live: Vec<i64> = members.iter().filter(|m| self.engine.live(m.id).is_some()).map(|m| m.id).collect();
                        let menu = ui.menu_button("•••", |ui| {
                            if ui.button("Reset conversation…").clicked() {
                                self.dialog = Some(Dialog::Confirm(Confirm::Reset(chat_id)));
                                ui.close();
                            }
                            if ui.button("Mark as unread").clicked() {
                                let _ = self.engine.store().set_unread(chat_id, true);
                                self.engine.bump();
                                self.view = super::View::Home;
                                ui.close();
                            }
                            if chat.kind == ChatKind::Group {
                                if ui.button("Members…").clicked() {
                                    self.dialog = Some(Dialog::Members(chat_id, chat.members.clone()));
                                    ui.close();
                                }
                                if ui.button("Rename group…").clicked() {
                                    self.dialog = Some(Dialog::RenameGroup(chat_id, chat.title.clone()));
                                    ui.close();
                                }
                            }
                        });
                        super::a11y_label(&menu.response, "Chat menu");
                        let show = self.config().ui.show_details;
                        if ui.selectable_label(show, "Details").on_hover_text("Ctrl+.").clicked() {
                            let _ = self.engine.update_config(|c| c.ui.show_details = !show);
                        }
                        if !live.is_empty()
                            && ui
                                .button(RichText::new("Stop").color(p.danger))
                                .on_hover_text("Stops now. Finished actions aren't undone.")
                                .clicked()
                        {
                            for b in live {
                                self.engine.stop_bot(b);
                            }
                        }
                    });
                });
            });

        // ---- composer
        egui::Panel::bottom("composer")
            .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin { left: 0, right: 0, top: 6, bottom: 2 }))
            .show(ui, |ui| {
                self.composer(ui, chat_id, &chat.kind, &members);
            });

        // ---- messages
        egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
            let messages = self.messages.clone();
            let live = self.engine.live_in_chat(chat_id);
            if messages.is_empty() && live.is_empty() {
                self.empty_chat(ui, chat.kind, &members);
                return;
            }
            egui::ScrollArea::vertical().id_salt(("chat", chat_id)).stick_to_bottom(true).auto_shrink(false).show(ui, |ui| {
                let w = ui.available_width();
                let col = w.min(COLUMN);
                ui.horizontal(|ui| {
                    ui.add_space(((w - col) / 2.0).max(0.0));
                    ui.vertical(|ui| {
                        ui.set_width(col);
                        let mut last_author: Option<Author> = None;
                        for m in &messages {
                            let same = last_author == Some(m.author) && matches!(m.kind, MsgKind::Text);
                            ui.push_id(m.id, |ui| self.message(ui, m, same));
                            last_author = if m.kind == MsgKind::Text { Some(m.author) } else { None };
                        }
                        for (bot, l) in &live {
                            if let Some(b) = self.bot(*bot).cloned() {
                                ui.push_id(("live", *bot), |ui| self.live_reply(ui, &b, l));
                            }
                        }
                        ui.add_space(12.0);
                    });
                });
            });
        });
    }

    fn empty_chat(&mut self, ui: &mut Ui, kind: ChatKind, members: &[Bot]) {
        let p = theme::palette(self.dark());
        let dir = self.paths.avatars();
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.16);
            match (kind, members.first()) {
                (ChatKind::Dm, Some(b)) => {
                    // The welcome character waves hello.
                    let st = match self.pet_state(b.id) {
                        crate::character::PetState::Idle => crate::character::PetState::Wave,
                        s => s,
                    };
                    avatar::show_state(ui, &b.avatar, 104.0, st, &mut self.images, &dir);
                    ui.add_space(6.0);
                    ui.label(RichText::new(&b.name).size(24.0).strong());
                    if !b.label.is_empty() {
                        ui.label(RichText::new(&b.label).color(p.muted));
                    }
                    ui.add_space(10.0);
                    ui.set_max_width(560.0);
                    ui.label(
                        RichText::new("Start with its job, its sources and what needs your approval, and ask it to remember them. Then give it a real first task with a clear finish line.")
                            .color(p.muted),
                    );
                    ui.add_space(10.0);
                    let chat = self.engine.store().dm_chat(b.id).ok().map(|c| c.id);
                    for s in starters(b) {
                        if ui.button(&s).clicked()
                            && let Some(c) = chat
                        {
                            self.drafts.insert(c, s);
                        }
                    }
                }
                _ => {
                    ui.label(RichText::new("Group chat").size(24.0).strong());
                    ui.label(RichText::new("@mention a bot to ask it directly, or just write: the bots decide who answers. @everyone asks all of them.").color(p.muted));
                }
            }
        });
    }

    fn author_line(&mut self, ui: &mut Ui, m: &Message) {
        let p = theme::palette(self.dark());
        let dir = self.paths.avatars();
        if let Author::Bot(id) = m.author
            && let Some(b) = self.bot(id).cloned()
        {
            ui.horizontal(|ui| {
                avatar::show(ui, &b.avatar, 24.0, &mut self.images, &dir);
                ui.label(RichText::new(&b.name).strong());
                ui.label(RichText::new(m.ts.with_timezone(&chrono::Local).format("%H:%M").to_string()).small().color(p.muted));
            });
        }
    }

    fn message(&mut self, ui: &mut Ui, m: &Message, continued: bool) {
        let p = theme::palette(self.dark());
        match (m.kind, m.author) {
            (MsgKind::Text, Author::User) => {
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    egui::Frame::new().fill(p.user_bubble).corner_radius(14).inner_margin(egui::Margin::symmetric(14, 9)).show(ui, |ui| {
                        ui.set_max_width(COLUMN * 0.72);
                        ui.add(egui::Label::new(RichText::new(&m.text).color(p.text)).wrap());
                    });
                });
            }
            (MsgKind::Text, _) => {
                ui.add_space(if continued { 2.0 } else { 10.0 });
                if !continued {
                    self.author_line(ui, m);
                }
                if let Some(r) = m.meta.get("reasoning").and_then(Value::as_str).filter(|r| !r.trim().is_empty()) {
                    ui.indent(("thoughts", m.id), |ui| {
                        egui::CollapsingHeader::new(RichText::new("Thoughts").small().color(p.muted)).id_salt(("thoughts", m.id)).show(
                            ui,
                            |ui| {
                                ui.add(egui::Label::new(RichText::new(r).small().color(p.muted)).wrap());
                            },
                        );
                    });
                }
                let attention = m.meta.get("attention").and_then(Value::as_bool).unwrap_or(false);
                let frame = if attention {
                    egui::Frame::new().stroke(egui::Stroke::new(1.0, p.warn)).corner_radius(10).inner_margin(egui::Margin::same(8))
                } else {
                    egui::Frame::new()
                };
                frame.show(ui, |ui| {
                    ui.indent("body", |ui| {
                        CommonMarkViewer::new().show(ui, &mut self.md, &m.text);
                    });
                });
                ui.horizontal(|ui| {
                    ui.add_space(30.0);
                    if ui.add(egui::Button::new(RichText::new("Copy").small().color(p.muted)).frame(false)).clicked() {
                        ui.ctx().copy_text(m.text.clone());
                    }
                });
            }
            (MsgKind::Tool, _) => {
                let status = m.meta.get("status").and_then(Value::as_str).unwrap_or("done");
                let tool = friendly_tool(m.meta.get("tool").and_then(Value::as_str).unwrap_or("tool"));
                let (icon, color) = match status {
                    "running" => ("⟳", p.accent),
                    "error" => ("✖", p.danger),
                    _ => ("✔", p.muted),
                };
                let dur = m.meta.get("duration").and_then(Value::as_f64).map(|d| format!(" · {d:.1}s")).unwrap_or_default();
                let head =
                    format!("{icon} {tool}{}{dur}", if m.text.is_empty() { String::new() } else { format!(" · {}", one_line(&m.text)) });
                ui.indent("tool", |ui| {
                    egui::CollapsingHeader::new(RichText::new(head).small().color(color)).id_salt(("tool", m.id)).default_open(false).show(
                        ui,
                        |ui| {
                            if !m.text.is_empty() {
                                ui.add(egui::Label::new(RichText::new(&m.text).monospace().small()).wrap());
                            }
                            if let Some(r) = m.meta.get("result").and_then(Value::as_str) {
                                ui.label(RichText::new("result").small().color(p.muted));
                                ui.add(egui::Label::new(RichText::new(r).monospace().small()).wrap());
                            }
                        },
                    );
                });
            }
            (MsgKind::Approval, _) => self.approval_card(ui, m),
            (MsgKind::Handoff, _) => {
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(1.0, p.border))
                    .corner_radius(10)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            let dir = self.paths.avatars();
                            if let Author::Bot(id) = m.author
                                && let Some(b) = self.bot(id).cloned()
                            {
                                avatar::show(ui, &b.avatar, 20.0, &mut self.images, &dir);
                            }
                            ui.label(RichText::new("↪").color(p.accent));
                            ui.add(egui::Label::new(RichText::new(&m.text).color(p.text)).wrap());
                        });
                    });
            }
            (MsgKind::Routine, _) => {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("⏱").color(p.accent));
                    ui.label(RichText::new(&m.text).small().color(p.muted));
                });
            }
            (MsgKind::Notice, _) => {
                ui.add_space(4.0);
                ui.vertical_centered(|ui| {
                    ui.add(egui::Label::new(RichText::new(&m.text).small().italics().color(p.muted)).wrap());
                });
            }
            (MsgKind::Error, _) => {
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(1.0, p.danger))
                    .corner_radius(10)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(&m.text).color(p.danger)).wrap());
                    });
            }
        }
    }

    fn approval_card(&mut self, ui: &mut Ui, m: &Message) {
        let p = theme::palette(self.dark());
        let status = m.meta.get("status").and_then(Value::as_str).unwrap_or("pending").to_string();
        let bot = m.meta.get("bot").and_then(Value::as_i64).and_then(|b| self.bot(b).cloned());
        ui.add_space(8.0);
        let border = if status == "pending" { p.warn } else { p.border };
        egui::Frame::new()
            .fill(p.surface)
            .stroke(egui::Stroke::new(1.0, border))
            .corner_radius(12)
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let who = bot.as_ref().map(|b| b.name.clone()).unwrap_or_else(|| "A bot".into());
                ui.label(RichText::new(format!("{who} needs your approval")).strong());
                if let Some(s) = m.meta.get("summary").and_then(Value::as_str) {
                    ui.add(egui::Label::new(RichText::new(s).color(p.muted)).wrap());
                }
                egui::Frame::new().fill(p.raised).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(&m.text).monospace()).wrap());
                });
                if let Some(ws) = m.meta.get("warnings").and_then(Value::as_array) {
                    for w in ws.iter().filter_map(Value::as_str) {
                        ui.label(RichText::new(format!("⚠ {w}")).small().color(p.warn));
                    }
                }
                if let Some(r) = m.meta.get("rule").and_then(Value::as_str) {
                    ui.label(RichText::new(format!("Paused by your Ask first rule: {r}")).small().color(p.muted));
                }
                if m.meta.get("background").and_then(Value::as_bool).unwrap_or(false) && status == "pending" {
                    ui.label(RichText::new("From background work: expires after 30 minutes.").small().color(p.muted));
                }
                ui.add_space(4.0);
                match status.as_str() {
                    "pending" => {
                        let mut choice = None;
                        ui.horizontal(|ui| {
                            if ui.button(RichText::new("Allow once").strong()).clicked() {
                                choice = Some(ApprovalChoice::AllowOnce);
                            }
                            if ui.button("Always allow").on_hover_text("Allow now and save an Allow rule for this exact action").clicked() {
                                choice = Some(ApprovalChoice::AlwaysAllow);
                            }
                            if ui.button(RichText::new("Deny").color(p.danger)).clicked() {
                                choice = Some(ApprovalChoice::Deny);
                            }
                        });
                        if let Some(c) = choice {
                            let e = self.engine.clone();
                            let tx = self.tx.clone();
                            let id = m.id;
                            self.spawn(async move {
                                if let Err(err) = e.answer_approval(id, c).await {
                                    let _ = tx.send(super::UiMsg::Toast(format!("{err:#}")));
                                }
                            });
                        }
                    }
                    "answering" => {
                        ui.label(RichText::new("Sending your answer…").small().color(p.muted));
                    }
                    other => {
                        let (label, color) = match other {
                            "allowed" => ("Allowed", p.ok),
                            "denied" => ("Denied", p.danger),
                            "expired" => ("Expired", p.muted),
                            _ => ("Closed", p.muted),
                        };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(label).strong().color(color));
                            if let Some(n) = m.meta.get("note").and_then(Value::as_str) {
                                ui.label(RichText::new(n).small().color(p.muted));
                            }
                            if m.meta.get("saved_rule").and_then(Value::as_bool).unwrap_or(false) {
                                ui.label(RichText::new("Saved to Custom Rules").small().color(p.muted));
                            }
                        });
                    }
                }
            });
    }

    fn live_reply(&mut self, ui: &mut Ui, b: &Bot, l: &crate::engine::Live) {
        let p = theme::palette(self.dark());
        let dir = self.paths.avatars();
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let st = self.pet_state(b.id);
            avatar::show_state(ui, &b.avatar, 30.0, st, &mut self.images, &dir);
            ui.label(RichText::new(&b.name).strong());
            let secs = l.started.map(|s| s.elapsed().as_secs()).unwrap_or(0);
            let what = match &l.tool {
                Some(t) => format!("Working · {t} · {secs}s"),
                None if l.text.is_empty() => format!("Thinking… {secs}s"),
                None => format!("Writing… {secs}s"),
            };
            ui.add(egui::Spinner::new().size(12.0));
            ui.label(RichText::new(what).small().color(p.muted));
        });
        if !l.reasoning.trim().is_empty() {
            ui.indent("live_thoughts", |ui| {
                egui::CollapsingHeader::new(RichText::new("Thinking").small().color(p.muted))
                    .id_salt(("live_thoughts", b.id))
                    .default_open(l.text.is_empty())
                    .show(ui, |ui| {
                        let tail: String = l.reasoning.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
                        ui.add(egui::Label::new(RichText::new(tail).small().color(p.muted)).wrap());
                    });
            });
        }
        if !l.text.is_empty() {
            ui.indent("live_body", |ui| {
                CommonMarkViewer::new().show(ui, &mut self.md, &l.text);
            });
        }
    }

    fn composer(&mut self, ui: &mut Ui, chat_id: ChatId, kind: &ChatKind, members: &[Bot]) {
        let p = theme::palette(self.dark());
        let w = ui.available_width();
        let col = w.min(COLUMN);
        let mut draft = self.drafts.remove(&chat_id).unwrap_or_default();
        let mut send = false;
        let mut steer = false;
        let mut files = self.attachments.remove(&chat_id).unwrap_or_default();
        // A DM bot that's working can take the message into its current task (Hermes 0.21).
        let steerable = *kind == ChatKind::Dm
            && members.first().is_some_and(|b| self.engine.live(b.id).is_some_and(|l| l.chat == chat_id))
            && self.engine.can_steer();
        ui.horizontal(|ui| {
            ui.add_space(((w - col) / 2.0).max(0.0));
            ui.vertical(|ui| {
                ui.set_width(col);
                // @mention suggestions for the word being typed.
                if let Some(partial) = draft.rsplit(char::is_whitespace).next().and_then(|w| w.strip_prefix('@')) {
                    let partial = partial.to_lowercase();
                    let mut cands: Vec<(String, String)> = members
                        .iter()
                        .filter(|b| b.slug.starts_with(&partial) || b.name.to_lowercase().starts_with(&partial))
                        .map(|b| (b.slug.clone(), b.name.clone()))
                        .collect();
                    if *kind == ChatKind::Group && "everyone".starts_with(&partial) {
                        cands.push(("everyone".into(), "Everyone".into()));
                    }
                    if !cands.is_empty() && !cands.iter().any(|(s, _)| *s == partial) {
                        ui.horizontal_wrapped(|ui| {
                            for (slug, name) in cands.into_iter().take(6) {
                                if ui.button(format!("@{slug}  {name}")).clicked() {
                                    let cut = draft.len() - partial.len() - 1;
                                    draft.truncate(cut);
                                    draft.push_str(&format!("@{slug} "));
                                }
                            }
                        });
                    }
                }
                // Attached files (drop files on the window, or Attach).
                if !files.is_empty() || self.attach_input.is_some() {
                    ui.horizontal_wrapped(|ui| {
                        let mut remove = None;
                        for (i, f) in files.iter().enumerate() {
                            let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                            if ui.small_button(format!("{name}  ✖")).on_hover_text(format!("{} (click to remove)", f.display())).clicked()
                            {
                                remove = Some(i);
                            }
                        }
                        if let Some(i) = remove {
                            files.remove(i);
                        }
                    });
                    if let Some(path) = self.attach_input.as_mut() {
                        let mut add = false;
                        ui.horizontal(|ui| {
                            let r = ui.add(egui::TextEdit::singleline(path).hint_text("/path/to/file").desired_width(col - 140.0));
                            super::a11y_label(&r, "File to attach");
                            add = ui.button("Add").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
                        });
                        if add {
                            let p = crate::config::expand_path(path.trim());
                            if p.is_file() {
                                files.push(p);
                                self.attach_input = None;
                            } else if !path.trim().is_empty() {
                                self.toasts.push((format!("No file at {}", p.display()), std::time::Instant::now()));
                            }
                        }
                    }
                }
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(1.0, p.border))
                    .corner_radius(16)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let hint = match (kind, members.first()) {
                                (ChatKind::Dm, Some(b)) => format!("Message {}", b.name),
                                _ => "Message the group (@ to mention)".to_string(),
                            };
                            let btn_w = if steerable { 210.0 } else { 140.0 };
                            let edit = egui::TextEdit::multiline(&mut draft)
                                .id(egui::Id::unique(("composer", chat_id)))
                                .hint_text(format!("{hint}  ·  Enter to send"))
                                .desired_rows(2)
                                .desired_width(ui.available_width() - btn_w - 8.0)
                                .frame(egui::Frame::new())
                                .return_key(Some(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter)));
                            let r = ui.add(edit);
                            super::a11y_label(&r, "Message");
                            let enter = r.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
                            let can = !draft.trim().is_empty() || !files.is_empty();
                            if steerable
                                && ui
                                    .add_enabled(
                                        !draft.trim().is_empty() && files.is_empty(),
                                        egui::Button::new("Steer").min_size(vec2(64.0, 32.0)),
                                    )
                                    .on_hover_text("Add this to what it's doing right now, instead of queueing it")
                                    .clicked()
                            {
                                steer = true;
                            }
                            if ui
                                .add(egui::Button::new("Attach").min_size(vec2(60.0, 32.0)))
                                .on_hover_text("Attach a file (or drop files on the window)")
                                .clicked()
                            {
                                self.attach_input = Some(self.attach_input.take().unwrap_or_default());
                            }
                            if ui.add_enabled(can, egui::Button::new(RichText::new("Send").strong()).min_size(vec2(70.0, 32.0))).clicked()
                                || (enter && can)
                            {
                                send = true;
                                r.request_focus();
                            }
                        });
                    });
            });
        });
        if steer && let Some(b) = members.first() {
            let text = std::mem::take(&mut draft);
            let (e, tx, bot) = (self.engine.clone(), self.tx.clone(), b.id);
            self.spawn(async move {
                // Not taken (the run just ended, or steering failed): send it normally.
                let taken = e.steer(bot, text.trim()).await.unwrap_or(false);
                if !taken && let Err(err) = e.send(chat_id, text.trim()) {
                    let _ = tx.send(super::UiMsg::Toast(format!("{err:#}")));
                }
            });
        } else if send {
            let text = std::mem::take(&mut draft);
            let sent = std::mem::take(&mut files);
            if let Err(e) = self.engine.send_with_files(chat_id, text.trim(), &sent) {
                self.toast(format!("{e:#}"));
                draft = text;
                files = sent;
            }
        }
        if !files.is_empty() {
            self.attachments.insert(chat_id, files);
        }
        if !draft.is_empty() {
            self.drafts.insert(chat_id, draft);
        }
    }
}

fn starters(b: &Bot) -> Vec<String> {
    let mut v = vec![];
    if b.description.trim().is_empty() {
        v.push(format!("Your job is … Your sources are … Ask me before … Please remember this, {}.", b.name));
    } else {
        v.push("What do you need from me to do your job well?".to_string());
    }
    if b.primary {
        v.push("Look at the team and tell me what you could take off my plate this week.".into());
    }
    v.push("Set up a routine for this on weekday mornings.".into());
    v
}
