//! HTTP client for the Hermes gateway's API server.
//!
//! Crew drives Hermes through the **Runs API** rather than chat completions: a run streams
//! structured events (tool progress, approval requests) and can be approved or stopped, which is
//! what bot work needs. Each bot is a Hermes profile; with `gateway.multiplex_profiles` one
//! listener serves every profile under `/p/<profile>/…`.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::events::{RunEvent, SseParser, parse_frame, parse_usage};

#[derive(Clone)]
pub struct HermesClient {
    base: String,
    key: String,
    http: reqwest::Client,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct HistoryItem {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Default)]
pub struct RunRequest {
    pub input: String,
    pub session_id: String,
    /// Layered on top of Hermes's own system prompt (SOUL.md, memory, skills stay).
    pub instructions: String,
    pub history: Vec<HistoryItem>,
    /// `X-Hermes-Session-Key`: stable memory scope for this bot/channel.
    pub session_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunInfo {
    pub status: String,
    pub output: String,
    pub error: String,
    pub usage: super::events::Usage,
}

impl RunInfo {
    pub fn is_terminal(&self) -> bool {
        matches!(self.status.as_str(), "completed" | "failed" | "cancelled" | "interrupted")
    }
}

#[derive(Debug)]
pub enum HermesError {
    UnknownProfile(String),
    Unauthorized,
    Unreachable(String),
}

impl std::fmt::Display for HermesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HermesError::UnknownProfile(p) => write!(f, "Hermes doesn't serve a profile named '{p}' (is gateway.multiplex_profiles on?)"),
            HermesError::Unauthorized => write!(f, "Hermes rejected the API key"),
            HermesError::Unreachable(e) => write!(f, "can't reach Hermes: {e}"),
        }
    }
}
impl std::error::Error for HermesError {}

impl HermesClient {
    pub fn new(base: &str, key: &str) -> Self {
        let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(8)).build().expect("http client");
        Self { base: base.trim_end_matches('/').to_string(), key: key.to_string(), http }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// `/p/<profile>` prefix for named profiles; the default profile has none.
    pub fn prefix(profile: &str) -> String {
        if profile.is_empty() || profile == "default" { String::new() } else { format!("/p/{profile}") }
    }

    fn url(&self, profile: &str, path: &str) -> String {
        format!("{}{}{}", self.base, Self::prefix(profile), path)
    }

    fn get(&self, url: String) -> reqwest::RequestBuilder {
        self.http.get(url).bearer_auth(&self.key)
    }
    fn post(&self, url: String) -> reqwest::RequestBuilder {
        self.http.post(url).bearer_auth(&self.key)
    }

