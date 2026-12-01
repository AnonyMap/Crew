//! Hermes `/v1/runs/{id}/events` stream: an SSE parser and the event types Crew acts on.
//!
//! Hermes 0.19 sends every event as `data: {"event": "<name>", ...}` with no `event:` line and
//! `: keepalive` comments; newer builds may add `event:` lines and approval identities
//! (`request_id`, `execution_generation`). Both shapes parse to the same [`RunEvent`].

use serde_json::Value;

/// Incremental SSE parser: feed bytes, get complete `(event, data)` frames.
#[derive(Default)]
pub struct SseParser {
    buf: String,
    pending: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SseFrame {
    pub event: Option<String>,
    pub data: String,
}

impl SseParser {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<SseFrame> {
        // Keep partial UTF-8 sequences across chunk boundaries.
        self.pending.extend_from_slice(bytes);
        let valid = match std::str::from_utf8(&self.pending) {
            Ok(s) => s.len(),
            Err(e) => e.valid_up_to(),
        };
        let text = String::from_utf8_lossy(&self.pending[..valid]).into_owned();
        self.pending.drain(..valid);
        self.buf.push_str(&text.replace("\r\n", "\n"));

        let mut out = Vec::new();
        while let Some(pos) = self.buf.find("\n\n") {
            let block: String = self.buf.drain(..pos + 2).collect();
            let mut event = None;
            let mut data: Vec<&str> = Vec::new();
            for line in block.lines() {
                if line.is_empty() || line.starts_with(':') {
                    continue;
                }
                let (field, value) = match line.split_once(':') {
                    Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
                    None => (line, ""),
                };
                match field {
                    "event" => event = Some(value.to_string()),
                    "data" => data.push(value),
                    _ => {}
                }
            }
            if !data.is_empty() || event.is_some() {
                out.push(SseFrame { event, data: data.join("\n") });
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Usage {
    pub input: i64,
    pub output: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalRequest {
    pub command: String,
    pub description: String,
    pub choices: Vec<String>,
    pub allow_permanent: bool,
    /// Newer Hermes: identity of the pending prompt.
    pub request_id: Option<String>,
    pub execution_generation: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RunEvent {
    Delta(String),
    /// Mid-turn commentary; `already_streamed` means it also arrived as deltas.
    Interim {
        text: String,
        already_streamed: bool,
    },
    /// Reasoning text: a whole block (`reasoning.available`) or a streamed piece (`reasoning.delta`).
    Reasoning {
        text: String,
        block: bool,
    },
    ToolStarted {
        tool: String,
        preview: String,
    },
    ToolCompleted {
        tool: String,
        duration: f64,
        error: bool,
        preview: String,
    },
    Approval(ApprovalRequest),
    ApprovalResponded {
        choice: String,
    },
    Subagent {
        kind: String,
        summary: String,
    },
    Completed {
        output: String,
        usage: Usage,
    },
    Failed(String),
    Cancelled,
    Interrupted,
    Other(String),
}

impl RunEvent {
    pub fn is_terminal(&self) -> bool {
        matches!(self, RunEvent::Completed { .. } | RunEvent::Failed(_) | RunEvent::Cancelled | RunEvent::Interrupted)
    }
}

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

pub fn parse_usage(v: &Value) -> Usage {
    let u = v.get("usage").cloned().unwrap_or(Value::Null);
    let n = |a: &str, b: &str| u.get(a).or_else(|| u.get(b)).and_then(Value::as_i64).unwrap_or(0);
    Usage { input: n("input_tokens", "prompt_tokens"), output: n("output_tokens", "completion_tokens") }
}

pub fn parse_frame(frame: &SseFrame) -> Option<RunEvent> {
    let v: Value = serde_json::from_str(&frame.data).ok()?;
    let name = frame.event.clone().or_else(|| v.get("event").and_then(Value::as_str).map(String::from)).unwrap_or_default();
    Some(parse_event(&name, &v))
}

pub fn parse_event(name: &str, v: &Value) -> RunEvent {
    match name {
        "message.delta" | "assistant.delta" => RunEvent::Delta(if v.get("delta").is_some() { s(v, "delta") } else { s(v, "text") }),
        "message.interim" | "assistant.commentary" => {
            RunEvent::Interim { text: s(v, "text"), already_streamed: v.get("already_streamed").and_then(Value::as_bool).unwrap_or(false) }
        }
        "reasoning.available" => RunEvent::Reasoning { text: s(v, "text"), block: true },
        "reasoning.delta" => {
            RunEvent::Reasoning { text: if v.get("delta").is_some() { s(v, "delta") } else { s(v, "text") }, block: false }
        }
        "tool.started" => RunEvent::ToolStarted { tool: s(v, "tool"), preview: s(v, "preview") },
        "tool.completed" | "tool.failed" => RunEvent::ToolCompleted {
            tool: s(v, "tool"),
            duration: v.get("duration").and_then(Value::as_f64).unwrap_or(0.0),
            error: name == "tool.failed" || v.get("error").and_then(Value::as_bool).unwrap_or(false),
            preview: s(v, "preview"),
        },
        "approval.request" => {
            let choices = v
                .get("choices")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
                .unwrap_or_else(|| vec!["once".into(), "deny".into()]);
            let mut description = s(v, "description");
            if description.is_empty() {
                description = s(v, "pattern_key");
            }
            RunEvent::Approval(ApprovalRequest {
                command: if v.get("command").is_some() { s(v, "command") } else { s(v, "preview") },
                description,
                choices,
                allow_permanent: v.get("allow_permanent").and_then(Value::as_bool).unwrap_or(true),
                request_id: v.get("request_id").or_else(|| v.get("prompt_id")).and_then(Value::as_str).map(String::from),
                execution_generation: v.get("execution_generation").and_then(Value::as_i64),
            })
        }
        "approval.responded" => RunEvent::ApprovalResponded { choice: s(v, "choice") },
        "subagent.start" | "subagent.complete" => RunEvent::Subagent { kind: name.to_string(), summary: s(v, "summary") },
        "run.completed" => RunEvent::Completed { output: s(v, "output"), usage: parse_usage(v) },
        "run.failed" => RunEvent::Failed({
            let e = s(v, "error");
            if e.is_empty() { "the run failed".into() } else { e }
        }),
        "run.cancelled" => RunEvent::Cancelled,
        "run.interrupted" => RunEvent::Interrupted,
        other => RunEvent::Other(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hermes_019_frames_split_anywhere() {
        let raw = concat!(
            "data: {\"event\": \"message.delta\", \"run_id\": \"r\", \"delta\": \"héllo \"}\n\n",
            ": keepalive\n\n",
            "data: {\"event\": \"tool.started\", \"tool\": \"terminal\", \"preview\": \"ls\"}\n\n",
            "data: {\"command\": \"rm -rf /tmp/x\", \"pattern_key\": \"delete in root path\", \"description\": \"delete in root path\", \"allow_permanent\": true, \"event\": \"approval.request\", \"choices\": [\"once\", \"session\", \"always\", \"deny\"]}\n\n",
            "data: {\"event\": \"run.completed\", \"output\": \"done\", \"usage\": {\"input_tokens\": 10, \"output_tokens\": 5}}\n\n",
            ": stream closed\n\n"
        )
        .as_bytes();
        for split in [1usize, 2, 3, 7, 13, raw.len()] {
            let mut p = SseParser::default();
            let mut evs = vec![];
            for chunk in raw.chunks(split) {
                evs.extend(p.feed(chunk).iter().filter_map(parse_frame));
            }
            assert_eq!(evs.len(), 4, "split {split}");
            assert_eq!(evs[0], RunEvent::Delta("héllo ".into()));
            assert_eq!(evs[1], RunEvent::ToolStarted { tool: "terminal".into(), preview: "ls".into() });
            match &evs[2] {
                RunEvent::Approval(a) => {
                    assert_eq!(a.command, "rm -rf /tmp/x");
                    assert_eq!(a.choices.len(), 4);
                    assert!(a.request_id.is_none());
                }
                e => panic!("{e:?}"),
            }
            assert_eq!(evs[3], RunEvent::Completed { output: "done".into(), usage: Usage { input: 10, output: 5 } });
            assert!(evs[3].is_terminal());
        }
    }

    #[test]
    fn newer_shape_with_event_lines_and_identity() {
        let raw = b"event: approval.request\r\ndata: {\"request_id\": \"p1\", \"execution_generation\": 3, \"command\": \"sudo x\"}\r\n\r\nevent: run.failed\ndata: {}\n\n";
        let mut p = SseParser::default();
        let evs: Vec<_> = p.feed(raw).iter().filter_map(parse_frame).collect();
        match &evs[0] {
            RunEvent::Approval(a) => {
                assert_eq!(a.request_id.as_deref(), Some("p1"));
                assert_eq!(a.execution_generation, Some(3));
                assert_eq!(a.choices, vec!["once", "deny"]);
            }
            e => panic!("{e:?}"),
        }
        assert_eq!(evs[1], RunEvent::Failed("the run failed".into()));
    }

    #[test]
    fn multiline_data_and_unknown_events() {
        let mut p = SseParser::default();
        let f = p.feed(b"data: {\"event\":\ndata: \"subagent.complete\", \"summary\": \"ok\"}\n\n");
        assert_eq!(parse_frame(&f[0]), Some(RunEvent::Subagent { kind: "subagent.complete".into(), summary: "ok".into() }));
        assert_eq!(parse_event("whatever", &serde_json::json!({})), RunEvent::Other("whatever".into()));
    }
}
