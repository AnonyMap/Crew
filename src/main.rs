//! `crew`: the desktop app, plus a terminal interface for headless machines and scripts.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use crew::config::{BackendMode, Config, Paths, ProviderSettings};
use crew::engine::{BackendState, Engine, EngineEvent};
use crew::store::{MsgKind, NewBot};

#[derive(Parser)]
#[command(name = "crew", version, about = "A Grok-Bot-style team of bots on Hermes Agent")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Open the desktop app (the default).
    Gui,
    /// Check the setup: data folder, backend, provider, bots.
    Doctor,
    /// List the bots.
    Bots,
    /// Create a bot.
    NewBot {
        name: String,
        #[arg(long, default_value = "")]
        label: String,
        #[arg(long, default_value = "")]
        job: String,
        #[arg(long)]
        primary: bool,
        /// chief, lead or specialist (default specialist; chief = --primary).
        #[arg(long, value_parser = ["chief", "lead", "specialist"])]
        role: Option<String>,
        /// Who it reports to (@slug or name; default the Chief of Staff).
        #[arg(long)]
        reports_to: Option<String>,
    },
    /// Send a message to a bot (or `#group`) and print the reply.
    Send {
        /// Bot @slug or name, or a group title prefixed with '#'.
        to: String,
        message: String,
        /// Allow approvals this run raises (otherwise they're denied).
        #[arg(long)]
        yes: bool,
        #[arg(long, default_value_t = 600)]
        timeout: u64,
    },
    /// Configure the Hermes backend.
    Backend {
        #[arg(value_parser = ["container", "local", "existing"])]
        mode: String,
        /// Existing gateway URL.
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        key: Option<String>,
        /// HERMES_HOME of the existing gateway (per-bot profiles).
        #[arg(long)]
        home: Option<String>,
        /// Path to the hermes executable (local mode).
        #[arg(long)]
        hermes: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        image: Option<String>,
    },
    /// Set the OpenAI-compatible model provider (e.g. DeepInfra).
    Provider {
        base_url: String,
        model: String,
        #[arg(long, default_value = "")]
        key: String,
        #[arg(long, default_value = "")]
        label: String,
        /// Send a test request.
        #[arg(long)]
        test: bool,
    },
    /// Start/stop the managed Hermes gateway, or show its logs.
    Hermes {
        #[arg(value_parser = ["up", "down", "status", "logs"])]
        action: String,
    },
    /// Run headless: the bridge, routines and check-ins, printing activity.
    Serve,
    /// Write the app icon as a PNG (used by the AppImage build).
    #[command(hide = true)]
    RenderIcon {
        path: std::path::PathBuf,
        #[arg(default_value_t = 256)]
        size: u32,
    },
    /// Render an animated GIF of characters in each state (for docs and visual checks).
    #[command(hide = true)]
    RenderDemo {
        path: std::path::PathBuf,
        /// Seconds of animation.
        #[arg(long, default_value_t = 6.0)]
        seconds: f32,
        /// Pixels per character.
        #[arg(long, default_value_t = 120)]
        size: u32,
    },
    /// List a bot's routines, or run one now.
    Routines {
        bot: String,
        #[arg(long)]
        run: Option<String>,
    },
}

fn load() -> Result<(Paths, Config)> {
    let paths = Paths::detect();
    paths.ensure()?;
    let mut cfg = Config::load(&paths.config_file())?;
    if cfg.ensure_secrets() {
        cfg.save(&paths.config_file())?;
    }
    Ok((paths, cfg))
}

fn runtime() -> Result<Arc<tokio::runtime::Runtime>> {
    Ok(Arc::new(tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(4).build()?))
}

