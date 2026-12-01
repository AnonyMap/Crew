//! Test doubles: a mock Hermes gateway (Runs API with profiles, SSE events, approvals, stop)
//! and a mock OpenAI-compatible LLM for driving a *real* Hermes.
#![allow(dead_code)]

use std::collections::HashMap;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::stream::Stream;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

pub const KEY: &str = "test-key-0123456789abcdef0123456789";

#[derive(Default)]
pub struct MockRun {
    pub profile: String,
    pub events: Option<mpsc::UnboundedReceiver<Value>>,
    pub approval: Option<oneshot::Sender<String>>,
    pub stop: Option<oneshot::Sender<()>>,
    pub status: String,
    pub output: String,
}

pub struct MockHermes {
    /// HERMES_HOME the mock serves profiles from (like multiplexing: any folder under profiles/).
    pub home: Option<PathBuf>,
    pub runs: Mutex<HashMap<String, MockRun>>,
    /// Every POST /v1/runs body, with the profile.
    pub log: Mutex<Vec<Value>>,
    pub approvals: Mutex<Vec<(String, Value)>>,
    pub stops: Mutex<Vec<String>>,
    /// Reject profile routes with 401 unless the profile .env has API_SERVER_KEY (newer Hermes).
    pub require_profile_keys: bool,
    /// Behave like Hermes 0.21 (advertise run_steer, accept steering).
    pub modern: std::sync::atomic::AtomicBool,
    /// Steering received: (run_id, text).
    pub steers: Mutex<Vec<(String, String)>>,
    /// Hermes cron jobs (one, created by a bot), and actions taken on them.
    pub jobs: Mutex<Vec<Value>>,
    pub job_actions: Mutex<Vec<String>>,
}

pub struct MockHandle {
    pub url: String,
    pub state: Arc<MockHermes>,
}

impl MockHandle {
    pub fn runs_for(&self, profile: &str) -> Vec<Value> {
        self.state.log.lock().unwrap().iter().filter(|v| v["profile"] == profile).cloned().collect()
    }
    pub fn all_runs(&self) -> Vec<Value> {
        self.state.log.lock().unwrap().clone()
    }
}

fn authed(h: &HeaderMap) -> bool {
    h.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {KEY}"))
}

fn served(st: &MockHermes, profile: &str) -> bool {
    if profile == "default" {
        return true;
    }
    match &st.home {
        Some(h) => h.join("profiles").join(profile).is_dir(),
        None => false,
    }
}

