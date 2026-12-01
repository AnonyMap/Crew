//! Starting and stopping a Hermes gateway Crew manages: either the official container image under
//! Docker/Podman, or a local `hermes` install run as a detached process. Both use Crew's own
//! HERMES_HOME so the user's `~/.hermes` is never touched.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::process::Command;

use crate::config::{Config, ContainerSettings, NetworkMode, Paths};

/// Where the shared workspace appears inside the container.
pub const CONTAINER_WORKSPACE: &str = "/workspace";
pub const CONTAINER_HOME: &str = "/opt/data";

#[derive(Debug, Clone, PartialEq)]
pub enum GatewayState {
    Running,
    Stopped,
    Missing,
    Unavailable(String),
}

impl GatewayState {
    pub fn label(&self) -> String {
        match self {
            GatewayState::Running => "running".into(),
            GatewayState::Stopped => "stopped".into(),
            GatewayState::Missing => "not created yet".into(),
            GatewayState::Unavailable(e) => e.clone(),
        }
    }
}

pub fn which(bin: &str) -> Option<PathBuf> {
    if bin.contains('/') {
        let p = PathBuf::from(bin);
        return p.is_file().then_some(p);
    }
    let from_path = std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(bin)).find(|p| p.is_file()));
    // Apps started from the dock or a desktop menu get a minimal PATH: also look where Homebrew,
    // Docker Desktop, pipx/uv and the Hermes installer put things.
    from_path.or_else(|| extra_bin_dirs().into_iter().map(|d| d.join(bin)).find(|p| p.is_file()))
}

/// PATH plus the usual install folders, for Hermes started by Crew (its tools need them too).
pub fn full_path() -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    for d in extra_bin_dirs() {
        if d.is_dir() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

fn extra_bin_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = ["/opt/homebrew/bin", "/usr/local/bin", "/Applications/Docker.app/Contents/Resources/bin", "/snap/bin"]
        .iter()
        .map(PathBuf::from)
        .collect();
    if let Some(h) = dirs::home_dir() {
        v.extend([h.join(".local/bin"), h.join(".hermes/bin"), h.join(".cargo/bin"), h.join(".docker/bin")]);
    }
    v
}

pub fn detect_runtime(cs: &ContainerSettings) -> Option<String> {
    if !cs.runtime.trim().is_empty() {
        return which(cs.runtime.trim()).map(|p| p.display().to_string());
    }
    ["docker", "podman"].iter().find_map(|b| which(b).map(|p| p.display().to_string()))
}

#[cfg(unix)]
fn ids() -> (u32, u32) {
    // SAFETY: getuid/getgid have no failure modes.
    unsafe extern "C" {
        fn getuid() -> u32;
        fn getgid() -> u32;
    }
    unsafe { (getuid(), getgid()) }
}
#[cfg(not(unix))]
fn ids() -> (u32, u32) {
    (1000, 1000)
}

/// A stable fingerprint of everything that requires recreating the container when it changes.
pub fn spec_hash(cs: &ContainerSettings, home: &Path, workspace: &Path) -> String {
    let s = format!("{}|{:?}|{}|{}|{}|{}", cs.image, cs.network, cs.port, cs.extra_args, home.display(), workspace.display());
    let h = s.bytes().fold(14695981039346656037u64, |h, b| (h ^ b as u64).wrapping_mul(1099511628211));
    format!("{h:016x}")
}

/// Is this runtime binary Podman (rootless by default)?
pub fn is_podman(runtime: &str) -> bool {
    Path::new(runtime).file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("podman"))
}

/// `docker run` arguments for the managed gateway (without the runtime binary).
pub fn run_args(cs: &ContainerSettings, home: &Path, workspace: &Path) -> Vec<String> {
    run_args_for("docker", cs, home, workspace)
}

