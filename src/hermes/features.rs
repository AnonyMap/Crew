//! Hermes features a bot can be given, stored where Hermes reads them: the bot's profile.
//!
//! * **Toolsets** (`platform_toolsets.api_server`): which of Hermes's tool families the bot has
//!   (web, browser, terminal, files, code, vision, image generation, delegation, …).
//! * **Skills** (`skills/` + `skills.disabled`): Hermes's reusable procedures; Crew lists, writes,
//!   copies and switches them per bot.
//! * **Connections** (`mcp_servers.<name>`): the user's own MCP servers for one bot. Crew's own
//!   `crew` entry is never touched here.
//! * **Channels** (`.env`): Telegram, Discord and Slack bots served by the same gateway, so a
//!   teammate can be messaged from your phone. Hermes's pairing keeps strangers out unless their
//!   IDs are in the allow-list.
//! * **Thinking** (`agent.reasoning_effort`).
//!
//! Everything is plain file edits: Hermes re-reads profile config per run (toolsets, skills,
//! reasoning) and, from 0.21, reconciles MCP servers and messaging adapters while running.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};

use super::home::{read_yaml, write_yaml, yaml_get, yaml_remove, yaml_set};
use crate::config::write_private;

/// Crew's own MCP server name; user connections can't use it.
pub const BRIDGE_NAME: &str = "crew";

fn s(v: &str) -> Value {
    Value::String(v.to_string())
}

fn config_path(profile_dir: &Path) -> PathBuf {
    profile_dir.join("config.yaml")
}

fn edit(profile_dir: &Path, f: impl FnOnce(&mut Value) -> Result<()>) -> Result<()> {
    let path = config_path(profile_dir);
    let mut cfg = read_yaml(&path);
    f(&mut cfg)?;
    write_yaml(&path, &cfg, "")
}

// ------------------------------------------------------------------ toolsets

/// One of Hermes's toolsets as `/v1/toolsets` reports it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Toolset {
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub enabled: bool,
    /// Has what it needs (API keys etc.).
    #[serde(default = "yes")]
    pub configured: bool,
    #[serde(default)]
    pub tools: Vec<String>,
}

fn yes() -> bool {
    true
}

/// Parse a `/v1/toolsets` answer.
pub fn parse_toolsets(v: &serde_json::Value) -> Vec<Toolset> {
    v.get("data").and_then(|d| serde_json::from_value(d.clone()).ok()).unwrap_or_default()
}

/// The toolsets the profile asks for explicitly, if it does.
pub fn toolsets(profile_dir: &Path) -> Option<Vec<String>> {
    let cfg = read_yaml(&config_path(profile_dir));
    yaml_get(&cfg, "platform_toolsets.api_server")
        .and_then(Value::as_sequence)
        .map(|seq| seq.iter().filter_map(|v| v.as_str().map(String::from)).collect())
}

/// Give the bot exactly these toolsets (None = Hermes's defaults). MCP servers, including Crew's
/// bridge, stay on: Hermes adds every enabled server unless the list names some.
pub fn set_toolsets(profile_dir: &Path, enabled: Option<&[String]>) -> Result<()> {
    edit(profile_dir, |cfg| {
        match enabled {
            Some(list) => {
                let mut list: Vec<String> = list.iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
                list.sort();
                list.dedup();
                yaml_set(cfg, "platform_toolsets.api_server", Value::Sequence(list.iter().map(|x| s(x)).collect()));
            }
            None => yaml_remove(cfg, "platform_toolsets.api_server"),
        }
        Ok(())
    })
}

// ------------------------------------------------------------------ thinking

pub const REASONING_LEVELS: [&str; 6] = ["", "none", "low", "medium", "high", "xhigh"];

pub fn reasoning_effort(profile_dir: &Path) -> String {
    let cfg = read_yaml(&config_path(profile_dir));
    match yaml_get(&cfg, "agent.reasoning_effort") {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Bool(false)) => "none".into(),
        _ => String::new(),
    }
}

