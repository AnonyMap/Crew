//! Desktop app (eframe/egui), laid out like a team chat app: a roster of bots on the left, the
//! conversation in a centred column, and the selected bot's details on the right.

pub mod avatar;
mod chat;
mod details;
mod dialogs;
mod org;
mod settings;
mod sidebar;
pub mod theme;
mod tools;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use egui::{Key, KeyboardShortcut, Modifiers, RichText, Ui};
use egui_commonmark::CommonMarkCache;

use crate::config::{Config, Paths, ThemePref};
use crate::engine::{BackendState, Engine};
use crate::store::{Bot, BotId, Chat, ChatId, ChatKind, Message};

pub use dialogs::{AvatarDraft, Dialog, GroupDraft, NewBotDraft};
pub use settings::Tab;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// Nothing selected: the home screen with suggested teammates.
    Home,
    Chat(ChatId),
    Settings(Tab),
    /// The org chart: who reports to whom, everyone animated.
    Org,
    Onboarding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailsTab {
    #[default]
    Details,
    Library,
    Tools,
    Memory,
    Handoffs,
}

/// Results of background work, delivered to the UI thread.
pub enum UiMsg {
    Toast(String),
    Models(Result<Vec<String>, String>),
    ProviderTest(Result<String, String>),
    Logs(String),
    Connected(Result<(), String>),
    Tools(BotId, Result<Vec<crate::hermes::features::Toolset>, String>, Vec<(String, String)>),
    Sessions(BotId, Result<Vec<crate::engine::HermesSession>, String>),
    Jobs(BotId, Result<Vec<crate::engine::HermesJob>, String>),
    Transcript(String, Result<Vec<(String, String)>, String>),
}

/// (bot, when, recent files, links) for the Library tab.
pub type LibraryCache = (BotId, Instant, Vec<(std::time::SystemTime, std::path::PathBuf)>, Vec<String>);

pub struct CrewApp {
    pub engine: Engine,
    pub rt: Arc<tokio::runtime::Runtime>,
    pub paths: Paths,
    pub view: View,
    pub drafts: HashMap<ChatId, String>,
    pub dialog: Option<Dialog>,
    pub palette: Option<dialogs::PaletteState>,
    pub toasts: Vec<(String, Instant)>,
    pub show_sidebar: bool,
    pub details_tab: DetailsTab,
    pub details: details::DetailsDraft,
    pub settings: settings::SettingsDraft,
    pub onboarding: dialogs::Onboarding,
    pub images: avatar::AvatarImages,
    pub tools: tools::ToolsState,
    /// Files waiting to be sent, per chat.
    pub attachments: HashMap<ChatId, Vec<std::path::PathBuf>>,
    /// The Attach box's path, while open.
    pub attach_input: Option<String>,
    /// Hermes's sessions for the bot in the Library tab.
    pub sessions: Option<(BotId, Result<Vec<crate::engine::HermesSession>, String>)>,
    /// Hermes cron jobs for the bot in the Details tab.
    pub jobs: Option<(BotId, Result<Vec<crate::engine::HermesJob>, String>)>,
    pub md: CommonMarkCache,
    pub tx: Sender<UiMsg>,
    rx: Receiver<UiMsg>,
    last_rev: u64,
    last_rev_pets: u64,
    // cached view of the engine, refreshed on change
    pub bots: Vec<Bot>,
    pub groups: Vec<Chat>,
    pub status: HashMap<BotId, String>,
    pub messages: Vec<Message>,
    pub unread: HashMap<ChatId, bool>,
    /// Each bot's DM chat, and each group's last line (refreshed with the rest).
    pub dm_of: HashMap<BotId, ChatId>,
    pub group_last: HashMap<ChatId, String>,
    /// The Library tab's file and link lists (walking the workspace every frame is too slow).
    pub library_cache: Option<LibraryCache>,
    pub backend: BackendState,
    theme_applied: Option<(bool, u32)>,
    repaint_hooked: bool,
    focused_chat: Option<ChatId>,
    pub collapsed_sections: std::collections::HashSet<String>,
    pub show_hidden: bool,
    /// Each bot's character state, refreshed a few times a second.
    pub pet_states: HashMap<BotId, crate::character::PetState>,
    pet_states_at: Option<Instant>,
    /// Org chart: the bot being dragged onto a new manager.
    pub org_drag: Option<BotId>,
}

pub const TEXT_MIN: f32 = 0.8;
pub const TEXT_MAX: f32 = 2.0;
pub const TEXT_STEP: f32 = 0.1;