/// Like [`run_args`] for a given runtime: rootless Podman keeps the user's id inside the
/// container so files Hermes writes into the bind mounts stay the user's.
pub fn run_args_for(runtime: &str, cs: &ContainerSettings, home: &Path, workspace: &Path) -> Vec<String> {
    let (uid, gid) = ids();
    let mut a: Vec<String> = vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        cs.name.clone(),
        "--restart".into(),
        "unless-stopped".into(),
        "--label".into(),
        format!("crew.spec={}", spec_hash(cs, home, workspace)),
        "-v".into(),
        format!("{}:{CONTAINER_HOME}", home.display()),
        "-v".into(),
        format!("{}:{CONTAINER_WORKSPACE}", workspace.display()),
        "-e".into(),
        format!("HERMES_UID={uid}"),
        "-e".into(),
        format!("HERMES_GID={gid}"),
    ];
    if is_podman(runtime) && !cs.extra_args.contains("--userns") {
        a.push("--userns=keep-id".into());
    }
    match cs.network {
        NetworkMode::Host => a.extend(["--network".into(), "host".into()]),
        NetworkMode::Bridge => a.extend([
            "-p".into(),
            format!("127.0.0.1:{}:{}", cs.port, cs.port),
            "--add-host".into(),
            "host.docker.internal:host-gateway".into(),
        ]),
    }
    a.extend(cs.extra_args.split_whitespace().map(String::from));
    a.push(cs.image.clone());
    a.extend(["gateway".into(), "run".into()]);
    a
}

async fn output(bin: &str, args: &[&str]) -> Result<(bool, String, String)> {
    let out = Command::new(bin)
        .args(args)
        .env("PATH", full_path())
        .stdin(Stdio::null())
        .output()
        .await
        .with_context(|| format!("running {bin}"))?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).trim().to_string(),
        String::from_utf8_lossy(&out.stderr).trim().to_string(),
    ))
}

pub struct ContainerLauncher {
    pub runtime: String,
    pub settings: ContainerSettings,
    pub home: PathBuf,
    pub workspace: PathBuf,
}

impl ContainerLauncher {
    pub fn new(cfg: &Config, paths: &Paths) -> Result<Self> {
        let runtime =
            detect_runtime(&cfg.container).context("neither docker nor podman is installed (or set the runtime in Settings › Hermes)")?;
        Ok(Self { runtime, settings: cfg.container.clone(), home: paths.managed_hermes_home(), workspace: paths.workspace() })
    }

    pub async fn state(&self) -> GatewayState {
        match output(&self.runtime, &["inspect", "-f", "{{.State.Status}}", &self.settings.name]).await {
            Ok((true, s, _)) if s == "running" => GatewayState::Running,
            Ok((true, _, _)) => GatewayState::Stopped,
            Ok((false, _, e)) if e.contains("No such") || e.contains("no such") => GatewayState::Missing,
            Ok((false, _, e)) => GatewayState::Unavailable(e),
            Err(e) => GatewayState::Unavailable(e.to_string()),
        }
    }

    async fn current_spec(&self) -> Option<String> {
        output(&self.runtime, &["inspect", "-f", "{{index .Config.Labels \"crew.spec\"}}", &self.settings.name])
            .await
            .ok()
            .filter(|o| o.0)
            .map(|o| o.1)
    }

    pub async fn image_present(&self) -> bool {
        output(&self.runtime, &["image", "inspect", &self.settings.image]).await.map(|o| o.0).unwrap_or(false)
    }

    pub async fn pull(&self) -> Result<()> {
        let (ok, _, err) = output(&self.runtime, &["pull", &self.settings.image]).await?;
        if !ok {
            bail!("pulling {} failed: {err}", self.settings.image);
        }
        Ok(())
    }

    /// Make sure the container exists with the current settings and is running.
    pub async fn up(&self, mut progress: impl FnMut(&str)) -> Result<()> {
        std::fs::create_dir_all(&self.home)?;
        std::fs::create_dir_all(&self.workspace)?;
        let want = spec_hash(&self.settings, &self.home, &self.workspace);
        let state = self.state().await;
        if matches!(state, GatewayState::Running | GatewayState::Stopped) && self.current_spec().await.as_deref() != Some(want.as_str()) {
            progress("Settings changed: recreating the Hermes container");
            let _ = output(&self.runtime, &["rm", "-f", &self.settings.name]).await;
        } else if state == GatewayState::Running {
            return Ok(());
        } else if state == GatewayState::Stopped {
            progress("Starting the Hermes container");
            let (ok, _, err) = output(&self.runtime, &["start", &self.settings.name]).await?;
            if !ok {
                bail!("starting {} failed: {err}", self.settings.name);
            }
            return Ok(());
        } else if let GatewayState::Unavailable(e) = state {
            bail!("{} isn't usable: {e}", self.runtime);
        }
        if !self.image_present().await {
            progress(&format!("Downloading {} (first run only)", self.settings.image));
            self.pull().await?;
        }
        progress("Creating the Hermes container");
        let args = run_args_for(&self.runtime, &self.settings, &self.home, &self.workspace);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let (ok, _, err) = output(&self.runtime, &refs).await?;
        if !ok {
            bail!("{} run failed: {err}", self.runtime);
        }
        Ok(())
    }

