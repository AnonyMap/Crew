# Crew

A Grok-Bot-style team of always-on AI teammates, built on **Hermes Agent**. One AppImage, written in Rust.

Each bot is a named, animated teammate with one job, its own memory and its own chat. The team has an org
chart: a **Chief of Staff** at the top, **Leads** who run an area, and **Specialists** who do the work.
Bots hand work along the chain of command, escalate what's above them, talk in group chats, run routines
on a schedule or a webhook, and come back to you only for approvals and judgment calls.

```bash
chmod +x Crew-0.3.2-x86_64.AppImage
./Crew-0.3.2-x86_64.AppImage                        # desktop app (first run walks you through setup)
./Crew-0.3.2-x86_64.AppImage send chief "Plan my week"   # terminal
```

**Linux:** needs glibc 2.31+ (Ubuntu 20.04, Debian 11, Fedora 32 and later). Without FUSE, run it with
`--appimage-extract-and-run`.

**macOS** (11 Big Sur or later, Apple silicon and Intel): open `Crew-<version>-macos-universal.dmg` and drag
Crew to Applications. Release builds are ad-hoc signed unless the repository has a Developer ID set up, so
the first launch needs right-click › Open (or `xattr -dr com.apple.quarantine /Applications/Crew.app`).
The terminal commands work from the app bundle: `/Applications/Crew.app/Contents/MacOS/crew send chief "…"`.
In the container backend Crew uses bridge networking on macOS (Docker Desktop runs containers in a VM).

