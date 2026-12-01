//! End to end with a **real Hermes Agent** gateway started by Crew (local-process backend),
//! a scripted OpenAI-compatible LLM, and Crew's real MCP bridge. Set `CREW_TEST_HERMES` to the
//! `hermes` executable to run it (skipped otherwise):
//!
//! ```sh
//! CREW_TEST_HERMES=/opt/hermes-test/.venv/bin/hermes cargo test --test real_hermes -- --nocapture
//! ```
#![allow(clippy::field_reassign_with_default)]

mod common;

use std::time::Duration;

use common::*;
use crew::config::{BackendMode, Config, Paths, ProviderSettings};
use crew::engine::{ApprovalChoice, BackendState, Engine};
use crew::store::{HandoffStatus, MsgKind, NewBot};
use serde_json::Value;

fn hermes_bin() -> Option<String> {
    std::env::var("CREW_TEST_HERMES").ok().filter(|p| std::path::Path::new(p).is_file())
}

async fn wait_for<F: Fn() -> bool>(secs: u64, what: &str, f: F, e: &Engine) {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut dump = String::new();
    for b in e.store().bots().unwrap() {
        let c = e.store().dm_chat(b.id).unwrap();
        for m in e.store().messages(c.id, 50).unwrap() {
            dump.push_str(&format!("[{}] {:?} {:?}: {}\n", b.slug, m.author, m.kind, m.text.chars().take(300).collect::<String>()));
        }
    }
    if std::env::var("CREW_KEEP").is_ok() {
        std::thread::sleep(Duration::from_secs(1));
    }
    panic!("timed out waiting for {what}\n{dump}\n--- gateway log ---\n{}", e.backend_logs().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn crew_drives_a_real_hermes_team() {
    let Some(bin) = hermes_bin() else {
        eprintln!("skipped: set CREW_TEST_HERMES to a hermes executable");
        return;
    };
    let llm = start_mock_llm().await;
    let dir = tempfile::tempdir().unwrap();
    let dir_path = dir.path().to_path_buf();
    if std::env::var("CREW_KEEP").is_ok() {
        eprintln!("keeping {}", dir.path().display());
        // Keep it even if the test fails.
        std::mem::forget(dir);
    }
    let mut cfg = Config::default();
    cfg.onboarded = true;
    cfg.backend = BackendMode::LocalProcess;
    cfg.local.hermes_bin = bin;
    cfg.local.port = free_port();
    cfg.bridge_port = free_port();
    cfg.provider = ProviderSettings {
        label: "Mock".into(),
        base_url: llm.url.clone(),
        api_key: "sk-test-provider-key".into(),
        model: "mock-model".into(),
    };
    cfg.behaviour.model_routing = false;
    cfg.behaviour.checkin_time = String::new();
    cfg.behaviour.desktop_notifications = false;
    let paths = Paths::under(dir_path.join("crew"));
    let e = Engine::new(paths.clone(), cfg, tokio::runtime::Handle::current()).unwrap();
    // Bots exist before Hermes starts: their profiles are written at connect.
    let chief = e
        .create_bot(NewBot {
            name: "Chief".into(),
            label: "Chief of Staff".into(),
            description: "Coordinate the team.".into(),
            primary: true,
            ..Default::default()
        })
        .unwrap();
    e.start_async().await.unwrap();
    wait_for(120, "Hermes ready", || e.backend_state() == BackendState::Ready || matches!(e.backend_state(), BackendState::Error(_)), &e)
        .await;
    assert_eq!(e.backend_state(), BackendState::Ready, "{:?}", e.backend_state());
    // A bot created while Hermes runs is served right away (profiles are just folders).
    let ledger = e
        .create_bot(NewBot {
            name: "Ledger".into(),
            label: "Expenses".into(),
            description: "Receipts and reimbursements.".into(),
            ..Default::default()
        })
        .unwrap();

    // 1. A DM turn goes through Hermes to the provider, with SOUL.md + Crew's layer + bridge tools.
    let lchat = e.store().dm_chat(ledger.id).unwrap();
    e.send(lchat.id, "hello ledger").unwrap();
    wait_for(90, "ledger reply", || texts(&e, lchat.id).iter().any(|t| t.starts_with("Echo:") && t.contains("hello ledger")), &e).await;
    let reqs = llm.state.requests.lock().unwrap().clone();
    // Skip auxiliary calls (Hermes 0.21 also asks the model for a session title): the agent turn has tools.
    let req = reqs
        .iter()
        .rev()
        .find(|r| r.to_string().contains("hello ledger") && r["tools"].as_array().is_some_and(|t| !t.is_empty()))
        .expect("the provider saw the message")
        .clone();
    assert_eq!(req["auth"], "Bearer sk-test-provider-key", "Crew's provider key reaches Hermes");
    let system = req["messages"][0]["content"].as_str().unwrap_or_default().to_string();
    assert!(system.contains("You are Ledger, Expenses"), "SOUL.md is the persona: {}", &system[..system.len().min(1500)]);
    assert!(system.contains("[Crew] You are Ledger (@ledger)"), "instructions are layered on top");
    let tools: Vec<String> = req["tools"]
        .as_array()
        .map(|t| t.iter().filter_map(|t| t["function"]["name"].as_str().map(String::from)).collect())
        .unwrap_or_default();
    assert!(tools.iter().any(|t| t == "mcp__crew__message_bot"), "the bridge's tools are in the bot's toolbox: {tools:?}");
    assert!(tools.iter().any(|t| t == "terminal"));

    // 2. A handoff made by the model through the real MCP client.
    let cchat = e.store().dm_chat(chief.id).unwrap();
    e.send(cchat.id, r#"TOOL mcp__crew__message_bot {"bot": "ledger", "message": "Total the taxi receipts"}"#).unwrap();
    wait_for(120, "handoff answered", || e.store().handoffs(false).unwrap().iter().any(|h| h.status == HandoffStatus::Answered), &e).await;
    let h = e.store().handoffs(false).unwrap().remove(0);
    assert_eq!((h.from_bot, h.to_bot), (chief.id, ledger.id));
    assert!(h.result.contains("Total the taxi receipts"), "{}", h.result);
    wait_for(
        60,
        "chief saw the tool result",
        || texts(&e, cchat.id).iter().any(|t| t.contains("Tool result:") && t.contains("Handed to Ledger as handoff #1")),
        &e,
    )
    .await;
    wait_for(
        60,
        "result card in chief's chat",
        || e.store().messages(cchat.id, 50).unwrap().iter().any(|m| m.kind == MsgKind::Handoff && m.text.contains("answered handoff")),
        &e,
    )
    .await;

    // 3. A dangerous command raises a Hermes approval, shown as a card; allowing it runs it.
    let victim = paths.workspace().join("crew-approval-victim");
    std::fs::create_dir_all(&victim).unwrap();
    let cmd = format!("rm -rf {}", victim.display());
    e.send(lchat.id, &format!(r#"TOOL terminal {{"command": "{cmd}"}}"#)).unwrap();
    wait_for(90, "approval card", || !e.store().pending_approvals(Some(lchat.id)).unwrap().is_empty(), &e).await;
    let card = e.store().pending_approvals(Some(lchat.id)).unwrap().remove(0);
    assert!(card.text.contains("rm -rf"), "{}", card.text);
    assert!(victim.exists(), "nothing ran before approval");
    e.answer_approval(card.id, ApprovalChoice::AllowOnce).await.unwrap();
    wait_for(90, "command ran", || !victim.exists(), &e).await;
    wait_for(60, "reply after approval", || texts(&e, lchat.id).iter().filter(|t| t.starts_with("Tool result:")).count() >= 1, &e).await;

    // 4. Denying blocks it.
    std::fs::create_dir_all(&victim).unwrap();
    e.send(lchat.id, &format!(r#"TOOL terminal {{"command": "{cmd}"}}"#)).unwrap();
    wait_for(90, "second card", || !e.store().pending_approvals(Some(lchat.id)).unwrap().is_empty(), &e).await;
    let card = e.store().pending_approvals(Some(lchat.id)).unwrap().remove(0);
    e.answer_approval(card.id, ApprovalChoice::Deny).await.unwrap();
    wait_for(90, "run finished", || idle(&e), &e).await;
    assert!(victim.exists(), "denied command didn't run");

    // 5. The hierarchy through Hermes's MCP client: a specialist can't go around its manager,
    //    and escalating goes up the chain and comes back.
    let scout = e
        .create_bot(NewBot { name: "Scout".into(), label: "Research".into(), role: Some(crew::org::Role::Lead), ..Default::default() })
        .unwrap();
    let mut l = e.store().bot(ledger.id).unwrap();
    l.reports_to = Some(scout.id);
    e.update_bot(&l).unwrap();
    e.send(lchat.id, r#"TOOL mcp__crew__message_bot {"bot": "chief", "message": "approve my budget"}"#).unwrap();
    wait_for(90, "chain refusal", || texts(&e, lchat.id).iter().any(|t| t.contains("isn't in your chain of command")), &e).await;
    let before = e.store().handoffs(false).unwrap().len();
    e.send(lchat.id, r#"TOOL mcp__crew__escalate {"issue": "Is a $40 taxi OK?"}"#).unwrap();
    wait_for(
        120,
        "escalation answered",
        || {
            e.store()
                .handoffs(false)
                .unwrap()
                .iter()
                .any(|h| h.from_bot == ledger.id && h.to_bot == scout.id && h.status == HandoffStatus::Answered)
        },
        &e,
    )
    .await;
    assert_eq!(e.store().handoffs(false).unwrap().len(), before + 1);
    wait_for(60, "settled", || idle(&e), &e).await;

    // 6. Hermes features per bot: an explicit toolset list (team tools stay), a thinking level,
    //    a skill, and one of the user's own MCP servers (here: a second door to Crew's bridge).
    let tools_seen = |e: &Engine, llm: &LlmHandle, marker: &str| -> Vec<String> {
        let _ = e;
        let reqs = llm.state.requests.lock().unwrap().clone();
        reqs.iter()
            .rev()
            .find(|r| r.to_string().contains(marker) && r["tools"].as_array().is_some_and(|t| !t.is_empty()))
            .map(|r| r["tools"].as_array().unwrap().iter().filter_map(|t| t["function"]["name"].as_str().map(String::from)).collect())
            .unwrap_or_default()
    };
    let lb = e.store().bot(ledger.id).unwrap();
    e.set_toolsets(&lb, Some(&["file".into(), "memory".into()])).unwrap();
    e.set_reasoning_effort(&lb, "low").unwrap();
    e.write_skill(&lb, "Receipt filing", "When filing receipts", "1. Save to receipts/").unwrap();
    let live_ts = e.toolsets(&lb).await.unwrap();
    assert_eq!(
        live_ts.iter().filter(|t| t.enabled).map(|t| t.name.clone()).collect::<Vec<_>>(),
        vec!["file".to_string(), "memory".to_string()]
    );
    e.send(lchat.id, "probe toolsets").unwrap();
    wait_for(90, "probe reply", || texts(&e, lchat.id).iter().any(|t| t.contains("Echo: probe toolsets")), &e).await;
    let tools = tools_seen(&e, &llm, "probe toolsets");
    assert!(!tools.iter().any(|t| t == "terminal"), "terminal switched off: {tools:?}");
    assert!(tools.iter().any(|t| t == "read_file"), "{tools:?}");
    assert!(tools.iter().any(|t| t == "mcp__crew__escalate"), "team tools survive an explicit toolset list: {tools:?}");
    let cfg = e.config();
    let extra = crew::hermes::features::McpServer {
        name: "extra".into(),
        url: cfg.bridge_url_for_hermes(),
        headers: vec![("Authorization".into(), format!("Bearer {}", cfg.bridge_token)), ("X-Crew-Bot".into(), "ledger".into())],
        ..Default::default()
    };
    e.add_connection(&lb, &extra).unwrap();
    if !e.hermes_is_modern() {
        assert!(e.pending_restart().is_some());
        e.restart_gateway().await.unwrap();
        assert!(e.pending_restart().is_none());
    }
    let mut connected = false;
    for i in 0..14 {
        let marker = format!("probe extra {i}");
        e.send(lchat.id, &marker).unwrap();
        wait_for(90, "probe reply", || texts(&e, lchat.id).iter().any(|t| t.contains(&format!("Echo: {marker}"))), &e).await;
        if tools_seen(&e, &llm, &marker).iter().any(|t| t == "mcp__extra__list_bots") {
            connected = true;
            break;
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
    assert!(connected, "the bot's own MCP server connected");
    let chief_tools = {
        e.send(cchat.id, "probe chief").unwrap();
        wait_for(90, "chief probe", || texts(&e, cchat.id).iter().any(|t| t.contains("Echo: probe chief")), &e).await;
        tools_seen(&e, &llm, "probe chief")
    };
    assert!(!chief_tools.iter().any(|t| t.starts_with("mcp__extra__")), "only Ledger has it: {chief_tools:?}");
    assert!(chief_tools.iter().any(|t| t == "terminal"), "Chief keeps the default toolsets");

    // 7. Steering (Hermes 0.21): guidance added while a tool runs reaches the model's next call.
    if e.can_steer() {
        e.set_toolsets(&lb, None).unwrap();
        e.send(lchat.id, r#"TOOL terminal {"command": "sleep 6"}"#).unwrap();
        wait_for(60, "tool running", || e.live(ledger.id).is_some_and(|l| l.tool.is_some()), &e).await;
        assert!(e.steer(ledger.id, "STEERED: use the staging folder").await.unwrap());
        wait_for(90, "settled", || idle(&e), &e).await;
        let reqs = llm.state.requests.lock().unwrap().clone();
        assert!(reqs.iter().any(|r| r.to_string().contains("STEERED: use the staging folder")), "the model saw the steer");
    }

    // 8. A messaging channel doesn't upset the gateway (no network here, so it can't connect).
    e.set_channel(
        &lb,
        crew::hermes::features::ChannelKind::Telegram,
        &crew::hermes::features::Channel { token: "123456:FAKE".into(), allowed: "42".into(), ..Default::default() },
    )
    .unwrap();
    if !e.hermes_is_modern() {
        e.restart_gateway().await.unwrap();
    } else {
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    e.send(lchat.id, "still there?").unwrap();
    wait_for(90, "reply after channel", || texts(&e, lchat.id).iter().any(|t| t.contains("Echo: still there?")), &e).await;
    e.set_channel(&lb, crew::hermes::features::ChannelKind::Telegram, &Default::default()).unwrap();

    // 9. Hermes's records through Crew: sessions (with transcripts) and the bot's own cron jobs.
    let sess = e.hermes_sessions(&lb).await.unwrap();
    assert!(sess.iter().any(|x| x.source == "api_server" && x.messages > 0), "{sess:?}");
    let lines = e.session_messages(&lb, &sess[0].id).await.unwrap();
    assert!(lines.iter().any(|(r, _)| r == "user"), "{lines:?}");
    e.hermes_jobs(&lb).await.unwrap();

    // 10. Hermes kept a session per bot conversation.
    let sessions = e.client().sessions("ledger", 20).await.unwrap();
    assert!(sessions.iter().any(|s| s["id"].as_str().is_some_and(|id: &str| id.starts_with("crew-ledger-c"))), "{sessions:?}");
    let _: Vec<Value> = sessions;

    e.stop_backend().await.unwrap();
}