fn has_display() -> bool {
    // macOS always has its window server (Crew run over SSH still opens nothing useful there,
    // but the GUI reports that itself).
    cfg!(target_os = "macos") || std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn main() {
    // `crew --version | head` and similar shouldn't panic on a closed pipe.
    if let Err(e) = real_main() {
        let s = format!("{e:#}");
        if !s.contains("Broken pipe") {
            eprintln!("crew: {s}");
            std::process::exit(1);
        }
    }
}

fn real_main() -> Result<()> {
    let cli = Cli::parse();
    let (paths, cfg) = load()?;
    match cli.cmd.unwrap_or(Cmd::Gui) {
        Cmd::Gui => {
            #[cfg(feature = "gui")]
            {
                if !has_display() {
                    println!("No display found. Use `crew doctor`, `crew send <bot> <message>` or `crew serve` here.");
                    return Ok(());
                }
                let rt = runtime()?;
                let engine = Engine::new(paths, cfg, rt.handle().clone())?;
                engine.start()?;
                crew::gui::run(engine, rt)
            }
            #[cfg(not(feature = "gui"))]
            {
                bail!("built without the desktop app; use the terminal commands")
            }
        }
        Cmd::Doctor => doctor(paths, cfg),
        Cmd::Bots => {
            let rt = runtime()?;
            let e = Engine::new(paths, cfg, rt.handle().clone())?;
            let bots = e.store().bots()?;
            if bots.is_empty() {
                println!("No bots yet. Create one: crew new-bot Chief --primary --job \"Coordinate my other bots\"");
            }
            // The team as a tree: each bot under its manager.
            let org = crew::org::Org::new(&bots);
            for (depth, b) in org.tree() {
                let name = format!("{}{}", "  ".repeat(depth), b.name);
                println!(
                    "{}{:<20} @{:<16} {:<15} {}",
                    if b.primary { "★ " } else { "  " },
                    name,
                    b.slug,
                    b.role.label(),
                    if b.label.is_empty() { b.summary() } else { b.label.clone() }
                );
            }
            Ok(())
        }
        Cmd::NewBot { name, label, job, primary, role, reports_to } => {
            let rt = runtime()?;
            let e = Engine::new(paths, cfg, rt.handle().clone())?;
            let role = role.map(|r| crew::org::Role::parse(&r));
            let primary = primary || role == Some(crew::org::Role::Chief);
            let reports_to = match reports_to {
                Some(m) => Some(e.store().find_bot(&m)?.ok_or_else(|| anyhow::anyhow!("no bot called {m}"))?.id),
                None => None,
            };
            let b = e.create_bot(NewBot { name, label, description: job, primary, role, reports_to, ..Default::default() })?;
            let mgr = b.reports_to.and_then(|m| e.store().bot(m).ok()).map(|m| format!(", reporting to {}", m.name)).unwrap_or_default();
            println!("Created {} (@{}), {}{mgr}", b.name, b.slug, b.role.label());
            Ok(())
        }
        Cmd::Backend { mode, url, key, home, hermes, port, image } => {
            let mut cfg = cfg;
            cfg.backend = match mode.as_str() {
                "container" => BackendMode::Container,
                "local" => BackendMode::LocalProcess,
                _ => BackendMode::Existing,
            };
            if let Some(u) = url {
                cfg.existing.url = u;
            }
            if let Some(k) = key {
                cfg.existing.api_key = k;
            }
            if let Some(h) = home {
                cfg.existing.hermes_home = h;
                cfg.existing.apply_provider = true;
            }
            if let Some(h) = hermes {
                cfg.local.hermes_bin = h;
            }
            if let Some(p) = port {
                cfg.container.port = p;
                cfg.local.port = p;
            }
            if let Some(i) = image {
                cfg.container.image = i;
            }
            cfg.onboarded = true;
            cfg.save(&paths.config_file())?;
            println!("Backend: {} ({})", cfg.backend.label(), cfg.hermes_url());
            Ok(())
        }
        Cmd::Provider { base_url, model, key, label, test } => {
            let mut cfg = cfg;
            cfg.provider = ProviderSettings { label, base_url, api_key: key, model };
            cfg.save(&paths.config_file())?;
            println!("Provider saved.");
            if test {
                let rt = runtime()?;
                match rt.block_on(crew::provider::test(&cfg.provider)) {
                    Ok(s) => println!("{s}"),
                    Err(e) => bail!("{e}"),
                }
            }
            Ok(())
        }
        Cmd::Hermes { action } => {
            let rt = runtime()?;
            let e = Engine::new(paths, cfg, rt.handle().clone())?;
            rt.block_on(async {
                match action.as_str() {
                    "up" => {
                        e.connect().await?;
                        println!("Hermes is up at {}", e.config().hermes_url());
                    }
                    "down" => {
                        e.stop_backend().await?;
                        println!("Stopped.");
                    }
                    "logs" => println!("{}", e.backend_logs().await),
                    _ => match e.client().health().await {
                        Ok(()) => println!("Hermes answers at {}", e.config().hermes_url()),
                        Err(err) => println!("Hermes isn't answering at {}: {err:#}", e.config().hermes_url()),
                    },
                }
                anyhow::Ok(())
            })
        }
        Cmd::Send { to, message, yes, timeout } => send(paths, cfg, &to, &message, yes, timeout),
        Cmd::Serve => {
            let rt = runtime()?;
            let e = Engine::new(paths, cfg, rt.handle().clone())?;
            let port = e.start()?;
            println!("Crew bridge on port {port}; routines and check-ins running. Ctrl+C to stop.");
            let mut rx = e.subscribe();
            rt.block_on(async {
                loop {
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => break,
                        ev = rx.recv() => {
                            match ev {
                                Ok(EngineEvent::RunFinished { bot, text, .. }) => {
                                    let name = e.store().bot(bot).map(|b| b.name).unwrap_or_default();
                                    println!("[{name}] {}", text.lines().next().unwrap_or(""));
                                }
                                Ok(EngineEvent::Backend(s)) => println!("hermes: {s:?}"),
                                Ok(EngineEvent::Approval { id, .. }) => {
                                    let m = e.store().message(id);
                                    if let Ok(m) = m { println!("approval needed (answer in the app): {}", m.text); }
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                                _ => {}
                            }
                        }
                    }
                }
            });
            Ok(())
        }
        Cmd::RenderIcon { path, size } => {
            let a = crew::avatar::Avatar {
                shape: crew::avatar::Shape::Squircle,
                color: 0x9ab8ff,
                face: true,
                image: None,
                pet: None,
                hermes_pet: false,
            };
            let px = crew::avatar::rasterize(&a, size);
            image::save_buffer(&path, &px, size, size, image::ColorType::Rgba8)?;
            println!("wrote {}", path.display());
            Ok(())
        }
        Cmd::RenderDemo { path, seconds, size } => {
            use crew::avatar::{Avatar, Shape};
            use crew::character::{Live, PetState, frame_live, rasterize, seed_for};
            // A row of characters, each with its own personality and state; one gets poked.
            let cast: [(&str, Shape, u32, PetState); 6] = [
                ("Chief", Shape::Hexagon, 0x9ab8ff, PetState::Idle),
                ("Ledger", Shape::Star, 0xa6e87a, PetState::Run),
                ("Scout", Shape::Cloud, 0xe8e8e8, PetState::Review),
                ("Pixel", Shape::Shield, 0xff8fb8, PetState::Jump),
                ("Ops", Shape::Diamond, 0xffc857, PetState::Waiting),
                ("Quill", Shape::Triangle, 0x5ec8f0, PetState::Wave),
            ];
            let fps = 25.0;
            let n = (seconds * fps) as u32;
            let (w, h) = (size * cast.len() as u32, size);
            let file = std::fs::File::create(&path)?;
            let mut enc = image::codecs::gif::GifEncoder::new_with_speed(file, 10);
            enc.set_repeat(image::codecs::gif::Repeat::Infinite)?;
            for i in 0..n {
                let t = i as f32 / fps;
                let mut img = image::RgbaImage::from_pixel(w, h, image::Rgba([24, 26, 31, 255]));
                for (k, (name, shape, color, state)) in cast.iter().enumerate() {
                    let a = Avatar { shape: *shape, color: *color, face: true, image: None, pet: None, hermes_pet: false };
                    let seed = seed_for(name);
                    // The Chief gets poked every 2.5 s and follows an imaginary pointer.
                    let live = if k == 0 {
                        Live { poke: Some(t % 2.5), look_at: Some(((t * 1.3).sin() * 2.0, 0.3)), ..Default::default() }
                    } else {
                        Live::default()
                    };
                    let px = rasterize(&frame_live(&a, *state, t + k as f32 * 0.37, seed, &live), size, size);
                    let tile = image::RgbaImage::from_raw(size, size, px).context("tile")?;
                    image::imageops::overlay(&mut img, &tile, (k as u32 * size) as i64, 0);
                }
                let delay = image::Delay::from_numer_denom_ms(1000, fps as u32);
                enc.encode_frame(image::Frame::from_parts(img, 0, 0, delay))?;
            }
            println!("wrote {}", path.display());
            Ok(())
        }
        Cmd::Routines { bot, run } => {
            let rt = runtime()?;
            let e = Engine::new(paths, cfg, rt.handle().clone())?;
            let b = e.store().find_bot(&bot)?.with_context(|| format!("no bot '{bot}'"))?;
            let rs = e.store().routines(Some(b.id))?;
            match run {
                None => {
                    for r in rs {
                        let when = crew::schedule::Schedule::parse(&r.schedule).map(|s| s.describe()).unwrap_or(r.schedule.clone());
                        println!("{:<20} {:<28} {}", r.name, when, if r.paused { "paused" } else { "active" });
                    }
                    Ok(())
                }
                Some(name) => {
                    let r = rs
                        .into_iter()
                        .find(|r| r.name.eq_ignore_ascii_case(&name))
                        .with_context(|| format!("{} has no routine '{name}'", b.name))?;
                    e.start()?;
                    rt.block_on(async {
                        wait_ready(&e).await?;
                        let mut rx = e.subscribe();
                        e.run_routine(r.id, "test", None)?;
                        loop {
                            if let Ok(EngineEvent::RunFinished { bot, text, .. }) = rx.recv().await
                                && bot == b.id
                            {
                                println!("{text}");
                                break;
                            }
                        }
                        anyhow::Ok(())
                    })
                }
            }
        }
    }
}

async fn wait_ready(e: &Engine) -> Result<()> {
    for _ in 0..600 {
        match e.backend_state() {
            BackendState::Ready => return Ok(()),
            BackendState::Error(err) => bail!("Hermes: {err}"),
            _ => tokio::time::sleep(Duration::from_millis(250)).await,
        }
    }
    bail!("Hermes didn't become ready")
}

fn send(paths: Paths, cfg: Config, to: &str, message: &str, yes: bool, timeout: u64) -> Result<()> {
    let rt = runtime()?;
    let e = Engine::new(paths, cfg, rt.handle().clone())?;
    e.inner.focused.store(true, std::sync::atomic::Ordering::Relaxed);
    let chat = if let Some(title) = to.strip_prefix('#') {
        e.store().groups()?.into_iter().find(|g| g.title.eq_ignore_ascii_case(title)).with_context(|| format!("no group '{title}'"))?
    } else {
        let b = e.store().find_bot(to)?.with_context(|| format!("no bot '{to}' (see `crew bots`)"))?;
        e.store().dm_chat(b.id)?
    };
    e.start()?;
    let multi = chat.members.len() > 1;
    // Print what lands in this chat; answer approvals. Returns true when a run in this chat ended.
    let handle = |ev: &EngineEvent| -> Result<bool> {
        if std::env::var_os("CREW_DEBUG").is_some() {
            eprintln!("event: {ev:?}");
        }
        match ev {
            EngineEvent::Message { chat: c, id } if *c == chat.id => {
                let m = e.store().message(*id)?;
                match m.kind {
                    MsgKind::Text if m.author != crew::store::Author::User => {
                        let who = match m.author {
                            crew::store::Author::Bot(b) => e.store().bot(b).map(|b| b.name).unwrap_or_default(),
                            _ => String::new(),
                        };
                        if multi {
                            println!("[{who}] {}", m.text);
                        } else {
                            println!("{}", m.text);
                        }
                    }
                    MsgKind::Error => eprintln!("error: {}", m.text),
                    MsgKind::Handoff => eprintln!("↪ {}", m.text),
                    _ => {}
                }
                Ok(false)
            }
            EngineEvent::RunFinished { chat: c, .. } => Ok(*c == chat.id),
            _ => Ok(false),
        }
    };
    rt.block_on(async {
        wait_ready(&e).await?;
        let mut rx = e.subscribe();
        e.send(chat.id, message)?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout);
        let idle = || e.store().bots().map(|bots| bots.iter().all(|b| e.live(b.id).is_none() && e.queued(b.id) == 0)).unwrap_or(true);
        let mut started = false;
        loop {
            match tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
                Ok(Ok(ev)) => {
                    if let EngineEvent::Approval { id, .. } = &ev {
                        let m = e.store().message(*id)?;
                        let choice = if yes { crew::engine::ApprovalChoice::AllowOnce } else { crew::engine::ApprovalChoice::Deny };
                        eprintln!("approval: {} -> {}", m.text, if yes { "allowed (--yes)" } else { "denied (pass --yes to allow)" });
                        e.answer_approval(*id, choice).await?;
                    }
                    if matches!(ev, EngineEvent::RunStarted { .. }) {
                        started = true;
                    }
                    if let EngineEvent::Message { chat: c, id } = &ev
                        && *c == chat.id
                        && e.store().message(*id).map(|m| m.kind == MsgKind::Error).unwrap_or(false)
                    {
                        started = true; // a turn that failed to start still ends the wait
                    }
                    handle(&ev)?;
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => break,
                Ok(Err(_)) => {}
                Err(_) => {}
            }
            // Done when the team is idle (follow-ups and handoffs included) and nothing is pending.
            if started && idle() {
                while let Ok(ev) = rx.try_recv() {
                    handle(&ev)?;
                }
                break;
            }
            if tokio::time::Instant::now() > deadline {
                bail!("timed out waiting for the reply");
            }
        }
        anyhow::Ok(())
    })
}