    pub async fn stop(&self) -> Result<()> {
        let (ok, _, err) = output(&self.runtime, &["stop", &self.settings.name]).await?;
        if !ok && !err.contains("No such") {
            bail!("{err}");
        }
        Ok(())
    }

    pub async fn remove(&self) -> Result<()> {
        let _ = output(&self.runtime, &["rm", "-f", &self.settings.name]).await?;
        Ok(())
    }

    pub async fn restart(&self) -> Result<()> {
        let (ok, _, err) = output(&self.runtime, &["restart", &self.settings.name]).await?;
        if !ok {
            bail!("{err}");
        }
        Ok(())
    }

    pub async fn logs(&self, tail: usize) -> Result<String> {
        let t = tail.to_string();
        let (_, out, err) = output(&self.runtime, &["logs", "--tail", &t, &self.settings.name]).await?;
        Ok(format!("{out}\n{err}").trim().to_string())
    }
}

pub struct LocalLauncher {
    pub hermes_bin: PathBuf,
    pub home: PathBuf,
    pub workspace: PathBuf,
    pub log: PathBuf,
}

impl LocalLauncher {
    pub fn new(cfg: &Config, paths: &Paths) -> Result<Self> {
        let bin = if cfg.local.hermes_bin.trim().is_empty() {
            "hermes".to_string()
        } else {
            crate::config::expand_path(&cfg.local.hermes_bin).display().to_string()
        };
        let hermes_bin = which(&bin)
            .with_context(|| format!("can't find the hermes executable ({bin}); install Hermes or set its path in Settings › Hermes"))?;
        Ok(Self {
            hermes_bin,
            home: paths.managed_hermes_home(),
            workspace: paths.workspace(),
            log: paths.logs().join("hermes-gateway.log"),
        })
    }

    fn pid_file(&self) -> PathBuf {
        self.home.join("crew-gateway.pid")
    }

    fn pid(&self) -> Option<u32> {
        std::fs::read_to_string(self.pid_file()).ok()?.trim().parse().ok()
    }

    #[cfg(target_os = "linux")]
    fn alive(pid: u32) -> bool {
        Path::new(&format!("/proc/{pid}")).exists()
            && std::fs::read_to_string(format!("/proc/{pid}/stat")).map(|s| !s.contains(") Z ")).unwrap_or(true)
    }

    /// macOS and other Unixes have no /proc: signal 0 asks whether the process exists.
    #[cfg(all(unix, not(target_os = "linux")))]
    fn alive(pid: u32) -> bool {
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        // SAFETY: signal 0 performs only the existence and permission check.
        i32::try_from(pid).is_ok_and(|p| p > 0 && unsafe { kill(p, 0) } == 0)
    }

    #[cfg(not(unix))]
    fn alive(_pid: u32) -> bool {
        false
    }

    pub fn state(&self) -> GatewayState {
        match self.pid() {
            Some(p) if Self::alive(p) => GatewayState::Running,
            Some(_) => GatewayState::Stopped,
            None => GatewayState::Missing,
        }
    }