pub fn set_reasoning_effort(profile_dir: &Path, level: &str) -> Result<()> {
    let level = level.trim().to_lowercase();
    if !REASONING_LEVELS.contains(&level.as_str()) {
        bail!("thinking level must be one of none, low, medium, high, xhigh (or blank for the model's default)");
    }
    edit(profile_dir, |cfg| {
        if level.is_empty() {
            yaml_remove(cfg, "agent.reasoning_effort");
        } else {
            yaml_set(cfg, "agent.reasoning_effort", s(&level));
        }
        Ok(())
    })
}

// ------------------------------------------------------------------ skills

#[derive(Debug, Clone, PartialEq)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub enabled: bool,
    /// Its folder, when it lives in this profile.
    pub dir: Option<PathBuf>,
}

fn frontmatter(text: &str, key: &str) -> Option<String> {
    let body = text.strip_prefix("---")?;
    let end = body.find("\n---")?;
    body[..end].lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').trim_matches('\'').to_string())
    })
}

fn disabled_skills(cfg: &Value) -> Vec<String> {
    yaml_get(cfg, "skills.disabled")
        .and_then(Value::as_sequence)
        .map(|s| s.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// Skills in a profile's `skills/` folder (any depth), with their on/off state. `extra` are
/// skills Hermes reports that live elsewhere (bundled or hub-installed).
pub fn skills(profile_dir: &Path, extra: &[(String, String)]) -> Vec<SkillInfo> {
    let cfg = read_yaml(&config_path(profile_dir));
    let off = disabled_skills(&cfg);
    let mut out: Vec<SkillInfo> = vec![];
    let mut stack = vec![profile_dir.join("skills")];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if !p.is_dir() || e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if p.join("SKILL.md").is_file() {
                let text = std::fs::read_to_string(p.join("SKILL.md")).unwrap_or_default();
                let name = frontmatter(&text, "name").unwrap_or_else(|| e.file_name().to_string_lossy().into_owned());
                out.push(SkillInfo {
                    enabled: !off.contains(&name),
                    description: frontmatter(&text, "description").unwrap_or_default(),
                    name,
                    dir: Some(p),
                });
            } else {
                stack.push(p);
            }
        }
    }
    for (n, d) in extra {
        if !out.iter().any(|x| &x.name == n) {
            out.push(SkillInfo { name: n.clone(), description: d.clone(), enabled: !off.contains(n), dir: None });
        }
    }
    out.sort_by_key(|x| x.name.to_lowercase());
    out
}

pub fn set_skill_enabled(profile_dir: &Path, name: &str, on: bool) -> Result<()> {
    edit(profile_dir, |cfg| {
        let mut off = disabled_skills(cfg);
        off.retain(|x| x != name);
        if !on {
            off.push(name.to_string());
        }
        off.sort();
        if off.is_empty() {
            yaml_remove(cfg, "skills.disabled");
        } else {
            yaml_set(cfg, "skills.disabled", Value::Sequence(off.iter().map(|x| s(x)).collect()));
        }
        Ok(())
    })
}

/// A folder-safe skill name: lowercase words joined by dashes.
pub fn skill_slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(60).collect()
}

/// Write a skill (Hermes's SKILL.md format) into the profile. Overwrites one of the same name.
pub fn write_skill(profile_dir: &Path, name: &str, description: &str, instructions: &str) -> Result<PathBuf> {
    let slug = skill_slug(name);
    if slug.is_empty() {
        bail!("a skill needs a name");
    }
    if description.trim().is_empty() {
        bail!("say when the bot should use this skill (the description)");
    }
    if instructions.trim().is_empty() {
        bail!("a skill needs its steps");
    }
    let one_line = |x: &str| x.split_whitespace().collect::<Vec<_>>().join(" ").replace('"', "'");
    let dir = profile_dir.join("skills").join(&slug);
    std::fs::create_dir_all(&dir)?;
    let text =
        format!("---\nname: {slug}\ndescription: \"{}\"\n---\n\n# {}\n\n{}\n", one_line(description), name.trim(), instructions.trim());
    std::fs::write(dir.join("SKILL.md"), text)?;
    Ok(dir)
}

/// Copy a skill folder into another profile.
pub fn copy_skill(src_dir: &Path, dest_profile_dir: &Path) -> Result<PathBuf> {
    let name = src_dir.file_name().context("not a skill folder")?;
    let dest = dest_profile_dir.join("skills").join(name);
    copy_dir(src_dir, &dest)?;
    Ok(dest)
}

