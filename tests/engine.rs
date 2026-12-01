//! The team engine against a mock Hermes gateway: DMs, approvals and Auto-review rules,
//! handoffs through the MCP bridge, group chats, routines and webhooks, stopping, recovery.
#![allow(clippy::field_reassign_with_default)]

mod common;

use std::time::Duration;

use common::*;
use crew::engine::{ApprovalChoice, BackendState};
use crew::store::{Author, HandoffStatus, MsgKind, NewBot, RuleKind, RunStatus};
use serde_json::{Value, json};

fn nb(name: &str, label: &str, job: &str) -> NewBot {
    NewBot { name: name.into(), label: label.into(), description: job.into(), ..Default::default() }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dm_turn_uses_the_bots_profile_and_keeps_history() {
    let s = setup().await;
    let e = &s.engine;
    let chief = e.create_bot(NewBot { primary: true, ..nb("Chief", "Chief of Staff", "Coordinates.") }).unwrap();
    let ledger = e.create_bot(nb("Ledger", "Expenses", "Receipts and budgets.")).unwrap();
    // Creating a bot writes its Hermes profile.
    let pdir = s.dir.path().join("hermes/profiles/ledger");
    assert!(pdir.join("config.yaml").is_file() && pdir.join("SOUL.md").is_file());
    let chat = e.store().dm_chat(ledger.id).unwrap();
    e.send(chat.id, "hello there").unwrap();
    eventually(10, "reply", || texts(e, chat.id).len() == 2).await;
    assert_eq!(texts(e, chat.id)[1], "ledger: echo hello there");
    e.send(chat.id, "second").unwrap();
    eventually(10, "second reply", || texts(e, chat.id).len() == 4).await;
    let runs = s.mock.runs_for("ledger");
    assert_eq!(runs.len(), 2);
    let r = &runs[1];
    assert_eq!(r["input"], "second");
    assert_eq!(r["session_id"], format!("crew-ledger-c{}-e0", chat.id));
    assert_eq!(r["session_key_header"], "crew:bot:ledger");
    let instr = r["instructions"].as_str().unwrap();
    assert!(instr.contains("You are Ledger (@ledger), Expenses"));
    assert!(instr.contains("- Chief (@chief), Chief of Staff: Coordinates."), "{instr}");
    assert!(instr.contains("You report to Chief (@chief, Chief of Staff)"), "{instr}");
    assert!(instr.contains("message_bot"), "bridge tools are offered when profiles are per bot");
    let hist = r["conversation_history"].as_array().unwrap();
    assert_eq!(hist.len(), 2);
    assert_eq!(hist[0], json!({"role": "user", "content": "hello there"}));
    assert_eq!(hist[1], json!({"role": "assistant", "content": "ledger: echo hello there"}));
    // Usage is counted per bot.
    assert_eq!(e.store().bot(ledger.id).unwrap().tokens_out, 10);
    // Reset starts a new Hermes session and drops history, keeps the transcript.
    e.reset_chat(chat.id).unwrap();
    e.send(chat.id, "after reset").unwrap();
    eventually(10, "third reply", || texts(e, chat.id).len() == 6).await;
    let r3 = s.mock.runs_for("ledger").pop().unwrap();
    assert_eq!(r3["session_id"], format!("crew-ledger-c{}-e1", chat.id));
    assert!(r3.get("conversation_history").is_none() || r3["conversation_history"].as_array().unwrap().is_empty());
    let _ = chief;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn approvals_allow_deny_always_and_rules() {
    let s = setup().await;
    let e = &s.engine;
    let ops = e.create_bot(nb("Ops", "Operations", "Servers.")).unwrap();
    let chat = e.store().dm_chat(ops.id).unwrap();

    // Allow once
    e.send(chat.id, "APPROVE: rm -rf /tmp/build").unwrap();
    eventually(10, "card", || !e.store().pending_approvals(Some(chat.id)).unwrap().is_empty()).await;
    let card = e.store().pending_approvals(Some(chat.id)).unwrap().remove(0);
    assert_eq!(card.text, "rm -rf /tmp/build");
    assert!(card.meta["warnings"].as_array().unwrap().iter().any(|w| w == "This can't be undone"));
    assert_eq!(e.status_line(&ops), "1 waiting on your approval");
    e.answer_approval(card.id, ApprovalChoice::AllowOnce).await.unwrap();
    eventually(10, "approved reply", || texts(e, chat.id).iter().any(|t| t == "command was approved")).await;
    assert_eq!(e.store().message(card.id).unwrap().meta["status"], "allowed");
    assert!(e.answer_approval(card.id, ApprovalChoice::Deny).await.is_err(), "a card is answered once");

    // Deny
    e.send(chat.id, "APPROVE: sudo reboot").unwrap();
    eventually(10, "card 2", || !e.store().pending_approvals(Some(chat.id)).unwrap().is_empty()).await;
    let card = e.store().pending_approvals(Some(chat.id)).unwrap().remove(0);
    e.answer_approval(card.id, ApprovalChoice::Deny).await.unwrap();
    eventually(10, "denied reply", || texts(e, chat.id).iter().any(|t| t == "command was denied")).await;

    // Always allow saves a rule, and the next identical command is answered automatically.
    e.send(chat.id, "APPROVE: git push origin staging").unwrap();
    eventually(10, "card 3", || !e.store().pending_approvals(Some(chat.id)).unwrap().is_empty()).await;
    let card = e.store().pending_approvals(Some(chat.id)).unwrap().remove(0);
    e.answer_approval(card.id, ApprovalChoice::AlwaysAllow).await.unwrap();
    assert!(e.store().rules().unwrap().iter().any(|r| r.kind == RuleKind::Allow && r.text == "git push origin staging"));
    assert_eq!(e.store().message(card.id).unwrap().meta["saved_rule"], true);
    eventually(10, "reply 3", || texts(e, chat.id).iter().filter(|t| *t == "command was approved").count() == 2).await;
    e.send(chat.id, "APPROVE: git push origin staging").unwrap();
    eventually(10, "auto reply", || texts(e, chat.id).iter().filter(|t| *t == "command was approved").count() == 3).await;
    let notes: Vec<String> =
        e.store().messages(chat.id, 200).unwrap().into_iter().filter(|m| m.kind == MsgKind::Notice).map(|m| m.text).collect();
    assert!(notes.iter().any(|n| n.contains("Auto-allowed") && n.contains("rule: git push origin staging")), "{notes:?}");

    // Ask first beats Allow.
    e.store().add_rule(RuleKind::AskFirst, "anything that pushes to staging").unwrap();
    e.send(chat.id, "APPROVE: git push origin staging").unwrap();
    eventually(10, "ask-first card", || !e.store().pending_approvals(Some(chat.id)).unwrap().is_empty()).await;
    let card = e.store().pending_approvals(Some(chat.id)).unwrap().remove(0);
    assert_eq!(card.meta["rule"], "anything that pushes to staging");
    // A new message closes the open card (and denies it in Hermes).
    e.send(chat.id, "never mind").unwrap();
    eventually(10, "closed", || e.store().message(card.id).unwrap().meta["status"] == "closed").await;
    eventually(10, "denied by close", || texts(e, chat.id).iter().filter(|t| *t == "command was denied").count() == 2).await;
    eventually(10, "idle", || idle(e)).await;
    let approvals = s.mock.state.approvals.lock().unwrap().clone();
    assert!(
        approvals.iter().all(|(_, v)| v["choice"] == "once" || v["choice"] == "deny"),
        "Crew never grants Hermes-wide permanent approvals"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_review_off_allows_everything() {
    let s = setup_with(true, false, |c| c.behaviour.auto_review = false).await;
    let e = &s.engine;
    let ops = e.create_bot(nb("Ops", "", "")).unwrap();
    let cfg = std::fs::read_to_string(s.dir.path().join("hermes/profiles/ops/config.yaml")).unwrap();
    assert!(cfg.contains("mode: off") || cfg.contains("mode: 'off'"), "{cfg}");
    let chat = e.store().dm_chat(ops.id).unwrap();
    e.send(chat.id, "APPROVE: rm -rf /").unwrap();
    eventually(10, "auto", || texts(e, chat.id).iter().any(|t| t == "command was approved")).await;
    assert!(e.store().pending_approvals(None).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn handoff_through_the_bridge_and_back() {
    let s = setup().await;
    let e = &s.engine;
    let chief = e.create_bot(NewBot { primary: true, ..nb("Chief", "Chief of Staff", "Coordinates.") }).unwrap();
    let ledger = e.create_bot(nb("Ledger", "Expenses", "Receipts.")).unwrap();
    let cchat = e.store().dm_chat(chief.id).unwrap();
    let lchat = e.store().dm_chat(ledger.id).unwrap();
    e.send(cchat.id, r#"BRIDGE: message_bot {"bot": "@ledger", "message": "File the taxi receipt"}"#).unwrap();
    eventually(10, "handoff answered", || e.store().handoffs(false).unwrap().iter().any(|h| h.status == HandoffStatus::Answered)).await;
    let h = e.store().handoffs(false).unwrap().remove(0);
    assert_eq!((h.from_bot, h.to_bot, h.task.as_str()), (chief.id, ledger.id, "File the taxi receipt"));
    assert_eq!(h.result, "ledger: echo File the taxi receipt");
    // Chief's tool call returned immediately with the handoff number.
    eventually(10, "chief reply", || texts(e, cchat.id).iter().any(|t| t.contains("Handed to Ledger as handoff #"))).await;
    // Ledger's DM shows where the work came from.
    let lmsgs = e.store().messages(lchat.id, 50).unwrap();
    assert!(lmsgs.iter().any(|m| m.kind == MsgKind::Handoff && m.text.starts_with("From Chief")));
    // The answer comes back to Chief's chat, and Chief gets a follow-up turn.
    eventually(10, "result card", || {
        e.store().messages(cchat.id, 50).unwrap().iter().any(|m| m.kind == MsgKind::Handoff && m.text.contains("Ledger answered handoff"))
    })
    .await;
    eventually(10, "follow-up turn", || s.mock.runs_for("chief").len() == 2).await;
    let follow = s.mock.runs_for("chief").pop().unwrap();
    assert!(follow["input"].as_str().unwrap().contains("Ledger answered handoff"));
    assert!(follow["instructions"].as_str().unwrap().contains("answered handoff"));
    let ledger_run = s.mock.runs_for("ledger").pop().unwrap();
    assert!(ledger_run["instructions"].as_str().unwrap().contains("a handoff (#"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bridge_identifies_callers_without_a_header() {
    // Hermes 0.19 shares one MCP connection for all profiles: Crew matches the call to the
    // bot whose run just reported starting that tool, even with several bots at once.
    let s = setup().await;
    let e = &s.engine;
    let a = e.create_bot(nb("Alpha", "", "")).unwrap();
    let b = e.create_bot(nb("Beta", "", "")).unwrap();
    let _c = e.create_bot(nb("Gamma", "", "")).unwrap();
    let ca = e.store().dm_chat(a.id).unwrap();
    let cb = e.store().dm_chat(b.id).unwrap();
    e.send(ca.id, r#"ANONBRIDGE: message_bot {"bot": "gamma", "message": "task from alpha"}"#).unwrap();
    e.send(cb.id, r#"ANONBRIDGE: message_bot {"bot": "gamma", "message": "task from beta"}"#).unwrap();
    eventually(15, "both handoffs answered", || {
        e.store().handoffs(false).unwrap().iter().filter(|h| h.status == HandoffStatus::Answered).count() == 2
    })
    .await;
    let hs = e.store().handoffs(false).unwrap();
    let from_alpha = hs.iter().find(|h| h.task == "task from alpha").unwrap();
    let from_beta = hs.iter().find(|h| h.task == "task from beta").unwrap();
    assert_eq!(from_alpha.from_bot, a.id);
    assert_eq!(from_beta.from_bot, b.id);
    assert!(e.bridge_seen().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ask_bot_waits_for_the_answer_and_refuses_cycles() {
    let s = setup().await;
    let e = &s.engine;
    let a = e.create_bot(nb("Alpha", "", "")).unwrap();
    let _b = e.create_bot(nb("Beta", "", "")).unwrap();
    let chat = e.store().dm_chat(a.id).unwrap();
    e.send(chat.id, r#"BRIDGE: ask_bot {"bot": "beta", "question": "what is 2+2"}"#).unwrap();
    eventually(10, "answer inline", || texts(e, chat.id).iter().any(|t| t == "bridge said: beta: echo what is 2+2")).await;
    // No follow-up turn for a synchronous question.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.mock.runs_for("alpha").len(), 1);
    // Unknown teammate errors are useful.
    e.send(chat.id, r#"BRIDGE: ask_bot {"bot": "gamma", "question": "?"}"#).unwrap();
    eventually(10, "error text", || texts(e, chat.id).iter().any(|t| t.contains("no teammate called 'gamma'") && t.contains("@beta")))
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bridge_tools_routines_facts_attention_and_new_bots() {
    let s = setup().await;
    let e = &s.engine;
    let chief = e.create_bot(NewBot { primary: true, ..nb("Chief", "", "") }).unwrap();
    let chat = e.store().dm_chat(chief.id).unwrap();
    let say = |m: &str| e.send(chat.id, m).unwrap();
    say(r#"BRIDGE: create_routine {"name": "Brief", "schedule": "weekdays at 8:30", "instruction": "Summarise the inbox"}"#);
    eventually(10, "routine", || e.store().routines(Some(chief.id)).unwrap().len() == 1).await;
    let r = e.store().routines(Some(chief.id)).unwrap().remove(0);
    assert!(r.next_run.is_some());
    say(r#"BRIDGE: create_routine {"name": "Spam", "schedule": "every minute", "instruction": "x"}"#);
    eventually(10, "five-minute floor", || texts(e, chat.id).iter().any(|t| t.contains("at least 5 minutes apart"))).await;
    say(r#"BRIDGE: update_routine {"name": "brief", "paused": true}"#);
    eventually(10, "paused", || e.store().routine(r.id).unwrap().paused).await;
    say(r#"BRIDGE: list_routines {}"#);
    eventually(10, "listed", || texts(e, chat.id).iter().any(|t| t.contains("Brief: Weekdays at 08:30 (paused)"))).await;
    say(r#"BRIDGE: remember_shared_fact {"fact": "Works from Boston"}"#);
    eventually(10, "fact", || e.store().facts().unwrap().len() == 1).await;
    say(r#"BRIDGE: remember_shared_fact {"fact": "password is hunter2"}"#);
    eventually(10, "secret refused", || texts(e, chat.id).iter().any(|t| t.contains("secrets don't go in shared facts"))).await;
    say(r#"BRIDGE: create_bot {"name": "Scout", "label": "Research", "job": "Market research."}"#);
    // The bot row appears a moment before its Hermes profile is written.
    eventually(10, "new bot with its profile", || {
        e.store().find_bot("scout").unwrap().is_some() && s.dir.path().join("hermes/profiles/scout/SOUL.md").is_file()
    })
    .await;
    say(r#"BRIDGE: notify_user {"message": "Need your OK on the budget"}"#);
    eventually(10, "attention", || {
        e.status_line(&e.store().bot(chief.id).unwrap()) == "Needs attention"
            || texts(e, chat.id).iter().any(|t| t == "Need your OK on the budget")
    })
    .await;
    say(r#"BRIDGE: delete_routine {"name": "Brief"}"#);
    eventually(10, "deleted", || e.store().routines(Some(chief.id)).unwrap().is_empty()).await;
    // Shared facts reach every bot's instructions.
    let scout = e.store().find_bot("scout").unwrap().unwrap();
    let sc = e.store().dm_chat(scout.id).unwrap();
    e.send(sc.id, "hi").unwrap();
    eventually(10, "scout ran", || !s.mock.runs_for("scout").is_empty()).await;
    assert!(s.mock.runs_for("scout")[0]["instructions"].as_str().unwrap().contains("Works from Boston"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bridge_protocol_and_auth() {
    let s = setup().await;
    let e = &s.engine;
    e.create_bot(nb("Chief", "", "")).unwrap();
    let url = format!("http://127.0.0.1:{}/mcp", e.config().bridge_port);
    let token = e.config().bridge_token;
    let c = reqwest::Client::new();
    let r = c.post(&url).json(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let r = c
        .post(&url)
        .bearer_auth(&token)
        .header("X-Crew-Bot", "chief")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.headers().get("mcp-session-id").is_some());
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["result"]["protocolVersion"], "2025-03-26");
    let r = c.post(&url).bearer_auth(&token).json(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).send().await.unwrap();
    assert_eq!(r.status(), 202);
    let v: Value = c
        .post(&url)
        .bearer_auth(&token)
        .json(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let names: Vec<&str> = v["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for t in ["list_bots", "message_bot", "ask_bot", "notify_user", "remember_shared_fact", "create_routine", "create_bot"] {
        assert!(names.contains(&t), "{t}");
    }
    let v: Value = c
        .post(&url)
        .bearer_auth(&token)
        .header("X-Crew-Bot", "nobody")
        .json(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "list_bots", "arguments": {}}}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["error"]["code"], -32001);
    assert_eq!(c.get(&url).bearer_auth(&token).send().await.unwrap().status(), 405);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn group_chat_mentions_routing_pass_and_bot_mentions() {
    let s = setup().await;
    let e = &s.engine;
    let a = e.create_bot(nb("Ledger", "Expenses", "Receipts, reimbursements and the budget.")).unwrap();
    let b = e.create_bot(nb("Scout", "Research", "Market research and competitor briefs.")).unwrap();
    let c = e.create_bot(nb("Patch", "Engineering", "Bug fixes in the repository.")).unwrap();
    let g = e.store().create_group("Team", &[a.id, b.id, c.id]).unwrap();
    // @mention → only that bot.
    e.send(g.id, "@scout what's new?").unwrap();
    eventually(10, "scout answered", || texts(e, g.id).len() == 2).await;
    assert_eq!(texts(e, g.id)[1], "scout: echo @scout what's new?");
    assert!(s.mock.runs_for("ledger").is_empty() && s.mock.runs_for("patch").is_empty());
    let gi = s.mock.runs_for("scout")[0]["instructions"].as_str().unwrap().to_string();
    assert!(gi.contains("group chat \"Team\"") && gi.contains("reply with exactly PASS"));
    // Unaddressed → routed by job.
    e.send(g.id, "please reimburse my receipts").unwrap();
    eventually(10, "ledger answered", || texts(e, g.id).len() == 4).await;
    assert!(texts(e, g.id)[3].starts_with("ledger: echo"));
    // Group history is labelled by speaker.
    let lr = s.mock.runs_for("ledger").pop().unwrap();
    let hist = lr["conversation_history"].as_array().unwrap();
    assert!(hist[0]["content"].as_str().unwrap().starts_with("[You]: @scout what's new?"));
    // Nobody matches → everyone gets the turn; PASS replies are hidden.
    e.send(g.id, "SAY: PASS").unwrap();
    eventually(10, "all three asked", || s.mock.all_runs().iter().filter(|r| r["input"] == "SAY: PASS").count() == 3).await;
    eventually(10, "idle", || idle(e)).await;
    assert_eq!(texts(e, g.id).len(), 5, "only the user's message was added");
    // A bot that mentions a teammate in the group wakes it, labelled with who spoke.
    let before_msg = e.store().messages(g.id, 1).unwrap()[0].id + 1;
    e.enqueue(
        crew::engine::Turn {
            bot: a.id,
            chat: g.id,
            input: "SAY: @patch can you check the build?".into(),
            kind: crew::engine::TurnKind::Group { hops: 0 },
            before: Some(before_msg),
            done: None,
        },
        true,
    );
    eventually(10, "patch woken", || s.mock.runs_for("patch").iter().any(|r| r["input"] == "[Ledger]: @patch can you check the build?"))
        .await;
    eventually(10, "idle", || idle(e)).await;
    let last = texts(e, g.id);
    assert!(last.iter().any(|t| t == "patch: echo [Ledger]: @patch can you check the build?"), "{last:?}");
    let patch_run = s.mock.runs_for("patch").into_iter().find(|r| r["input"] == "[Ledger]: @patch can you check the build?").unwrap();
    let ph = patch_run["conversation_history"].as_array().unwrap();
    assert!(
        !ph.iter().any(|h| h["content"].as_str().unwrap().contains("[Ledger]: @patch can you check")),
        "the trigger isn't duplicated in history"
    );
    // @everyone
    let before = s.mock.all_runs().len();
    e.send(g.id, "@everyone standup").unwrap();
    eventually(10, "everyone", || s.mock.all_runs().len() == before + 3).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn routines_test_schedule_webhook_and_limits() {
    let s = setup().await;
    let e = &s.engine;
    let bot = e.create_bot(nb("Beacon", "Ops", "Health checks.")).unwrap();
    let r = e.create_routine(bot.id, "Health", "every 2 hours", "Check the services").unwrap();
    assert!(e.create_routine(bot.id, "Bad", "whenever", "x").is_err());
    // Test now
    e.run_routine(r.id, "test", None).unwrap();
    eventually(10, "test run done", || e.store().routine_runs(r.id).unwrap().first().is_some_and(|x| x.status == RunStatus::Succeeded))
        .await;
    let run = s.mock.runs_for("beacon").pop().unwrap();
    assert!(run["input"].as_str().unwrap().contains("Run your routine \"Health\": Check the services"));
    assert!(run["instructions"].as_str().unwrap().contains("routine \"Health\" is running"));
    // Due on schedule (missed while closed) → runs once and is rescheduled.
    let mut rr = e.store().routine(r.id).unwrap();
    rr.next_run = Some(chrono::Utc::now() - chrono::Duration::minutes(1));
    e.store().update_routine(&rr).unwrap();
    assert_eq!(e.run_due_routines(), 1);
    let next = e.store().routine(r.id).unwrap().next_run.unwrap();
    assert!(next > chrono::Utc::now() + chrono::Duration::minutes(110));
    assert_eq!(e.run_due_routines(), 0);
    eventually(10, "two runs", || e.store().routine_runs(r.id).unwrap().iter().filter(|x| x.status == RunStatus::Succeeded).count() == 2)
        .await;
    // Webhook
    let hook = e.create_routine(bot.id, "On deploy", "webhook", "Check the deploy").unwrap();
    assert!(hook.next_run.is_none());
    let url = crew::bridge::webhook_url(e, hook.id);
    let c = reqwest::Client::new();
    assert_eq!(c.post(&url).bearer_auth("wrong").send().await.unwrap().status(), 401);
    let resp = c.post(&url).bearer_auth(&hook.webhook_key).json(&json!({"service": "api", "version": "1.2"})).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    eventually(10, "webhook run", || {
        s.mock.runs_for("beacon").iter().any(|r| r["input"].as_str().unwrap().contains("\"version\":\"1.2\""))
    })
    .await;
    e.set_routine_paused(hook.id, true).unwrap();
    assert_eq!(c.post(&url).bearer_auth(&hook.webhook_key).send().await.unwrap().status(), 409);
    // Routine messages land in the bot's chat with a header card.
    let dm = e.store().dm_chat(bot.id).unwrap();
    assert!(
        e.store().messages(dm.id, 100).unwrap().iter().any(|m| m.kind == MsgKind::Routine && m.text.contains("Routine \"Health\" started"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_now_and_user_messages_jump_the_queue() {
    let s = setup().await;
    let e = &s.engine;
    let bot = e.create_bot(nb("Patch", "", "")).unwrap();
    let chat = e.store().dm_chat(bot.id).unwrap();
    e.send(chat.id, "SLOW").unwrap();
    eventually(10, "running", || e.live(bot.id).is_some_and(|l| !l.run_id.is_empty())).await;
    assert!(e.status_line(&bot).starts_with("Working"));
    // Background work queued behind, then a user message: the user goes first.
    let r = e.create_routine(bot.id, "Bg", "webhook", "background job").unwrap();
    e.run_routine(r.id, "test", None).unwrap();
    e.send(chat.id, "SAY: user first").unwrap();
    assert_eq!(e.queued(bot.id), 2);
    e.send(chat.id, "stop now").unwrap();
    eventually(10, "cancelled", || {
        e.store().messages(chat.id, 50).unwrap().iter().any(|m| m.kind == MsgKind::Notice && m.text == "Patch stopped.")
    })
    .await;
    assert_eq!(s.mock.state.stops.lock().unwrap().len(), 1);
    eventually(10, "user msg answered", || texts(e, chat.id).iter().any(|t| t == "user first")).await;
    // Stop dropped the queued background routine.
    eventually(10, "idle", || idle(e)).await;
    assert!(!s.mock.all_runs().iter().any(|r| r["input"].as_str().unwrap().contains("background job")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failures_and_missing_profiles_recover() {
    let s = setup().await;
    let e = &s.engine;
    let bot = e.create_bot(nb("Scout", "", "")).unwrap();
    let chat = e.store().dm_chat(bot.id).unwrap();
    e.send(chat.id, "FAIL").unwrap();
    eventually(10, "error shown", || {
        e.store().messages(chat.id, 50).unwrap().iter().any(|m| m.kind == MsgKind::Error && m.text.contains("model exploded"))
    })
    .await;
    // The profile folder disappears (e.g. someone deleted it): Crew rewrites it and retries.
    std::fs::remove_dir_all(s.dir.path().join("hermes/profiles/scout")).unwrap();
    e.send(chat.id, "are you there").unwrap();
    eventually(10, "recovered", || texts(e, chat.id).iter().any(|t| t == "scout: echo are you there")).await;
    assert!(s.dir.path().join("hermes/profiles/scout/config.yaml").is_file());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn newer_hermes_wanting_profile_keys() {
    let s = setup_with(true, true, |_| {}).await;
    let e = &s.engine;
    let bot = e.create_bot(nb("Scout", "", "")).unwrap();
    let env = std::fs::read_to_string(s.dir.path().join("hermes/profiles/scout/.env")).unwrap();
    assert!(!env.contains("API_SERVER_KEY"), "Hermes 0.19 must not get a per-profile key");
    let chat = e.store().dm_chat(bot.id).unwrap();
    e.send(chat.id, "hi").unwrap();
    eventually(10, "answered after adding the key", || texts(e, chat.id).len() == 2).await;
    assert!(std::fs::read_to_string(s.dir.path().join("hermes/profiles/scout/.env")).unwrap().contains(&format!("API_SERVER_KEY={KEY}")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shared_profile_mode_uses_text_handoffs() {
    // No HERMES_HOME: every bot runs on the gateway's default profile.
    let s = setup_with(false, false, |_| {}).await;
    let e = &s.engine;
    let a = e.create_bot(nb("Chief", "", "")).unwrap();
    let b = e.create_bot(nb("Ledger", "", "")).unwrap();
    let chat = e.store().dm_chat(a.id).unwrap();
    e.send(chat.id, "SAY: On it.\nHANDOFF @ledger: total the receipts").unwrap();
    eventually(10, "handoff done", || e.store().handoffs(false).unwrap().iter().any(|h| h.status == HandoffStatus::Answered)).await;
    let runs = s.mock.all_runs();
    assert!(runs.iter().all(|r| r["profile"] == "default"));
    assert!(runs[0]["instructions"].as_str().unwrap().contains("HANDOFF @slug"));
    assert!(runs.iter().any(|r| r["input"] == "total the receipts" && r["session_id"].as_str().unwrap().starts_with("crew-ledger")));
    let _ = b;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn background_cards_expire_and_handoffs_get_nudged() {
    let s = setup().await;
    let e = &s.engine;
    let a = e.create_bot(nb("Chief", "", "")).unwrap();
    let b = e.create_bot(nb("Ops", "", "")).unwrap();
    // A routine asks for approval: background card.
    let r = e.create_routine(b.id, "Cleanup", "webhook", "x").unwrap();
    let dm = e.store().dm_chat(b.id).unwrap();
    {
        // Make the routine's input trigger an approval.
        let mut rr = e.store().routine(r.id).unwrap();
        rr.instruction = "x".into();
        e.store().update_routine(&rr).unwrap();
    }
    e.handoff(a.id, b.id, "APPROVE: rm -rf /var/tmp/x", e.store().dm_chat(a.id).unwrap().id).unwrap();
    eventually(10, "bg card", || !e.store().pending_approvals(Some(dm.id)).unwrap().is_empty()).await;
    let card = e.store().pending_approvals(Some(dm.id)).unwrap().remove(0);
    assert_eq!(card.meta["background"], true);
    assert_eq!(e.expire_approvals(Duration::from_secs(3600)), 0);
    assert_eq!(e.expire_approvals(Duration::ZERO), 1);
    assert_eq!(e.store().message(card.id).unwrap().meta["status"], "expired");
    eventually(10, "handoff finished", || e.store().handoffs(false).unwrap().iter().all(|h| h.status != HandoffStatus::Open)).await;
    // Nudges: an open handoff nobody is working on gets one reminder.
    let h = e.store().create_handoff(a.id, b.id, "SAY: done now", dm.id).unwrap();
    assert_eq!(e.nudge_stalled(Duration::ZERO), 1);
    assert_eq!(e.nudge_stalled(Duration::ZERO), 0, "once");
    eventually(10, "nudged handoff answered", || e.store().handoff(h.id).unwrap().status == HandoffStatus::Answered).await;
    let _ = r;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn primary_check_in_is_an_offer_and_pass_is_silent() {
    let s = setup().await;
    let e = &s.engine;
    let chief = e.create_bot(NewBot { primary: true, ..nb("Chief", "", "") }).unwrap();
    assert!(e.maybe_check_in(true));
    eventually(10, "check-in ran", || s.mock.runs_for("chief").len() == 1).await;
    let run = s.mock.runs_for("chief").remove(0);
    assert!(run["input"].as_str().unwrap().starts_with("Daily check-in."));
    assert!(run["instructions"].as_str().unwrap().contains("do nothing until the user agrees"));
    let dm = e.store().dm_chat(chief.id).unwrap();
    eventually(10, "posted", || texts(e, dm.id).len() == 1).await;
    let m = e.store().messages(dm.id, 10).unwrap().into_iter().find(|m| m.kind == MsgKind::Text).unwrap();
    assert_eq!(m.meta["attention"], true);
    assert_eq!(m.author, Author::Bot(chief.id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn templates_duplicate_and_delete() {
    let s = setup().await;
    let e = &s.engine;
    let t = crew::templates::suggested().into_iter().find(|t| t.name == "Inbox").unwrap();
    let bot = e.import_template(&t).unwrap();
    assert_eq!(e.store().routines(Some(bot.id)).unwrap().len(), 1);
    let copy = e.duplicate_bot(bot.id).unwrap();
    assert_eq!(copy.name, "Inbox copy");
    assert_eq!(e.store().routines(Some(copy.id)).unwrap().len(), 1);
    let exported = e.export_template(copy.id).unwrap();
    assert_eq!(exported.description, t.description);
    let dir = s.dir.path().join("hermes/profiles").join(&copy.slug);
    assert!(dir.is_dir());
    e.delete_bot(copy.id).unwrap();
    assert!(!dir.exists());
    assert!(e.store().routines(Some(copy.id)).unwrap().is_empty());
    assert!(matches!(e.backend_state(), BackendState::Ready));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hierarchy_chain_of_command_escalation_and_reorgs() {
    use crew::character::PetState;
    use crew::org::Role;
    let s = setup().await;
    let e = &s.engine;
    let chief = e.create_bot(NewBot { primary: true, ..nb("Chief", "Chief of Staff", "Coordinates.") }).unwrap();
    let ops = e.create_bot(NewBot { role: Some(Role::Lead), ..nb("Ops", "Operations lead", "Runs operations.") }).unwrap();
    let ledger = e.create_bot(NewBot { reports_to: Some(ops.id), ..nb("Ledger", "Expenses", "Receipts.") }).unwrap();
    let scout = e.create_bot(nb("Scout", "Research", "Finds things.")).unwrap();
    assert_eq!((ops.role, ops.reports_to), (Role::Lead, Some(chief.id)));
    assert_eq!((scout.role, scout.reports_to), (Role::Specialist, Some(chief.id)));
    assert_eq!(ledger.reports_to, Some(ops.id));

    // The prompt tells each bot where it sits.
    let lchat = e.store().dm_chat(ledger.id).unwrap();
    e.send(lchat.id, "hi").unwrap();
    eventually(10, "ledger reply", || texts(e, lchat.id).len() == 2).await;
    let instr = s.mock.runs_for("ledger")[0]["instructions"].as_str().unwrap().to_string();
    assert!(instr.contains("Your role: Specialist") && instr.contains("You report to Ops (@ops, Lead)"), "{instr}");
    assert!(instr.contains("  - Ops (@ops), Lead") && instr.contains("    - Ledger (@ledger), Specialist"), "{instr}");
    // The character waves after finishing, then settles.
    assert_eq!(e.pet_state(ledger.id), PetState::Wave);

    // A specialist can't go around its manager to another team.
    e.send(lchat.id, r#"BRIDGE: message_bot {"bot": "@scout", "message": "find me a cab"}"#).unwrap();
    eventually(10, "refusal", || {
        texts(e, lchat.id).iter().any(|t| t.contains("isn't in your chain of command") && t.contains("Ops (@ops)"))
    })
    .await;
    assert!(e.store().handoffs(false).unwrap().is_empty());
    // list_bots shows the tree and who is reachable.
    e.send(lchat.id, r#"BRIDGE: list_bots {}"#).unwrap();
    eventually(10, "org chart", || {
        texts(e, lchat.id)
            .iter()
            .any(|t| t.contains("- Scout (@scout), Specialist") && t.contains("[via your manager]") && t.contains("← you"))
    })
    .await;

    // Escalating goes to the manager, whose answer comes back.
    e.send(lchat.id, r#"BRIDGE: escalate {"issue": "Approve the $40 taxi?"}"#).unwrap();
    eventually(10, "escalation answered", || {
        e.store()
            .handoffs(false)
            .unwrap()
            .iter()
            .any(|h| h.from_bot == ledger.id && h.to_bot == ops.id && h.status == HandoffStatus::Answered)
    })
    .await;
    let ops_run = s.mock.runs_for("ops").pop().unwrap();
    assert_eq!(ops_run["input"], "Approve the $40 taxi?");
    assert!(ops_run["instructions"].as_str().unwrap().contains("escalat"), "{}", ops_run["instructions"]);
    eventually(10, "answer back to ledger", || {
        e.store().messages(lchat.id, 80).unwrap().iter().any(|m| m.kind == MsgKind::Handoff && m.text.contains("Ops answered"))
    })
    .await;

    // The Chief escalates to the user.
    let cchat = e.store().dm_chat(chief.id).unwrap();
    e.send(cchat.id, r#"BRIDGE: escalate {"issue": "Budget is over by 10%. Cut travel?"}"#).unwrap();
    eventually(10, "chief escalation", || {
        e.store()
            .messages(cchat.id, 50)
            .unwrap()
            .iter()
            .any(|m| m.text == "Budget is over by 10%. Cut travel?" && m.meta["attention"] == true)
    })
    .await;

    // A lead can only reorganise its own team; the Chief can reorganise anyone.
    let ochat = e.store().dm_chat(ops.id).unwrap();
    e.send(ochat.id, r#"BRIDGE: set_reporting {"bot": "@scout", "manager": "@ops"}"#).unwrap();
    eventually(10, "lead refused", || texts(e, ochat.id).iter().any(|t| t.contains("only the Chief of Staff"))).await;
    e.send(cchat.id, r#"BRIDGE: set_reporting {"bot": "@scout", "manager": "@ops", "role": "lead"}"#).unwrap();
    eventually(10, "reorg", || e.store().bot(scout.id).unwrap().reports_to == Some(ops.id)).await;
    assert_eq!(e.store().bot(scout.id).unwrap().role, Role::Lead);
    // Now Ledger and Scout are peers under Ops.
    assert!(e.check_contact(ledger.id, scout.id).is_ok());

    // No management loops, and turning chain of command off lifts the limits.
    let mut c = e.store().bot(chief.id).unwrap();
    c.reports_to = Some(ledger.id);
    assert!(e.update_bot(&c).is_err());
    let mut l = e.store().bot(ledger.id).unwrap();
    l.reports_to = Some(scout.id);
    e.update_bot(&l).unwrap();
    let mut o = e.store().bot(ops.id).unwrap();
    o.reports_to = Some(ledger.id);
    assert!(e.update_bot(&o).is_err(), "Ops manages Scout manages Ledger");
    // Promoting a bot to Chief makes it primary and demotes the old Chief.
    let mut sc = e.store().bot(scout.id).unwrap();
    sc.role = Role::Chief;
    e.update_bot(&sc).unwrap();
    let sc = e.store().bot(scout.id).unwrap();
    assert!(sc.primary && sc.reports_to.is_none());
    let old = e.store().bot(chief.id).unwrap();
    assert!(!old.primary && old.role != Role::Chief && old.reports_to == Some(scout.id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chain_of_command_can_be_turned_off() {
    let s = setup_with(true, false, |c| c.behaviour.chain_of_command = false).await;
    let e = &s.engine;
    let _chief = e.create_bot(NewBot { primary: true, ..nb("Chief", "", "") }).unwrap();
    let ops = e.create_bot(NewBot { role: Some(crew::org::Role::Lead), ..nb("Ops", "", "") }).unwrap();
    let ledger = e.create_bot(NewBot { reports_to: Some(ops.id), ..nb("Ledger", "", "") }).unwrap();
    let scout = e.create_bot(nb("Scout", "", "")).unwrap();
    assert!(e.check_contact(ledger.id, scout.id).is_ok());
    let lchat = e.store().dm_chat(ledger.id).unwrap();
    e.send(lchat.id, r#"BRIDGE: message_bot {"bot": "@scout", "message": "find me a cab"}"#).unwrap();
    eventually(10, "handoff answered", || e.store().handoffs(false).unwrap().iter().any(|h| h.status == HandoffStatus::Answered)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hermes_features_per_bot() {
    use crew::hermes::features::{Channel, ChannelKind, McpServer};
    let s = setup().await;
    let e = &s.engine;
    let home = s.dir.path().join("hermes");
    let a = e.create_bot(NewBot { primary: true, ..nb("Chief", "", "") }).unwrap();
    let b = e.create_bot(nb("Ledger", "", "")).unwrap();
    // Toolsets: live from Hermes, switched per bot in its profile.
    let ts = e.toolsets(&b).await.unwrap();
    assert_eq!(ts.iter().filter(|t| t.enabled).map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["web", "terminal"]);
    e.set_toolsets(&b, Some(&["web".into()])).unwrap();
    let ts = e.toolsets(&b).await.unwrap();
    assert_eq!(ts.iter().filter(|t| t.enabled).count(), 1);
    // Rewriting the profile (any bot edit) keeps the choice and the bridge.
    e.update_bot(&e.store().bot(b.id).unwrap()).unwrap();
    assert_eq!(e.toolsets(&b).await.unwrap().iter().filter(|t| t.enabled).count(), 1);
    assert_eq!(e.toolsets(&a).await.unwrap().iter().filter(|t| t.enabled).count(), 2, "other bots keep defaults");
    // Thinking level.
    e.set_reasoning_effort(&b, "high").unwrap();
    assert_eq!(e.reasoning_effort(&b), "high");
    // Skills: write, list with Hermes's own, switch off, copy to a teammate.
    let dir = e.write_skill(&b, "Expense report", "When asked for expenses", "1. Total\n2. Report").unwrap();
    let hs = e.hermes_skills(&b).await;
    let list = e.bot_skills(&b, &hs);
    assert_eq!(list.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["bundled-research", "expense-report"]);
    e.set_skill_enabled(&b, "bundled-research", false).unwrap();
    assert!(!e.bot_skills(&b, &hs).iter().find(|x| x.name == "bundled-research").unwrap().enabled);
    e.copy_skill(&dir, &a).unwrap();
    assert!(e.bot_skills(&a, &[]).iter().any(|x| x.name == "expense-report"));
    // Connections on Hermes 0.19: also declared in the root config, and a restart is due.
    let gh = McpServer { name: "github".into(), url: "https://example.com/mcp".into(), ..Default::default() };
    e.add_connection(&b, &gh).unwrap();
    assert_eq!(e.connections(&b), vec![gh.clone()]);
    assert!(e.connections(&a).is_empty());
    let root = std::fs::read_to_string(home.join("config.yaml")).unwrap();
    assert!(root.contains("github:") && root.contains("crew:"), "{root}");
    assert!(e.pending_restart().unwrap().contains("github"));
    // Same name, different server, on another bot: refused on 0.19 (one registry per name).
    let other = McpServer { name: "github".into(), url: "https://other.example.com/mcp".into(), ..Default::default() };
    assert!(e.add_connection(&a, &other).is_err());
    e.remove_connection(&b, "github").unwrap();
    assert!(!std::fs::read_to_string(home.join("config.yaml")).unwrap().contains("github:"));
    // Channels: per profile .env; one platform bot per teammate.
    let tg = Channel { token: "123:abc".into(), allowed: "42".into(), ..Default::default() };
    e.set_channel(&b, ChannelKind::Telegram, &tg).unwrap();
    assert_eq!(e.channel(&b, ChannelKind::Telegram).token, "123:abc");
    assert!(e.set_channel(&a, ChannelKind::Telegram, &tg).unwrap_err().to_string().contains("Ledger already uses"));
    let env = std::fs::read_to_string(home.join("profiles/ledger/.env")).unwrap();
    assert!(env.contains("TELEGRAM_ALLOWED_USERS=42"));
    e.update_bot(&e.store().bot(b.id).unwrap()).unwrap();
    assert!(
        std::fs::read_to_string(home.join("profiles/ledger/.env")).unwrap().contains("TELEGRAM_BOT_TOKEN=123:abc"),
        "profile rewrites keep channels"
    );
    // Hermes sessions, including ones from channels.
    let sess = e.hermes_sessions(&b).await.unwrap();
    assert_eq!(sess.len(), 2);
    assert_eq!((sess[1].source.as_str(), sess[1].title.as_str()), ("telegram", "Taxi receipts"));
    assert_eq!(sess[0].title, "hello there");
    // Jobs the bot scheduled in Hermes itself.
    let jobs = e.hermes_jobs(&b).await.unwrap();
    assert_eq!((jobs[0].name.as_str(), jobs[0].schedule.as_str(), jobs[0].enabled), ("Morning inbox", "every day at 08:00", true));
    e.hermes_job_action(&b, "j1", "pause").await.unwrap();
    assert!(!e.hermes_jobs(&b).await.unwrap()[0].enabled);
    e.hermes_job_action(&b, "j1", "run").await.unwrap();
    e.hermes_job_action(&b, "j1", "delete").await.unwrap();
    assert!(e.hermes_jobs(&b).await.unwrap().is_empty());
    assert!(e.hermes_job_action(&b, "j1", "explode").await.is_err());
    assert_eq!(*s.mock.state.job_actions.lock().unwrap(), vec!["pause j1", "run j1", "delete j1"]);
    let lines = e.session_messages(&b, "tg-123").await.unwrap();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[1], ("tool".to_string(), "called read_file".to_string()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn modern_hermes_connections_steering_reasoning_and_files() {
    use crew::hermes::features::McpServer;
    let s = setup().await;
    s.mock.state.modern.store(true, std::sync::atomic::Ordering::Relaxed);
    let e = &s.engine;
    e.connect().await.unwrap();
    assert!(e.hermes_is_modern() && e.can_steer());
    let home = s.dir.path().join("hermes");
    let b = e.create_bot(nb("Ledger", "", "")).unwrap();
    // 0.21 discovers MCP per profile: nothing in the root config, no restart.
    e.add_connection(&b, &McpServer { name: "notes".into(), command: "notes-mcp".into(), ..Default::default() }).unwrap();
    assert!(!std::fs::read_to_string(home.join("config.yaml")).unwrap().contains("notes:"));
    assert!(e.pending_restart().is_none());
    // Steering a running turn.
    let chat = e.store().dm_chat(b.id).unwrap();
    assert!(!e.steer(b.id, "nothing to steer").await.unwrap());
    e.send(chat.id, "SLOW").unwrap();
    eventually(10, "running", || e.live(b.id).is_some_and(|l| !l.run_id.is_empty())).await;
    assert!(e.steer(b.id, "also include tips").await.unwrap());
    assert_eq!(s.mock.state.steers.lock().unwrap()[0].1, "also include tips");
    let m = e.store().messages(chat.id, 10).unwrap().into_iter().find(|m| m.text == "also include tips").unwrap();
    assert_eq!(m.meta["steer"], true);
    eventually(10, "slow done", || texts(e, chat.id).iter().any(|t| t == "slow done")).await;
    // Reasoning is kept with the reply; sub-agents show as cards.
    e.send(chat.id, "THINK: $40 total").unwrap();
    eventually(10, "reply", || texts(e, chat.id).iter().any(|t| t == "$40 total")).await;
    let msgs = e.store().messages(chat.id, 50).unwrap();
    let reply = msgs.iter().find(|m| m.text == "$40 total").unwrap();
    let thoughts = reply.meta["reasoning"].as_str().unwrap();
    assert!(thoughts.contains("add the receipts"));
    assert!(!thoughts.contains("$40 total"), "the answer's own preview isn't a thought: {thoughts}");
    assert!(msgs.iter().any(|m| m.kind == MsgKind::Tool && m.text.starts_with("Delegated: check the receipts")));
    // Files: copied into the shared workspace, path in the message.
    let src = s.dir.path().join("receipt.png");
    std::fs::write(&src, b"png").unwrap();
    e.send_with_files(chat.id, "what's this?", &[src.clone(), src.clone()]).unwrap();
    let up = s.dir.path().join("crew/workspace/uploads").join(chat.id.to_string());
    assert!(up.join("receipt.png").is_file() && up.join("receipt-2.png").is_file());
    eventually(10, "file reply", || texts(e, chat.id).iter().any(|t| t.starts_with("ledger: echo what") && t.contains("receipt-2.png")))
        .await;
    let run = s.mock.runs_for("ledger").pop().unwrap();
    assert!(run["input"].as_str().unwrap().starts_with("what's this?\n\nAttached image: "), "{}", run["input"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn duplicates_keep_their_place_and_the_chief_steps_down_only_by_succession() {
    use crew::org::Role;
    let s = setup().await;
    let e = &s.engine;
    let chief = e.create_bot(NewBot { primary: true, ..nb("Chief", "", "") }).unwrap();
    let ops = e.create_bot(NewBot { role: Some(Role::Lead), ..nb("Ops", "", "") }).unwrap();
    let ledger = e.create_bot(NewBot { reports_to: Some(ops.id), ..nb("Ledger", "", "") }).unwrap();
    let dup = e.duplicate_bot(ledger.id).unwrap();
    let dup = e.store().bot(dup.id).unwrap();
    assert_eq!((dup.role, dup.reports_to), (Role::Specialist, Some(ops.id)));
    let dupc = e.store().bot(e.duplicate_bot(chief.id).unwrap().id).unwrap();
    assert_eq!((dupc.role, dupc.reports_to, dupc.primary), (Role::Lead, Some(chief.id), false));
    // The Chief can't just demote itself: another bot must become Chief.
    let mut c = e.store().bot(chief.id).unwrap();
    c.role = Role::Lead;
    assert!(e.update_bot(&c).unwrap_err().to_string().contains("make another bot Chief"));
    let c = e.store().bot(chief.id).unwrap();
    assert!(c.primary && c.role == Role::Chief);
    // Deleting a manager moves its reports up.
    e.delete_bot(ops.id).unwrap();
    assert_eq!(e.store().bot(ledger.id).unwrap().reports_to, Some(chief.id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn per_profile_keys_for_tools_and_at_connect() {
    let s = setup_with(true, true, |_| {}).await;
    let e = &s.engine;
    let bot = e.create_bot(nb("Scout", "", "")).unwrap();
    // The Tools tab's first call recovers from the 401 like a turn does.
    assert_eq!(e.toolsets(&bot).await.unwrap().len(), 3);
    let env = s.dir.path().join("hermes/profiles/scout/.env");
    assert!(std::fs::read_to_string(&env).unwrap().contains("API_SERVER_KEY="));
    // A fresh connection finds out up front.
    let s2 = setup_with(true, true, |_| {}).await;
    let b2 = s2.engine.create_bot(nb("Ledger", "", "")).unwrap();
    s2.engine.connect().await.unwrap();
    assert!(std::fs::read_to_string(s2.dir.path().join("hermes/profiles/ledger/.env")).unwrap().contains("API_SERVER_KEY="));
    assert_eq!(s2.engine.toolsets(&b2).await.unwrap().len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_daily_check_in_happens_once_a_day_across_restarts() {
    let s = setup_with(true, false, |c| c.behaviour.checkin_time = "00:00".into()).await;
    let e = &s.engine;
    e.create_bot(NewBot { primary: true, ..nb("Chief", "", "") }).unwrap();
    assert!(e.maybe_check_in(false));
    assert!(!e.maybe_check_in(false));
    // Crew restarts: a new engine on the same data doesn't check in again today.
    let again = crew::engine::Engine::new(e.inner.paths.clone(), e.config(), tokio::runtime::Handle::current()).unwrap();
    assert!(!again.maybe_check_in(false));
    assert!(again.maybe_check_in(true), "asking for one still works");
}
