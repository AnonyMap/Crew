//! Headless GUI tests: the real CrewApp driven through egui_kittest (AccessKit queries), with
//! the engine on a mock Hermes gateway.
#![allow(clippy::field_reassign_with_default)]
#![cfg(feature = "gui")]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use crew::config::{BackendMode, Config, Paths};
use crew::engine::{BackendState, Engine};
use crew::gui::{CrewApp, Dialog, Tab, View};
use crew::store::{MsgKind, NewBot};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

struct World {
    _dir: tempfile::TempDir,
    _rt: Arc<tokio::runtime::Runtime>,
    mock: MockHandle,
    engine: Engine,
}

fn world(onboarded: bool) -> (World, CrewApp) {
    let rt = Arc::new(tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(2).build().unwrap());
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("hermes");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.yaml"), "gateway:\n  multiplex_profiles: true\n").unwrap();
    let mock = rt.block_on(start_mock_hermes(Some(home.clone()), false));
    let mut cfg = Config::default();
    cfg.onboarded = onboarded;
    cfg.backend = BackendMode::Existing;
    cfg.existing.url = mock.url.clone();
    cfg.existing.api_key = KEY.into();
    cfg.existing.hermes_home = home.display().to_string();
    cfg.bridge_port = free_port();
    cfg.behaviour.model_routing = false;
    cfg.behaviour.checkin_time = String::new();
    cfg.behaviour.desktop_notifications = false;
    let engine = Engine::new(Paths::under(dir.path().join("crew")), cfg, rt.handle().clone()).unwrap();
    let e2 = engine.clone();
    rt.block_on(async move { e2.start_async().await.unwrap() });
    for _ in 0..200 {
        if engine.backend_state() == BackendState::Ready {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let app = CrewApp::new(engine.clone(), rt.clone());
    (World { _dir: dir, _rt: rt, mock, engine }, app)
}

fn harness(app: CrewApp) -> Harness<'static, CrewApp> {
    Harness::builder().with_size(egui::vec2(1360.0, 1000.0)).with_max_steps(80).build_ui_state(|ui, app: &mut CrewApp| app.ui_root(ui), app)
}

fn wait(h: &mut Harness<'static, CrewApp>, what: &str, cond: impl Fn(&CrewApp) -> bool) {
    for _ in 0..500 {
        h.step();
        if cond(h.state()) {
            h.run_steps(3);
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for: {what}");
}

#[test]
fn onboarding_creates_the_primary_bot_and_connects() {
    let (w, app) = world(false);
    let mut h = harness(app);
    h.run_steps(4);
    h.get_by_label("Welcome to Crew");
    h.get_by_label("Connect to an existing Hermes").click();
    h.run_steps(2);
    h.state_mut().onboarding.existing_url = w.mock.url.clone();
    h.state_mut().onboarding.existing_key = KEY.into();
    h.get_by_label("Continue").click();
    h.run_steps(2);
    h.get_by_label("Which model?");
    h.state_mut().onboarding.base_url = String::new(); // keep the gateway's own model
    h.get_by_label("Continue").click();
    h.run_steps(2);
    h.get_by_label("Your team");
    h.get_by_label("Scout · Research").click();
    h.get_by_label("Start my team").click();
    wait(&mut h, "chief opened", |a| matches!(a.view, View::Chat(_)) && a.bots.len() == 2);
    let chief = w.engine.store().primary_bot().unwrap().unwrap();
    assert_eq!(chief.name, "Chief");
    assert!(w.engine.config().onboarded);
    assert!(h.get_all_by_label_contains("Chief of Staff").count() >= 1);
    assert!(h.get_all_by_label("Scout").count() >= 1);
}

#[test]
fn chatting_streams_a_reply_into_the_window() {
    let (w, app) = world(true);
    let b = w
        .engine
        .create_bot(NewBot { name: "Ledger".into(), label: "Expenses".into(), description: "Receipts.".into(), ..Default::default() })
        .unwrap();
    let mut h = harness(app);
    h.state_mut().open_bot(b.id);
    let chat = w.engine.store().dm_chat(b.id).unwrap().id;
    h.run_steps(3);
    assert!(h.get_all_by_label("Ledger").count() >= 2, "sidebar and header");
    h.state_mut().drafts.insert(chat, "hello from the gui".into());
    h.run_steps(2);
    h.get_by_label("Send").click();
    wait(&mut h, "reply rendered", |a| a.messages.iter().any(|m| m.text == "ledger: echo hello from the gui"));
    assert!(h.get_all_by_label_contains("ledger: echo hello from the gui").count() >= 1);
    h.get_by_label("hello from the gui");
}

#[test]
fn approval_cards_answer_from_the_window() {
    let (w, app) = world(true);
    let b = w.engine.create_bot(NewBot { name: "Ops".into(), ..Default::default() }).unwrap();
    let chat = w.engine.store().dm_chat(b.id).unwrap().id;
    let mut h = harness(app);
    h.state_mut().open_bot(b.id);
    h.run_steps(2);
    w.engine.send(chat, "APPROVE: rm -rf /tmp/build-cache").unwrap();
    wait(&mut h, "card", |a| a.messages.iter().any(|m| m.kind == MsgKind::Approval));
    h.get_by_label("Ops needs your approval");
    h.get_by_label_contains("This can't be undone");
    h.get_by_label("Always allow").click();
    wait(&mut h, "approved", |a| a.messages.iter().any(|m| m.text == "command was approved"));
    h.get_by_label("Allowed");
    h.get_by_label("Saved to Custom Rules");
    assert_eq!(w.engine.store().rules().unwrap().len(), 1);
}

#[test]
fn new_bot_and_group_dialogs() {
    let (w, app) = world(true);
    w.engine.create_bot(NewBot { name: "Alpha".into(), ..Default::default() }).unwrap();
    let mut h = harness(app);
    h.run_steps(3);
    h.get_by_label("+ New").click();
    h.run_steps(2);
    h.get_by_label("New bot").click();
    h.run_steps(2);
    h.get_by_label("Create a bot");
    if let Some(Dialog::NewBot(d)) = h.state_mut().dialog.as_mut() {
        d.name = "Beacon".into();
        d.label = "Ops".into();
        d.description = "Health checks.".into();
    }
    h.run_steps(1);
    h.get_by_label("Hexagon").click();
    h.run_steps(1);
    h.get_by_label("Create").click();
    wait(&mut h, "bot created", |a| a.bots.iter().any(|b| b.name == "Beacon"));
    let beacon = w.engine.store().find_bot("beacon").unwrap().unwrap();
    assert_eq!(beacon.avatar.shape, crew::avatar::Shape::Hexagon);
    assert!(w.mock.state.home.as_ref().unwrap().join("profiles/beacon/SOUL.md").exists());
    // group chat
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::N);
    h.run_steps(2);
    h.get_by_label("New group chat");
    h.get_by_label_contains("Alpha · ").click();
    h.get_by_label_contains("Beacon · Ops").click();
    h.run_steps(1);
    h.get_by_label("Create group").click();
    wait(&mut h, "group open", |a| a.groups.len() == 1 && matches!(a.view, View::Chat(_)));
    h.get_by_label("Group chats");
}

#[test]
fn details_pane_saves_the_job_and_adds_a_routine() {
    let (w, app) = world(true);
    let b = w.engine.create_bot(NewBot { name: "Scout".into(), description: "Old job.".into(), ..Default::default() }).unwrap();
    let mut h = harness(app);
    h.state_mut().open_bot(b.id);
    h.run_steps(3);
    assert_eq!(h.get_all_by_label("Details").count(), 2, "header toggle and the pane's tab");
    h.state_mut().details.description = "Market research with sources.".into();
    h.run_steps(1);
    h.get_by_label("Save job").click();
    h.run_steps(2);
    let soul = std::fs::read_to_string(w.mock.state.home.as_ref().unwrap().join("profiles/scout/SOUL.md")).unwrap();
    assert!(soul.contains("Market research with sources."));
    h.get_by_label("Add routine").click();
    h.run_steps(2);
    {
        let d = &mut h.state_mut().details;
        d.r_name = "Weekly brief".into();
        d.r_when = "mondays at 9am".into();
        d.r_what = "Brief me on competitors".into();
    }
    h.run_steps(2);
    h.get_by_label("Mon at 09:00");
    h.get_by_label("Create routine").click();
    h.run_steps(3);
    assert_eq!(w.engine.store().routines(Some(b.id)).unwrap().len(), 1);
    h.get_by_label("Weekly brief");
    h.get_by_label("Test").click();
    wait(&mut h, "routine ran", |a| a.messages.iter().any(|m| m.text.contains("Run your routine")));
    h.get_by_label("Memory").click();
    h.run_steps(2);
    h.get_by_label("Scout's memory");
    h.get_by_label("Shared with every bot");
}

#[test]
fn settings_tabs_and_rules() {
    let (w, app) = world(true);
    let mut h = harness(app);
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Comma);
    h.run_steps(2);
    assert_eq!(h.state().view, View::Settings(Tab::General));
    for tab in ["Hermes", "Model provider", "Auto-review", "About", "General"] {
        h.get_by_label(tab).click();
        h.run_steps(2);
    }
    h.get_by_label("Auto-review").click();
    h.run_steps(2);
    h.get_by_label("Auto-review on");
    h.state_mut().settings.new_rule = "git push to staging".into();
    h.run_steps(1);
    h.get_by_label("Add Rule").click();
    h.run_steps(2);
    assert_eq!(w.engine.store().rules().unwrap().len(), 1);
    h.get_by_label("git push to staging");
    h.get_by_label("Hermes").click();
    h.run_steps(2);
    h.get_by_label("Connected");
    h.get_by_label("‹ Back").click();
    h.run_steps(2);
    assert_ne!(h.state().view, View::Settings(Tab::Hermes));
}

#[test]
fn palette_finds_bots_and_group_messages_route() {
    let (w, app) = world(true);
    let a = w
        .engine
        .create_bot(NewBot {
            name: "Ledger".into(),
            label: "Expenses".into(),
            description: "Receipts and reimbursements.".into(),
            ..Default::default()
        })
        .unwrap();
    let b = w
        .engine
        .create_bot(NewBot { name: "Patch".into(), label: "Engineering".into(), description: "Bug fixes.".into(), ..Default::default() })
        .unwrap();
    let g = w.engine.store().create_group("Team", &[a.id, b.id]).unwrap();
    w.engine.bump();
    let mut h = harness(app);
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(2);
    h.state_mut().palette.as_mut().unwrap().query = "patch".into();
    h.run_steps(2);
    h.get_by_label("Engineering");
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(h.state().palette.is_none());
    assert_eq!(h.state().current_bot().map(|x| x.id), Some(b.id));
    // A group message with a mention reaches only that bot.
    h.state_mut().open_chat(g.id);
    h.state_mut().drafts.insert(g.id, "@ledger total this month".into());
    h.run_steps(2);
    h.get_by_label("Send").click();
    wait(&mut h, "ledger answered in the group", |a| a.messages.iter().any(|m| m.text == "ledger: echo @ledger total this month"));
    assert!(w.mock.runs_for("patch").is_empty());
}

#[test]
fn sidebar_status_and_context_menu() {
    let (w, app) = world(true);
    let b = w.engine.create_bot(NewBot { name: "Patch".into(), ..Default::default() }).unwrap();
    let chat = w.engine.store().dm_chat(b.id).unwrap().id;
    let mut h = harness(app);
    h.run_steps(2);
    w.engine.send(chat, "SLOW").unwrap();
    wait(&mut h, "working status", |a| a.status.get(&b.id).is_some_and(|s| s.starts_with("Working")));
    w.engine.stop_bot(b.id);
    wait(&mut h, "stopped", |a| a.engine.live(b.id).is_none());
    h.get_by_label("Patch").click_secondary();
    h.run_steps(2);
    h.get_by_label("Hide from sidebar").click();
    wait(&mut h, "hidden", |a| a.bots.iter().any(|x| x.id == b.id && x.hidden));
    h.get_by_label_contains("Hidden bots (1)");
}

fn team(w: &World) -> (crew::store::Bot, crew::store::Bot, crew::store::Bot, crew::store::Bot) {
    use crew::org::Role;
    let chief = w.engine.create_bot(NewBot { name: "Chief".into(), primary: true, ..Default::default() }).unwrap();
    let ops = w.engine.create_bot(NewBot { name: "Ops".into(), role: Some(Role::Lead), ..Default::default() }).unwrap();
    let ledger = w.engine.create_bot(NewBot { name: "Ledger".into(), reports_to: Some(ops.id), ..Default::default() }).unwrap();
    let scout = w.engine.create_bot(NewBot { name: "Scout".into(), ..Default::default() }).unwrap();
    (chief, ops, ledger, scout)
}

#[test]
fn org_chart_opens_chats_and_drag_reassigns() {
    let (w, app) = world(true);
    let (chief, ops, ledger, scout) = team(&w);
    let mut h = harness(app);
    h.run_steps(3);
    // The sidebar shows the team tree; the org chart shows everyone.
    h.get_by_label("Org chart").click();
    h.run_steps(3);
    assert_eq!(h.state().view, View::Org);
    for n in ["Chief", "Ops", "Ledger", "Scout"] {
        h.get_by_label(&format!("Org: {n}"));
    }
    // Managers sit above their reports.
    let y = |h: &Harness<'static, CrewApp>, n: &str| h.get_by_label(&format!("Org: {n}")).rect().center().y;
    assert!(y(&h, "Chief") < y(&h, "Ops") && y(&h, "Ops") < y(&h, "Ledger"));
    assert!((y(&h, "Ops") - y(&h, "Scout")).abs() < 1.0);
    // Drag Ledger onto Scout: Ledger now reports to Scout.
    let from = h.get_by_label("Org: Ledger").rect().center();
    let to = h.get_by_label("Org: Scout").rect().center();
    h.event(egui::Event::PointerMoved(from));
    h.event(egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
    h.run_steps(1);
    for i in 1..=8 {
        let p = from + (to - from) * (i as f32 / 8.0);
        h.event(egui::Event::PointerMoved(p));
        h.run_steps(1);
    }
    assert_eq!(h.state().org_drag, Some(ledger.id));
    h.event(egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
    wait(&mut h, "reassigned", |a| a.bot(ledger.id).is_some_and(|b| b.reports_to == Some(scout.id)));
    assert!(h.state().org_drag.is_none());
    // Clicking a bot opens its chat.
    h.run_steps(3);
    h.get_by_label("Org: Ops").click();
    wait(&mut h, "ops chat", |a| a.current_bot().map(|b| b.id) == Some(ops.id));
    let _ = chief;
}

#[test]
fn details_role_and_manager_pickers() {
    let (w, app) = world(true);
    let (_chief, ops, _ledger, scout) = team(&w);
    let mut h = harness(app);
    h.state_mut().open_bot(scout.id);
    h.run_steps(3);
    h.get_by_label("Choose manager").click();
    h.run_steps(2);
    h.get_by_label_contains("  Ops").click();
    wait(&mut h, "scout under ops", |a| a.bot(scout.id).is_some_and(|b| b.reports_to == Some(ops.id)));
    h.get_by_label("Choose role").click();
    h.run_steps(2);
    h.get_all_by_label("Lead").last().unwrap().click();
    wait(&mut h, "scout is a lead", |a| a.bot(scout.id).is_some_and(|b| b.role == crew::org::Role::Lead));
    // Promoting to Chief of Staff makes it the primary bot.
    h.get_by_label("Choose role").click();
    h.run_steps(2);
    h.get_all_by_label("Chief of Staff").last().unwrap().click();
    wait(&mut h, "scout is chief", |a| a.bot(scout.id).is_some_and(|b| b.primary));
    let soul = std::fs::read_to_string(w.mock.state.home.as_ref().unwrap().join("profiles/scout/SOUL.md")).unwrap();
    assert!(soul.contains("Your role: Chief of Staff"), "{soul}");
}

#[test]
fn characters_animate_and_show_what_bots_do() {
    use crew::character::PetState;
    let (w, app) = world(true);
    let b = w.engine.create_bot(NewBot { name: "Patch".into(), ..Default::default() }).unwrap();
    let chat = w.engine.store().dm_chat(b.id).unwrap().id;
    let mut h = harness(app);
    h.state_mut().open_bot(b.id);
    h.run_steps(3);
    assert!(h.state().config().ui.animate);
    // Animating keeps frames coming (~30 fps) without an immediate-repaint loop.
    let d = h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    assert!(d > Duration::ZERO && d <= Duration::from_millis(50), "{d:?}");
    assert_eq!(h.state().pet_state(b.id), PetState::Idle);
    w.engine.send(chat, "SLOW").unwrap();
    wait(&mut h, "working pose", |a| matches!(a.pet_state(b.id), PetState::Run | PetState::Review));
    w.engine.stop_bot(b.id);
    wait(&mut h, "settled", |a| a.engine.live(b.id).is_none());
    // An approval makes the character wait for you.
    w.engine.send(chat, "APPROVE: rm -rf /tmp/x").unwrap();
    wait(&mut h, "waiting pose", |a| a.pet_state(b.id) == PetState::Waiting);
    h.get_by_label("Allow once").click();
    wait(&mut h, "waves when done", |a| a.pet_state(b.id) == PetState::Wave);
    // Turning animation off stops the frame loop.
    w.engine.update_config(|c| c.ui.animate = false).unwrap();
    std::thread::sleep(Duration::from_millis(2300));
    h.run_steps(3);
    assert!(h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay >= Duration::from_secs(1));
}

#[test]
fn hermes_pets_import_pick_and_export() {
    let (w, app) = world(true);
    let b = w.engine.create_bot(NewBot { name: "Scout".into(), ..Default::default() }).unwrap();
    // A petdex pet in the Hermes home (as Hermes would have it).
    let home = w.mock.state.home.clone().unwrap();
    let av = crew::avatar::Avatar::for_name("Mochi");
    crew::pets::export(&av, 7, "mochi", "Mochi", "A test pet", &home.join("pets")).unwrap();
    let mut h = harness(app);
    h.state_mut().open_bot(b.id);
    h.run_steps(3);
    h.state_mut().dialog = Some(Dialog::Avatar(b.id, crew::gui::AvatarDraft::from(&b.avatar)));
    h.run_steps(2);
    h.get_by_label("Hermes pet").click();
    h.run_steps(2);
    h.get_by_label("In your Hermes home");
    h.get_by_label("Import Mochi").click();
    h.run_steps(3);
    h.get_by_label("Set avatar").click();
    wait(&mut h, "pet set", |a| a.bot(b.id).is_some_and(|x| x.avatar.pet.as_deref() == Some("mochi")));
    assert!(w.engine.inner.paths.pets().join("mochi/pet.json").is_file());
    // The other way: export the bot's own character as its Hermes pet.
    let mut x = w.engine.store().bot(b.id).unwrap();
    x.avatar = crew::avatar::Avatar { pet: None, hermes_pet: true, ..crew::avatar::Avatar::for_name("Scout") };
    w.engine.update_bot(&x).unwrap();
    let prof = home.join("profiles/scout");
    // Rendering the sheet takes a few seconds in a debug build.
    for _ in 0..1200 {
        if prof.join("pets/crew-scout/pet.json").is_file() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(prof.join("pets/crew-scout/pet.json").is_file());
    let cfg = std::fs::read_to_string(prof.join("config.yaml")).unwrap();
    assert!(cfg.contains("slug: crew-scout"), "{cfg}");
}

#[test]
fn tools_tab_toolsets_skills_connections_channels() {
    let (w, app) = world(true);
    let b = w.engine.create_bot(NewBot { name: "Scout".into(), ..Default::default() }).unwrap();
    let pdir = w.mock.state.home.as_ref().unwrap().join("profiles/scout");
    let mut h = harness(app);
    h.state_mut().open_bot(b.id);
    h.run_steps(3);
    h.get_by_label("Tools").click();
    wait(&mut h, "toolsets loaded", |a| matches!(a.tools.toolsets, Some(Ok(_))));
    h.get_by_label("Toolsets · 2 of 3 on").click();
    h.run_steps(2);
    // Labels lose the emoji the default fonts can't draw.
    h.get_by_label("Web Search");
    h.get_by_label("needs setup in Hermes");
    h.get_by_label("Terminal & Processes").click();
    wait(&mut h, "terminal off", |a| {
        a.tools.toolsets.as_ref().is_some_and(|r| r.as_ref().is_ok_and(|v| v.iter().any(|t| t.name == "terminal" && !t.enabled)))
    });
    let cfg = std::fs::read_to_string(pdir.join("config.yaml")).unwrap();
    assert!(cfg.contains("api_server:\n  - web") || cfg.contains("api_server:\n    - web"), "{cfg}");
    // A skill written from the form.
    h.get_by_label("+ New skill").click();
    h.run_steps(2);
    h.state_mut().tools.new_skill = ("Market scan".into(), "When asked about competitors".into(), "1. Search\n2. Summarise".into());
    h.run_steps(1);
    h.get_by_label("Save skill").click();
    wait(&mut h, "skill listed", |a| a.tools.skills.iter().any(|s| s.name == "market-scan"));
    assert!(pdir.join("skills/market-scan/SKILL.md").is_file());
    h.get_by_label("bundled-research");
    // A connection.
    h.get_by_label("+ Add connection").click();
    h.run_steps(2);
    h.state_mut().tools.new_conn.name = "github".into();
    h.state_mut().tools.new_conn.url = "https://example.com/mcp".into();
    h.state_mut().tools.new_conn.headers = "Authorization: Bearer t".into();
    h.run_steps(1);
    h.get_by_label("Save connection").click();
    wait(&mut h, "connection listed", |a| a.tools.connections.iter().any(|c| c.name == "github"));
    // Hermes 0.19 needs a restart for it; this gateway isn't Crew's, so it says how.
    h.get_by_label_contains("Restart Hermes to connect Scout to github");
    h.get_by_label_contains("hermes gateway restart");
    // A channel.
    h.get_all_by_label("Connect").next().unwrap(); // the Telegram row's button is labelled Connect too
    h.state_mut().tools.editing_channel = Some((crew::hermes::features::ChannelKind::Telegram, Default::default()));
    h.run_steps(2);
    h.get_by_label("Telegram token").click();
    h.run_steps(1);
    h.get_by_label("Telegram token").type_text("123:abc");
    h.run_steps(1);
    h.get_by_label("Telegram allowed users").click();
    h.run_steps(1);
    h.get_by_label("Telegram allowed users").type_text("42");
    h.run_steps(1);
    h.get_by_label("Save").click();
    wait(&mut h, "telegram connected", |a| {
        a.tools.channels.iter().any(|(k, c)| *k == crew::hermes::features::ChannelKind::Telegram && c.is_set())
    });
    h.get_by_label_contains("connected · ");
    assert!(std::fs::read_to_string(pdir.join(".env")).unwrap().contains("TELEGRAM_ALLOWED_USERS=42"));
}

#[test]
fn library_shows_hermes_sessions_and_files_attach() {
    let (w, app) = world(true);
    let b = w.engine.create_bot(NewBot { name: "Ledger".into(), ..Default::default() }).unwrap();
    let chat = w.engine.store().dm_chat(b.id).unwrap().id;
    let mut h = harness(app);
    h.state_mut().open_bot(b.id);
    h.run_steps(3);
    h.get_by_label("Library").click();
    h.run_steps(2);
    h.get_by_label("Show sessions").click();
    wait(&mut h, "sessions", |a| a.sessions.as_ref().is_some_and(|(_, r)| r.is_ok()));
    h.get_by_label_contains("Telegram · ").click();
    wait(&mut h, "transcript", |a| matches!(&a.dialog, Some(Dialog::Transcript(_, Some(Ok(_))))));
    h.get_by_label("That's $40 in total.");
    h.get_by_label("Close").click();
    h.run_steps(2);
    // A file attached to the next message.
    let f = w.engine.inner.paths.root.join("notes.txt");
    std::fs::write(&f, "hello").unwrap();
    h.state_mut().attachments.insert(chat, vec![f]);
    h.run_steps(2);
    h.get_by_label_contains("notes.txt");
    h.get_by_label("Send").click();
    wait(&mut h, "file sent", |a| a.messages.iter().any(|m| m.text.contains("Attached file:") && m.text.ends_with("notes.txt")));
    assert!(h.state().attachments.is_empty());
}

#[test]
fn steer_button_adds_to_the_running_task() {
    let (w, app) = world(true);
    w.mock.state.modern.store(true, std::sync::atomic::Ordering::Relaxed);
    let e2 = w.engine.clone();
    w._rt.block_on(async move { e2.connect().await.unwrap() });
    let b = w.engine.create_bot(NewBot { name: "Patch".into(), ..Default::default() }).unwrap();
    let chat = w.engine.store().dm_chat(b.id).unwrap().id;
    let mut h = harness(app);
    h.state_mut().open_bot(b.id);
    h.run_steps(3);
    w.engine.send(chat, "SLOW").unwrap();
    wait(&mut h, "working", |a| a.engine.live(b.id).is_some_and(|l| !l.run_id.is_empty()));
    h.state_mut().drafts.insert(chat, "use the staging DB".into());
    h.run_steps(2);
    h.get_by_label("Steer").click();
    wait(&mut h, "steered", |a| a.messages.iter().any(|m| m.text == "use the staging DB" && m.meta["steer"] == true));
    assert_eq!(w.mock.state.steers.lock().unwrap().len(), 1);
}

#[test]
fn quick_text_resizing() {
    let (w, app) = world(true);
    let mut h = harness(app);
    h.run_steps(2);
    let scale = |w: &World| w.engine.config().ui.scale;
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Equals);
    h.run_steps(2);
    assert!((scale(&w) - 1.1).abs() < 0.001, "{}", scale(&w));
    assert!((h.ctx.zoom_factor() - 1.1).abs() < 0.001, "the UI zooms right away");
    h.get_by_label_contains("Text size 110%");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Minus);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Minus);
    h.run_steps(2);
    assert!((scale(&w) - 0.9).abs() < 0.001);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Num0);
    h.run_steps(2);
    assert!((scale(&w) - 1.0).abs() < 0.001);
    // The sidebar buttons, and the limits.
    for _ in 0..15 {
        h.get_by_label("A+").click();
        h.run_steps(1);
    }
    assert!((scale(&w) - 2.0).abs() < 0.001, "capped at 200%");
    h.get_by_label("A-").click();
    h.run_steps(2);
    assert!((scale(&w) - 1.9).abs() < 0.001);
    // Saving Settings afterwards keeps the new size.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Comma);
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Minus);
    h.run_steps(2);
    h.get_by_label("Save").click();
    h.run_steps(2);
    assert!((scale(&w) - 1.8).abs() < 0.001, "{}", scale(&w));
    // It's saved to disk.
    let saved = crew::config::Config::load(&w.engine.inner.paths.config_file()).unwrap();
    assert!((saved.ui.scale - 1.8).abs() < 0.001);
}

#[test]
fn poking_a_character_squishes_it() {
    let (w, app) = world(true);
    let b = w.engine.create_bot(NewBot { name: "Patch".into(), ..Default::default() }).unwrap();
    let mut h = harness(app);
    h.run_steps(3);
    let seed = crew::gui::avatar::seed_of(&b.avatar);
    assert!(h.state().images.last_poke(seed).is_none());
    // Click the avatar at the left of the sidebar row.
    let row = h.get_by_label("Patch").rect();
    let at = egui::pos2(row.left() + 24.0, row.center().y);
    h.event(egui::Event::PointerMoved(at));
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
    h.run_steps(2);
    assert!(h.state().images.last_poke(seed).is_some(), "poked");
    // With animation off, characters hold still and don't react.
    w.engine.update_config(|c| c.ui.animate = false).unwrap();
    h.run_steps(2);
    assert!(!h.state().images.animate);
}