fn doctor(paths: Paths, cfg: Config) -> Result<()> {
    println!("Crew {}", env!("CARGO_PKG_VERSION"));
    println!("data:      {}", paths.root.display());
    println!("backend:   {} ({})", cfg.backend.label(), cfg.hermes_url());
    match cfg.backend {
        BackendMode::Container => match crew::hermes::launcher::detect_runtime(&cfg.container) {
            Some(r) => println!("runtime:   {r} · image {}", cfg.container.image),
            None => println!("runtime:   none found (install docker or podman)"),
        },
        BackendMode::LocalProcess => {
            let bin = if cfg.local.hermes_bin.is_empty() { "hermes".to_string() } else { cfg.local.hermes_bin.clone() };
            println!(
                "hermes:    {}",
                crew::hermes::launcher::which(&bin).map(|p| p.display().to_string()).unwrap_or_else(|| format!("{bin} not found"))
            );
        }
        BackendMode::Existing => {
            println!(
                "profiles:  {}",
                if cfg.existing.hermes_home.is_empty() {
                    "shared (no HERMES_HOME given)".to_string()
                } else {
                    cfg.existing.hermes_home.clone()
                }
            );
        }
    }
    println!(
        "provider:  {}",
        if cfg.provider.is_set() {
            format!("{} {} · {}", cfg.provider.label, cfg.provider.base_url, cfg.provider.model)
        } else {
            "not set (Hermes uses its own model)".into()
        }
    );
    let rt = runtime()?;
    let e = Engine::new(paths, cfg.clone(), rt.handle().clone())?;
    let bots = e.store().bots()?;
    println!("bots:      {}", bots.len());
    match rt.block_on(e.client().health()) {
        Ok(()) => println!("hermes:    answering"),
        Err(err) => println!("hermes:    not answering ({err:#})"),
    }
    let _ = has_display();
    Ok(())
}
