//! Crew's MCP bridge: a small Streamable-HTTP MCP server every bot profile lists under
//! `mcp_servers.crew`. Hermes exposes its tools to the model as `mcp_crew_<tool>`; calling one
//! lands here with the bot's slug in `X-Crew-Bot`. This is what turns a set of independent
//! Hermes profiles into a team that can message each other, hand off work, ask the user for
//! attention, share facts and own routines.
//!
//! The same listener takes routine webhooks: `POST /hooks/<routine id>` with
//! `Authorization: Bearer <routine key>` and an optional JSON body. `200` means the run started.

use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};

use crate::engine::Engine;
use crate::store::{Author, Bot, MsgKind, NewBot};

pub const PROTOCOL_VERSION: &str = "2025-06-18";

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": props, "required": required},
    })
}

pub fn tool_list() -> Vec<Value> {
    let s = |d: &str| json!({"type": "string", "description": d});
    vec![
        tool(
            "list_bots",
            "Show the team as an org chart: each teammate's @slug, role, manager, job, what they're doing right now, and whether you can message them directly.",
            json!({}),
            &[],
        ),
        tool(
            "escalate",
            "Send a problem, decision or request outside your area up to your manager (the Chief of Staff escalates to the user). Their answer comes back to you here. Say what you need decided and what you recommend.",
            json!({"issue": s("What needs your manager's decision or help, with your recommendation")}),
            &["issue"],
        ),
        tool(
            "set_reporting",
            "Reorganise the team (Chief of Staff, or a Lead for bots in their own team): change who a bot reports to and/or its role (lead or specialist). Only after the user agreed.",
            json!({"bot": s("The bot's @slug or name"), "manager": s("Its new manager's @slug or name (optional)"), "role": s("lead or specialist (optional)")}),
            &["bot"],
        ),
        tool(
            "message_bot",
            "Hand work to a teammate (asynchronous). They work on it in the background and their answer comes back to you as a new message in this conversation. Use for anything that takes more than a moment. Give one clear task with a finish line.",
            json!({"bot": s("Teammate's @slug or name"), "message": s("The task or message, with everything they need")}),
            &["bot", "message"],
        ),
        tool(
            "ask_bot",
            "Ask a teammate a quick question and wait for the answer (up to about 4 minutes). For longer work use message_bot.",
            json!({"bot": s("Teammate's @slug or name"), "question": s("The question")}),
            &["bot", "question"],
        ),
        tool(
            "notify_user",
            "Get the user's attention: posts the message in your private chat with them, marks it as needing attention and sends a notification. Use for judgment calls, blockers and finished work they're waiting on, not for routine updates.",
            json!({"message": s("What you need from the user, in one or two sentences")}),
            &["message"],
        ),
        tool(
            "remember_shared_fact",
            "Save a short durable fact about the user that every bot should know (name, time zone, a standing preference). Your own notes belong in your memory tool instead. Never store logins, card numbers or secrets.",
            json!({"fact": s("The fact, as a short sentence")}),
            &["fact"],
        ),
        tool("list_routines", "List the routines you own (name, schedule, paused, next run).", json!({}), &[]),
        tool(
            "create_routine",
            "Create a routine you own that runs on a schedule or webhook. Schedules are plain language (\"weekdays at 8:30\", \"every 2 hours\", \"mondays at 9am\"), a 5-field cron line, or \"webhook\". At least 5 minutes apart. Confirm the schedule, inputs, expected result and approval rules with the user first.",
            json!({"name": s("Short name"), "schedule": s("When it runs"), "instruction": s("What each run does, including where results go and what needs approval")}),
            &["name", "schedule", "instruction"],
        ),
        tool(
            "update_routine",
            "Change, pause or resume one of your routines (by name).",
            json!({"name": s("Routine name"), "schedule": s("New schedule (optional)"), "instruction": s("New instruction (optional)"), "paused": {"type": "boolean", "description": "Pause (true) or resume (false)"}}),
            &["name"],
        ),
        tool(
            "delete_routine",
            "Delete one of your routines (by name). Future runs stop for good.",
            json!({"name": s("Routine name")}),
            &["name"],
        ),
        tool(
            "create_bot",
            "Create a new focused teammate for a long-lived job (only after the user agreed). It gets its own profile, memory and chat.",
            json!({
                "name": s("Its name"),
                "label": s("Short title shown under the name"),
                "job": s("Its job, written like a job description: what it owns, its sources, what needs approval"),
                "role": s("lead or specialist (default specialist)"),
                "manager": s("Who it reports to: @slug (default: you if you're a Chief or Lead, else your manager)")
            }),
            &["name", "job"],
        ),
    ]
}

