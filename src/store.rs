//! Crew's own state in SQLite: the roster, chats (one DM per bot plus group chats), the
//! transcript shown in the app, handoffs between bots, routines and their run history, and
//! Auto-review rules. Hermes keeps its own sessions and memory per profile; this is the
//! "team" layer Hermes doesn't have.

use std::path::Path;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::avatar::Avatar;
use crate::org::Role;

pub type BotId = i64;
pub type ChatId = i64;
pub type MsgId = i64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bot {
    pub id: BotId,
    /// Hermes profile name (`[a-z0-9][a-z0-9_-]{0,63}`).
    pub slug: String,
    pub name: String,
    /// Shown under the name ("Chief of Staff", "Expenses").
    pub label: String,
    /// The bot's job: written to the profile's SOUL.md, used for routing.
    pub description: String,
    pub avatar: Avatar,
    pub primary: bool,
    pub pinned: bool,
    pub hidden: bool,
    pub section: String,
    pub notifications: bool,
    /// Optional model override for this bot's profile.
    pub model: String,
    /// Hermes profile to use instead of `slug` (existing gateways); "default" = shared profile.
    pub profile_override: String,
    pub sort: i64,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub created_at: DateTime<Utc>,
    /// Place in the hierarchy (the Chief of Staff is the primary bot).
    pub role: Role,
    /// Manager; `None` for the Chief (or a bot at the top of its own tree).
    pub reports_to: Option<BotId>,
}

impl Bot {
    pub fn profile(&self) -> &str {
        if self.profile_override.trim().is_empty() { &self.slug } else { self.profile_override.trim() }
    }
    /// First line of the job, for rosters and hover text.
    pub fn summary(&self) -> String {
        let first = self.description.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        let mut s: String = first.chars().take(140).collect();
        if first.chars().count() > 140 {
            s.push('…');
        }
        s
    }
    pub fn mention(&self) -> String {
        format!("@{}", self.slug)
    }
}