fn profile_key_ok(st: &MockHermes, profile: &str) -> bool {
    if !st.require_profile_keys || profile == "default" {
        return true;
    }
    let env = st
        .home
        .as_ref()
        .map(|h| h.join("profiles").join(profile).join(".env"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    env.lines().any(|l| l.starts_with("API_SERVER_KEY=") && l.len() > 20)
}

async fn health() -> &'static str {
    "{\"status\": \"ok\"}"
}

async fn caps(State(st): State<Arc<MockHermes>>, headers: HeaderMap) -> Response {
    if !authed(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let modern = st.modern.load(std::sync::atomic::Ordering::Relaxed);
    axum::Json(json!({"object": "hermes.api_server.capabilities", "features": {"run_submission": true, "run_events_sse": true, "run_approval_response": true, "run_steer": modern}})).into_response()
}

fn profile_config(st: &MockHermes, p: &str) -> Value {
    let Some(home) = &st.home else { return Value::Null };
    let path = if p == "default" { home.join("config.yaml") } else { home.join("profiles").join(p).join("config.yaml") };
    std::fs::read_to_string(path).ok().and_then(|t| serde_yaml::from_str::<Value>(&t).ok()).unwrap_or(Value::Null)
}

/// `/v1/toolsets`: three toolsets, enabled per the profile's platform_toolsets.api_server.
async fn toolsets_p(State(st): State<Arc<MockHermes>>, headers: HeaderMap, Path(p): Path<String>) -> Response {
    if !authed(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !profile_key_ok(&st, &p) {
        return (StatusCode::UNAUTHORIZED, axum::Json(json!({"error": {"message": "Invalid API key"}}))).into_response();
    }
    let cfg = profile_config(&st, &p);
    let explicit: Option<Vec<String>> = cfg
        .pointer("/platform_toolsets/api_server")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect());
    let data: Vec<Value> = [("web", "🔍 Web Search", true), ("terminal", "💻 Terminal & Processes", true), ("tts", "🔊 Text-to-Speech", false)]
        .iter()
        .map(|(n, l, default_on)| {
            let on = explicit.as_ref().map(|e| e.iter().any(|x| x == n)).unwrap_or(*default_on);
            json!({"name": n, "label": l, "description": format!("{n} tools"), "enabled": on, "configured": *n != "tts", "tools": [format!("{n}_tool")]})
        })
        .collect();
    axum::Json(json!({"object": "list", "data": data})).into_response()
}

async fn skills_p(headers: HeaderMap) -> Response {
    if !authed(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(
        json!({"object": "list", "data": [{"name": "bundled-research", "description": "Research with sources", "category": "research"}]}),
    )
    .into_response()
}

async fn sessions_p(headers: HeaderMap, Path(p): Path<String>) -> Response {
    if !authed(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(json!({"object": "list", "data": [
        {"id": format!("crew-{p}-c1-e0"), "source": "api_server", "title": null, "preview": "hello there", "message_count": 4, "tool_call_count": 1, "input_tokens": 10, "output_tokens": 5, "estimated_cost_usd": 0.0012, "last_active": 1796083534.4},
        {"id": "tg-123", "source": "telegram", "title": "Taxi receipts", "message_count": 2, "tool_call_count": 0, "input_tokens": 3, "output_tokens": 3, "estimated_cost_usd": 0.0, "last_active": 1796083000.0}
    ]}))
    .into_response()
}

async fn session_messages_p(headers: HeaderMap, Path((_p, id)): Path<(String, String)>) -> Response {
    if !authed(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(json!({"object": "list", "session_id": id, "data": [
        {"role": "user", "content": "Can you total my taxi receipts?"},
        {"role": "assistant", "content": "", "tool_calls": [{"function": {"name": "read_file"}}]},
        {"role": "tool", "tool_name": "read_file", "content": "receipt: $40"},
        {"role": "assistant", "content": "That's $40 in total."}
    ]}))
    .into_response()
}

async fn jobs_p(State(st): State<Arc<MockHermes>>, headers: HeaderMap) -> Response {
    if !authed(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(json!({"jobs": st.jobs.lock().unwrap().clone()})).into_response()
}

async fn job_delete_p(State(st): State<Arc<MockHermes>>, Path((_p, id)): Path<(String, String)>) -> Response {
    st.jobs.lock().unwrap().retain(|j| j["id"] != id.as_str());
    st.job_actions.lock().unwrap().push(format!("delete {id}"));
    axum::Json(json!({"ok": true})).into_response()
}

async fn job_action_p(State(st): State<Arc<MockHermes>>, Path((_p, id, action)): Path<(String, String, String)>) -> Response {
    for j in st.jobs.lock().unwrap().iter_mut().filter(|j| j["id"] == id.as_str()) {
        match action.as_str() {
            "pause" => j["enabled"] = json!(false),
            "resume" => j["enabled"] = json!(true),
            _ => {}
        }
    }
    st.job_actions.lock().unwrap().push(format!("{action} {id}"));
    axum::Json(json!({"ok": true})).into_response()
}

async fn steer_p(State(st): State<Arc<MockHermes>>, headers: HeaderMap, Path((_p, id)): Path<(String, String)>, body: Bytes) -> Response {
    if !authed(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !st.modern.load(std::sync::atomic::Ordering::Relaxed) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let running = st.runs.lock().unwrap().get(&id).is_some_and(|r| r.status == "running");
    if !running {
        return (StatusCode::CONFLICT, axum::Json(json!({"error": {"code": "run_not_accepting_steer"}}))).into_response();
    }
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    st.steers.lock().unwrap().push((id.clone(), v["input"].as_str().unwrap_or("").to_string()));
    axum::Json(json!({"object": "hermes.run.steer", "run_id": id, "accepted": true})).into_response()
}

async fn models_default(State(st): State<Arc<MockHermes>>, headers: HeaderMap) -> Response {
    models(st, headers, "default".into()).await
}
async fn models_p(State(st): State<Arc<MockHermes>>, headers: HeaderMap, Path(p): Path<String>) -> Response {
    models(st, headers, p).await
}
async fn models(st: Arc<MockHermes>, headers: HeaderMap, p: String) -> Response {
    if !authed(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !served(&st, &p) {
        return (StatusCode::NOT_FOUND, axum::Json(json!({"error": "Unknown or unconfigured profile"}))).into_response();
    }
    if !profile_key_ok(&st, &p) {
        return (StatusCode::UNAUTHORIZED, axum::Json(json!({"error": {"message": "Invalid API key"}}))).into_response();
    }
    let id = if p == "default" { "hermes-agent".to_string() } else { p };
    axum::Json(json!({"object": "list", "data": [{"id": id}]})).into_response()
}

/// Read the bridge URL and headers the profile config gives Hermes.
fn bridge_for(st: &MockHermes, profile: &str) -> Option<(String, String, String)> {
    let home = st.home.as_ref()?;
    let cfg: serde_yaml::Value =
        serde_yaml::from_str(&std::fs::read_to_string(home.join("profiles").join(profile).join("config.yaml")).ok()?).ok()?;
    let crew = cfg.get("mcp_servers")?.get("crew")?;
    Some((
        crew.get("url")?.as_str()?.to_string(),
        crew.get("headers")?.get("Authorization")?.as_str()?.to_string(),
        crew.get("headers")?.get("X-Crew-Bot")?.as_str()?.to_string(),
    ))
}

async fn call_bridge(st: &MockHermes, profile: &str, tool: &str, args: Value, identify: bool) -> String {
    let Some((url, auth, bot)) = bridge_for(st, profile) else { return "NO BRIDGE".into() };
    let c = reqwest::Client::new();
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}});
    let mut rb = c.post(&url).header("Authorization", auth);
    if identify {
        rb = rb.header("X-Crew-Bot", bot);
    }
    match rb.json(&body).send().await {
        Ok(r) => {
            let v: Value = r.json().await.unwrap_or(Value::Null);
            v.pointer("/result/content/0/text").and_then(Value::as_str).map(String::from).unwrap_or_else(|| v.to_string())
        }
        Err(e) => format!("bridge error: {e}"),
    }
}

async fn start_run_default(State(st): State<Arc<MockHermes>>, headers: HeaderMap, body: Bytes) -> Response {
    start_run(st, headers, "default".into(), body).await
}
async fn start_run_p(State(st): State<Arc<MockHermes>>, headers: HeaderMap, Path(p): Path<String>, body: Bytes) -> Response {
    start_run(st, headers, p, body).await
}

/// Scripted behaviour by input:
/// * `APPROVE: <cmd>` → approval.request, waits for the answer, completes with it
/// * `SLOW` → completes after 3 s unless stopped (→ run.cancelled)
/// * `FAIL` → run.failed
/// * `SAY: <text>` → replies exactly <text>
/// * `BRIDGE: <tool> <json args>` → calls Crew's bridge as this profile, replies with the result
/// * otherwise → "<profile>: echo <input>"
async fn start_run(st: Arc<MockHermes>, headers: HeaderMap, p: String, body: Bytes) -> Response {
    if !authed(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !served(&st, &p) {
        return (StatusCode::NOT_FOUND, axum::Json(json!({"error": "Unknown or unconfigured profile"}))).into_response();
    }
    if !profile_key_ok(&st, &p) {
        return (StatusCode::UNAUTHORIZED, axum::Json(json!({"error": {"message": "Invalid API key"}}))).into_response();
    }
    let mut v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    v["profile"] = json!(p);
    v["session_key_header"] = json!(headers.get("x-hermes-session-key").and_then(|h| h.to_str().ok()));
    st.log.lock().unwrap().push(v.clone());
    let input = v["input"].as_str().unwrap_or("").to_string();
    let run_id = format!("run_{}", uuid::Uuid::new_v4().simple());
    let (tx, rx) = mpsc::unbounded_channel();
    let (atx, arx) = oneshot::channel::<String>();
    let (stx, mut srx) = oneshot::channel::<()>();
    st.runs.lock().unwrap().insert(
        run_id.clone(),
        MockRun {
            profile: p.clone(),
            events: Some(rx),
            approval: Some(atx),
            stop: Some(stx),
            status: "running".into(),
            output: String::new(),
        },
    );
    let st2 = st.clone();
    let rid = run_id.clone();
    tokio::spawn(async move {
        let send = |e: Value| {
            let _ = tx.send(e);
        };
        let finish = |status: &str, output: &str| {
            if let Some(r) = st2.runs.lock().unwrap().get_mut(&rid) {
                r.status = status.into();
                r.output = output.into();
            }
        };
        tokio::time::sleep(Duration::from_millis(30)).await;
        if let Some(cmd) = input.strip_prefix("APPROVE: ") {
            send(json!({"event": "tool.started", "tool": "terminal", "preview": cmd}));
            send(
                json!({"event": "approval.request", "command": cmd, "description": "dangerous command", "pattern_key": "dangerous", "allow_permanent": true, "choices": ["once", "session", "always", "deny"]}),
            );
            let choice =
                tokio::time::timeout(Duration::from_secs(20), arx).await.ok().and_then(|r| r.ok()).unwrap_or_else(|| "timeout".into());
            send(json!({"event": "approval.responded", "choice": choice}));
            send(json!({"event": "tool.completed", "tool": "terminal", "duration": 0.2, "error": choice == "deny"}));
            let out = format!("command was {}", if choice == "deny" { "denied" } else { "approved" });
            finish("completed", &out);
            send(json!({"event": "run.completed", "output": out, "usage": {"input_tokens": 3, "output_tokens": 2}}));
        } else if input.starts_with("SLOW") {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(3)) => {
                    finish("completed", "slow done");
                    send(json!({"event": "run.completed", "output": "slow done"}));
                }
                _ = &mut srx => {
                    finish("cancelled", "");
                    send(json!({"event": "run.cancelled"}));
                }
            }
        } else if let Some(t) = input.strip_prefix("THINK: ") {
            send(json!({"event": "reasoning.available", "text": "The user wants a total. I'll add the receipts up carefully."}));
            // Hermes 0.21 also relays a preview of the visible answer as "reasoning".
            send(json!({"event": "reasoning.available", "text": t}));
            send(json!({"event": "subagent.start", "summary": "check the receipts folder"}));
            send(json!({"event": "subagent.complete", "summary": "found 2 receipts"}));
            finish("completed", t);
            send(json!({"event": "run.completed", "output": t}));
        } else if input.starts_with("FAIL") {
            finish("failed", "");
            send(json!({"event": "run.failed", "error": "model exploded"}));
        } else if let Some(t) = input.strip_prefix("SAY: ") {
            finish("completed", t);
            for ch in t.as_bytes().chunks(5) {
                send(json!({"event": "message.delta", "delta": String::from_utf8_lossy(ch)}));
            }
            send(json!({"event": "run.completed", "output": t, "usage": {"input_tokens": 1, "output_tokens": 1}}));
        } else if let Some((rest, identify)) =
            input.strip_prefix("BRIDGE: ").map(|r| (r, true)).or_else(|| input.strip_prefix("ANONBRIDGE: ").map(|r| (r, false)))
        {
            // ANONBRIDGE mimics Hermes 0.19: one shared MCP connection, no per-profile header.
            let (tool, args) = rest.split_once(' ').unwrap_or((rest, "{}"));
            send(json!({"event": "tool.started", "tool": format!("mcp__crew__{tool}"), "preview": args}));
            let res = call_bridge(&st2, &p, tool, serde_json::from_str(args).unwrap_or(json!({})), identify).await;
            send(json!({"event": "tool.completed", "tool": format!("mcp__crew__{tool}"), "duration": 0.1, "error": false}));
            let out = format!("bridge said: {res}");
            finish("completed", &out);
            send(json!({"event": "run.completed", "output": out}));
        } else {
            let out = format!("{p}: echo {input}");
            for ch in out.as_bytes().chunks(7) {
                send(json!({"event": "message.delta", "delta": String::from_utf8_lossy(ch)}));
            }
            finish("completed", &out);
            send(json!({"event": "run.completed", "output": out, "usage": {"input_tokens": 10, "output_tokens": 5}}));
        }
    });
    axum::Json(json!({"run_id": run_id, "status": "started"})).into_response()
}

async fn events_default(State(st): State<Arc<MockHermes>>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    events(st, headers, id).await
}
async fn events_p(State(st): State<Arc<MockHermes>>, headers: HeaderMap, Path((_p, id)): Path<(String, String)>) -> Response {
    events(st, headers, id).await
}
async fn events(st: Arc<MockHermes>, headers: HeaderMap, id: String) -> Response {
    if !authed(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let rx = st.runs.lock().unwrap().get_mut(&id).and_then(|r| r.events.take());
    let Some(mut rx) = rx else { return (StatusCode::NOT_FOUND, "no run").into_response() };
    let stream = async_stream(move |yield_| async move {
        while let Some(e) = rx.recv().await {
            let terminal = e["event"].as_str().is_some_and(|n| n.starts_with("run."));
            yield_(Event::default().data(e.to_string())).await;
            if terminal {
                break;
            }
        }
    });
    Sse::new(stream).into_response()
}

/// Tiny generator helper (no extra crates): an mpsc-backed stream.
fn async_stream<F, Fut>(f: F) -> impl Stream<Item = Result<Event, Infallible>>
where
    F: FnOnce(Box<dyn Fn(Event) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send + Sync>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (tx, rx) = mpsc::unbounded_channel::<Event>();
    let tx = Arc::new(tx);
    let y = move |e: Event| {
        let tx = tx.clone();
        Box::pin(async move {
            let _ = tx.send(e);
        }) as std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
    };
    tokio::spawn(f(Box::new(y)));
    futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (Ok(e), rx)) })
}

async fn run_info_default(State(st): State<Arc<MockHermes>>, Path(id): Path<String>) -> Response {
    run_info(st, id).await
}
async fn run_info_p(State(st): State<Arc<MockHermes>>, Path((_p, id)): Path<(String, String)>) -> Response {
    run_info(st, id).await
}
async fn run_info(st: Arc<MockHermes>, id: String) -> Response {
    let runs = st.runs.lock().unwrap();
    match runs.get(&id) {
        Some(r) => axum::Json(json!({"object": "hermes.run", "run_id": id, "status": r.status, "output": r.output})).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn approval_default(State(st): State<Arc<MockHermes>>, Path(id): Path<String>, body: Bytes) -> Response {
    approval(st, id, body).await
}
async fn approval_p(State(st): State<Arc<MockHermes>>, Path((_p, id)): Path<(String, String)>, body: Bytes) -> Response {
    approval(st, id, body).await
}
async fn approval(st: Arc<MockHermes>, id: String, body: Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    st.approvals.lock().unwrap().push((id.clone(), v.clone()));
    let tx = st.runs.lock().unwrap().get_mut(&id).and_then(|r| r.approval.take());
    match tx {
        Some(tx) => {
            let _ = tx.send(v["choice"].as_str().unwrap_or("").to_string());
            axum::Json(json!({"object": "hermes.run.approval_response", "resolved": 1})).into_response()
        }
        None => (StatusCode::CONFLICT, axum::Json(json!({"error": {"message": "Run has no pending approval"}}))).into_response(),
    }
}

async fn stop_default(State(st): State<Arc<MockHermes>>, Path(id): Path<String>) -> Response {
    stop(st, id).await
}
async fn stop_p(State(st): State<Arc<MockHermes>>, Path((_p, id)): Path<(String, String)>) -> Response {
    stop(st, id).await
}
async fn stop(st: Arc<MockHermes>, id: String) -> Response {
    st.stops.lock().unwrap().push(id.clone());
    if let Some(tx) = st.runs.lock().unwrap().get_mut(&id).and_then(|r| r.stop.take()) {
        let _ = tx.send(());
    }
    axum::Json(json!({"status": "stopping"})).into_response()
}

pub async fn start_mock_hermes(home: Option<PathBuf>, require_profile_keys: bool) -> MockHandle {
    let st = Arc::new(MockHermes {
        home,
        runs: Mutex::new(HashMap::new()),
        log: Mutex::new(vec![]),
        approvals: Mutex::new(vec![]),
        stops: Mutex::new(vec![]),
        require_profile_keys,
        modern: Default::default(),
        steers: Mutex::new(vec![]),
        jobs: Mutex::new(vec![
            json!({"id": "j1", "name": "Morning inbox", "prompt": "Check the inbox", "schedule_display": "every day at 08:00", "enabled": true, "next_run_at": "2026-12-01T08:00:00", "last_status": "ok"}),
        ]),
        job_actions: Mutex::new(vec![]),
    });
    let app = Router::new()
        .route("/health", get(health))
        .route("/v1/capabilities", get(caps))
        .route("/v1/models", get(models_default))
        .route("/p/{p}/v1/models", get(models_p))
        .route("/v1/runs", post(start_run_default))
        .route("/p/{p}/v1/runs", post(start_run_p))
        .route("/v1/runs/{id}/events", get(events_default))
        .route("/p/{p}/v1/runs/{id}/events", get(events_p))
        .route("/v1/runs/{id}", get(run_info_default))
        .route("/p/{p}/v1/runs/{id}", get(run_info_p))
        .route("/v1/runs/{id}/approval", post(approval_default))
        .route("/p/{p}/v1/runs/{id}/approval", post(approval_p))
        .route("/v1/runs/{id}/stop", post(stop_default))
        .route("/p/{p}/v1/runs/{id}/stop", post(stop_p))
        .route("/p/{p}/v1/runs/{id}/steer", post(steer_p))
        .route("/p/{p}/v1/toolsets", get(toolsets_p))
        .route("/p/{p}/v1/skills", get(skills_p))
        .route("/p/{p}/api/sessions", get(sessions_p))
        .route("/p/{p}/api/jobs", get(jobs_p))
        .route("/p/{p}/api/jobs/{id}", axum::routing::delete(job_delete_p))
        .route("/p/{p}/api/jobs/{id}/{action}", post(job_action_p))
        .route("/p/{p}/api/sessions/{id}/messages", get(session_messages_p))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    MockHandle { url, state: st }
}

// ------------------------------------------------------------------ mock LLM (for real Hermes)

#[derive(Default)]
pub struct MockLlm {
    pub requests: Mutex<Vec<Value>>,
}

pub struct LlmHandle {
    pub url: String,
    pub state: Arc<MockLlm>,
}

/// An OpenAI-compatible endpoint. Scripted on the last user message:
/// * `TOOL <name> <json>` → one tool call (name may be a bridge tool like mcp_crew_list_bots)
/// * after a tool result → "Tool result: <first 300 chars>"
/// * otherwise → "Echo: <message>"
pub async fn start_mock_llm() -> LlmHandle {
    let st = Arc::new(MockLlm::default());
    async fn models() -> axum::Json<Value> {
        axum::Json(json!({"object": "list", "data": [{"id": "mock-model", "object": "model"}]}))
    }
    async fn chat(State(st): State<Arc<MockLlm>>, headers: HeaderMap, body: Bytes) -> Response {
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let mut logged = v.clone();
        logged["auth"] = json!(headers.get("authorization").and_then(|h| h.to_str().ok()));
        st.requests.lock().unwrap().push(logged);
        let msgs = v["messages"].as_array().cloned().unwrap_or_default();
        let last = msgs.last().cloned().unwrap_or(Value::Null);
        let content = |m: &Value| match &m["content"] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let (text, call): (Option<String>, Option<(String, String)>) = if last["role"] == "tool" {
            (Some(format!("Tool result: {}", content(&last).chars().take(2000).collect::<String>())), None)
        } else {
            let c = content(&last);
            match c.find("TOOL ") {
                Some(i) => {
                    let rest = &c[i + 5..];
                    let (name, args) = rest.split_once(' ').unwrap_or((rest, "{}"));
                    (None, Some((name.trim().to_string(), args.trim().to_string())))
                }
                None => (Some(format!("Echo: {}", c.chars().rev().take(200).collect::<String>().chars().rev().collect::<String>())), None),
            }
        };
        let stream = v["stream"].as_bool().unwrap_or(false);
        let base = json!({"id": "x", "object": "chat.completion.chunk", "created": 1, "model": "mock-model"});
        if stream {
            let mut out = String::new();
            let mut push = |d: Value| out.push_str(&format!("data: {d}\n\n"));
            if let Some((name, args)) = &call {
                let mut c = base.clone();
                c["choices"] = json!([{"index": 0, "delta": {"role": "assistant", "tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": name, "arguments": args}}]}, "finish_reason": null}]);
                push(c);
                let mut f = base.clone();
                f["choices"] = json!([{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]);
                push(f);
            } else {
                let t = text.unwrap_or_default();
                for chunk in t.as_bytes().chunks(16) {
                    let mut c = base.clone();
                    c["choices"] = json!([{"index": 0, "delta": {"content": String::from_utf8_lossy(chunk)}, "finish_reason": null}]);
                    push(c);
                }
                let mut f = base.clone();
                f["choices"] = json!([{"index": 0, "delta": {}, "finish_reason": "stop"}]);
                f["usage"] = json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15});
                push(f);
            }
            out.push_str("data: [DONE]\n\n");
            return (StatusCode::OK, [("content-type", "text/event-stream")], out).into_response();
        }
        let mut msg = json!({"role": "assistant", "content": text});
        if let Some((name, args)) = call {
            msg["tool_calls"] = json!([{"id": "call_1", "type": "function", "function": {"name": name, "arguments": args}}]);
        }
        axum::Json(json!({"id": "x", "object": "chat.completion", "created": 1, "model": "mock-model", "choices": [{"index": 0, "message": msg, "finish_reason": "stop"}], "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}})).into_response()
    }
    let app = Router::new().route("/v1/models", get(models)).route("/v1/chat/completions", post(chat)).with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    LlmHandle { url, state: st }
}

// ------------------------------------------------------------------ engine helpers

pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Wait for `cond` (polling) up to `secs`.
pub async fn eventually<F: Fn() -> bool>(secs: u64, what: &str, cond: F) {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for: {what}");
}

pub struct Setup {
    pub dir: tempfile::TempDir,
    pub mock: MockHandle,
    pub engine: crew::engine::Engine,
}

/// An engine on a mock Hermes. `per_bot_profiles`: give Crew a HERMES_HOME to write profiles
/// into (otherwise every bot shares the default profile).
pub async fn setup_with(per_bot_profiles: bool, require_profile_keys: bool, tweak: impl FnOnce(&mut crew::config::Config)) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("hermes");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.yaml"), "gateway:\n  multiplex_profiles: true\n").unwrap();
    let mock = start_mock_hermes(per_bot_profiles.then(|| home.clone()), require_profile_keys).await;
    let mut cfg = crew::config::Config::default();
    cfg.onboarded = true;
    cfg.backend = crew::config::BackendMode::Existing;
    cfg.existing.url = mock.url.clone();
    cfg.existing.api_key = KEY.into();
    if per_bot_profiles {
        cfg.existing.hermes_home = home.display().to_string();
    }
    cfg.bridge_port = free_port();
    cfg.behaviour.model_routing = false;
    cfg.behaviour.checkin_time = String::new();
    cfg.behaviour.nudge_after_minutes = 0;
    cfg.behaviour.desktop_notifications = false;
    tweak(&mut cfg);
    let paths = crew::config::Paths::under(dir.path().join("crew"));
    let engine = crew::engine::Engine::new(paths, cfg, tokio::runtime::Handle::current()).unwrap();
    engine.start_async().await.unwrap();
    let e2 = engine.clone();
    eventually(10, "backend ready", move || e2.backend_state() == crew::engine::BackendState::Ready).await;
    Setup { dir, mock, engine }
}

pub async fn setup() -> Setup {
    setup_with(true, false, |_| {}).await
}

pub fn texts(engine: &crew::engine::Engine, chat: i64) -> Vec<String> {
    engine.store().messages(chat, 500).unwrap().into_iter().filter(|m| m.kind == crew::store::MsgKind::Text).map(|m| m.text).collect()
}

pub fn idle(engine: &crew::engine::Engine) -> bool {
    engine.store().bots().unwrap().iter().all(|b| engine.live(b.id).is_none() && engine.queued(b.id) == 0)
}