Downloads are on the [releases page](https://github.com/AnonyMap/Crew/releases). Hermes runs in Docker/Podman (no install), from a local `hermes` install,
or anywhere you already run it.

## How it uses Hermes (the unusual part)

Hermes is normally one agent you talk to. Grok Bot is a *team*. Crew gets there without patching Hermes:

| Grok Bot | Crew on Hermes |
|---|---|
| A Bot with a name, label, picture and job | A **Hermes profile** per bot (`profiles/<slug>/`): `SOUL.md` = its job, `profile.yaml` description, its own memory, skills and sessions. Crew keeps name, label and avatar |
| Many bots, one app | One gateway serves every profile with `gateway.multiplex_profiles` at `/p/<profile>/v1/…`. Profiles are just folders, so new bots work without restarting Hermes |
| Messaging a bot; watching it work | Hermes **Runs API** (`/v1/runs` + SSE events): live text, tool activity, approvals, stop. Crew sends its transcript as `conversation_history`, a stable `session_id` per conversation, `X-Hermes-Session-Key` per bot, and the team context as `instructions` (layered on top of SOUL.md, memory and skills) |
| Bots message each other, hand off work, create routines and bots | **Crew's MCP bridge**: an MCP server Hermes loads as `mcp_servers.crew`, giving every bot `message_bot`, `ask_bot`, `list_bots`, `notify_user`, `remember_shared_fact`, `create/update/delete/list_routine` and `create_bot`. Hermes 0.19 loads MCP servers once from the root config and shares one connection across profiles, so the bridge works out which bot is calling from the run that just reported starting that tool. Fallback without the bridge: a line `HANDOFF @bot: task` |
| Approval cards, Allow once / Always allow / Deny, Auto-review and custom rules | Hermes approvals (`approval.request` events, `/v1/runs/{id}/approval`); Auto-review on = Hermes `approvals.mode: smart` (model-reviewed), off = `off`. Crew's rules answer what they cover (Ask first wins), "Always allow" saves a narrow rule instead of granting Hermes a permanent pattern |
| Bots on a team with roles | Crew's org chart (Chief of Staff, Lead, Specialist; who reports to whom) goes into each bot's `SOUL.md` and per-turn instructions, and the bridge enforces it: `message_bot`/`ask_bot` reach your manager, your reports and teammates under the same manager (Leads reach their whole team, the Chief anyone); anything else is refused with who to ask. `escalate` sends a decision up to the manager (the Chief escalates to you) and the answer comes back; `set_reporting` lets the Chief (or a Lead, within its team) reorganise |
| Cute animated bots | Crew's characters animate from what Hermes reports (thinking, running a tool, waiting on you, done, failed, asleep), following Hermes's own pet states. A bot can also **be** a Hermes pet: Crew renders its character as a petdex spritesheet into the bot's profile (`pets/crew-<slug>/`, `display.pet`), so it animates in Hermes's CLI/TUI too; petdex pets you have in Hermes can be imported and used as bot pictures |
| Hermes's own features, per bot | A **Tools** tab writes them into the bot's profile, where Hermes reads them: **toolsets** (`platform_toolsets.api_server`, live from `/v1/toolsets`; Crew's team tools stay on), **thinking level** (`agent.reasoning_effort`), **skills** (write, switch off, copy to a teammate), **connections** (the bot's own MCP servers, URL or command), and **channels** (a Telegram, Discord or Slack bot served by the same gateway, with an allow-list). The Library shows Hermes's **sessions** (including channel chats, with transcripts and estimated cost); Details shows jobs the bot put in Hermes's **cron**. The chat shows the model's **reasoning** and **sub-agents**, takes **files** (copied into the shared workspace) and, on Hermes 0.21, can **steer** a running task |
| A shared cloud computer | All profiles share one working directory (`/workspace` in the container) |
| Memory per bot, a few facts shared by all | Hermes `MEMORY.md`/`USER.md` per profile (view, add, forget in the Memory tab) + Crew's shared facts sent to every bot |

## Features

* **Team and hierarchy**: the roster shows bots under their managers (fold a team away) or in your own
  sections; an **Org chart** view with every bot animated, click to open, drag a bot onto its new manager,
  right-click for its role. Role and Reports-to in the details pane and the New bot dialog; making a bot
  Chief of Staff makes it the primary bot and the old Chief a Lead. Chain of command can be switched off.
* **Animated characters**, squishy and bouncy: bodies are jelly (squash and stretch anchored at the base,
  a spreading bottom, wobbles that ring after every landing), jumps have a crouch before and a jiggle after,
  and state changes blend with a little boing. Each bot has a personality from its seed: how bouncy and
  jiggly it is, its pace, its eyes and resting mouth (smile, `:3` or "o"), and two favourite idle quirks
  (a hop, a wiggle, looking around, a big stretch and yawn, or a wet-dog shake). They watch your pointer,
  perk up when you hover, squish with `> <` eyes when you click them, and dangle when you drag them in the
  org chart. Working bots hop with determined brows and kick up dust; thinkers raise an eyebrow; waiting bots
  bounce on their toes; celebrations throw confetti. Preview each animation in the Picture dialog; turn
  animation off in Settings. Pictures can be a character, a Hermes (petdex) pet, or an uploaded image.

  ![Crew's characters](docs/characters.gif)
* **Roster**: primary bot (★), pinned bots, sections, hidden bots, live status lines ("Working · terminal",
  "1 waiting on your approval", unread), right-click menu (rename, pin, move to section, make Chief of
  Staff, reports to, role, hide, mark unread, duplicate, share as template, delete), up to 50 bots and groups.
* **Bots**: name, label, job (SOUL.md), picture (8 shapes × 12 colours with an optional face, or an uploaded
  image), per-bot model override, notifications. Six suggested teammates (Chief, Inbox, Ledger, Scout, Patch,
  Beacon) and JSON templates that carry identity, job and routines, never chats, memory or logins.
* **Chat**: centred column, markdown, tool cards, handoff and routine cards, live reply with the current tool,
  Stop (also stops handoffs that bot started), "stop now", Reset conversation (new Hermes session, memory
  kept), drafts per chat, @mention suggestions.
* **Group chats** (2–6 bots): `@bot` asks one, several mentions ask several, `@everyone` asks all; unaddressed
  messages are routed by a small model call over the roster (or by matching jobs), and bots that have
  nothing to add answer `PASS`, which is hidden. Bots that mention a teammate wake it (bounded).
* **Hermes features per bot** (Tools tab): toolsets, thinking level, skills (new / on-off / copy / delete),
  MCP connections, Telegram/Discord/Slack channels. Library: Hermes sessions with transcripts and cost.
  Details: a model picker from your provider, and Hermes cron jobs the bot created (pause, run, delete).
* **Chat extras**: "Thoughts" (the model's reasoning) and sub-agent cards, file attachments (drop files on the
  window or Attach), and **Steer** to add a message to the task a bot is running (Hermes 0.21).
* **Escalations**: `escalate` sends a problem up to the bot's manager and the answer comes back to it;
  the Chief of Staff escalates to you (a highlighted message in its chat).
* **Handoffs**: asynchronous `message_bot` (the answer comes back and the asker gets a follow-up turn),
  synchronous `ask_bot` (with cycle detection), nudges for stalled handoffs, a Handoffs tab.
* **Routines**: plain-language schedules ("weekdays at 8:30", "every 2 hours", "mondays at 9am"), cron lines
  or webhooks (`POST /hooks/<id>` with a bearer key), in your time zone, at least 5 minutes apart, pause /
  resume / Test / edit / delete, the last 20 runs with failure reasons, 300 runs/hour overall and 200 per
  routine, missed runs caught up once.
* **Initiative**: the primary bot's daily check-in offers help and does nothing until you agree.
* **Approvals**: warnings ("This can't be undone", "…changes sign-in or security settings", "…shares your
  data outside this chat"), cards from background work expire after 30 minutes, a new message closes open
  cards, Auto-review rules (20 Allow, 20 Ask first, 1,000 characters each).
* **Details pane**: profile, job, routines with webhook URL/header, Library (recent files in the shared
  workspace, links the bot sent), Memory (Hermes memory + shared facts), Handoffs.
* **Search** (Ctrl+K) over bots, chats, messages, settings and actions. Shortcuts: Ctrl+N new bot,
  Ctrl+Shift+N new group, Ctrl+, settings, Ctrl+B sidebar, Ctrl+. details, Ctrl+= / Ctrl+- / Ctrl+0 text
  size (also A-/A+ in the sidebar footer; saved).
* **Backends**: Hermes in a container (official `nousresearch/hermes-agent` image, host or bridge
  networking, your UID mapped onto the volume, recreated when settings change), a local `hermes` install
  started detached with Crew's own HERMES_HOME, or an existing gateway (with its HERMES_HOME for per-bot
  profiles, or sharing its default profile).
* **Any OpenAI-compatible provider**: presets for DeepInfra, OpenRouter, OpenAI, Together, Groq, Fireworks,
  Ollama, LM Studio, llama.cpp and vLLM; Test connection; model list (DeepInfra's non-chat models filtered).
  Written into Hermes as a `custom` provider for every bot.
* **Hermes 0.19 to 0.21**: Crew keeps the team tools out of Hermes 0.21's tool search (so bots see them
  directly), asks a running 0.21 gateway to serve a new bot's profile at once, gives its managed gateway its
  own lock directory so it runs beside a gateway you already have, adds per-profile API keys when Hermes
  asks for them, and on 0.19 declares connections in the root config and offers a one-click restart.
* **Terminal**: `crew doctor`, `crew bots` (as a tree), `crew new-bot [--role lead] [--reports-to ops]`, `crew send <bot|#group> <message> [--yes]`,
  `crew backend container|local|existing …`, `crew provider <url> <model> --key … --test`,
  `crew hermes up|down|status|logs`, `crew routines <bot> [--run NAME]`, `crew serve` (headless).

## Building and testing

```bash
cargo test                                   # unit, mock-Hermes engine, headless GUI (egui_kittest)
CREW_TEST_HERMES=$(which hermes) cargo test --test real_hermes   # a real Hermes gateway, end to end
CREW_TEST_IMAGE=nousresearch/hermes-agent:latest cargo test --test container
packaging/build-appimage.sh                  # glibc 2.31 floor via cargo-zigbuild
packaging/build-macos.sh                     # on a Mac: universal Crew.app, .dmg and .zip
SMOKE_HERMES=$(which hermes) SMOKE_IMAGE=nousresearch/hermes-agent:latest packaging/smoke.sh dist/Crew-*.AppImage
```

Data lives in `~/.local/share/crew` on Linux, `~/Library/Application Support/crew` on macOS (or `CREW_HOME`): `config.toml` (0600), `crew.db`, `hermes/` (the
managed HERMES_HOME), `workspace/` (the shared computer), `avatars/` and `pets/` (imported Hermes pets).

## Not yet

Grok Bot's hosted pieces have no Hermes equivalent here: Vault and secure forms, connected apps and the
plugin marketplace (Hermes MCP servers and skills cover part of it), voice chat, the bot email address,
pages, image/video generation, phone calls, team bots, X/Slack presence, and teaching a task by
demonstration. Grok's illustrated mascots aren't copied; Crew's characters are its own (see PLAN.md).

## Releases

Push a tag (`git tag v0.3.2 && git push origin v0.3.2`) and the Release workflow builds the Linux AppImage
and the universal macOS disk image and zip, tests them, and attaches them to a GitHub release. For signed
and notarized macOS builds add these repository secrets: `MACOS_CERTIFICATE` (base64 .p12 of a Developer ID
Application certificate), `MACOS_CERTIFICATE_PASSWORD`, `MACOS_SIGN_IDENTITY` (e.g. `Developer ID
Application: Name (TEAMID)`), and for notarization `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_PASSWORD`
(an app-specific password).