    /// Start `hermes gateway run` detached (it keeps serving the bots after Crew closes).
    pub fn up(&self) -> Result<()> {
        if self.state() == GatewayState::Running {
            return Ok(());
        }
        std::fs::create_dir_all(&self.home)?;
        std::fs::create_dir_all(&self.workspace)?;
        if let Some(p) = self.log.parent() {
            std::fs::create_dir_all(p)?;
        }
        let log = std::fs::OpenOptions::new().create(true).append(true).open(&self.log)?;
        let mut cmd = std::process::Command::new(&self.hermes_bin);
        cmd.args(["gateway", "run"])
            .env("HERMES_HOME", &self.home)
            .env("PATH", full_path())
            // Hermes 0.21+ allows one multiplexing gateway per OS user and refuses to start beside
            // the user's own; Crew's gateway serves a separate home, so it gets its own lock dir.
            .env("HERMES_GATEWAY_LOCK_DIR", self.home.join(".crew-gateway-locks"))
            .env_remove("API_SERVER_ENABLED")
            .env_remove("API_SERVER_KEY")
            .env_remove("API_SERVER_PORT")
            .env_remove("API_SERVER_HOST")
            .current_dir(&self.workspace)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let child = cmd.spawn().with_context(|| format!("starting {}", self.hermes_bin.display()))?;
        std::fs::write(self.pid_file(), child.id().to_string())?;
        // Reap it if it dies while we're running, so it doesn't linger as a zombie.
        std::thread::spawn(move || {
            let mut c = child;
            let _ = c.wait();
        });
        Ok(())
    }

    pub fn stop(&self) -> Result<()> {
        if let Some(pid) = self.pid()
            && Self::alive(pid)
        {
            let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
            for _ in 0..50 {
                if !Self::alive(pid) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if Self::alive(pid) {
                let _ = std::process::Command::new("kill").args(["-9", &pid.to_string()]).status();
            }
        }
        let _ = std::fs::remove_file(self.pid_file());
        Ok(())
    }

    pub fn logs(&self, tail: usize) -> String {
        let s = std::fs::read_to_string(&self.log).unwrap_or_default();
        let lines: Vec<&str> = s.lines().collect();
        lines[lines.len().saturating_sub(tail)..].join("\n")
    }
}

/// Poll `/health` until the gateway answers or the timeout passes.
pub async fn wait_healthy(client: &super::HermesClient, timeout: Duration) -> Result<()> {
    let start = std::time::Instant::now();
    let mut last = String::new();
    while start.elapsed() < timeout {
        match client.health().await {
            Ok(()) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    bail!("Hermes didn't come up within {}s ({last})", timeout.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_args_host_and_bridge() {
        let mut cs = ContainerSettings::default();
        let a = run_args(&cs, Path::new("/d/hermes"), Path::new("/d/ws"));
        let s = a.join(" ");
        assert!(s.starts_with("run -d --name crew-hermes --restart unless-stopped"));
        assert!(s.contains("-v /d/hermes:/opt/data"));
        assert!(s.contains("-v /d/ws:/workspace"));
        assert!(s.contains("--network host"));
        assert!(s.contains("HERMES_UID="));
        assert!(s.ends_with("nousresearch/hermes-agent:latest gateway run"));
        cs.network = NetworkMode::Bridge;
        cs.extra_args = "--memory 4g".into();
        let s = run_args(&cs, Path::new("/d/hermes"), Path::new("/d/ws")).join(" ");
        assert!(s.contains("-p 127.0.0.1:18642:18642"));
        assert!(s.contains("--add-host host.docker.internal:host-gateway"));
        assert!(s.contains("--memory 4g nousresearch"));
        assert!(!s.contains("--network host"));
        assert!(!s.contains("--userns"));
        // Rootless Podman keeps the user's id for the bind mounts (unless the user set a userns).
        let s = run_args_for("/usr/bin/podman", &cs, Path::new("/d/hermes"), Path::new("/d/ws")).join(" ");
        assert!(s.contains("--userns=keep-id"));
        cs.extra_args = "--userns=auto".into();
        let s = run_args_for("podman", &cs, Path::new("/d/hermes"), Path::new("/d/ws")).join(" ");
        assert!(!s.contains("keep-id"));
        assert!(!is_podman("/usr/bin/docker") && is_podman("podman-remote"));
    }

    #[test]
    fn spec_hash_tracks_settings() {
        let cs = ContainerSettings::default();
        let h1 = spec_hash(&cs, Path::new("/a"), Path::new("/b"));
        assert_eq!(h1, spec_hash(&cs, Path::new("/a"), Path::new("/b")));
        let mut cs2 = cs.clone();
        cs2.port = 1;
        assert_ne!(h1, spec_hash(&cs2, Path::new("/a"), Path::new("/b")));
    }

    #[test]
    fn which_finds_sh() {
        assert!(which("sh").is_some());
        assert!(which("/definitely/not/here").is_none());
    }
}