fn rpc_result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}
fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}
fn text_result(text: impl Into<String>, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text.into()}], "isError": is_error})
}

fn authorized(engine: &Engine, headers: &HeaderMap) -> bool {
    let want = format!("Bearer {}", engine.config().bridge_token);
    headers.get("authorization").and_then(|v| v.to_str().ok()).is_some_and(|v| v.trim() == want)
}

fn header_bot(engine: &Engine, headers: &HeaderMap) -> Option<Bot> {
    let slug = headers.get("x-crew-bot")?.to_str().ok()?.trim().to_string();
    engine.store().bot_by_slug(&slug).ok().flatten()
}

/// Who is calling: the `X-Crew-Bot` header when Hermes sends the profile's own MCP config;
/// otherwise (Hermes 0.19 shares one connection across profiles) the bot whose run just
/// reported starting this tool.
async fn resolve_caller(engine: &Engine, headers: &HeaderMap, tool: &str, args: &Value) -> Option<Bot> {
    if let Some(b) = header_bot(engine, headers) {
        return Some(b);
    }
    for _ in 0..80 {
        if let Some(id) = engine.claim_crew_call(tool, args) {
            return engine.store().bot(id).ok();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let id = engine.sole_live_bot()?;
    engine.store().bot(id).ok()
}

/// Where the caller is talking right now (its live run's chat), else its DM.
fn caller_chat(engine: &Engine, bot: &Bot) -> Option<i64> {
    engine.live(bot.id).map(|l| l.chat).or_else(|| engine.store().dm_chat(bot.id).ok().map(|c| c.id))
}

fn arg(args: &Value, k: &str) -> String {
    args.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string()
}

pub async fn call_tool(engine: &Engine, bot: &Bot, name: &str, args: &Value) -> Value {
    match call_tool_inner(engine, bot, name, args).await {
        Ok(t) => text_result(t, false),
        Err(e) => text_result(format!("{e:#}"), true),
    }
}

async fn call_tool_inner(engine: &Engine, bot: &Bot, name: &str, args: &Value) -> Result<String> {
    let find = |needle: &str| -> Result<Bot> {
        let found = engine.store().find_bot(needle)?;
        found.ok_or_else(|| {
            let names: Vec<String> = engine.store().bots().unwrap_or_default().iter().map(|b| format!("@{}", b.slug)).collect();
            anyhow::anyhow!("no teammate called '{needle}'. Teammates: {}", names.join(", "))
        })
    };
    let chat = caller_chat(engine, bot).ok_or_else(|| anyhow::anyhow!("no chat for {}", bot.name))?;
    match name {
        "list_bots" => {
            let bots = engine.store().bots()?;
            let org = crate::org::Org::new(&bots);
            let chain = engine.config().behaviour.chain_of_command;
            let mut lines = vec![];
            for (depth, b) in org.tree() {
                let reach = if b.id == bot.id {
                    " ← you"
                } else if org.allowed(bot.id, b.id, chain) {
                    " [you can message]"
                } else {
                    " [via your manager]"
                };
                let label = if b.label.is_empty() || b.label.eq_ignore_ascii_case(b.role.label()) {
                    String::new()
                } else {
                    format!(" · {}", b.label)
                };
                let status = engine.status_line(b);
                let status = if status == b.label || status.is_empty() { "idle".to_string() } else { status };
                lines.push(format!(
                    "{}- {} (@{}), {}{label}: {} [{status}]{reach}",
                    "  ".repeat(depth),
                    b.name,
                    b.slug,
                    b.role.label(),
                    b.summary()
                ));
            }
            Ok(if bots.len() <= 1 { "You're the only bot so far.".into() } else { lines.join("\n") })
        }
        "escalate" => {
            let issue = arg(args, "issue");
            anyhow::ensure!(!issue.is_empty(), "say what you need decided");
            engine.escalate(bot.id, &issue, chat)
        }
        "set_reporting" => {
            let mut target = find(&arg(args, "bot"))?;
            let bots = engine.store().bots()?;
            let org = crate::org::Org::new(&bots);
            let allowed =
                bot.role == crate::org::Role::Chief || (bot.role == crate::org::Role::Lead && org.descendants(bot.id).contains(&target.id));
            anyhow::ensure!(
                allowed,
                "only the Chief of Staff (or a Lead, inside their own team) can reorganise the team; escalate it instead"
            );
            let m = arg(args, "manager");
            if !m.is_empty() {
                let mgr = find(&m)?;
                if bot.role == crate::org::Role::Lead {
                    anyhow::ensure!(
                        mgr.id == bot.id || org.descendants(bot.id).contains(&mgr.id),
                        "a Lead can only move bots within their own team"
                    );
                }
                target.reports_to = Some(mgr.id);
            }
            let r = arg(args, "role");
            if !r.is_empty() {
                let role = crate::org::Role::parse(&r);
                anyhow::ensure!(role != crate::org::Role::Chief, "the user picks the Chief of Staff (Make primary bot)");
                target.role = role;
            }
            engine.update_bot(&target)?;
            let fresh = engine.store().bot(target.id)?;
            let mgr = fresh.reports_to.and_then(|m| engine.store().bot(m).ok()).map(|m| m.name).unwrap_or_else(|| "nobody".into());
            engine.store().add_message(
                chat,
                Author::System,
                MsgKind::Notice,
                &format!("{} reorganised the team: {} is now a {} reporting to {mgr}", bot.name, fresh.name, fresh.role.label()),
                json!({}),
            )?;
            engine.bump();
            Ok(format!("{} is now a {} reporting to {mgr}.", fresh.name, fresh.role.label()))
        }
        "message_bot" => {
            let to = find(&arg(args, "bot"))?;
            engine.check_contact(bot.id, to.id)?;
            let msg = arg(args, "message");
            anyhow::ensure!(!msg.is_empty(), "say what you need from {}", to.name);
            let id = engine.handoff(bot.id, to.id, &msg, chat)?;
            Ok(format!(
                "Handed to {} as handoff #{id}. Their answer will come back to you in this conversation; don't wait for it.",
                to.name
            ))
        }
        "ask_bot" => {
            let to = find(&arg(args, "bot"))?;
            engine.check_contact(bot.id, to.id)?;
            let q = arg(args, "question");
            anyhow::ensure!(!q.is_empty(), "ask a question");
            anyhow::ensure!(to.id != bot.id, "that's you");
            engine.ask(bot.id, to.id, &q, chat, Duration::from_secs(240)).await
        }
        "notify_user" => {
            let msg = arg(args, "message");
            anyhow::ensure!(!msg.is_empty(), "say what you need");
            let dm = engine.store().dm_chat(bot.id)?;
            let m =
                engine.store().add_message(dm.id, Author::Bot(bot.id), MsgKind::Text, &msg, json!({"attention": true, "notify": true}))?;
            engine.store().set_unread(dm.id, true)?;
            engine.bump();
            let _ = m;
            engine.notify(bot, &msg);
            Ok("The user has been notified.".into())
        }
        "remember_shared_fact" => {
            let f = arg(args, "fact");
            anyhow::ensure!(!f.is_empty(), "give the fact");
            anyhow::ensure!(f.chars().count() <= 300, "keep shared facts under 300 characters");
            let lower = f.to_lowercase();
            anyhow::ensure!(
                !["password", "passcode", "api key", "card number", "cvv", "secret"].iter().any(|w| lower.contains(w)),
                "secrets don't go in shared facts"
            );
            let added = engine.store().add_fact(&f, Some(bot.id))?;
            engine.bump();
            Ok(if added { "Saved for every bot.".into() } else { "Already known.".into() })
        }
        "list_routines" => {
            let rs = engine.store().routines(Some(bot.id))?;
            if rs.is_empty() {
                return Ok("You own no routines.".into());
            }
            Ok(rs
                .iter()
                .map(|r| {
                    let when = crate::schedule::Schedule::parse(&r.schedule).map(|s| s.describe()).unwrap_or_else(|_| r.schedule.clone());
                    format!(
                        "- {}: {when}{}; next run {}",
                        r.name,
                        if r.paused { " (paused)" } else { "" },
                        r.next_run.map(|t| t.to_rfc3339()).unwrap_or_else(|| "—".into())
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        "create_routine" => {
            let r = engine.create_routine(bot.id, &arg(args, "name"), &arg(args, "schedule"), &arg(args, "instruction"))?;
            let when = crate::schedule::Schedule::parse(&r.schedule)?.describe();
            engine.store().add_message(
                chat,
                Author::System,
                MsgKind::Routine,
                &format!("{} created the routine \"{}\" ({when})", bot.name, r.name),
                json!({"routine": r.id}),
            )?;
            engine.bump();
            Ok(format!("Created \"{}\": {when}. It waits for its first scheduled time; the user can Test it from your details.", r.name))
        }
        "update_routine" => {
            let name = arg(args, "name");
            let mut r = engine
                .store()
                .routines(Some(bot.id))?
                .into_iter()
                .find(|r| r.name.eq_ignore_ascii_case(&name))
                .ok_or_else(|| anyhow::anyhow!("you own no routine called '{name}'"))?;
            let sched = arg(args, "schedule");
            if !sched.is_empty() {
                r.schedule = sched;
            }
            let instr = arg(args, "instruction");
            if !instr.is_empty() {
                r.instruction = instr;
            }
            if let Some(p) = args.get("paused").and_then(Value::as_bool) {
                r.paused = p;
            }
            engine.update_routine(&r)?;
            Ok(format!("Updated \"{}\".", r.name))
        }
        "delete_routine" => {
            let name = arg(args, "name");
            let r = engine
                .store()
                .routines(Some(bot.id))?
                .into_iter()
                .find(|r| r.name.eq_ignore_ascii_case(&name))
                .ok_or_else(|| anyhow::anyhow!("you own no routine called '{name}'"))?;
            engine.delete_routine(r.id)?;
            Ok(format!("Deleted \"{}\".", r.name))
        }
        "create_bot" => {
            let role = crate::org::Role::parse(&arg(args, "role"));
            anyhow::ensure!(role != crate::org::Role::Chief, "there's one Chief of Staff; create a lead or specialist");
            let m = arg(args, "manager");
            let reports_to = if !m.is_empty() {
                Some(find(&m)?.id)
            } else if bot.role == crate::org::Role::Specialist {
                bot.reports_to.or(Some(bot.id))
            } else {
                Some(bot.id)
            };
            let nb = NewBot {
                name: arg(args, "name"),
                label: arg(args, "label"),
                description: arg(args, "job"),
                section: bot.section.clone(),
                role: Some(role),
                reports_to,
                ..Default::default()
            };
            let b = engine.create_bot(nb)?;
            engine.store().add_message(
                chat,
                Author::System,
                MsgKind::Notice,
                &format!("{} created a new teammate: {} (@{})", bot.name, b.name, b.slug),
                json!({"bot": b.id}),
            )?;
            engine.bump();
            let mgr = b.reports_to.and_then(|m| engine.store().bot(m).ok()).map(|m| m.name).unwrap_or_else(|| "nobody".into());
            Ok(format!("Created {} (@{}), a {} reporting to {mgr}. Hand them work with message_bot.", b.name, b.slug, b.role.label()))
        }
        other => anyhow::bail!("unknown tool '{other}'"),
    }
}

async fn handle_rpc(engine: &Engine, headers: &HeaderMap, req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let id = id?; // notifications get no response
    Some(match method {
        "initialize" => {
            let v = req.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL_VERSION);
            rpc_result(
                &id,
                json!({
                    "protocolVersion": v,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "crew", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": "Crew team tools: hand off work to teammates, ask them questions, get the user's attention, and manage your routines.",
                }),
            )
        }
        "ping" => rpc_result(&id, json!({})),
        "tools/list" => rpc_result(&id, json!({"tools": tool_list()})),
        "tools/call" => {
            let name = req.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            let args = req.pointer("/params/arguments").cloned().unwrap_or(json!({}));
            let Some(bot) = resolve_caller(engine, headers, name, &args).await else {
                return Some(rpc_error(&id, -32001, "unknown bot: Crew couldn't tell which bot is calling"));
            };
            rpc_result(&id, call_tool(engine, &bot, name, &args).await)
        }
        "resources/list" => rpc_result(&id, json!({"resources": []})),
        "prompts/list" => rpc_result(&id, json!({"prompts": []})),
        _ => rpc_error(&id, -32601, &format!("method not found: {method}")),
    })
}

async fn mcp_post(State(engine): State<Engine>, headers: HeaderMap, body: Bytes) -> Response {
    if !authorized(&engine, &headers) {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    engine.mark_bridge_seen();
    let Ok(v) = serde_json::from_slice::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, axum::Json(rpc_error(&Value::Null, -32700, "parse error"))).into_response();
    };
    let session =
        headers.get("mcp-session-id").and_then(|h| h.to_str().ok()).map(String::from).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let reply = if let Some(batch) = v.as_array() {
        let mut out = vec![];
        for r in batch {
            if let Some(x) = handle_rpc(&engine, &headers, r).await {
                out.push(x);
            }
        }
        if out.is_empty() { None } else { Some(Value::Array(out)) }
    } else {
        handle_rpc(&engine, &headers, &v).await
    };
    match reply {
        None => (StatusCode::ACCEPTED, [("mcp-session-id", session)]).into_response(),
        Some(r) => {
            (StatusCode::OK, [("mcp-session-id", session), ("content-type", "application/json".to_string())], r.to_string()).into_response()
        }
    }
}

async fn mcp_get() -> Response {
    // No server-initiated stream: the client falls back to plain request/response.
    (StatusCode::METHOD_NOT_ALLOWED, "").into_response()
}

async fn hook(State(engine): State<Engine>, Path(id): Path<i64>, headers: HeaderMap, body: Bytes) -> Response {
    let Ok(r) = engine.store().routine(id) else { return (StatusCode::NOT_FOUND, "no such routine").into_response() };
    let want = format!("Bearer {}", r.webhook_key);
    if headers.get("authorization").and_then(|v| v.to_str().ok()).map(str::trim) != Some(want.as_str()) {
        return (StatusCode::UNAUTHORIZED, "wrong key").into_response();
    }
    if r.paused {
        return (StatusCode::CONFLICT, "routine is paused").into_response();
    }
    let payload = String::from_utf8_lossy(&body).to_string();
    match engine.run_routine(id, "webhook", Some(&payload)) {
        Ok(run) => (StatusCode::OK, axum::Json(json!({"status": "started", "run": run}))).into_response(),
        Err(e) => (StatusCode::TOO_MANY_REQUESTS, e.to_string()).into_response(),
    }
}

pub fn router(engine: Engine) -> Router {
    Router::new()
        .route("/mcp", post(mcp_post).get(mcp_get).delete(mcp_get))
        .route("/hooks/{id}", post(hook))
        .route("/health", get(|| async { "crew-bridge ok" }))
        .with_state(engine)
}

/// Bind the bridge (configured port, or a free one if that's taken, saving the change and
/// rewriting profiles) and serve it in the background. Returns the port.
pub async fn serve(engine: Engine) -> Result<u16> {
    let cfg = engine.config();
    let bind = cfg.bridge_bind();
    let (listener, other_crew) = match tokio::net::TcpListener::bind((bind.as_str(), cfg.bridge_port)).await {
        Ok(l) => (l, false),
        Err(_) => {
            // Another Crew (the app, while `crew send` runs) may own the port: then keep the
            // configured port so the bots keep reaching that one, and use a temporary port here.
            let url = format!("http://127.0.0.1:{}/health", cfg.bridge_port);
            let other = reqwest::Client::new()
                .get(&url)
                .timeout(Duration::from_secs(2))
                .send()
                .await
                .map(|r| r.status().is_success())
                .unwrap_or(false);
            (tokio::net::TcpListener::bind((bind.as_str(), 0)).await?, other)
        }
    };
    let port = listener.local_addr()?.port();
    if port != cfg.bridge_port {
        if other_crew {
            eprintln!("crew: another Crew is serving the team bridge on port {}; this one uses {port} for now", cfg.bridge_port);
        } else {
            engine.update_config(|c| c.bridge_port = port)?;
            let _ = engine.write_all_profiles();
        }
    }
    let app = router(engine);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(port)
}

/// The webhook URL to show for a routine.
pub fn webhook_url(engine: &Engine, routine: i64) -> String {
    format!("http://127.0.0.1:{}/hooks/{routine}", engine.config().bridge_port)
}