pub(crate) fn a11y_label(r: &egui::Response, label: &str) {
    r.ctx.accesskit_node_builder(r.id, |n| n.set_label(label));
}

impl CrewApp {
    pub fn new(engine: Engine, rt: Arc<tokio::runtime::Runtime>) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let paths = engine.inner.paths.clone();
        let cfg = engine.config();
        let view = if cfg.onboarded { View::Home } else { View::Onboarding };
        let mut app = Self {
            settings: settings::SettingsDraft::from(&cfg),
            onboarding: dialogs::Onboarding::new(&cfg),
            engine,
            rt,
            paths,
            view,
            drafts: HashMap::new(),
            dialog: None,
            palette: None,
            toasts: vec![],
            show_sidebar: true,
            details_tab: DetailsTab::Details,
            details: details::DetailsDraft::default(),
            images: avatar::AvatarImages::default(),
            tools: Default::default(),
            attachments: HashMap::new(),
            attach_input: None,
            sessions: None,
            jobs: None,
            md: CommonMarkCache::default(),
            tx,
            rx,
            last_rev: 0,
            last_rev_pets: 0,
            bots: vec![],
            groups: vec![],
            status: HashMap::new(),
            messages: vec![],
            unread: HashMap::new(),
            dm_of: HashMap::new(),
            group_last: HashMap::new(),
            library_cache: None,
            backend: BackendState::Starting(String::new()),
            theme_applied: None,
            repaint_hooked: false,
            focused_chat: None,
            collapsed_sections: Default::default(),
            show_hidden: false,
            pet_states: HashMap::new(),
            pet_states_at: None,
            org_drag: None,
        };
        app.refresh(true);
        // Open the primary bot's chat if there is one.
        if app.view == View::Home
            && let Some(p) = app.bots.iter().find(|b| b.primary).cloned()
        {
            app.open_bot(p.id);
        }
        app
    }

    pub fn config(&self) -> Config {
        self.engine.config()
    }

    pub fn dark(&self) -> bool {
        self.engine.config().ui.theme == ThemePref::Dark
    }

    pub fn toast(&mut self, t: impl Into<String>) {
        self.toasts.push((t.into(), Instant::now()));
    }

    /// Reload what the UI shows when the engine changed.
    pub fn refresh(&mut self, force: bool) {
        let rev = self.engine.revision();
        if !force && rev == self.last_rev {
            return;
        }
        self.last_rev = rev;
        let (bots, groups) = {
            let s = self.engine.store();
            (s.bots().unwrap_or_default(), s.groups().unwrap_or_default())
        };
        self.status = bots.iter().map(|b| (b.id, self.engine.status_line(b))).collect();
        self.unread.clear();
        {
            let s = self.engine.store();
            for b in &bots {
                if let Ok(c) = s.dm_chat(b.id) {
                    self.unread.insert(c.id, c.unread);
                    self.dm_of.insert(b.id, c.id);
                }
            }
            self.group_last.clear();
            for g in &groups {
                self.unread.insert(g.id, g.unread);
                if let Ok(Some(m)) = s.last_message(g.id) {
                    self.group_last.insert(g.id, crate::engine::one_line(&m.text));
                }
            }
        }
        self.bots = bots;
        self.groups = groups;
        self.backend = self.engine.backend_state();
        if let View::Chat(c) = self.view {
            match self.engine.store().messages(c, 400) {
                Ok(m) => self.messages = m,
                Err(_) => {
                    self.view = View::Home;
                    self.messages.clear();
                }
            }
        }
    }

    /// What `id`'s character is doing.
    pub fn pet_state(&self, id: BotId) -> crate::character::PetState {
        self.pet_states.get(&id).copied().unwrap_or_default()
    }

    fn refresh_pet_states(&mut self, force: bool) {
        if force || self.pet_states_at.is_none_or(|t| t.elapsed() >= Duration::from_millis(150)) {
            self.pet_states = self.engine.pet_states();
            self.pet_states_at = Some(Instant::now());
        }
    }

    pub fn bot(&self, id: BotId) -> Option<&Bot> {
        self.bots.iter().find(|b| b.id == id)
    }

    pub fn current_chat(&self) -> Option<Chat> {
        match self.view {
            View::Chat(c) => self.engine.store().chat(c).ok(),
            _ => None,
        }
    }

    pub fn open_chat(&mut self, chat: ChatId) {
        self.view = View::Chat(chat);
        self.engine.set_viewing(Some(chat));
        self.details = details::DetailsDraft::default();
        self.refresh(true);
    }

    pub fn open_bot(&mut self, bot: BotId) {
        let dm = self.engine.store().dm_chat(bot);
        if let Ok(c) = dm {
            self.open_chat(c.id);
        }
    }

    /// The bot whose chat is open (DM), if any.
    pub fn current_bot(&self) -> Option<Bot> {
        let chat = self.current_chat()?;
        if chat.kind == ChatKind::Dm { chat.bot_id.and_then(|b| self.bot(b).cloned()) } else { None }
    }

    pub fn spawn<F>(&self, f: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.rt.spawn(f);
    }

    /// Reconnect to Hermes in the background (after settings change).
    pub fn reconnect(&mut self) {
        let e = self.engine.clone();
        let tx = self.tx.clone();
        self.spawn(async move {
            let r = e.connect().await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(UiMsg::Connected(r));
        });
    }

    fn poll(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                UiMsg::Toast(t) => self.toast(t),
                UiMsg::Models(r) => self.settings.models = Some(r),
                UiMsg::ProviderTest(r) => {
                    self.settings.test = Some(r.clone());
                    self.onboarding.test = Some(r);
                }
                UiMsg::Logs(l) => self.settings.logs = Some(l),
                UiMsg::Tools(b, r, skills) => self.on_tools_loaded(b, r, skills),
                UiMsg::Sessions(b, r) => self.sessions = Some((b, r)),
                UiMsg::Jobs(b, r) => self.jobs = Some((b, r)),
                UiMsg::Transcript(t, r) => {
                    if let Some(Dialog::Transcript(title, lines)) = self.dialog.as_mut()
                        && *title == t
                    {
                        *lines = Some(r);
                    }
                }
                UiMsg::Connected(r) => {
                    if let Err(e) = r {
                        self.toast(format!("Hermes: {e}"));
                    }
                }
            }
        }
        self.toasts.retain(|(_, t)| t.elapsed() < Duration::from_secs(6));
    }

    /// Change the text size by `delta` (None = back to 100%), saved like the Settings slider.
    pub fn bump_text_size(&mut self, delta: Option<f32>) {
        let cur = self.config().ui.scale;
        let next = match delta {
            Some(d) => ((cur + d) * 20.0).round() / 20.0,
            None => 1.0,
        }
        .clamp(TEXT_MIN, TEXT_MAX);
        if (next - cur).abs() > f32::EPSILON {
            let _ = self.engine.update_config(|c| c.ui.scale = next);
            // Keep an open Settings page in step, so saving it doesn't undo this.
            self.settings.cfg.ui.scale = next;
        }
        self.toasts.retain(|(t, _)| !t.starts_with("Text size"));
        self.toast(format!("Text size {:.0}%  ·  Ctrl+= / Ctrl+- / Ctrl+0", next * 100.0));
    }

    fn shortcuts(&mut self, ui: &mut Ui) {
        // Text size: Ctrl+= or Ctrl++ larger, Ctrl+- smaller, Ctrl+0 reset (also on the keypad).
        let (bigger, smaller, reset) = ui.input_mut(|i| {
            let any = |i: &mut egui::InputState, keys: &[Key]| {
                keys.iter().any(|k| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, *k)))
            };
            (any(i, &[Key::Equals, Key::Plus]), any(i, &[Key::Minus]), any(i, &[Key::Num0]))
        });
        if bigger {
            self.bump_text_size(Some(TEXT_STEP));
        } else if smaller {
            self.bump_text_size(Some(-TEXT_STEP));
        } else if reset {
            self.bump_text_size(None);
        }
        let (palette, new_group, new_bot, settings, sidebar, esc, details) = ui.input_mut(|i| {
            (
                i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::K)),
                // Ctrl+Shift+N before Ctrl+N: shortcuts match ignoring extra Shift.
                i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::N)),
                i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::N)),
                i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Comma)),
                i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::B)),
                i.key_pressed(Key::Escape),
                i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Period)),
            )
        });
        if self.view == View::Onboarding {
            return;
        }
        if palette {
            self.palette = if self.palette.is_some() { None } else { Some(dialogs::PaletteState::default()) };
        }
        if new_group {
            self.dialog = Some(Dialog::NewGroup(GroupDraft::default()));
        } else if new_bot {
            self.dialog = Some(Dialog::NewBot(NewBotDraft::default()));
        }
        if settings {
            self.settings = settings::SettingsDraft::from(&self.config());
            self.view = View::Settings(Tab::General);
        }
        if sidebar {
            self.show_sidebar = !self.show_sidebar;
        }
        if details {
            let _ = self.engine.update_config(|c| c.ui.show_details = !c.ui.show_details);
        }
        if esc {
            if self.palette.is_some() {
                self.palette = None;
            } else if self.dialog.is_some() {
                self.dialog = None;
            }
        }
    }

    /// The whole UI. Tests drive this directly through egui_kittest.
    pub fn ui_root(&mut self, ui: &mut Ui) {
        if !self.repaint_hooked {
            let ctx = ui.ctx().clone();
            self.engine.set_on_change(Box::new(move || ctx.request_repaint()));
            self.repaint_hooked = true;
        }
        let cfg = self.config();
        let want = (cfg.ui.theme == ThemePref::Dark, (cfg.ui.scale * 100.0) as u32);
        if self.theme_applied != Some(want) {
            theme::install(ui.ctx(), want.0, cfg.ui.scale);
            self.theme_applied = Some(want);
        }
        let focused = ui.ctx().input(|i| i.viewport().focused.unwrap_or(true));
        self.engine.inner.focused.store(focused, std::sync::atomic::Ordering::Relaxed);
        self.poll();
        let rev = self.engine.revision();
        self.refresh(false);
        self.refresh_pet_states(rev != self.last_rev_pets);
        self.last_rev_pets = rev;
        self.images.animate = cfg.ui.animate;
        self.images.held = None; // the org chart sets it while carrying a bot
        if self.images.pets_dir.as_os_str().is_empty() {
            self.images.pets_dir = self.paths.pets();
        }
        self.shortcuts(ui);
        // Files dropped on the window attach to the open chat.
        let dropped: Vec<std::path::PathBuf> =
            ui.ctx().input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| p.is_file()).collect());
        if !dropped.is_empty() {
            if let View::Chat(c) = self.view {
                self.attachments.entry(c).or_default().extend(dropped);
            } else {
                self.toast("Open a chat, then drop files on it to attach them.");
            }
        }
        // Keep the "viewing" chat in sync (unread markers).
        let viewing = if let View::Chat(c) = self.view { Some(c) } else { None };
        if viewing != self.focused_chat {
            self.engine.set_viewing(viewing);
            self.focused_chat = viewing;
        }
        // Animated characters run at ~30 fps; live text and timers need frames while bots work.
        if cfg.ui.animate && self.view != View::Onboarding {
            // Full speed while you're looking; a slow idle loop otherwise (saves CPU).
            ui.ctx().request_repaint_after(Duration::from_millis(if focused { 40 } else { 250 }));
        } else if self.bots.iter().any(|b| self.engine.live(b.id).is_some()) || self.pet_states.values().any(|s| s.busy()) {
            ui.ctx().request_repaint_after(Duration::from_millis(120));
        } else {
            ui.ctx().request_repaint_after(Duration::from_secs(2));
        }

        let p = theme::palette(self.dark());
        if self.view == View::Onboarding {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::same(24)))
                .show(ui, |ui| self.onboarding_view(ui));
            self.draw_toasts(ui);
            return;
        }
        if self.show_sidebar {
            egui::Panel::left("sidebar")
                .resizable(true)
                .default_size(cfg.ui.sidebar_width)
                .min_size(220.0)
                .max_size(420.0)
                .frame(egui::Frame::new().fill(p.sidebar).inner_margin(egui::Margin::symmetric(10, 10)))
                .show(ui, |ui| self.sidebar(ui));
        }
        let show_details = cfg.ui.show_details && matches!(self.view, View::Chat(_));
        if show_details {
            egui::Panel::right("details")
                .resizable(true)
                .default_size(330.0)
                .min_size(260.0)
                .max_size(520.0)
                .frame(egui::Frame::new().fill(p.sidebar).inner_margin(egui::Margin::symmetric(14, 12)))
                .show(ui, |ui| self.details_pane(ui));
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(18, 10))).show(ui, |ui| {
            match self.view {
                View::Chat(c) => self.chat_view(ui, c),
                View::Settings(tab) => self.settings_view(ui, tab),
                View::Org => self.org_view(ui),
                View::Home | View::Onboarding => self.home_view(ui),
            }
        });
        self.draw_dialogs(ui);
        self.draw_palette(ui);
        self.draw_toasts(ui);
    }

    fn draw_toasts(&mut self, ui: &mut Ui) {
        if self.toasts.is_empty() {
            return;
        }
        let p = theme::palette(self.dark());
        egui::Area::new(egui::Id::unique("toasts")).anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 12.0)).interactable(false).show(
            ui.ctx(),
            |ui| {
                for (t, _) in &self.toasts {
                    egui::Frame::new()
                        .fill(p.raised)
                        .stroke(egui::Stroke::new(1.0, p.border))
                        .corner_radius(10)
                        .inner_margin(egui::Margin::symmetric(14, 8))
                        .show(ui, |ui| {
                            ui.set_max_width(520.0);
                            ui.label(RichText::new(t).color(p.text));
                        });
                    ui.add_space(4.0);
                }
            },
        );
    }

    /// Nothing selected: introduce the team and suggest teammates.
    fn home_view(&mut self, ui: &mut Ui) {
        let p = theme::palette(self.dark());
        egui::ScrollArea::vertical().id_salt("home").auto_shrink(false).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.set_max_width(720.0);
                ui.add_space(40.0);
                ui.label(RichText::new("Your team").size(28.0).strong());
                ui.label(
                    RichText::new(
                        "Each bot is a teammate with one job, its own memory and a Hermes profile. Message them like colleagues.",
                    )
                    .color(p.muted),
                );
                ui.add_space(18.0);
                if !self.bots.iter().any(|b| b.primary) {
                    egui::Frame::new()
                        .fill(p.surface)
                        .stroke(egui::Stroke::new(1.0, p.border))
                        .corner_radius(14)
                        .inner_margin(egui::Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("Introducing your primary bot").strong().size(17.0));
                            ui.label(
                                RichText::new("Your main point of contact: it checks in on its own and coordinates your other bots.")
                                    .color(p.muted),
                            );
                            ui.horizontal(|ui| {
                                if ui.button(RichText::new("Create primary bot").strong()).clicked() {
                                    let t = crate::templates::suggested().into_iter().next().expect("chief template");
                                    self.dialog = Some(Dialog::NewBot(NewBotDraft::from_template(&t, true)));
                                }
                                if !self.bots.is_empty() && ui.button("Choose an existing bot").clicked() {
                                    self.dialog = Some(Dialog::ChoosePrimary(self.bots.first().map(|b| b.id)));
                                }
                            });
                        });
                    ui.add_space(14.0);
                }
                ui.label(RichText::new("Suggested teammates").strong());
                ui.add_space(6.0);
                let templates = crate::templates::suggested();
                for t in templates {
                    egui::Frame::new()
                        .fill(p.surface)
                        .stroke(egui::Stroke::new(1.0, p.border))
                        .corner_radius(12)
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                avatar::show(ui, &t.avatar, 40.0, &mut self.images, &self.paths.avatars());
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(format!("{} · {}", t.name, t.label)).strong());
                                    ui.add(egui::Label::new(RichText::new(&t.description).small().color(p.muted)).wrap());
                                });
                            });
                            if ui.button(format!("Add {}", t.name)).clicked() {
                                let primary = !self.bots.iter().any(|b| b.primary) && t.label == "Chief of Staff";
                                self.dialog = Some(Dialog::NewBot(NewBotDraft::from_template(&t, primary)));
                            }
                        });
                    ui.add_space(6.0);
                }
            });
        });
    }
}