    async fn check(resp: reqwest::Response, profile: &str) -> Result<Value> {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if status.is_success() {
            return Ok(serde_json::from_str(&body).unwrap_or(Value::Null));
        }
        if status.as_u16() == 401 {
            return Err(HermesError::Unauthorized.into());
        }
        if status.as_u16() == 404 && body.contains("profile") {
            return Err(HermesError::UnknownProfile(profile.to_string()).into());
        }
        let msg = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| v.pointer("/error/message").or_else(|| v.get("error")).and_then(|m| m.as_str().map(String::from)))
            .unwrap_or_else(|| body.chars().take(300).collect());
        bail!("Hermes answered {status}: {msg}")
    }

    /// Liveness (`/health`, no auth).
    pub async fn health(&self) -> Result<()> {
        let r = self
            .http
            .get(format!("{}/health", self.base))
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        if r.status().is_success() { Ok(()) } else { bail!("Hermes /health answered {}", r.status()) }
    }

    pub async fn capabilities(&self) -> Result<Value> {
        let r = self
            .get(self.url("", "/v1/capabilities"))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        Self::check(r, "").await
    }

    /// The model id a profile advertises (its profile name, or `hermes-agent` for default).
    pub async fn profile_model(&self, profile: &str) -> Result<String> {
        let r = self
            .get(self.url(profile, "/v1/models"))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        let v = Self::check(r, profile).await?;
        Ok(v.pointer("/data/0/id").and_then(Value::as_str).unwrap_or("hermes-agent").to_string())
    }

    pub async fn start_run(&self, profile: &str, req: &RunRequest) -> Result<String> {
        let mut body = json!({ "input": req.input, "session_id": req.session_id });
        if !req.instructions.is_empty() {
            body["instructions"] = json!(req.instructions);
        }
        if !req.history.is_empty() {
            body["conversation_history"] = serde_json::to_value(&req.history)?;
        }
        let mut rb = self.post(self.url(profile, "/v1/runs")).json(&body).timeout(Duration::from_secs(60));
        if let Some(k) = &req.session_key {
            rb = rb.header("X-Hermes-Session-Key", k);
        }
        let r = rb.send().await.map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        let v = Self::check(r, profile).await?;
        v.get("run_id").and_then(Value::as_str).map(String::from).ok_or_else(|| anyhow!("Hermes started a run but returned no run_id: {v}"))
    }

    /// Stream a run's events into `tx` until the run ends or the stream closes. Returns `true` if
    /// a terminal event was seen (otherwise the caller should poll [`Self::run_info`]).
    pub async fn stream_events(&self, profile: &str, run_id: &str, tx: mpsc::UnboundedSender<RunEvent>) -> Result<bool> {
        let r = self
            .get(self.url(profile, &format!("/v1/runs/{run_id}/events")))
            .header("Accept", "text/event-stream")
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        if !r.status().is_success() {
            Self::check(r, profile).await?;
            return Ok(false);
        }
        let mut parser = SseParser::default();
        let mut stream = r.bytes_stream();
        // Hermes sends a keepalive comment at least every 30 s; three minutes of silence means
        // the connection is gone.
        loop {
            let next = tokio::time::timeout(Duration::from_secs(180), stream.next()).await;
            let chunk = match next {
                Err(_) => return Ok(false),
                Ok(None) => return Ok(false),
                Ok(Some(Err(_))) => return Ok(false),
                Ok(Some(Ok(c))) => c,
            };
            for frame in parser.feed(&chunk) {
                if let Some(ev) = parse_frame(&frame) {
                    let terminal = ev.is_terminal();
                    let _ = tx.send(ev);
                    if terminal {
                        return Ok(true);
                    }
                }
            }
        }
    }

    pub async fn run_info(&self, profile: &str, run_id: &str) -> Result<RunInfo> {
        let r = self
            .get(self.url(profile, &format!("/v1/runs/{run_id}")))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        let v = Self::check(r, profile).await?;
        let st = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        Ok(RunInfo { status: st("status"), output: st("output"), error: st("error"), usage: parse_usage(&v) })
    }

    /// Answer an approval: `once`, `session`, `always` or `deny`.
    pub async fn approve(
        &self,
        profile: &str,
        run_id: &str,
        choice: &str,
        request_id: Option<&str>,
        generation: Option<i64>,
    ) -> Result<()> {
        let mut body = json!({ "choice": choice });
        if let Some(id) = request_id {
            body["request_id"] = json!(id);
        }
        if let Some(g) = generation {
            body["execution_generation"] = json!(g);
        }
        let r = self
            .post(self.url(profile, &format!("/v1/runs/{run_id}/approval")))
            .json(&body)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        Self::check(r, profile).await.context("answering the approval")?;
        Ok(())
    }

    pub async fn stop(&self, profile: &str, run_id: &str) -> Result<()> {
        let r = self
            .post(self.url(profile, &format!("/v1/runs/{run_id}/stop")))
            .json(&json!({}))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        Self::check(r, profile).await?;
        Ok(())
    }

    /// Hermes's own sessions for a profile (used by the Library/diagnostics).
    pub async fn sessions(&self, profile: &str, limit: usize) -> Result<Vec<Value>> {
        let r = self
            .get(self.url(profile, &format!("/api/sessions?limit={limit}")))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        let v = Self::check(r, profile).await?;
        Ok(v.get("data").and_then(Value::as_array).cloned().unwrap_or_default())
    }

    /// The toolsets a profile's API-server runs get (`/v1/toolsets`).
    pub async fn toolsets(&self, profile: &str) -> Result<Vec<crate::hermes::features::Toolset>> {
        let r = self
            .get(self.url(profile, "/v1/toolsets"))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        let v = Self::check(r, profile).await?;
        Ok(crate::hermes::features::parse_toolsets(&v))
    }

    /// Add guidance to a run in progress (Hermes 0.21+). Ok(false) when the run no longer takes it.
    pub async fn steer(&self, profile: &str, run_id: &str, text: &str) -> Result<bool> {
        let r = self
            .post(self.url(profile, &format!("/v1/runs/{run_id}/steer")))
            .json(&json!({ "input": text }))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        if matches!(r.status().as_u16(), 404 | 405 | 409) {
            return Ok(false);
        }
        let v = Self::check(r, profile).await?;
        Ok(v.get("accepted").and_then(Value::as_bool).unwrap_or(true))
    }

    /// One Hermes session's messages (`/api/sessions/{id}/messages`).
    pub async fn session_messages(&self, profile: &str, id: &str) -> Result<Vec<Value>> {
        let r = self
            .get(self.url(profile, &format!("/api/sessions/{}/messages", urlencoding(id))))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        let v = Self::check(r, profile).await?;
        Ok(v.get("data").and_then(Value::as_array).cloned().unwrap_or_default())
    }

    /// Jobs a profile scheduled in Hermes's own cron (`/api/jobs`).
    pub async fn jobs(&self, profile: &str) -> Result<Vec<Value>> {
        let r = self
            .get(self.url(profile, "/api/jobs"))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        let v = Self::check(r, profile).await?;
        Ok(v.get("jobs").or_else(|| v.get("data")).and_then(Value::as_array).cloned().unwrap_or_default())
    }

    /// pause | resume | run | delete one of those jobs.
    pub async fn job_action(&self, profile: &str, id: &str, action: &str) -> Result<()> {
        let path = format!("/api/jobs/{}", urlencoding(id));
        let req = match action {
            "delete" => self.http.delete(self.url(profile, &path)).bearer_auth(&self.key),
            a => self.post(self.url(profile, &format!("{path}/{a}"))).json(&json!({})),
        };
        let r = req.timeout(Duration::from_secs(15)).send().await.map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        Self::check(r, profile).await?;
        Ok(())
    }

    /// Skills a profile has (`/v1/skills`).
    pub async fn skills(&self, profile: &str) -> Result<Vec<(String, String)>> {
        let r = self
            .get(self.url(profile, "/v1/skills"))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| HermesError::Unreachable(e.without_url().to_string()))?;
        let v = Self::check(r, profile).await?;
        let arr = v.get("data").or_else(|| v.get("skills")).and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(arr
            .iter()
            .map(|s| {
                (
                    s.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                    s.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
                )
            })
            .filter(|(n, _)| !n.is_empty())
            .collect())
    }
}

fn urlencoding(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes() {
        assert_eq!(HermesClient::prefix("default"), "");
        assert_eq!(HermesClient::prefix(""), "");
        assert_eq!(HermesClient::prefix("expenses"), "/p/expenses");
        let c = HermesClient::new("http://h:1/", "k");
        assert_eq!(c.url("ops", "/v1/runs"), "http://h:1/p/ops/v1/runs");
    }
}
