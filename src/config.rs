//! Paths and settings. Everything lives under one data directory (XDG data dir, or `CREW_HOME`):
//!
//! ```text
//! ~/.local/share/crew/
//!   config.toml      settings (0600: holds API keys)
//!   crew.db          bots, chats, messages, routines, rules
//!   hermes/          HERMES_HOME for a managed Hermes (container volume or local process)
//!   workspace/       the bots' shared computer: one folder every bot works in
//!   avatars/         uploaded avatar images
//!   logs/
//! ```

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    pub fn detect() -> Self {
        if let Some(p) = std::env::var_os("CREW_HOME").filter(|p| !p.is_empty()) {
            return Self { root: PathBuf::from(p) };
        }
        let base = dirs::data_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".local/share"));
        Self { root: base.join("crew") }
    }
    pub fn under(root: PathBuf) -> Self {
        Self { root }
    }
    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }
    pub fn db_file(&self) -> PathBuf {
        self.root.join("crew.db")
    }
    pub fn managed_hermes_home(&self) -> PathBuf {
        self.root.join("hermes")
    }
    pub fn workspace(&self) -> PathBuf {
        self.root.join("workspace")
    }
    pub fn avatars(&self) -> PathBuf {
        self.root.join("avatars")
    }
    /// Hermes-format pets (petdex spritesheets) imported into Crew.
    pub fn pets(&self) -> PathBuf {
        self.root.join("pets")
    }
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }
    pub fn ensure(&self) -> Result<()> {
        for d in [self.root.clone(), self.workspace(), self.avatars(), self.logs()] {
            std::fs::create_dir_all(&d).with_context(|| format!("creating {}", d.display()))?;
        }
        Ok(())
    }
}

/// How Crew reaches Hermes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BackendMode {
    /// Crew runs `nousresearch/hermes-agent` in Docker or Podman, with its own data volume.
    #[default]
    Container,
    /// Crew starts `hermes gateway run` from a local install, with its own HERMES_HOME.
    LocalProcess,
    /// A Hermes gateway someone else runs (this machine, LAN or remote).
    Existing,
}

