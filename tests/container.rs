//! The containerized backend for real: Crew writes the volume, `docker run`s the Hermes image,
//! waits for the gateway, and drives a team through it (including an MCP handoff).
//!
//! Needs Docker and an image that behaves like `nousresearch/hermes-agent` (entrypoint
//! `hermes`, `HERMES_HOME=/opt/data`). Set `CREW_TEST_IMAGE` (and optionally extra `docker run`
//! arguments in `CREW_TEST_DOCKER_ARGS`) to run it; skipped otherwise.
#![allow(clippy::field_reassign_with_default)]

mod common;

use std::time::Duration;

use common::*;
use crew::config::{BackendMode, Config, NetworkMode, Paths, ProviderSettings};
use crew::engine::{BackendState, Engine};
use crew::hermes::launcher::{ContainerLauncher, GatewayState};
use crew::store::{HandoffStatus, NewBot};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn crew_runs_hermes_in_a_container() {
    let Ok(image) = std::env::var("CREW_TEST_IMAGE") else {
        eprintln!("skipped: set CREW_TEST_IMAGE");
        return;
    };
    let llm = start_mock_llm().await;
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.onboarded = true;
    cfg.backend = BackendMode::Container;
    cfg.container.image = image;
    cfg.container.name = format!("crew-test-{}", std::process::id());
    cfg.container.port = free_port();
    cfg.container.network = NetworkMode::Host;
    cfg.container.extra_args = std::env::var("CREW_TEST_DOCKER_ARGS").unwrap_or_default();
    cfg.bridge_port = free_port();
    cfg.provider =
        ProviderSettings { label: "Mock".into(), base_url: llm.url.clone(), api_key: "sk-container".into(), model: "mock-model".into() };
    cfg.behaviour.checkin_time = String::new();
    cfg.behaviour.model_routing = false;
    let paths = Paths::under(dir.path().join("crew"));
    let e = Engine::new(paths.clone(), cfg.clone(), tokio::runtime::Handle::current()).unwrap();
    let chief =
        e.create_bot(NewBot { name: "Chief".into(), primary: true, description: "Coordinate.".into(), ..Default::default() }).unwrap();
    let ledger = e.create_bot(NewBot { name: "Ledger".into(), description: "Receipts.".into(), ..Default::default() }).unwrap();
    e.start_async().await.unwrap();
    for _ in 0..600 {
        if matches!(e.backend_state(), BackendState::Ready | BackendState::Error(_)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let launcher = ContainerLauncher::new(&cfg, &paths).unwrap();
    if e.backend_state() != BackendState::Ready {
        let logs = launcher.logs(100).await.unwrap_or_default();
        let _ = launcher.remove().await;
        panic!("container backend not ready: {:?}\n{logs}", e.backend_state());
    }
    assert_eq!(launcher.state().await, GatewayState::Running);
    // The volume holds Crew's HERMES_HOME with a profile per bot.
    assert!(paths.managed_hermes_home().join("profiles/ledger/SOUL.md").is_file());
    assert!(std::fs::read_to_string(paths.managed_hermes_home().join("config.yaml")).unwrap().contains("multiplex_profiles: true"));

    let lchat = e.store().dm_chat(ledger.id).unwrap();
    e.send(lchat.id, "hello from a container").unwrap();
    eventually(120, "reply", || texts(&e, lchat.id).iter().any(|t| t.contains("hello from a container") && t.starts_with("Echo:"))).await;
    let terminal_cwd = std::fs::read_to_string(paths.managed_hermes_home().join("profiles/ledger/config.yaml")).unwrap();
    assert!(terminal_cwd.contains("cwd: /workspace"), "bots share the container's /workspace");

    let cchat = e.store().dm_chat(chief.id).unwrap();
    e.send(cchat.id, r#"TOOL mcp__crew__message_bot {"bot": "ledger", "message": "count receipts"}"#).unwrap();
    eventually(120, "handoff", || e.store().handoffs(false).unwrap().iter().any(|h| h.status == HandoffStatus::Answered)).await;

    // Restarting with changed settings recreates the container; stop leaves it stopped.
    e.stop_backend().await.unwrap();
    assert_eq!(launcher.state().await, GatewayState::Stopped);
    launcher.remove().await.unwrap();
    assert_eq!(launcher.state().await, GatewayState::Missing);
}