#[derive(Debug, Clone, Default)]
pub struct NewBot {
    pub name: String,
    pub label: String,
    pub description: String,
    pub avatar: Option<Avatar>,
    pub primary: bool,
    pub section: String,
    /// Defaults: Chief if primary, else Specialist.
    pub role: Option<Role>,
    /// Defaults to the Chief of Staff.
    pub reports_to: Option<BotId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatKind {
    Dm,
    Group,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chat {
    pub id: ChatId,
    pub kind: ChatKind,
    /// The bot for a DM.
    pub bot_id: Option<BotId>,
    pub title: String,
    pub unread: bool,
    pub pinned: bool,
    /// Bumped by "Reset conversation": a new Hermes session, same memory.
    pub epoch: i64,
    pub last_activity: DateTime<Utc>,
    pub members: Vec<BotId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    User,
    Bot(BotId),
    System,
}

impl Author {
    fn encode(self) -> (String, Option<BotId>) {
        match self {
            Author::User => ("user".into(), None),
            Author::Bot(id) => ("bot".into(), Some(id)),
            Author::System => ("system".into(), None),
        }
    }
    fn decode(kind: &str, bot: Option<BotId>) -> Self {
        match (kind, bot) {
            ("bot", Some(id)) => Author::Bot(id),
            ("user", _) => Author::User,
            _ => Author::System,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MsgKind {
    Text,
    /// One tool call the bot made (Hermes `tool.started`/`tool.completed`).
    Tool,
    /// An approval card.
    Approval,
    /// A bot handing work to another bot, or the answer coming back.
    Handoff,
    /// "Routine X started / finished".
    Routine,
    /// Small grey notes: errors, status, "Stopped".
    Notice,
    Error,
}

impl MsgKind {
    fn as_str(self) -> &'static str {
        match self {
            MsgKind::Text => "text",
            MsgKind::Tool => "tool",
            MsgKind::Approval => "approval",
            MsgKind::Handoff => "handoff",
            MsgKind::Routine => "routine",
            MsgKind::Notice => "notice",
            MsgKind::Error => "error",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "tool" => MsgKind::Tool,
            "approval" => MsgKind::Approval,
            "handoff" => MsgKind::Handoff,
            "routine" => MsgKind::Routine,
            "notice" => MsgKind::Notice,
            "error" => MsgKind::Error,
            _ => MsgKind::Text,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub id: MsgId,
    pub chat_id: ChatId,
    pub author: Author,
    pub kind: MsgKind,
    pub text: String,
    pub meta: serde_json::Value,
    pub ts: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffStatus {
    Open,
    Answered,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Handoff {
    pub id: i64,
    pub from_bot: BotId,
    pub to_bot: BotId,
    pub task: String,
    pub status: HandoffStatus,
    pub result: String,
    pub origin_chat: ChatId,
    pub nudges: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Routine {
    pub id: i64,
    pub bot_id: BotId,
    pub name: String,
    pub instruction: String,
    /// As typed ("weekdays at 8:30", "every 2 hours", "0 9 * * 1", "webhook").
    pub schedule: String,
    pub paused: bool,
    pub next_run: Option<DateTime<Utc>>,
    pub webhook_key: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoutineRun {
    pub id: i64,
    pub routine_id: i64,
    pub status: RunStatus,
    pub detail: String,
    pub trigger: String,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    Allow,
    AskFirst,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub id: i64,
    pub kind: RuleKind,
    pub text: String,
    pub created_at: DateTime<Utc>,
}

pub const MAX_RULES_PER_KIND: usize = 20;
pub const MAX_RULE_CHARS: usize = 1000;
pub const MAX_BOTS_AND_GROUPS: usize = 50;
pub const MAX_ROUTINES_PER_BOT: usize = 50;
pub const RUNS_KEPT: usize = 20;

pub struct Store {
    conn: Connection,
}

const SCHEMA: &str = r#"
PRAGMA journal_mode=WAL;
PRAGMA foreign_keys=ON;
CREATE TABLE IF NOT EXISTS bots (
  id INTEGER PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  label TEXT NOT NULL DEFAULT '',
  description TEXT NOT NULL DEFAULT '',
  avatar TEXT NOT NULL DEFAULT '{}',
  is_primary INTEGER NOT NULL DEFAULT 0,
  pinned INTEGER NOT NULL DEFAULT 0,
  hidden INTEGER NOT NULL DEFAULT 0,
  section TEXT NOT NULL DEFAULT '',
  notifications INTEGER NOT NULL DEFAULT 1,
  model TEXT NOT NULL DEFAULT '',
  profile_override TEXT NOT NULL DEFAULT '',
  sort INTEGER NOT NULL DEFAULT 0,
  tokens_in INTEGER NOT NULL DEFAULT 0,
  tokens_out INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  role TEXT NOT NULL DEFAULT 'specialist',
  reports_to INTEGER REFERENCES bots(id) ON DELETE SET NULL
);
CREATE TABLE IF NOT EXISTS chats (
  id INTEGER PRIMARY KEY,
  kind TEXT NOT NULL,
  bot_id INTEGER REFERENCES bots(id) ON DELETE CASCADE,
  title TEXT NOT NULL DEFAULT '',
  unread INTEGER NOT NULL DEFAULT 0,
  pinned INTEGER NOT NULL DEFAULT 0,
  epoch INTEGER NOT NULL DEFAULT 0,
  last_activity TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS chats_dm ON chats(bot_id) WHERE kind = 'dm';
CREATE TABLE IF NOT EXISTS members (
  chat_id INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  bot_id INTEGER NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  PRIMARY KEY (chat_id, bot_id)
);
CREATE TABLE IF NOT EXISTS messages (
  id INTEGER PRIMARY KEY,
  chat_id INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  author TEXT NOT NULL,
  author_bot INTEGER,
  kind TEXT NOT NULL,
  text TEXT NOT NULL,
  meta TEXT NOT NULL DEFAULT '{}',
  epoch INTEGER NOT NULL DEFAULT 0,
  ts TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS messages_chat ON messages(chat_id, id);
CREATE TABLE IF NOT EXISTS handoffs (
  id INTEGER PRIMARY KEY,
  from_bot INTEGER NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  to_bot INTEGER NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  task TEXT NOT NULL,
  status TEXT NOT NULL,
  result TEXT NOT NULL DEFAULT '',
  origin_chat INTEGER NOT NULL,
  nudges INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS routines (
  id INTEGER PRIMARY KEY,
  bot_id INTEGER NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  instruction TEXT NOT NULL,
  schedule TEXT NOT NULL,
  paused INTEGER NOT NULL DEFAULT 0,
  next_run TEXT,
  webhook_key TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS routine_runs (
  id INTEGER PRIMARY KEY,
  routine_id INTEGER NOT NULL REFERENCES routines(id) ON DELETE CASCADE,
  status TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT '',
  trigger TEXT NOT NULL DEFAULT '',
  started_at TEXT NOT NULL,
  finished_at TEXT
);
CREATE TABLE IF NOT EXISTS rules (
  id INTEGER PRIMARY KEY,
  kind TEXT NOT NULL,
  text TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS facts (
  id INTEGER PRIMARY KEY,
  text TEXT NOT NULL UNIQUE,
  source_bot INTEGER,
  created_at TEXT NOT NULL
);
"#;

fn ts(s: String) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(&s).map(|d| d.with_timezone(&Utc)).unwrap_or_else(|_| Utc::now())
}
fn now() -> String {
    Utc::now().to_rfc3339()
}

/// Turn a bot name into a Hermes profile id: lowercase ASCII letters/digits/`-`, ≤ 40 chars.
pub fn slugify(name: &str) -> String {
    let mut s = String::new();
    for c in name.trim().chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    let s = s.trim_end_matches('-').chars().take(40).collect::<String>();
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() || s == "default" { format!("bot-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]) } else { s }
}

pub fn valid_profile_id(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

const BOT_COLS: &str = "id, slug, name, label, description, avatar, is_primary, pinned, hidden, section, notifications, model, profile_override, sort, tokens_in, tokens_out, created_at, role, reports_to";

fn row_bot(r: &rusqlite::Row) -> rusqlite::Result<Bot> {
    let avatar: String = r.get(5)?;
    Ok(Bot {
        id: r.get(0)?,
        slug: r.get(1)?,
        name: r.get(2)?,
        label: r.get(3)?,
        description: r.get(4)?,
        avatar: serde_json::from_str(&avatar).unwrap_or_default(),
        primary: r.get::<_, i64>(6)? != 0,
        pinned: r.get::<_, i64>(7)? != 0,
        hidden: r.get::<_, i64>(8)? != 0,
        section: r.get(9)?,
        notifications: r.get::<_, i64>(10)? != 0,
        model: r.get(11)?,
        profile_override: r.get(12)?,
        sort: r.get(13)?,
        tokens_in: r.get(14)?,
        tokens_out: r.get(15)?,
        created_at: ts(r.get(16)?),
        role: Role::parse(&r.get::<_, String>(17)?),
        reports_to: r.get(18)?,
    })
}

fn row_msg(r: &rusqlite::Row) -> rusqlite::Result<Message> {
    let author: String = r.get(2)?;
    let meta: String = r.get(6)?;
    Ok(Message {
        id: r.get(0)?,
        chat_id: r.get(1)?,
        author: Author::decode(&author, r.get(3)?),
        kind: MsgKind::parse(&r.get::<_, String>(4)?),
        text: r.get(5)?,
        meta: serde_json::from_str(&meta).unwrap_or(serde_json::Value::Null),
        ts: ts(r.get(7)?),
    })
}

const MSG_COLS: &str = "id, chat_id, author, author_bot, kind, text, meta, ts";

fn handoff_status(s: &str) -> HandoffStatus {
    match s {
        "answered" => HandoffStatus::Answered,
        "failed" => HandoffStatus::Failed,
        _ => HandoffStatus::Open,
    }
}
fn handoff_status_str(s: HandoffStatus) -> &'static str {
    match s {
        HandoffStatus::Open => "open",
        HandoffStatus::Answered => "answered",
        HandoffStatus::Failed => "failed",
    }
}

fn row_handoff(r: &rusqlite::Row) -> rusqlite::Result<Handoff> {
    Ok(Handoff {
        id: r.get(0)?,
        from_bot: r.get(1)?,
        to_bot: r.get(2)?,
        task: r.get(3)?,
        status: handoff_status(&r.get::<_, String>(4)?),
        result: r.get(5)?,
        origin_chat: r.get(6)?,
        nudges: r.get(7)?,
        created_at: ts(r.get(8)?),
        updated_at: ts(r.get(9)?),
    })
}
const HANDOFF_COLS: &str = "id, from_bot, to_bot, task, status, result, origin_chat, nudges, created_at, updated_at";

fn row_routine(r: &rusqlite::Row) -> rusqlite::Result<Routine> {
    Ok(Routine {
        id: r.get(0)?,
        bot_id: r.get(1)?,
        name: r.get(2)?,
        instruction: r.get(3)?,
        schedule: r.get(4)?,
        paused: r.get::<_, i64>(5)? != 0,
        next_run: r.get::<_, Option<String>>(6)?.map(ts),
        webhook_key: r.get(7)?,
        created_at: ts(r.get(8)?),
    })
}
const ROUTINE_COLS: &str = "id, bot_id, name, instruction, schedule, paused, next_run, webhook_key, created_at";

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Self::init(conn)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        // Databases from Crew 0.1 predate the hierarchy columns: add them before the schema
        // (whose CREATE TABLE IF NOT EXISTS leaves existing tables alone).
        let has_bots =
            conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='bots'", [], |r| r.get::<_, i64>(0))? > 0;
        if has_bots {
            let cols: Vec<String> =
                conn.prepare("PRAGMA table_info(bots)")?.query_map([], |r| r.get::<_, String>(1))?.collect::<rusqlite::Result<_>>()?;
            if !cols.iter().any(|c| c == "role") {
                conn.execute_batch(
                    "ALTER TABLE bots ADD COLUMN role TEXT NOT NULL DEFAULT 'specialist';
                     ALTER TABLE bots ADD COLUMN reports_to INTEGER REFERENCES bots(id) ON DELETE SET NULL;
                     UPDATE bots SET role = 'chief' WHERE is_primary = 1;
                     UPDATE bots SET reports_to = (SELECT id FROM bots p WHERE p.is_primary = 1) WHERE is_primary = 0;",
                )?;
            }
        }
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    // ---------------------------------------------------------------- bots

    pub fn create_bot(&self, nb: NewBot) -> Result<Bot> {
        let name = nb.name.trim();
        if name.is_empty() {
            bail!("a bot needs a name");
        }
        let count: i64 =
            self.conn
                .query_row("SELECT (SELECT COUNT(*) FROM bots) + (SELECT COUNT(*) FROM chats WHERE kind='group')", [], |r| r.get(0))?;
        if count as usize >= MAX_BOTS_AND_GROUPS {
            bail!("you can have up to {MAX_BOTS_AND_GROUPS} bots and group chats combined");
        }
        let base = slugify(name);
        let mut slug = base.clone();
        let mut n = 2;
        while self.bot_by_slug(&slug)?.is_some() {
            slug = format!("{base}-{n}");
            n += 1;
        }
        let avatar = nb.avatar.unwrap_or_else(|| Avatar::for_name(name));
        let sort: i64 = self.conn.query_row("SELECT COALESCE(MAX(sort), 0) + 1 FROM bots", [], |r| r.get(0))?;
        let chief = self.primary_bot()?;
        let wants_chief = nb.primary || nb.role == Some(Role::Chief);
        let role = if wants_chief { Role::Chief } else { nb.role.unwrap_or_default() };
        let reports_to = if wants_chief { None } else { nb.reports_to.filter(|m| self.bot(*m).is_ok()).or(chief.as_ref().map(|c| c.id)) };
        self.conn.execute(
            "INSERT INTO bots (slug, name, label, description, avatar, is_primary, section, sort, created_at, role, reports_to) VALUES (?,?,?,?,?,0,?,?,?,?,?)",
            params![slug, name, nb.label.trim(), nb.description.trim(), serde_json::to_string(&avatar)?, nb.section, sort, now(), role.as_str(), reports_to],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute("INSERT INTO chats (kind, bot_id, title, last_activity) VALUES ('dm', ?, '', ?)", params![id, now()])?;
        if wants_chief {
            self.set_primary(id)?;
        }
        self.bot(id)
    }

    pub fn bot(&self, id: BotId) -> Result<Bot> {
        self.conn.query_row(&format!("SELECT {BOT_COLS} FROM bots WHERE id = ?"), [id], row_bot).with_context(|| format!("no bot #{id}"))
    }

    pub fn bot_by_slug(&self, slug: &str) -> Result<Option<Bot>> {
        Ok(self.conn.query_row(&format!("SELECT {BOT_COLS} FROM bots WHERE slug = ?"), [slug], row_bot).optional()?)
    }

    /// Find a bot by `@slug`, slug, or (case-insensitive) name.
    pub fn find_bot(&self, needle: &str) -> Result<Option<Bot>> {
        let n = needle.trim().trim_start_matches('@');
        if let Some(b) = self.bot_by_slug(&n.to_ascii_lowercase())? {
            return Ok(Some(b));
        }
        Ok(self.bots()?.into_iter().find(|b| b.name.eq_ignore_ascii_case(n) || slugify(&b.name) == slugify(n)))
    }

    pub fn bots(&self) -> Result<Vec<Bot>> {
        let mut st = self.conn.prepare(&format!("SELECT {BOT_COLS} FROM bots ORDER BY is_primary DESC, pinned DESC, sort"))?;
        let v = st.query_map([], row_bot)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    pub fn primary_bot(&self) -> Result<Option<Bot>> {
        Ok(self.conn.query_row(&format!("SELECT {BOT_COLS} FROM bots WHERE is_primary = 1"), [], row_bot).optional()?)
    }

    /// Make `id` the primary bot and Chief of Staff. The previous Chief becomes a Lead (if it has
    /// reports) or a Specialist reporting to the new Chief; bots without a manager report to it.
    pub fn set_primary(&self, id: BotId) -> Result<()> {
        self.bot(id)?;
        let old: Vec<BotId> = {
            let mut st = self.conn.prepare("SELECT id FROM bots WHERE (is_primary = 1 OR role = 'chief') AND id != ?")?;
            st.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for o in old {
            let has_reports: i64 =
                self.conn.query_row("SELECT COUNT(*) FROM bots WHERE reports_to = ? AND id != ?", params![o, id], |r| r.get(0))?;
            self.conn.execute(
                "UPDATE bots SET role = ?, reports_to = ? WHERE id = ?",
                params![if has_reports > 0 { "lead" } else { "specialist" }, id, o],
            )?;
        }
        self.conn.execute("UPDATE bots SET is_primary = (id = ?)", [id])?;
        self.conn.execute("UPDATE bots SET role = 'chief', reports_to = NULL WHERE id = ?", [id])?;
        self.conn.execute("UPDATE bots SET reports_to = ? WHERE reports_to IS NULL AND id != ?", params![id, id])?;
        Ok(())
    }

    pub fn update_bot(&self, b: &Bot) -> Result<()> {
        if b.name.trim().is_empty() {
            bail!("a bot needs a name");
        }
        self.conn.execute(
            "UPDATE bots SET name=?, label=?, description=?, avatar=?, pinned=?, hidden=?, section=?, notifications=?, model=?, profile_override=?, sort=?, role=?, reports_to=? WHERE id=?",
            params![
                b.name.trim(),
                b.label.trim(),
                b.description,
                serde_json::to_string(&b.avatar)?,
                b.pinned as i64,
                b.hidden as i64,
                b.section,
                b.notifications as i64,
                b.model.trim(),
                b.profile_override.trim(),
                b.sort,
                if b.role == Role::Chief && !b.primary { Role::Lead.as_str() } else { b.role.as_str() },
                if b.primary { None } else { b.reports_to.filter(|m| *m != b.id) },
                b.id
            ],
        )?;
        Ok(())
    }

    pub fn add_usage(&self, id: BotId, input: i64, output: i64) -> Result<()> {
        self.conn
            .execute("UPDATE bots SET tokens_in = tokens_in + ?, tokens_out = tokens_out + ? WHERE id = ?", params![input, output, id])?;
        Ok(())
    }

    /// Deletes the bot with its conversations, routines and handoffs.
    /// Small bits of app state that must survive a restart (e.g. the last check-in day).
    pub fn get_state(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM state WHERE key = ?", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_state(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO state (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn delete_bot(&self, id: BotId) -> Result<()> {
        // Its reports move up to its manager. Group chats lose the member; a group left with
        // fewer than two bots stays readable.
        let manager: Option<BotId> =
            self.conn.query_row("SELECT reports_to FROM bots WHERE id = ?", [id], |r| r.get(0)).optional()?.flatten();
        self.conn.execute("UPDATE bots SET reports_to = ? WHERE reports_to = ?", params![manager, id])?;
        self.conn.execute("DELETE FROM chats WHERE kind='dm' AND bot_id = ?", [id])?;
        self.conn.execute("DELETE FROM bots WHERE id = ?", [id])?;
        Ok(())
    }

    // ---------------------------------------------------------------- chats

    fn row_chat(&self, r: &rusqlite::Row) -> rusqlite::Result<Chat> {
        let kind: String = r.get(1)?;
        Ok(Chat {
            id: r.get(0)?,
            kind: if kind == "group" { ChatKind::Group } else { ChatKind::Dm },
            bot_id: r.get(2)?,
            title: r.get(3)?,
            unread: r.get::<_, i64>(4)? != 0,
            pinned: r.get::<_, i64>(5)? != 0,
            epoch: r.get(6)?,
            last_activity: ts(r.get(7)?),
            members: vec![],
        })
    }

    fn fill_members(&self, mut c: Chat) -> Result<Chat> {
        if c.kind == ChatKind::Group {
            let mut st = self.conn.prepare("SELECT bot_id FROM members WHERE chat_id = ? ORDER BY rowid")?;
            c.members = st.query_map([c.id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        } else if let Some(b) = c.bot_id {
            c.members = vec![b];
        }
        Ok(c)
    }

    pub fn chat(&self, id: ChatId) -> Result<Chat> {
        let c = self
            .conn
            .query_row("SELECT id, kind, bot_id, title, unread, pinned, epoch, last_activity FROM chats WHERE id = ?", [id], |r| {
                self.row_chat(r)
            })
            .with_context(|| format!("no chat #{id}"))?;
        self.fill_members(c)
    }

    pub fn dm_chat(&self, bot: BotId) -> Result<Chat> {
        let id: Option<ChatId> =
            self.conn.query_row("SELECT id FROM chats WHERE kind='dm' AND bot_id = ?", [bot], |r| r.get(0)).optional()?;
        match id {
            Some(id) => self.chat(id),
            None => {
                self.conn.execute("INSERT INTO chats (kind, bot_id, title, last_activity) VALUES ('dm', ?, '', ?)", params![bot, now()])?;
                self.chat(self.conn.last_insert_rowid())
            }
        }
    }

    pub fn create_group(&self, title: &str, members: &[BotId]) -> Result<Chat> {
        if !(2..=6).contains(&members.len()) {
            bail!("a group chat has two to six bots");
        }
        let count: i64 =
            self.conn
                .query_row("SELECT (SELECT COUNT(*) FROM bots) + (SELECT COUNT(*) FROM chats WHERE kind='group')", [], |r| r.get(0))?;
        if count as usize >= MAX_BOTS_AND_GROUPS {
            bail!("you can have up to {MAX_BOTS_AND_GROUPS} bots and group chats combined");
        }
        let title = if title.trim().is_empty() {
            let names: Vec<String> = members.iter().filter_map(|m| self.bot(*m).ok()).map(|b| b.name).collect();
            names.join(", ")
        } else {
            title.trim().to_string()
        };
        self.conn.execute("INSERT INTO chats (kind, title, last_activity) VALUES ('group', ?, ?)", params![title, now()])?;
        let id = self.conn.last_insert_rowid();
        for m in members {
            self.conn.execute("INSERT OR IGNORE INTO members (chat_id, bot_id) VALUES (?, ?)", params![id, m])?;
        }
        self.chat(id)
    }

    pub fn set_group_members(&self, chat: ChatId, members: &[BotId]) -> Result<()> {
        if !(2..=6).contains(&members.len()) {
            bail!("a group chat has two to six bots");
        }
        self.conn.execute("DELETE FROM members WHERE chat_id = ?", [chat])?;
        for m in members {
            self.conn.execute("INSERT OR IGNORE INTO members (chat_id, bot_id) VALUES (?, ?)", params![chat, m])?;
        }
        Ok(())
    }

    pub fn rename_chat(&self, chat: ChatId, title: &str) -> Result<()> {
        self.conn.execute("UPDATE chats SET title = ? WHERE id = ?", params![title.trim(), chat])?;
        Ok(())
    }

    pub fn delete_chat(&self, chat: ChatId) -> Result<()> {
        self.conn.execute("DELETE FROM chats WHERE id = ? AND kind = 'group'", [chat])?;
        Ok(())
    }

    pub fn groups(&self) -> Result<Vec<Chat>> {
        let ids: Vec<ChatId> = {
            let mut st = self.conn.prepare("SELECT id FROM chats WHERE kind='group' ORDER BY pinned DESC, last_activity DESC")?;
            st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?
        };
        ids.into_iter().map(|id| self.chat(id)).collect()
    }

    pub fn set_unread(&self, chat: ChatId, unread: bool) -> Result<()> {
        self.conn.execute("UPDATE chats SET unread = ? WHERE id = ?", params![unread as i64, chat])?;
        Ok(())
    }

    pub fn set_chat_pinned(&self, chat: ChatId, pinned: bool) -> Result<()> {
        self.conn.execute("UPDATE chats SET pinned = ? WHERE id = ?", params![pinned as i64, chat])?;
        Ok(())
    }

    /// Start a fresh conversation (new Hermes session). Messages stay, but history sent to the
    /// model starts after this point. Memory, routines and settings are kept.
    pub fn reset_chat(&self, chat: ChatId) -> Result<i64> {
        self.conn.execute("UPDATE chats SET epoch = epoch + 1 WHERE id = ?", [chat])?;
        Ok(self.conn.query_row("SELECT epoch FROM chats WHERE id = ?", [chat], |r| r.get(0))?)
    }

    // ---------------------------------------------------------------- messages

    pub fn add_message(&self, chat: ChatId, author: Author, kind: MsgKind, text: &str, meta: serde_json::Value) -> Result<Message> {
        let (a, ab) = author.encode();
        let epoch: i64 = self
            .conn
            .query_row("SELECT epoch FROM chats WHERE id = ?", [chat], |r| r.get(0))
            .with_context(|| format!("no chat #{chat}"))?;
        self.conn.execute(
            "INSERT INTO messages (chat_id, author, author_bot, kind, text, meta, epoch, ts) VALUES (?,?,?,?,?,?,?,?)",
            params![chat, a, ab, kind.as_str(), text, meta.to_string(), epoch, now()],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute("UPDATE chats SET last_activity = ? WHERE id = ?", params![now(), chat])?;
        self.message(id)
    }

    pub fn message(&self, id: MsgId) -> Result<Message> {
        Ok(self.conn.query_row(&format!("SELECT {MSG_COLS} FROM messages WHERE id = ?"), [id], row_msg)?)
    }

    pub fn update_message(&self, id: MsgId, text: &str, meta: &serde_json::Value) -> Result<()> {
        self.conn.execute("UPDATE messages SET text = ?, meta = ? WHERE id = ?", params![text, meta.to_string(), id])?;
        Ok(())
    }

    pub fn delete_message(&self, id: MsgId) -> Result<()> {
        self.conn.execute("DELETE FROM messages WHERE id = ?", [id])?;
        Ok(())
    }

    pub fn messages(&self, chat: ChatId, limit: usize) -> Result<Vec<Message>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {MSG_COLS} FROM (SELECT * FROM messages WHERE chat_id = ? ORDER BY id DESC LIMIT ?) ORDER BY id"))?;
        let v = st.query_map(params![chat, limit as i64], row_msg)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    /// Messages of the chat's current epoch (what the model should see), oldest first.
    pub fn history(&self, chat: ChatId, limit: usize) -> Result<Vec<Message>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {MSG_COLS} FROM (SELECT m.* FROM messages m JOIN chats c ON c.id = m.chat_id WHERE m.chat_id = ? AND m.epoch = c.epoch ORDER BY m.id DESC LIMIT ?) ORDER BY id"
        ))?;
        let v = st.query_map(params![chat, limit as i64], row_msg)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    pub fn last_message(&self, chat: ChatId) -> Result<Option<Message>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {MSG_COLS} FROM messages WHERE chat_id = ? AND kind IN ('text','handoff','routine','approval') ORDER BY id DESC LIMIT 1"), [chat], row_msg)
            .optional()?)
    }

    /// Full-text-ish search across all chats (case-insensitive substring), newest first.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Message>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(vec![]);
        }
        let pat = format!("%{}%", q.replace('%', "\\%").replace('_', "\\_"));
        let mut st = self.conn.prepare(&format!("SELECT {MSG_COLS} FROM messages WHERE text LIKE ? ESCAPE '\\' AND kind IN ('text','handoff','routine') ORDER BY id DESC LIMIT ?"))?;
        let v = st.query_map(params![pat, limit as i64], row_msg)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    /// Approval cards still waiting in a chat.
    pub fn pending_approvals(&self, chat: Option<ChatId>) -> Result<Vec<Message>> {
        let sql = format!(
            "SELECT {MSG_COLS} FROM messages WHERE kind = 'approval' AND json_extract(meta, '$.status') = 'pending' {} ORDER BY id",
            if chat.is_some() { "AND chat_id = ?" } else { "" }
        );
        let mut st = self.conn.prepare(&sql)?;
        let v = match chat {
            Some(c) => st.query_map([c], row_msg)?.collect::<rusqlite::Result<Vec<_>>>()?,
            None => st.query_map([], row_msg)?.collect::<rusqlite::Result<Vec<_>>>()?,
        };
        Ok(v)
    }

    // ---------------------------------------------------------------- handoffs

    pub fn create_handoff(&self, from: BotId, to: BotId, task: &str, origin_chat: ChatId) -> Result<Handoff> {
        self.conn.execute(
            "INSERT INTO handoffs (from_bot, to_bot, task, status, origin_chat, created_at, updated_at) VALUES (?,?,?,'open',?,?,?)",
            params![from, to, task, origin_chat, now(), now()],
        )?;
        self.handoff(self.conn.last_insert_rowid())
    }

    pub fn handoff(&self, id: i64) -> Result<Handoff> {
        Ok(self.conn.query_row(&format!("SELECT {HANDOFF_COLS} FROM handoffs WHERE id = ?"), [id], row_handoff)?)
    }

    pub fn finish_handoff(&self, id: i64, status: HandoffStatus, result: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE handoffs SET status = ?, result = ?, updated_at = ? WHERE id = ?",
            params![handoff_status_str(status), result, now(), id],
        )?;
        Ok(())
    }

    pub fn nudge_handoff(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE handoffs SET nudges = nudges + 1, updated_at = ? WHERE id = ?", params![now(), id])?;
        Ok(())
    }

    pub fn handoffs(&self, only_open: bool) -> Result<Vec<Handoff>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {HANDOFF_COLS} FROM handoffs {} ORDER BY id DESC LIMIT 200",
            if only_open { "WHERE status = 'open'" } else { "" }
        ))?;
        let v = st.query_map([], row_handoff)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    // ---------------------------------------------------------------- routines

    pub fn create_routine(
        &self,
        bot: BotId,
        name: &str,
        instruction: &str,
        schedule: &str,
        next_run: Option<DateTime<Utc>>,
    ) -> Result<Routine> {
        let n: i64 = self.conn.query_row("SELECT COUNT(*) FROM routines WHERE bot_id = ?", [bot], |r| r.get(0))?;
        if n as usize >= MAX_ROUTINES_PER_BOT {
            bail!("a bot can own up to {MAX_ROUTINES_PER_BOT} routines");
        }
        if name.trim().is_empty() {
            bail!("a routine needs a name");
        }
        self.conn.execute(
            "INSERT INTO routines (bot_id, name, instruction, schedule, next_run, webhook_key, created_at) VALUES (?,?,?,?,?,?,?)",
            params![
                bot,
                name.trim(),
                instruction.trim(),
                schedule.trim(),
                next_run.map(|t| t.to_rfc3339()),
                crate::config::random_token(),
                now()
            ],
        )?;
        self.routine(self.conn.last_insert_rowid())
    }

    pub fn routine(&self, id: i64) -> Result<Routine> {
        self.conn
            .query_row(&format!("SELECT {ROUTINE_COLS} FROM routines WHERE id = ?"), [id], row_routine)
            .with_context(|| format!("no routine #{id}"))
    }

    pub fn routines(&self, bot: Option<BotId>) -> Result<Vec<Routine>> {
        let sql = format!("SELECT {ROUTINE_COLS} FROM routines {} ORDER BY id", if bot.is_some() { "WHERE bot_id = ?" } else { "" });
        let mut st = self.conn.prepare(&sql)?;
        let v = match bot {
            Some(b) => st.query_map([b], row_routine)?.collect::<rusqlite::Result<Vec<_>>>()?,
            None => st.query_map([], row_routine)?.collect::<rusqlite::Result<Vec<_>>>()?,
        };
        Ok(v)
    }

    pub fn update_routine(&self, r: &Routine) -> Result<()> {
        self.conn.execute(
            "UPDATE routines SET name=?, instruction=?, schedule=?, paused=?, next_run=? WHERE id=?",
            params![r.name, r.instruction, r.schedule, r.paused as i64, r.next_run.map(|t| t.to_rfc3339()), r.id],
        )?;
        Ok(())
    }

    pub fn delete_routine(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM routines WHERE id = ?", [id])?;
        Ok(())
    }

    pub fn start_routine_run(&self, routine: i64, trigger: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO routine_runs (routine_id, status, trigger, started_at) VALUES (?, 'running', ?, ?)",
            params![routine, trigger, now()],
        )?;
        let id = self.conn.last_insert_rowid();
        // Keep the most recent RUNS_KEPT records.
        self.conn.execute(
            "DELETE FROM routine_runs WHERE routine_id = ? AND id NOT IN (SELECT id FROM routine_runs WHERE routine_id = ? ORDER BY id DESC LIMIT ?)",
            params![routine, routine, RUNS_KEPT as i64],
        )?;
        Ok(id)
    }

    pub fn finish_routine_run(&self, run: i64, status: RunStatus, detail: &str) -> Result<()> {
        let s = match status {
            RunStatus::Running => "running",
            RunStatus::Succeeded => "succeeded",
            RunStatus::Failed => "failed",
        };
        self.conn
            .execute("UPDATE routine_runs SET status = ?, detail = ?, finished_at = ? WHERE id = ?", params![s, detail, now(), run])?;
        Ok(())
    }

    pub fn routine_runs(&self, routine: i64) -> Result<Vec<RoutineRun>> {
        let mut st = self.conn.prepare("SELECT id, routine_id, status, detail, trigger, started_at, finished_at FROM routine_runs WHERE routine_id = ? ORDER BY id DESC")?;
        let v = st
            .query_map([routine], |r| {
                let s: String = r.get(2)?;
                Ok(RoutineRun {
                    id: r.get(0)?,
                    routine_id: r.get(1)?,
                    status: match s.as_str() {
                        "succeeded" => RunStatus::Succeeded,
                        "failed" => RunStatus::Failed,
                        _ => RunStatus::Running,
                    },
                    detail: r.get(3)?,
                    trigger: r.get(4)?,
                    started_at: ts(r.get(5)?),
                    finished_at: r.get::<_, Option<String>>(6)?.map(ts),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    /// Runs started in the last hour, across all routines and for one routine.
    pub fn runs_last_hour(&self, routine: Option<i64>) -> Result<usize> {
        let since = (Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
        let n: i64 = match routine {
            Some(r) => self.conn.query_row(
                "SELECT COUNT(*) FROM routine_runs WHERE routine_id = ? AND started_at > ?",
                params![r, since],
                |r| r.get(0),
            )?,
            None => self.conn.query_row("SELECT COUNT(*) FROM routine_runs WHERE started_at > ?", [since], |r| r.get(0))?,
        };
        Ok(n as usize)
    }

    // ---------------------------------------------------------------- rules

    pub fn rules(&self) -> Result<Vec<Rule>> {
        let mut st = self.conn.prepare("SELECT id, kind, text, created_at FROM rules ORDER BY id")?;
        let v = st
            .query_map([], |r| {
                let k: String = r.get(1)?;
                Ok(Rule {
                    id: r.get(0)?,
                    kind: if k == "allow" { RuleKind::Allow } else { RuleKind::AskFirst },
                    text: r.get(2)?,
                    created_at: ts(r.get(3)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    /// Add a rule. Allow rules beyond the limit replace the oldest one (as "Always allow" does);
    /// Ask-first rules beyond the limit are refused.
    pub fn add_rule(&self, kind: RuleKind, text: &str) -> Result<Rule> {
        let text = text.trim();
        if text.is_empty() {
            bail!("describe the action the rule is about");
        }
        if text.chars().count() > MAX_RULE_CHARS {
            bail!("rules are limited to {MAX_RULE_CHARS} characters");
        }
        let k = if kind == RuleKind::Allow { "allow" } else { "ask" };
        let existing: Vec<Rule> = self.rules()?.into_iter().filter(|r| r.kind == kind).collect();
        if let Some(dup) = existing.iter().find(|r| r.text.eq_ignore_ascii_case(text)) {
            return Ok(dup.clone());
        }
        if existing.len() >= MAX_RULES_PER_KIND {
            if kind == RuleKind::Allow {
                self.conn.execute("DELETE FROM rules WHERE id = ?", [existing[0].id])?;
            } else {
                bail!("you can have up to {MAX_RULES_PER_KIND} Ask first rules");
            }
        }
        self.conn.execute("INSERT INTO rules (kind, text, created_at) VALUES (?,?,?)", params![k, text, now()])?;
        let id = self.conn.last_insert_rowid();
        Ok(self.rules()?.into_iter().find(|r| r.id == id).expect("just inserted"))
    }

    pub fn update_rule(&self, id: i64, kind: RuleKind, text: &str) -> Result<()> {
        if text.trim().is_empty() || text.chars().count() > MAX_RULE_CHARS {
            bail!("a rule needs 1–{MAX_RULE_CHARS} characters");
        }
        self.conn.execute(
            "UPDATE rules SET kind = ?, text = ? WHERE id = ?",
            params![if kind == RuleKind::Allow { "allow" } else { "ask" }, text.trim(), id],
        )?;
        Ok(())
    }

    pub fn delete_rule(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM rules WHERE id = ?", [id])?;
        Ok(())
    }

    // ---------------------------------------------------------------- shared facts

    pub fn add_fact(&self, text: &str, source: Option<BotId>) -> Result<bool> {
        let t = text.trim();
        if t.is_empty() {
            return Ok(false);
        }
        let n =
            self.conn.execute("INSERT OR IGNORE INTO facts (text, source_bot, created_at) VALUES (?,?,?)", params![t, source, now()])?;
        Ok(n > 0)
    }

    pub fn facts(&self) -> Result<Vec<(i64, String)>> {
        let mut st = self.conn.prepare("SELECT id, text FROM facts ORDER BY id")?;
        let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    pub fn delete_fact(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM facts WHERE id = ?", [id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bot(s: &Store, name: &str) -> Bot {
        s.create_bot(NewBot { name: name.into(), label: "L".into(), description: "Does things.\nMore.".into(), ..Default::default() })
            .unwrap()
    }

    #[test]
    fn slugs_are_valid_profile_ids() {
        for n in ["Chief of Staff", "Expenses Bot!", "ÜBER bot", "  ", "default", "a/b\\c", "x".repeat(90).as_str()] {
            let s = slugify(n);
            assert!(valid_profile_id(&s), "{n:?} -> {s:?}");
            assert_ne!(s, "default");
        }
        assert_eq!(slugify("Chief of Staff"), "chief-of-staff");
    }

    #[test]
    fn bots_get_unique_slugs_and_a_dm() {
        let s = Store::in_memory().unwrap();
        let a = bot(&s, "Ops");
        let b = bot(&s, "ops");
        assert_eq!(a.slug, "ops");
        assert_eq!(b.slug, "ops-2");
        assert_eq!(s.dm_chat(a.id).unwrap().members, vec![a.id]);
        assert_eq!(s.find_bot("@ops-2").unwrap().unwrap().id, b.id);
        assert_eq!(s.find_bot("OPS").unwrap().unwrap().id, a.id);
        assert_eq!(a.summary(), "Does things.");
    }

    #[test]
    fn one_primary_at_a_time() {
        let s = Store::in_memory().unwrap();
        let a = s.create_bot(NewBot { name: "A".into(), primary: true, ..Default::default() }).unwrap();
        let b = s.create_bot(NewBot { name: "B".into(), primary: true, ..Default::default() }).unwrap();
        assert_eq!(s.primary_bot().unwrap().unwrap().id, b.id);
        s.set_primary(a.id).unwrap();
        assert_eq!(s.primary_bot().unwrap().unwrap().id, a.id);
        assert!(!s.bot(b.id).unwrap().primary);
    }

    #[test]
    fn hierarchy_defaults_primary_transfer_and_delete() {
        let s = Store::in_memory().unwrap();
        let a = s.create_bot(NewBot { name: "A".into(), ..Default::default() }).unwrap();
        assert_eq!((a.role, a.reports_to), (Role::Specialist, None), "no chief yet");
        let chief = s.create_bot(NewBot { name: "Chief".into(), primary: true, ..Default::default() }).unwrap();
        assert_eq!((chief.role, chief.reports_to), (Role::Chief, None));
        assert_eq!(s.bot(a.id).unwrap().reports_to, Some(chief.id), "orphans join the new chief");
        let lead = s.create_bot(NewBot { name: "Lead".into(), role: Some(Role::Lead), ..Default::default() }).unwrap();
        let spec = s.create_bot(NewBot { name: "Spec".into(), reports_to: Some(lead.id), ..Default::default() }).unwrap();
        assert_eq!(lead.reports_to, Some(chief.id));
        assert_eq!(spec.reports_to, Some(lead.id));
        // Promote the lead: the old chief (with reports) becomes a lead under it.
        s.set_primary(lead.id).unwrap();
        let (l, c) = (s.bot(lead.id).unwrap(), s.bot(chief.id).unwrap());
        assert_eq!((l.role, l.reports_to, l.primary), (Role::Chief, None, true));
        assert_eq!((c.role, c.reports_to, c.primary), (Role::Lead, Some(lead.id), false));
        // Deleting a manager moves its reports up.
        s.delete_bot(chief.id).unwrap();
        assert_eq!(s.bot(a.id).unwrap().reports_to, Some(lead.id));
        // A non-primary bot can't claim the chief role through update.
        let mut x = s.bot(spec.id).unwrap();
        x.role = Role::Chief;
        s.update_bot(&x).unwrap();
        assert_eq!(s.bot(spec.id).unwrap().role, Role::Lead);
    }

    #[test]
    fn migrates_a_crew_0_1_database() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("crew.db");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(
                "CREATE TABLE bots (id INTEGER PRIMARY KEY, slug TEXT NOT NULL UNIQUE, name TEXT NOT NULL, label TEXT NOT NULL DEFAULT '', description TEXT NOT NULL DEFAULT '', avatar TEXT NOT NULL DEFAULT '{}', is_primary INTEGER NOT NULL DEFAULT 0, pinned INTEGER NOT NULL DEFAULT 0, hidden INTEGER NOT NULL DEFAULT 0, section TEXT NOT NULL DEFAULT '', notifications INTEGER NOT NULL DEFAULT 1, model TEXT NOT NULL DEFAULT '', profile_override TEXT NOT NULL DEFAULT '', sort INTEGER NOT NULL DEFAULT 0, tokens_in INTEGER NOT NULL DEFAULT 0, tokens_out INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL);
                 INSERT INTO bots (slug, name, avatar, is_primary, created_at) VALUES ('chief', 'Chief', '{\"shape\":\"star\",\"color\":1,\"face\":true,\"image\":null}', 1, '2026-11-30T00:00:00Z'), ('ops', 'Ops', '{}', 0, '2026-11-30T00:00:00Z');",
            )
            .unwrap();
        }
        let s = Store::open(&p).unwrap();
        let bots = s.bots().unwrap();
        assert_eq!(bots[0].role, Role::Chief);
        assert_eq!(bots[1].reports_to, Some(bots[0].id));
        assert_eq!(bots[0].avatar.shape, crate::avatar::Shape::Star, "old avatars still parse");
        assert!(s.create_bot(NewBot { name: "New".into(), ..Default::default() }).is_ok());
    }

    #[test]
    fn groups_need_two_to_six() {
        let s = Store::in_memory().unwrap();
        let ids: Vec<_> = (0..7).map(|i| bot(&s, &format!("b{i}")).id).collect();
        assert!(s.create_group("x", &ids[..1]).is_err());
        assert!(s.create_group("x", &ids).is_err());
        let g = s.create_group("", &ids[..3]).unwrap();
        assert_eq!(g.members.len(), 3);
        assert_eq!(g.title, "b0, b1, b2");
    }

    #[test]
    fn history_respects_reset() {
        let s = Store::in_memory().unwrap();
        let a = bot(&s, "A");
        let c = s.dm_chat(a.id).unwrap();
        s.add_message(c.id, Author::User, MsgKind::Text, "old", json!({})).unwrap();
        s.reset_chat(c.id).unwrap();
        s.add_message(c.id, Author::User, MsgKind::Text, "new", json!({})).unwrap();
        let h = s.history(c.id, 50).unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].text, "new");
        assert_eq!(s.messages(c.id, 50).unwrap().len(), 2);
        assert_eq!(s.search("OLD", 10).unwrap().len(), 1);
    }

    #[test]
    fn pending_approvals_query() {
        let s = Store::in_memory().unwrap();
        let a = bot(&s, "A");
        let c = s.dm_chat(a.id).unwrap();
        let m = s.add_message(c.id, Author::Bot(a.id), MsgKind::Approval, "rm -rf x", json!({"status": "pending"})).unwrap();
        assert_eq!(s.pending_approvals(Some(c.id)).unwrap().len(), 1);
        s.update_message(m.id, "rm -rf x", &json!({"status": "allowed"})).unwrap();
        assert!(s.pending_approvals(None).unwrap().is_empty());
    }

    #[test]
    fn rule_limits() {
        let s = Store::in_memory().unwrap();
        for i in 0..MAX_RULES_PER_KIND {
            s.add_rule(RuleKind::Allow, &format!("allow {i}")).unwrap();
            s.add_rule(RuleKind::AskFirst, &format!("ask {i}")).unwrap();
        }
        // The 21st allow rule replaces the oldest; the 21st ask rule is refused.
        s.add_rule(RuleKind::Allow, "allow new").unwrap();
        let allows: Vec<_> = s.rules().unwrap().into_iter().filter(|r| r.kind == RuleKind::Allow).collect();
        assert_eq!(allows.len(), MAX_RULES_PER_KIND);
        assert!(!allows.iter().any(|r| r.text == "allow 0"));
        assert!(s.add_rule(RuleKind::AskFirst, "ask new").is_err());
        assert!(s.add_rule(RuleKind::Allow, &"x".repeat(1001)).is_err());
        // Duplicates are not added twice.
        let n = s.rules().unwrap().len();
        s.add_rule(RuleKind::Allow, "ALLOW NEW").unwrap();
        assert_eq!(s.rules().unwrap().len(), n);
    }

    #[test]
    fn routine_runs_are_capped() {
        let s = Store::in_memory().unwrap();
        let a = bot(&s, "A");
        let r = s.create_routine(a.id, "brief", "do it", "every 5 minutes", None).unwrap();
        for _ in 0..25 {
            let id = s.start_routine_run(r.id, "schedule").unwrap();
            s.finish_routine_run(id, RunStatus::Succeeded, "ok").unwrap();
        }
        assert_eq!(s.routine_runs(r.id).unwrap().len(), RUNS_KEPT);
        assert!(s.runs_last_hour(None).unwrap() >= RUNS_KEPT);
        assert_eq!(r.webhook_key.len(), 64);
    }

    #[test]
    fn deleting_a_bot_removes_its_things() {
        let s = Store::in_memory().unwrap();
        let a = bot(&s, "A");
        let b = bot(&s, "B");
        let c = s.dm_chat(a.id).unwrap();
        s.create_routine(a.id, "r", "i", "daily at 9", None).unwrap();
        s.create_handoff(a.id, b.id, "t", c.id).unwrap();
        s.delete_bot(a.id).unwrap();
        assert!(s.routines(None).unwrap().is_empty());
        assert!(s.handoffs(false).unwrap().is_empty());
        assert!(s.chat(c.id).is_err());
    }

    #[test]
    fn facts_dedupe() {
        let s = Store::in_memory().unwrap();
        assert!(s.add_fact("Lives in Boston", None).unwrap());
        assert!(!s.add_fact("Lives in Boston", None).unwrap());
        assert_eq!(s.facts().unwrap().len(), 1);
    }
}