impl BackendMode {
    pub fn label(self) -> &'static str {
        match self {
            BackendMode::Container => "Run Hermes in a container",
            BackendMode::LocalProcess => "Run my local Hermes install",
            BackendMode::Existing => "Connect to an existing Hermes",
        }
    }
    pub fn is_managed(self) -> bool {
        !matches!(self, BackendMode::Existing)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    /// `--network host`: the container sees this machine's 127.0.0.1 (local models, the Crew bridge).
    /// The default on Linux; Docker Desktop (macOS) runs containers in a VM where it doesn't apply.
    #[cfg_attr(not(target_os = "macos"), default)]
    Host,
    /// Default bridge network, port published on 127.0.0.1, host reached as host.docker.internal.
    #[cfg_attr(target_os = "macos", default)]
    Bridge,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ContainerSettings {
    /// `docker`, `podman`, or empty = auto-detect.
    pub runtime: String,
    pub image: String,
    pub name: String,
    pub network: NetworkMode,
    /// Port the Hermes API server listens on (inside the container, and on the host).
    pub port: u16,
    /// Extra `docker run` arguments, whitespace separated.
    pub extra_args: String,
}

impl Default for ContainerSettings {
    fn default() -> Self {
        Self {
            runtime: String::new(),
            image: "nousresearch/hermes-agent:latest".into(),
            name: "crew-hermes".into(),
            network: NetworkMode::Host,
            port: 18642,
            extra_args: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalProcessSettings {
    /// Path to the `hermes` executable; empty = look on PATH.
    pub hermes_bin: String,
    pub port: u16,
}

impl Default for LocalProcessSettings {
    fn default() -> Self {
        Self { hermes_bin: String::new(), port: 18642 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ExistingSettings {
    /// e.g. `http://127.0.0.1:8642`
    pub url: String,
    pub api_key: String,
    /// Optional: that gateway's HERMES_HOME on this machine (e.g. `~/.hermes`). With it Crew can
    /// create a Hermes profile per bot; without it every bot shares the gateway's default profile.
    pub hermes_home: String,
    /// Write Crew's model provider into the bot profiles Crew creates there.
    pub apply_provider: bool,
}

/// An OpenAI-compatible endpoint (DeepInfra, OpenRouter, a local llama.cpp…). Crew writes it into
/// Hermes's `config.yaml` as a `custom` provider and also uses it directly for small jobs
/// (testing the connection, picking who answers in a group).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct ProviderSettings {
    pub label: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

impl ProviderSettings {
    pub fn is_set(&self) -> bool {
        !self.base_url.trim().is_empty() && !self.model.trim().is_empty()
    }
}

pub struct Preset {
    pub label: &'static str,
    pub base_url: &'static str,
    pub model: &'static str,
    pub needs_key: bool,
}

pub const PRESETS: &[Preset] = &[
    Preset { label: "DeepInfra", base_url: "https://api.deepinfra.com/v1/openai", model: "deepseek-ai/DeepSeek-V3.2", needs_key: true },
    Preset { label: "OpenRouter", base_url: "https://openrouter.ai/api/v1", model: "nousresearch/hermes-4-405b", needs_key: true },
    Preset { label: "OpenAI", base_url: "https://api.openai.com/v1", model: "gpt-5-mini", needs_key: true },
    Preset { label: "Together", base_url: "https://api.together.xyz/v1", model: "moonshotai/Kimi-K2-Instruct", needs_key: true },
    Preset { label: "Groq", base_url: "https://api.groq.com/openai/v1", model: "openai/gpt-oss-120b", needs_key: true },
    Preset {
        label: "Fireworks",
        base_url: "https://api.fireworks.ai/inference/v1",
        model: "accounts/fireworks/models/qwen3-235b-a22b",
        needs_key: true,
    },
    Preset { label: "Ollama (this machine)", base_url: "http://127.0.0.1:11434/v1", model: "qwen3:14b", needs_key: false },
    Preset { label: "LM Studio (this machine)", base_url: "http://127.0.0.1:1234/v1", model: "", needs_key: false },
    Preset { label: "llama.cpp (this machine)", base_url: "http://127.0.0.1:8080/v1", model: "", needs_key: false },
    Preset { label: "vLLM (this machine)", base_url: "http://127.0.0.1:8000/v1", model: "", needs_key: false },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemePref {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    pub theme: ThemePref,
    pub scale: f32,
    pub show_details: bool,
    pub sidebar_width: f32,
    /// Animate the bots (off = still pictures).
    pub animate: bool,
    /// Sidebar shows the org tree (true) or sections (false).
    pub team_view: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self { theme: ThemePref::Dark, scale: 1.0, show_details: true, sidebar_width: 270.0, animate: true, team_view: true }
    }
}

/// Facts every bot gets (Grok Bot shares "a few personal facts" across all Bots).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AboutYou {
    pub name: String,
    /// IANA zone (e.g. `America/New_York`) or empty = this computer's zone.
    pub timezone: String,
    /// Free-form facts any bot saved with `remember_shared_fact`, or you typed.
    pub facts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BotBehaviour {
    /// Auto-review: when off, every approval Hermes raises is allowed without asking.
    pub auto_review: bool,
    /// The primary bot checks in on its own once a day at this local time ("" = off).
    pub checkin_time: String,
    /// After a handoff comes back, give the bot that asked a turn to act on the result.
    pub follow_up_handoffs: bool,
    /// Minutes before an unanswered handoff gets a nudge (0 = never).
    pub nudge_after_minutes: u32,
    /// Ask the model which bots should answer an unaddressed group message.
    pub model_routing: bool,
    /// Messages of history sent with each turn.
    pub history_messages: usize,
    /// Desktop notifications (per bot switch in details) through `notify-send`.
    pub desktop_notifications: bool,
    /// Handoffs follow the org chart (manager, reports, peers); otherwise anyone can message anyone.
    pub chain_of_command: bool,
}

impl Default for BotBehaviour {
    fn default() -> Self {
        Self {
            auto_review: true,
            checkin_time: "09:00".into(),
            follow_up_handoffs: true,
            nudge_after_minutes: 30,
            model_routing: true,
            history_messages: 40,
            desktop_notifications: true,
            chain_of_command: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub onboarded: bool,
    pub backend: BackendMode,
    pub container: ContainerSettings,
    pub local: LocalProcessSettings,
    pub existing: ExistingSettings,
    pub provider: ProviderSettings,
    /// Key for the managed gateway's API server (generated).
    pub hermes_key: String,
    /// Port + token of Crew's MCP bridge, which gives Hermes the team tools.
    pub bridge_port: u16,
    pub bridge_token: String,
    /// Host name the bots use to reach the bridge (empty = derived from backend).
    pub bridge_host: String,
    pub ui: UiSettings,
    pub about: AboutYou,
    pub behaviour: BotBehaviour,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            onboarded: false,
            backend: BackendMode::Container,
            container: ContainerSettings::default(),
            local: LocalProcessSettings::default(),
            existing: ExistingSettings::default(),
            provider: ProviderSettings::default(),
            hermes_key: String::new(),
            bridge_port: 18650,
            bridge_token: String::new(),
            bridge_host: String::new(),
            ui: UiSettings::default(),
            about: AboutYou::default(),
            behaviour: BotBehaviour::default(),
        }
    }
}

pub fn random_token() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

impl Config {
    /// Fill in generated secrets. Returns true if anything changed.
    pub fn ensure_secrets(&mut self) -> bool {
        let mut changed = false;
        if self.hermes_key.len() < 32 {
            self.hermes_key = random_token();
            changed = true;
        }
        if self.bridge_token.len() < 32 {
            self.bridge_token = random_token();
            changed = true;
        }
        changed
    }

    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(s) => match toml::from_str::<Config>(&s) {
                Ok(c) => Ok(c),
                Err(e) => {
                    // A settings file that doesn't parse shouldn't brick the app: keep it aside.
                    let aside = path.with_extension(format!("toml.broken-{}", chrono::Local::now().format("%Y%m%d%H%M%S")));
                    let _ = std::fs::rename(path, &aside);
                    eprintln!("crew: {} did not parse ({e}); moved to {}", path.display(), aside.display());
                    Ok(Config::default())
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let s = toml::to_string_pretty(self)?;
        write_private(path, s.as_bytes())
    }

    /// The URL of the Hermes API server for the selected backend.
    pub fn hermes_url(&self) -> String {
        match self.backend {
            BackendMode::Container => format!("http://127.0.0.1:{}", self.container.port),
            BackendMode::LocalProcess => format!("http://127.0.0.1:{}", self.local.port),
            BackendMode::Existing => self.existing.url.trim().trim_end_matches('/').trim_end_matches("/v1").to_string(),
        }
    }

    pub fn hermes_api_key(&self) -> String {
        match self.backend {
            BackendMode::Existing => self.existing.api_key.clone(),
            _ => self.hermes_key.clone(),
        }
    }

    /// The HERMES_HOME Crew can write profiles into, if any.
    pub fn hermes_home(&self, paths: &Paths) -> Option<PathBuf> {
        match self.backend {
            BackendMode::Container | BackendMode::LocalProcess => Some(paths.managed_hermes_home()),
            BackendMode::Existing => {
                let h = self.existing.hermes_home.trim();
                if h.is_empty() { None } else { Some(expand_path(h)) }
            }
        }
    }

    /// Whether Crew writes its provider into profiles it creates.
    pub fn writes_provider(&self) -> bool {
        self.provider.is_set() && (self.backend.is_managed() || self.existing.apply_provider)
    }

    /// The URL the bots (inside Hermes) use to reach Crew's MCP bridge.
    pub fn bridge_url_for_hermes(&self) -> String {
        let host = if !self.bridge_host.trim().is_empty() {
            self.bridge_host.trim().to_string()
        } else if self.backend == BackendMode::Container && self.container.network == NetworkMode::Bridge {
            "host.docker.internal".to_string()
        } else {
            "127.0.0.1".to_string()
        };
        format!("http://{host}:{}/mcp", self.bridge_port)
    }

    /// Bind address for the bridge: loopback unless the container is on a bridge network.
    pub fn bridge_bind(&self) -> String {
        if self.backend == BackendMode::Container && self.container.network == NetworkMode::Bridge {
            "0.0.0.0".into()
        } else {
            "127.0.0.1".into()
        }
    }

    pub fn timezone(&self) -> Option<chrono_tz::Tz> {
        let t = self.about.timezone.trim();
        if t.is_empty() { None } else { t.parse().ok() }
    }
}

/// Accept paths the way people paste them: quotes, `file://` URIs, `~`.
pub fn expand_path(s: &str) -> PathBuf {
    let mut s = s.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
    if let Some(rest) = s.strip_prefix("file://") {
        s = rest.replace("%20", " ");
    }
    if s == "~" {
        return dirs::home_dir().unwrap_or_default();
    }
    if let Some(rest) = s.strip_prefix("~/")
        && let Some(h) = dirs::home_dir()
    {
        return h.join(rest);
    }
    PathBuf::from(s)
}

/// Write a file readable only by the owner, atomically (temp file + fsync + rename).
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp-write");
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp).with_context(|| format!("writing {}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        let mut c = Config::default();
        assert!(c.ensure_secrets());
        assert!(!c.ensure_secrets());
        c.provider = ProviderSettings {
            label: "DeepInfra".into(),
            base_url: "https://api.deepinfra.com/v1/openai".into(),
            api_key: "k".into(),
            model: "m".into(),
        };
        c.save(&p).unwrap();
        let back = Config::load(&p).unwrap();
        assert_eq!(back.provider, c.provider);
        assert_eq!(back.hermes_key, c.hermes_key);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn broken_config_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        std::fs::write(&p, "this is = = not toml").unwrap();
        let c = Config::load(&p).unwrap();
        assert!(!c.onboarded);
        assert!(!p.exists());
        assert!(std::fs::read_dir(dir.path()).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains("broken")));
    }

    #[test]
    fn urls_per_backend() {
        let mut c = Config::default();
        assert_eq!(c.hermes_url(), "http://127.0.0.1:18642");
        assert_eq!(c.bridge_url_for_hermes(), "http://127.0.0.1:18650/mcp");
        c.container.network = NetworkMode::Bridge;
        assert_eq!(c.bridge_url_for_hermes(), "http://host.docker.internal:18650/mcp");
        assert_eq!(c.bridge_bind(), "0.0.0.0");
        c.backend = BackendMode::Existing;
        c.existing.url = "http://10.0.0.5:8642/v1/".into();
        assert_eq!(c.hermes_url(), "http://10.0.0.5:8642");
        assert_eq!(c.bridge_bind(), "127.0.0.1");
        let paths = Paths::under("/x".into());
        assert!(c.hermes_home(&paths).is_none());
        c.existing.hermes_home = "~/.hermes".into();
        assert!(c.hermes_home(&paths).unwrap().ends_with(".hermes"));
    }

    #[test]
    fn pasted_paths() {
        assert_eq!(expand_path("'/tmp/a b'"), PathBuf::from("/tmp/a b"));
        assert_eq!(expand_path("file:///tmp/a%20b"), PathBuf::from("/tmp/a b"));
    }
}
