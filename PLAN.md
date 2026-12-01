# Crew — plan and status

Crew is a Rust desktop app (one AppImage) that gives Hermes Agent the shape of xAI's **Grok Bot**: a team
of named, always-on bots, each with one job and its own memory, coordinated by a primary bot, that hand
work to each other, share group chats, run routines and ask you only for approvals and judgment calls.
It reuses Mercury's stack (eframe/egui 0.37, egui_kittest, rustls, bundled SQLite, cargo-zigbuild with a
glibc 2.31 floor, the AppImage scripts) but is a different product: Mercury re-implements one Hermes agent
in Rust; Crew orchestrates many real Hermes agents.

## 1. What Grok Bot is (research, 2026-11-30)

Grok Bot (beta since 2026-08-11) is xAI's agent product, separate from the Grok chatbot. From xAI's
announcement and the docs at docs.x.ai/grok-bot:

* **Bots, not chats, are the unit.** Each Bot has a name, a label/title, a picture (a character built from
  one of eight shapes and a colour, or generated/uploaded), and a job. Personal Bots learn their job in
  chat; Team Bots keep a description. Up to 50 Bots and group chats combined.
* **Primary Bot** (chief of staff, starred in the sidebar) is the main contact, coordinates specialist
  Bots, and checks in on its own with offers it doesn't act on until you agree.
* **Specialisation**: a Bot is defined by one job; its sources, schedule and approval needs follow from it,
  and its memory accumulates around it. New Bots are created when a kind of request keeps recurring.
* **Shared cloud computer** (browser, terminal, files in `/workspace`) for all Bots; each Bot has its own
  screen, one computer task at a time; not a security boundary.
* **Messaging**: DMs from desktop/phone, @mentions, replies, reactions, "Stop now", new messages take
  priority over background work.
* **Group chats** of 2–6 Bots: unaddressed messages let Bots decide who answers; @mention one, several, or
  @everyone; Bots message each other and pass work; approvals don't appear in groups.
* **Handoffs**: asynchronous Bot-to-Bot messages with answers coming back; Bots nudge stalled handoffs;
  stopping a Bot stops what it started.
* **Approvals / Auto-review**: model-based review of every command and tool use; cards with Allow once /
  Always allow / Deny and warnings; custom rules (Allow automatically / Ask first, 20 each, 1,000 chars,
  Ask first wins); background cards expire after 30 minutes; a new message closes open cards.
* **Memory**: per Bot (preferences, rules, dated work log), a few personal facts shared by all Bots;
  resetting a conversation keeps memory; import from another assistant goes to the primary Bot.
* **Skills and routines**: save a process as a skill; routines run on a schedule (plain language, time
  zone, ≥5 minutes apart) or on events (Slack, GitHub…, email, webhook with a bearer key); Test; pause;
  20 run records; 50 routines per Bot; 300 runs/hour overall, 200 per routine.
* **Organising**: pin, sections, hide (routines keep running), duplicate, share as a template (identity,
  job, skills and routines, never chats, memory or logins), delete (irreversible).
* Plus hosted pieces with no Hermes counterpart: Vault and secure forms, connected apps/marketplace,
  1Password, a mail.grokbot.com address, pages, image/video, phone calls, voice chat, X/Slack presence,
  team bots, teach-by-demonstration.

## 2. How Hermes is used (and why it's unusual)

Findings verified against a real Hermes Agent 0.19.0 gateway (pip install + scripted LLM):