impl eframe::App for CrewApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.ui_root(ui);
    }
}

/// Desktop notification through `notify-send`, if the desktop has it.
pub fn desktop_notify(title: &str, body: &str) {
    if cfg!(target_os = "macos") {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display notification \"{}\" with title \"{}\"", esc(body), esc(title));
        let _ = std::process::Command::new("osascript").args(["-e", &script]).stdin(std::process::Stdio::null()).spawn();
        return;
    }
    if let Some(bin) = crate::hermes::launcher::which("notify-send") {
        let _ = std::process::Command::new(bin).args(["--app-name=Crew", title, body]).stdin(std::process::Stdio::null()).spawn();
    }
}

pub fn run(engine: Engine, rt: Arc<tokio::runtime::Runtime>) -> anyhow::Result<()> {
    engine.set_notifier(Box::new(desktop_notify));
    let app = CrewApp::new(engine, rt);
    let icon = crate::avatar::rasterize(
        &crate::avatar::Avatar {
            shape: crate::avatar::Shape::Squircle,
            color: 0x9ab8ff,
            face: true,
            image: None,
            pet: None,
            hermes_pet: false,
        },
        64,
    );
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Crew")
            .with_app_id("crew")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([760.0, 520.0])
            .with_icon(egui::IconData { rgba: icon, width: 64, height: 64 }),
        ..Default::default()
    };
    eframe::run_native(
        "Crew",
        options,
        Box::new(|cc| {
            theme::install_fallback_fonts(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