fn copy_dir(src: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    for e in std::fs::read_dir(src)?.flatten() {
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &dest.join(e.file_name()))?;
        } else {
            std::fs::copy(&p, dest.join(e.file_name()))?;
        }
    }
    Ok(())
}

pub fn delete_skill(dir: &Path) -> Result<()> {
    if !dir.join("SKILL.md").is_file() {
        bail!("{} isn't a skill folder", dir.display());
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

// ------------------------------------------------------------------ connections (MCP)

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpServer {
    pub name: String,
    /// Streamable HTTP / SSE endpoint, or empty for a local command.
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    /// Local server: command and arguments.
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

impl Default for McpServer {
    fn default() -> Self {
        McpServer {
            name: String::new(),
            url: String::new(),
            headers: vec![],
            command: String::new(),
            args: vec![],
            env: vec![],
            enabled: true,
        }
    }
}

impl McpServer {
    /// Parse "Name: value" lines (headers) or "NAME=value" lines (env).
    pub fn pairs(text: &str, sep: char) -> Vec<(String, String)> {
        text.lines()
            .filter_map(|l| l.split_once(sep))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .filter(|(k, _)| !k.is_empty())
            .collect()
    }

    /// Split a command line into command and arguments (double quotes group).
    pub fn command_line(line: &str) -> (String, Vec<String>) {
        let mut parts = vec![];
        let mut cur = String::new();
        let mut quoted = false;
        for c in line.trim().chars() {
            match c {
                '"' => quoted = !quoted,
                c if c.is_whitespace() && !quoted => {
                    if !cur.is_empty() {
                        parts.push(std::mem::take(&mut cur));
                    }
                }
                c => cur.push(c),
            }
        }
        if !cur.is_empty() {
            parts.push(cur);
        }
        let mut it = parts.into_iter();
        (it.next().unwrap_or_default(), it.collect())
    }

    pub fn validate(&self) -> Result<()> {
        let n = &self.name;
        if n.is_empty() || !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            bail!("name it with letters, digits, - or _ (it prefixes the tools: mcp__{n}__…)");
        }
        if n == BRIDGE_NAME {
            bail!("\"crew\" is Crew's own team connection; pick another name");
        }
        match (self.url.trim().is_empty(), self.command.trim().is_empty()) {
            (true, true) => bail!("give a URL (remote server) or a command (local server)"),
            (false, false) => bail!("a connection is either a URL or a command, not both"),
            (false, true) if !(self.url.starts_with("http://") || self.url.starts_with("https://")) => {
                bail!("the URL must start with http:// or https://")
            }
            _ => Ok(()),
        }
    }

    fn to_yaml(&self) -> Value {
        let mut m = Mapping::new();
        if !self.url.is_empty() {
            m.insert(s("url"), s(self.url.trim()));
            if !self.headers.is_empty() {
                let mut h = Mapping::new();
                for (k, v) in &self.headers {
                    h.insert(s(k), s(v));
                }
                m.insert(s("headers"), Value::Mapping(h));
            }
        } else {
            m.insert(s("command"), s(self.command.trim()));
            m.insert(s("args"), Value::Sequence(self.args.iter().map(|a| s(a)).collect()));
            if !self.env.is_empty() {
                let mut h = Mapping::new();
                for (k, v) in &self.env {
                    h.insert(s(k), s(v));
                }
                m.insert(s("env"), Value::Mapping(h));
            }
        }
        if !self.enabled {
            m.insert(s("enabled"), Value::Bool(false));
        }
        Value::Mapping(m)
    }

    fn from_yaml(name: &str, v: &Value) -> Self {
        let pairs = |k: &str| -> Vec<(String, String)> {
            v.get(k)
                .and_then(Value::as_mapping)
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, v)| {
                            Some((
                                k.as_str()?.to_string(),
                                v.as_str()
                                    .map(String::from)
                                    .unwrap_or_else(|| serde_yaml::to_string(v).unwrap_or_default().trim().to_string()),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        McpServer {
            name: name.to_string(),
            url: v.get("url").and_then(Value::as_str).unwrap_or("").to_string(),
            headers: pairs("headers"),
            command: v.get("command").and_then(Value::as_str).unwrap_or("").to_string(),
            args: v
                .get("args")
                .and_then(Value::as_sequence)
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default(),
            env: pairs("env"),
            enabled: !matches!(v.get("enabled"), Some(Value::Bool(false))),
        }
    }
}

/// The user's MCP servers in a config (Crew's bridge excluded).
pub fn mcp_servers(config_file: &Path) -> Vec<McpServer> {
    let cfg = read_yaml(config_file);
    let mut out: Vec<McpServer> = yaml_get(&cfg, "mcp_servers")
        .and_then(Value::as_mapping)
        .map(|m| m.iter().filter_map(|(k, v)| k.as_str().filter(|k| *k != BRIDGE_NAME).map(|k| McpServer::from_yaml(k, v))).collect())
        .unwrap_or_default();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Add or replace a connection in a config file (a profile's or, for Hermes 0.19, the root's).
pub fn put_mcp_server(config_file: &Path, server: &McpServer) -> Result<()> {
    server.validate()?;
    let mut cfg = read_yaml(config_file);
    if !cfg.is_mapping() {
        cfg = Value::Mapping(Mapping::new());
    }
    let map = cfg.as_mapping_mut().expect("mapping");
    let servers = map.entry(s("mcp_servers")).or_insert_with(|| Value::Mapping(Mapping::new()));
    if !servers.is_mapping() {
        *servers = Value::Mapping(Mapping::new());
    }
    servers.as_mapping_mut().expect("mapping").insert(s(&server.name), server.to_yaml());
    write_yaml(config_file, &cfg, "")
}

pub fn remove_mcp_server(config_file: &Path, name: &str) -> Result<bool> {
    if name == BRIDGE_NAME {
        bail!("that's Crew's own team connection");
    }
    let mut cfg = read_yaml(config_file);
    let removed = cfg.get_mut("mcp_servers").and_then(Value::as_mapping_mut).and_then(|m| m.remove(name)).is_some();
    if removed {
        write_yaml(config_file, &cfg, "")?;
    }
    Ok(removed)
}

// ------------------------------------------------------------------ channels

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelKind {
    Telegram,
    Discord,
    Slack,
}

pub const CHANNELS: [ChannelKind; 3] = [ChannelKind::Telegram, ChannelKind::Discord, ChannelKind::Slack];

impl ChannelKind {
    pub fn label(self) -> &'static str {
        match self {
            ChannelKind::Telegram => "Telegram",
            ChannelKind::Discord => "Discord",
            ChannelKind::Slack => "Slack",
        }
    }
    fn prefix(self) -> &'static str {
        match self {
            ChannelKind::Telegram => "TELEGRAM",
            ChannelKind::Discord => "DISCORD",
            ChannelKind::Slack => "SLACK",
        }
    }
    pub fn token_var(self) -> String {
        format!("{}_BOT_TOKEN", self.prefix())
    }
    pub fn allowed_var(self) -> String {
        format!("{}_ALLOWED_USERS", self.prefix())
    }
    /// Slack's Socket Mode app token.
    pub fn app_token_var(self) -> Option<&'static str> {
        (self == ChannelKind::Slack).then_some("SLACK_APP_TOKEN")
    }
    pub fn help(self) -> &'static str {
        match self {
            ChannelKind::Telegram => {
                "Create a bot with @BotFather and paste its token. Allowed users are numeric Telegram user IDs (ask @userinfobot)."
            }
            ChannelKind::Discord => {
                "Create an application at discord.com/developers, add a bot with the Message Content intent, invite it, and paste its token. Allowed users are Discord user IDs."
            }
            ChannelKind::Slack => {
                "Create a Slack app with Socket Mode: paste the bot token (xoxb-…) and the app-level token (xapp-…). Allowed users are Slack member IDs."
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Channel {
    pub token: String,
    pub app_token: String,
    /// Comma-separated user IDs allowed to talk to the bot; others must be approved (pairing).
    pub allowed: String,
}

impl Channel {
    pub fn is_set(&self) -> bool {
        !self.token.trim().is_empty()
    }
}

fn read_env(profile_dir: &Path) -> Vec<String> {
    std::fs::read_to_string(profile_dir.join(".env")).unwrap_or_default().lines().map(String::from).collect()
}

fn env_get(lines: &[String], var: &str) -> String {
    lines
        .iter()
        .rev()
        .find_map(|l| l.trim().strip_prefix(var).and_then(|r| r.strip_prefix('=')).map(|v| v.trim().trim_matches('"').to_string()))
        .unwrap_or_default()
}

pub fn channel(profile_dir: &Path, kind: ChannelKind) -> Channel {
    let lines = read_env(profile_dir);
    Channel {
        token: env_get(&lines, &kind.token_var()),
        app_token: kind.app_token_var().map(|v| env_get(&lines, v)).unwrap_or_default(),
        allowed: env_get(&lines, &kind.allowed_var()),
    }
}

/// Connect (or, with an empty token, disconnect) a messaging channel.
pub fn set_channel(profile_dir: &Path, kind: ChannelKind, ch: &Channel) -> Result<()> {
    let token = ch.token.trim();
    if token.chars().any(char::is_whitespace) || ch.app_token.trim().chars().any(char::is_whitespace) {
        bail!("tokens don't contain spaces; paste just the token");
    }
    if !token.is_empty() && kind == ChannelKind::Slack && ch.app_token.trim().is_empty() {
        bail!("Slack also needs the app-level token (xapp-…) for Socket Mode");
    }
    let allowed: Vec<String> = ch.allowed.split([',', ' ', '\n']).map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect();
    let mut vars = vec![kind.token_var(), kind.allowed_var()];
    if let Some(a) = kind.app_token_var() {
        vars.push(a.to_string());
    }
    let mut lines: Vec<String> =
        read_env(profile_dir).into_iter().filter(|l| !vars.iter().any(|v| l.trim_start().starts_with(&format!("{v}=")))).collect();
    if !token.is_empty() {
        lines.push(format!("{}={token}", kind.token_var()));
        if let Some(a) = kind.app_token_var() {
            lines.push(format!("{a}={}", ch.app_token.trim()));
        }
        if !allowed.is_empty() {
            lines.push(format!("{}={}", kind.allowed_var(), allowed.join(",")));
        }
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    write_private(&profile_dir.join(".env"), format!("{}\n", lines.join("\n")).as_bytes())
}

/// A short, safe-to-show form of a secret.
pub fn mask(secret: &str) -> String {
    let t = secret.trim();
    if t.len() <= 8 { "••••".into() } else { format!("{}…{}", &t[..4], &t[t.len() - 4..]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolsets_reasoning_and_skills() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        std::fs::write(p.join("config.yaml"), "mcp_servers:\n  crew:\n    url: http://x/mcp\nskills:\n  disabled: [old]\n").unwrap();
        assert_eq!(toolsets(p), None);
        set_toolsets(p, Some(&["web".into(), "terminal".into(), "web".into()])).unwrap();
        assert_eq!(toolsets(p), Some(vec!["terminal".to_string(), "web".to_string()]));
        set_toolsets(p, None).unwrap();
        assert_eq!(toolsets(p), None);
        assert_eq!(reasoning_effort(p), "");
        set_reasoning_effort(p, "High").unwrap();
        assert_eq!(reasoning_effort(p), "high");
        assert!(set_reasoning_effort(p, "turbo").is_err());
        set_reasoning_effort(p, "").unwrap();
        assert_eq!(reasoning_effort(p), "");
        // The bridge survived every edit.
        assert!(std::fs::read_to_string(p.join("config.yaml")).unwrap().contains("http://x/mcp"));

        let dir = write_skill(p, "Weekly Expense Report!", "When asked for the weekly expenses", "1. Read receipts\n2. Total").unwrap();
        assert!(dir.ends_with("skills/weekly-expense-report"));
        assert!(write_skill(p, "x", "", "y").is_err());
        let list = skills(p, &[("bundled-one".into(), "from Hermes".into())]);
        assert_eq!(list.len(), 2);
        let mine = list.iter().find(|x| x.name == "weekly-expense-report").unwrap();
        assert!(mine.enabled && mine.dir.is_some() && mine.description.contains("weekly"));
        set_skill_enabled(p, "weekly-expense-report", false).unwrap();
        assert!(!skills(p, &[]).iter().find(|x| x.name == "weekly-expense-report").unwrap().enabled);
        set_skill_enabled(p, "weekly-expense-report", true).unwrap();
        set_skill_enabled(p, "old", true).unwrap();
        assert!(yaml_get(&read_yaml(&p.join("config.yaml")), "skills.disabled").is_none());
        let other = tempfile::tempdir().unwrap();
        copy_skill(&dir, other.path()).unwrap();
        assert_eq!(skills(other.path(), &[]).len(), 1);
        delete_skill(&dir).unwrap();
        assert!(skills(p, &[]).is_empty());
    }

    #[test]
    fn connections() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("config.yaml");
        std::fs::write(&f, "mcp_servers:\n  crew:\n    url: http://127.0.0.1/mcp\n").unwrap();
        assert!(mcp_servers(&f).is_empty());
        let (cmd, args) = McpServer::command_line(r#"npx -y @modelcontextprotocol/server-filesystem "/home/me/My Docs""#);
        assert_eq!(cmd, "npx");
        assert_eq!(args, vec!["-y", "@modelcontextprotocol/server-filesystem", "/home/me/My Docs"]);
        let local =
            McpServer { name: "files".into(), command: cmd, args, env: McpServer::pairs("TOKEN=abc\nbad line", '='), ..Default::default() };
        put_mcp_server(&f, &local).unwrap();
        let remote = McpServer {
            name: "github".into(),
            url: "https://api.example.com/mcp".into(),
            headers: McpServer::pairs("Authorization: Bearer t0k", ':'),
            ..Default::default()
        };
        put_mcp_server(&f, &remote).unwrap();
        let got = mcp_servers(&f);
        assert_eq!(got, vec![McpServer { enabled: true, ..local.clone() }, McpServer { enabled: true, ..remote.clone() }]);
        assert!(std::fs::read_to_string(&f).unwrap().contains("crew:"));
        for bad in [
            McpServer { name: "crew".into(), url: "http://x".into(), ..Default::default() },
            McpServer { name: "a b".into(), url: "http://x".into(), ..Default::default() },
            McpServer { name: "x".into(), ..Default::default() },
            McpServer { name: "x".into(), url: "ftp://x".into(), ..Default::default() },
            McpServer { name: "x".into(), url: "http://x".into(), command: "y".into(), ..Default::default() },
        ] {
            assert!(put_mcp_server(&f, &bad).is_err(), "{bad:?}");
        }
        assert!(remove_mcp_server(&f, "github").unwrap());
        assert!(!remove_mcp_server(&f, "github").unwrap());
        assert!(remove_mcp_server(&f, "crew").is_err());
        assert_eq!(mcp_servers(&f).len(), 1);
    }

    #[test]
    fn channels_live_in_the_profile_env() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        std::fs::write(p.join(".env"), "OPENAI_API_KEY=x\nTELEGRAM_BOT_TOKEN=old\n").unwrap();
        set_channel(p, ChannelKind::Telegram, &Channel { token: "123:abc".into(), allowed: "111, 222".into(), ..Default::default() })
            .unwrap();
        let env = std::fs::read_to_string(p.join(".env")).unwrap();
        assert!(
            env.contains("OPENAI_API_KEY=x")
                && env.contains("TELEGRAM_BOT_TOKEN=123:abc")
                && env.contains("TELEGRAM_ALLOWED_USERS=111,222")
        );
        assert!(!env.contains("=old"));
        assert_eq!(channel(p, ChannelKind::Telegram).allowed, "111,222");
        assert!(set_channel(p, ChannelKind::Slack, &Channel { token: "xoxb-1".into(), ..Default::default() }).is_err());
        assert!(set_channel(p, ChannelKind::Discord, &Channel { token: "a b".into(), ..Default::default() }).is_err());
        set_channel(p, ChannelKind::Telegram, &Channel::default()).unwrap();
        assert!(!channel(p, ChannelKind::Telegram).is_set());
        assert!(std::fs::read_to_string(p.join(".env")).unwrap().contains("OPENAI_API_KEY=x"));
        assert_eq!(mask("1234567890abcdef"), "1234…cdef");
    }
}