* **Bot = Hermes profile.** `profiles/<slug>/` with `SOUL.md` (the job), `profile.yaml` (description, also
  used by Hermes's kanban router), `config.yaml` (model, approvals, `terminal.cwd`, MCP), memory, skills,
  sessions. Profiles are discovered per request, so creating a folder creates a bot with no restart.
* **One gateway, many profiles**: `gateway.multiplex_profiles: true`, routes `/p/<profile>/v1/…`.
  The API server must be configured in the root `config.yaml` as `platforms.api_server` (key ≥ 16 chars):
  `API_SERVER_*` env vars leak into every profile's scope, and a profile that "enables" a port-binding
  platform (including by having `API_SERVER_KEY` in its `.env`) is skipped. Newer Hermes wants a key per
  profile; Crew adds it only after a profile route answers 401.
* **Runs API, not chat completions**: `/v1/runs` + `/v1/runs/{id}/events` give tool progress, approvals and
  stop. 0.19 sends `data: {"event": …}` frames with keepalive comments, allows one subscriber per run, and
  doesn't load a session's transcript from `session_id` alone, so Crew sends its own transcript as
  `conversation_history` (authoritative in newer versions too), a stable `session_id` per conversation
  (Hermes still records one session per bot chat), `X-Hermes-Session-Key` per bot, and per-turn team
  context as `instructions` (layered on top of SOUL.md/memory/skills, not replacing them).
* **Approvals**: `approval.request` (command, description, choices) answered with
  `/v1/runs/{id}/approval {"choice": "once"|"deny"}`. Hermes's default approval timeout is 60 s; Crew sets
  `approvals.timeout: 1800`. Auto-review maps to `approvals.mode: smart` (model-reviewed) or `off`.
  Crew never sends `always` (that would allowlist a whole pattern profile-wide); "Always allow" saves a
  narrow Crew rule instead.
* **The team layer is an MCP server** (Crew's bridge). Hermes 0.19's gateway discovers MCP servers once,
  at start-up, from the **root** config, registers them globally and enables them per profile by name; so
  `mcp_servers.crew` goes in the root config and in each profile. Tools appear as `mcp__crew__<tool>`, and
  Hermes wraps their results as untrusted data. Because all profiles share one MCP connection, the
  `X-Crew-Bot` header can't identify the caller; the bridge matches each call to the bot whose run just
  emitted `tool.started` for that tool (arguments break ties). If Hermes hasn't contacted the bridge 80 s
  after Crew starts (a gateway left running gave up while Crew was closed), Crew restarts a managed
  gateway once while idle. Without the bridge, bots hand off by writing `HANDOFF @bot: task`.
* **Routines run in Crew**, not Hermes cron: in multiplex mode 0.19's cron ticker doesn't run jobs stored
  in secondary profiles (verified: `/p/<profile>/api/jobs` creates them, they never fire).

## 3. Architecture

```
src/
  config.rs      paths (XDG / CREW_HOME), settings, provider presets, 0600 atomic writes
  store.rs       SQLite: bots, chats (DMs + groups), members, messages, handoffs, routines, runs, rules, facts
  avatar.rs      shape + colour characters (outline geometry, rasterizer)
  character.rs   animated characters: Hermes pet states, poses (breath, blink, bounce, wave, jump,
                 droop, sleep), effects, vector primitives + a supersampling rasterizer
  pets.rs        petdex/Hermes pets: spritesheet grid + state rows, import, discovery, export of a
                 bot's character as a Hermes pet
  org.rs         roles (Chief of Staff, Lead, Specialist), reporting tree, chain-of-command policy
  hermes/        client (Runs API, approvals, stop, sessions, skills), SSE events, HERMES_HOME writer,
                 launchers (docker/podman, detached local process)
  engine.rs      per-bot queues (user first), turns, live state, approvals + rules, handoffs, ask_bot,
                 group routing, routines, check-ins, nudges, expiry, backend lifecycle, bridge self-heal
  bridge.rs      MCP server (Streamable HTTP, JSON responses) + routine webhooks
  prompt.rs      instructions layer and history from each bot's point of view
  router.rs      mentions, routing prompt, job matching, HANDOFF lines, PASS
  rules.rs       Auto-review rules (keywords with stems, globs; Ask first is loose, Allow is strict), warnings
  schedule.rs    plain-language and cron schedules in a time zone, DST-safe
  templates.rs   suggested teammates, template JSON
  provider.rs    direct OpenAI-compatible calls (test, models, routing)
  gui/           sidebar (team tree), org chart, chat, details, dialogs + palette + onboarding, settings,
                 theme, animated avatar painter
  main.rs        CLI
```

## 4. Tests

**v0.3.0**: **98 automated** (57 unit, 24 engine, 15 GUI, plus small suites) and the end-to-end tests
against **real Hermes 0.19 and 0.21.5**, which now also check per-bot toolsets reaching the model, a bot's
own MCP server connecting (restart on 0.19, hot on 0.21) for that bot only, a Telegram channel not upsetting
the gateway, steering a running tool call (0.21), and reading sessions, transcripts and cron jobs. Container
test passes. AppImage smoke: 20/20 (0.19 + container) and 18/18 (0.21.5). GUI QA under Xvfb on 0.21: Tools
tab, session transcript, Steer from the composer.

**v0.2.0** (hierarchy, animated bots, Hermes 0.21): **87 automated** — 54 unit (roles and the reporting
tree, chain-of-command policy, loops, migrations of 0.1 databases, character states and poses, spritesheet
layout/export/import, Podman args, Hermes 0.21 profile settings), 19 engine integration (chain refusals,
escalation to the manager and from the Chief to the user, reorganising through the bridge, promotions,
chain off), 12 headless GUI (org chart layout, drag a bot onto a new manager, click to open, Role and
Reports-to pickers, character state follows working / waiting on approval / done, ~30 fps repaint and off
when animation is off, importing a Hermes pet and exporting a bot as one), plus the gated end-to-end tests:
**real Hermes 0.19 and 0.21.5** as local processes (now including a chain-of-command refusal and an
escalation made by the model over Hermes's MCP client; 0.21 also beside a second, user-owned gateway) and
the container backend. Hermes 0.21's own pet loader reads Crew's exported sheets (7 states × 6 frames).
Found and fixed by those runs: Hermes 0.21 defers MCP tools behind `tool_search` (Crew now turns it off in
bot profiles unless the user set it), discovers a new profile's MCP servers only when it starts serving it
(Crew sends the gateway's `rescan-profiles` control verb and holds that bot's first turn until it's
served), allows one multiplexing gateway per OS user (Crew's managed gateway gets its own
`HERMES_GATEWAY_LOCK_DIR`), and sends an extra title-generation request per new session. The packaged
AppImage passes the smoke test 20/20 with Hermes 0.19 + the container backend and 18/18 with Hermes
0.21.5 (container step skipped). Visual QA under Xvfb with real Hermes: animated sidebar/org chart/chat,
drag-to-reassign, chain refusal and escalation typed into the window.

**v0.1.0:**

* **68 automated** (`cargo test`): 41 unit; 17 engine integration against a mock Hermes (profiles, SSE,
  approvals, stop, 401-per-profile) with Crew's real bridge; 8 headless GUI (egui_kittest); and two gated
  end-to-end tests that pass here: **real Hermes 0.19** as a local process (persona + instructions reach
  the model, the provider key flows through, bridge tools are in the toolbox, a model-made handoff over the
  real MCP client, approval allow and deny, Hermes sessions per bot) and the **container backend** (Crew
  writes the volume, `docker run`s the image, drives the team, stops and removes it). The container test
  ran against a locally built stand-in image because Docker Hub isn't reachable from this machine; CI runs
  the smoke test against `nousresearch/hermes-agent:latest`.
* **AppImage smoke test** (`packaging/smoke.sh`), 20/20 on the packaged artifact: version, glibc floor
  (2.30), only glibc linked, desktop entry, doctor, headless fallback, CLI bots/routines, provider test, DM
  through real Hermes, profile written, handoff over the real bridge, approval deny/allow, GUI start under
  Xvfb and a typed GUI round trip, DM through containerized Hermes, container stop.
* Clean `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check`.
* Bugs the tests caught: a re-entrant store lock deadlock (`if let` guards in Rust 2024), an approval card
  race between "answered" and "run ended", bot replies quoting @everyone waking everyone, group triggers
  duplicated in history, missing glyphs in egui's default fonts, MCP tool naming (`mcp__crew__…`), the root
  config requirement for MCP in multiplex mode, and `crew send` exiting before handoff answers arrived.

## 5. Risks and open questions

* **R1 Hermes moves fast.** The API surface used is documented and probed (`/v1/capabilities`), and the
  version-sensitive parts are adaptive (per-profile keys, approval identities, event shapes), but a future
  gateway that loads per-profile MCP configs would make the header identity work directly (already
  supported) and might change multiplex rules.
* **R1b Hermes 0.21** changes three things Crew depends on (tool search, per-profile MCP discovery,
  one gateway per user); all three are handled and tested, but `tools.tool_search.enabled: off` is a
  per-profile trade: bots with many other MCP servers carry all their schemas in context.
* **R2 Caller identity** relies on `tool.started` arriving around the MCP call. Hermes 0.19 sends no
  preview for MCP tools, so two bots calling the same team tool within the same instant are told apart by
  order only.
* **R3 Always-on** is only as on as the backend: the container uses `--restart unless-stopped` and the
  local process is detached, so bots keep answering, but routines and check-ins run while Crew (or
  `crew serve`) runs. Missed runs execute once on the next start.
* **R4 Existing gateways**: Crew writes `mcp_servers.crew` into that gateway's root config and asks for a
  restart; without a HERMES_HOME all bots share the default profile and its memory.
* **R5 Official image specifics**: now exercised in the Release workflow against
  `nousresearch/hermes-agent:latest` (Hermes 0.23.5). Its entrypoint migrates the config and generates its
  own `API_SERVER_KEY` in the home's `.env`, which overrides the key Crew put in config.yaml; Crew now adopts
  that key on the first 401. Smoke: 20/20 with the official image.

## 6. Cute bots and the hierarchy (v0.2.0)

**Animated characters.** Each bot's state comes from what Hermes reports, using Hermes's own pet
taxonomy and priority: failed > jump (celebrate: a handoff, escalation or routine finished) > wave (a
reply finished) > waiting (an approval card is open) > run (a tool is running) > review (thinking, no text
yet) > idle, plus sleep while the backend is down. The character is drawn from vector primitives each frame
(breathing, seeded blinks and glances, squash-and-stretch bounce, tilt, wave, droop) with effects
(thought dots, "!" bubble, motion lines, sweat drop, sparkles, Zzz). The same primitives rasterize into a
petdex spritesheet (192×208 frames, 6 per state, Codex 9-row layout with mirrored running-left), so a
bot can **be** a Hermes pet (`pets/crew-<slug>/` + `display.pet` in its profile) and animate in Hermes's
CLI/TUI/desktop; a petdex pet from Hermes can in turn be a bot's picture, played by state from its sheet.
Uploaded pictures bounce with the same poses.

**Hierarchy.** Roles are Chief of Staff (= the primary bot; one), Lead and Specialist; every other bot
reports to someone (default: the Chief). The org goes into SOUL.md (role and duties) and every turn's
instructions (manager, direct reports, the team as an indented tree, who the bot may contact). With chain
of command on (default), `message_bot`/`ask_bot` and HANDOFF lines reach the manager, direct reports and
teammates with the same manager; a Lead reaches its whole team and the Chief anyone. Refusals say which
manager to ask and who is reachable. `escalate` hands an issue to the manager (answer comes back as a
follow-up turn) or, for the Chief, to the user. The Chief (or a Lead inside its team) can `create_bot`
under itself and `set_reporting`. The GUI has the team tree in the sidebar, an Org chart (drag to
reassign), Role/Reports-to pickers, and role/manager in New bot. No loops: a bot can't report to itself or
anyone below it; deleting a manager moves its reports up.

**Still to do:** generated avatars (an image model through the user's provider), petdex gallery browsing
(Hermes 0.21 has `install_pet`), per-role default skills, an "all hands" group chat derived from the org.

## 6b. Hermes features in Crew (v0.3.0)

Verified against real Hermes 0.19 and 0.21.5:

| Hermes feature | Where in Crew | How |
|---|---|---|
| Toolsets | Tools tab | `/v1/toolsets` per profile (live state); writes `platform_toolsets.api_server`. An explicit list still includes every enabled MCP server, so the team tools stay (tested: terminal gone, read_file and `mcp__crew__*` present) |
| Reasoning effort | Tools tab | `agent.reasoning_effort` |
| Skills | Tools tab | profile `skills/<slug>/SKILL.md` + `skills.disabled`; `/v1/skills` adds bundled/hub ones |
| MCP servers | Tools tab › Connections | profile `mcp_servers.<name>`; 0.19 also needs it in the root config and a restart (Crew refuses same-name/different-server clashes); 0.21 connects it within a minute (tested both) |
| Messaging platforms | Tools tab › Channels | profile `.env` (`TELEGRAM_BOT_TOKEN` + `TELEGRAM_ALLOWED_USERS`, Discord, Slack + app token). Pairing is Hermes's default, so no "open policy" (which would abort a multiplexed gateway). One token per bot. Gateway stays healthy with an unreachable token (tested) |
| Sessions | Library | `/api/sessions`, `/api/sessions/{id}/messages`, with source (Crew, Telegram…) and estimated cost |
| Cron | Details › Scheduled in Hermes | `/api/jobs` + pause/resume/run/delete |
| Reasoning, sub-agents | Chat | `reasoning.available`/`.delta` kept as "Thoughts" (0.21's preview of the visible answer is filtered out), `subagent.*` as cards |
| Steering | Chat › Steer | `/v1/runs/{id}/steer` (0.21; tested in the GUI: the model got the out-of-band message) |
| Files | Chat › Attach / drop | copied into the shared workspace; inlined for small text files when Hermes is remote |

Bugs found in this round: the daily check-in fired on every launch (now remembered in the database); a
duplicated bot landed under the Chief instead of its own manager; the Chief could be demoted without a
successor; profile routes on 0.21 401'd for anything but a turn (now probed at connect and retried); the
Library walked the workspace and ran a regex 30×/s and the sidebar queried SQLite per row per frame
(cached); animation kept 30 fps while unfocused (now 25 fps focused, 4 fps otherwise); the check-in's team
state quoted the Chief's own previous check-in; composer buttons shifted under the pointer when a run ended.

## 6c. Repository and releases

Code: https://github.com/AnonyMap/Crew (main). CI runs fmt, clippy and the tests on Linux (with a real
Hermes 0.19, Python 3.13) and macOS. The Release workflow (tags `v*`, or by hand) builds the glibc-2.31
AppImage and smoke-tests it (real Hermes, official container image, GUI under Xvfb), and builds a universal
macOS app (`lipo` of aarch64 + x86_64) as .dmg and .zip, runs the test suite there and checks the packaged
binary; both attach to the GitHub release. macOS builds are ad-hoc signed unless Developer ID secrets are
set (then hardened runtime + notarization). macOS fixes that came with it: no /proc (process liveness via
signal 0), no $DISPLAY, notifications via osascript, system fonts, bridge networking by default under
Docker Desktop, and a full PATH for dock-launched apps and the Hermes they start.

## 7. Milestones

1. ✅ Core: config, store, Hermes client/events, HERMES_HOME writer, launchers.
2. ✅ Engine: turns, approvals + rules, MCP bridge handoffs, groups, routines, check-ins.
3. ✅ GUI + CLI.
4. ✅ Tests incl. real Hermes and container; AppImage + smoke test.
5. ✅ v0.2.0: animated characters + Hermes pets both ways, hierarchy with chain of command and
   escalation, org chart, Hermes 0.21 compatibility, Podman `--userns=keep-id`.
6. ✅ v0.3.0: Hermes features per bot (toolsets, thinking, skills, connections, channels, sessions, cron,
   reasoning, steering, files) and a bug sweep.
7. Next: generated avatars, petdex gallery, Hermes kanban as an optional handoff transport, teach-a-task via Hermes skills,
   voice (Hermes TTS/STT), connected apps through Hermes MCP catalog, aarch64 AppImage, publish.
