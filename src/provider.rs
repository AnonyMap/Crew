//! Direct calls to the user's OpenAI-compatible provider (DeepInfra, OpenRouter, a local server).
//! Hermes does the real work; Crew only uses the provider to test the connection, list models
//! and make small routing decisions in group chats.

use std::time::Duration;

use anyhow::{Result, bail};
use serde_json::{Value, json};

use crate::config::ProviderSettings;

fn base(p: &ProviderSettings) -> String {
    p.base_url.trim().trim_end_matches('/').to_string()
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().connect_timeout(Duration::from_secs(8)).build().expect("http client")
}

fn auth(rb: reqwest::RequestBuilder, p: &ProviderSettings) -> reqwest::RequestBuilder {
    if p.api_key.trim().is_empty() { rb } else { rb.bearer_auth(p.api_key.trim()) }
}

/// Chat models the endpoint lists (DeepInfra lists image/TTS/embedding models too: those are
/// filtered out by their tags/type when the server reports them).
pub async fn list_models(p: &ProviderSettings) -> Result<Vec<String>> {
    let r = auth(client().get(format!("{}/models", base(p))), p).timeout(Duration::from_secs(20)).send().await?;
    let status = r.status();
    let body: Value = r.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        bail!("{status}: {}", body.pointer("/error/message").and_then(Value::as_str).unwrap_or("listing models failed"));
    }
    let mut v: Vec<String> = body
        .get("data")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|m| {
                    let tags: Vec<&str> = m
                        .pointer("/metadata/tags")
                        .and_then(Value::as_array)
                        .map(|t| t.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    let ty = m.get("type").and_then(Value::as_str).unwrap_or("");
                    !(ty == "embeddings"
                        || ty == "embedding"
                        || tags
                            .iter()
                            .any(|t| ["embeddings", "text-to-image", "text-to-speech", "automatic-speech-recognition"].contains(t)))
                })
                .filter_map(|m| m.get("id").and_then(Value::as_str).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    Ok(v)
}

/// One non-streaming completion. Returns the assistant text.
pub async fn complete(p: &ProviderSettings, prompt: &str, max_tokens: u32) -> Result<String> {
    let body = json!({
        "model": p.model.trim(),
        "messages": [{"role": "user", "content": prompt}],
        "max_tokens": max_tokens,
        "temperature": 0,
        "stream": false,
    });
    let r = auth(client().post(format!("{}/chat/completions", base(p))), p).json(&body).timeout(Duration::from_secs(60)).send().await?;
    let status = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        bail!("{status}: {}", v.pointer("/error/message").and_then(Value::as_str).unwrap_or("request failed"));
    }
    Ok(v.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or("").to_string())
}

/// "Test connection": list models, then send a one-word request. Returns a summary or a hint.
pub async fn test(p: &ProviderSettings) -> std::result::Result<String, String> {
    if p.base_url.trim().is_empty() {
        return Err("Add the endpoint's base URL (it usually ends in /v1).".into());
    }
    let models = match list_models(p).await {
        Ok(m) => m,
        Err(e) => {
            let s = e.to_string();
            let hint = if s.contains("401") || s.contains("403") {
                "the API key was rejected"
            } else if s.contains("404") && !p.base_url.contains("/v1") {
                "the URL probably needs to end in /v1"
            } else if s.contains("onnect") {
                "nothing is answering at that address"
            } else {
                "the server didn't return a model list"
            };
            return Err(format!("{hint} ({s})"));
        }
    };
    if p.model.trim().is_empty() {
        return Err(format!("Connected ({} models). Pick a model.", models.len()));
    }
    match complete(p, "Reply with one word: ready", 8).await {
        Ok(t) => Ok(format!(
            "Connected: {} models, {} answered \"{}\"",
            models.len(),
            p.model.trim(),
            t.trim().chars().take(40).collect::<String>()
        )),
        Err(e) => Err(format!("Listed {} models, but {} failed: {e}", models.len(), p.model.trim())),
    }
}
