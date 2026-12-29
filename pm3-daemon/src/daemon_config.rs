use crate::utils::pm3_safe_dir::pm3_home_dir_safe;
use anyhow::Context;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use pm3_common::daemon_files::Settings;
use rand_core::{OsRng, RngCore};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Write,
    net::{IpAddr, SocketAddr, TcpListener},
    sync::OnceLock,
};

// The `env` of `pm3.kdl`. It goes into the `.env` file of each process
// created afterwards, and nowhere else.
static APP_ENV_DEFAULTS: OnceLock<HashMap<String, String>> = OnceLock::new();
pub(crate) fn app_env_defaults() -> &'static HashMap<String, String> {
    APP_ENV_DEFAULTS.get_or_init(HashMap::new)
}

// `pm3.kdl` as the daemon read it at start.
static SETTINGS: OnceLock<Settings> = OnceLock::new();
pub(crate) fn settings() -> &'static Settings {
    SETTINGS.get_or_init(Settings::default)
}

#[derive(Clone, Debug)]
pub struct DaemonConfig {
    pub port: u16,
    pub key_b64: String,
    key: [u8; 32],
    #[cfg(feature = "http-api")]
    pub metrics_api_port: u16,
    #[cfg(feature = "http-api")]
    pub metrics_api_addr: String,
}

impl DaemonConfig {
    /// Returns the config, the CLI listener and, with the `http-api` feature,
    /// the HTTP API listener.
    pub fn new() -> anyhow::Result<(Self, TcpListener, Option<TcpListener>)> {
        let home = pm3_home_dir_safe();
        fs::create_dir_all(home.join("configs"))?;
        let settings = load_settings(&home)?;
        let value = |name: &str| std::env::var(name).ok();
        let port = |name: &str, file: Option<u16>| -> anyhow::Result<Option<u16>> {
            match value(name) {
                Some(v) => Ok(Some(v.parse().with_context(|| format!("invalid {name}"))?)),
                None => Ok(file),
            }
        };
        // Reserve listeners instead of probing then dropping them. Different
        // users starting simultaneously cannot accidentally select the same port.
        let cli = bind(
            IpAddr::from([127, 0, 0, 1]),
            port("PM3_PORT", settings.port)?,
            8046,
        )?;
        #[cfg(feature = "http-api")]
        let (ip, api) = {
            let ip: IpAddr = value("PM3_IP")
                .or_else(|| settings.api_ip.clone())
                .unwrap_or_else(|| "127.0.0.1".into())
                .parse()
                .context("invalid api-ip")?;
            (
                ip,
                bind(ip, port("PM3_API_PORT", settings.api_port)?, 8096)?,
            )
        };
        #[cfg(feature = "http-api")]
        let api_port = api.local_addr()?.port();
        let defaults = settings.env.clone().into_iter().collect();
        let _ = SETTINGS.set(settings);
        APP_ENV_DEFAULTS
            .set(defaults)
            .map_err(|_| anyhow::anyhow!("daemon configuration initialized twice"))?;
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        let cfg = Self {
            port: cli.local_addr()?.port(),
            key_b64: URL_SAFE_NO_PAD.encode(key),
            key,
            #[cfg(feature = "http-api")]
            metrics_api_addr: ip.to_string(),
            #[cfg(feature = "http-api")]
            metrics_api_port: api_port,
        };
        cli.set_nonblocking(true)?;
        #[cfg(feature = "http-api")]
        {
            api.set_nonblocking(true)?;
            Ok((cfg, cli, Some(api)))
        }
        #[cfg(not(feature = "http-api"))]
        Ok((cfg, cli, None))
    }

    /// Writes `daemon.kdl` (port and key, owner-only), the file the CLI
    /// finds the daemon by, and removes the `config.proc` of pm3 0.6.
    pub fn publish(&self) -> anyhow::Result<()> {
        let home = pm3_home_dir_safe();
        let path = home.join("daemon.kdl");
        let temp = home.join("daemon.kdl.tmp");
        match fs::remove_file(&temp) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        #[allow(unused_mut)]
        let mut text = pm3_common::daemon_files::DaemonFile {
            port: self.port,
            token: self.key_b64.clone(),
        }
        .render();
        #[cfg(feature = "http-api")]
        {
            let ip = match self.metrics_api_addr.as_str() {
                "0.0.0.0" => "127.0.0.1",
                "::" => "::1",
                ip => ip,
            };
            let api = SocketAddr::new(ip.parse()?, self.metrics_api_port);
            text.push_str(&format!("api \"{api}\"\n"));
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(temp, path)?;
        match fs::remove_file(home.join("config.proc")) {
            Ok(()) => println!("[pm3] removed config.proc of pm3 0.6 (now daemon.kdl)"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("[pm3] cannot remove config.proc: {e}"),
        }
        Ok(())
    }

    pub fn key(&self) -> [u8; 32] {
        self.key
    }
}

/// `~/.pm3/pm3.kdl`. A `pm3.env` of pm3 0.6 is moved into it once and
/// removed.
fn load_settings(home: &std::path::Path) -> anyhow::Result<Settings> {
    let path = home.join("pm3.kdl");
    let old = home.join("pm3.env");
    if !path.exists() && old.exists() {
        let mut vars = std::collections::BTreeMap::new();
        for entry in dotenvy::from_path_iter(&old)
            .with_context(|| format!("cannot read {}", old.display()))?
        {
            let (name, value) = entry?;
            vars.insert(name, value);
        }
        let settings =
            Settings::from_dotenv(&vars).map_err(|e| anyhow::anyhow!("{}: {e}", old.display()))?;
        crate::utils::pm3_safe_cfg_handler::Staged::write(
            path.clone(),
            home.join("pm3.kdl.tmp"),
            &settings.render(),
            true,
        )?
        .commit()?;
        fs::remove_file(&old)?;
        println!("[pm3] moved {} into {}", old.display(), path.display());
    }
    match fs::read_to_string(&path) {
        Ok(text) => Settings::parse(&text).map_err(|problems| {
            let all: Vec<String> = problems.iter().map(ToString::to_string).collect();
            anyhow::anyhow!("{} is not valid: {}", path.display(), all.join("; "))
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(anyhow::anyhow!("cannot read {}: {e}", path.display())),
    }
}

fn bind(ip: IpAddr, configured: Option<u16>, default: u16) -> anyhow::Result<TcpListener> {
    let listener = match configured {
        Some(port) => TcpListener::bind((ip, port)),
        None => TcpListener::bind((ip, default)).or_else(|_| TcpListener::bind((ip, 0))),
    };
    listener.with_context(|| {
        format!(
            "cannot bind {}",
            SocketAddr::new(ip, configured.unwrap_or(default))
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn different_users_can_reserve_distinct_ports_but_explicit_conflicts_fail() {
        let ip = "127.0.0.1".parse().unwrap();
        let first = bind(ip, Some(0), 8046).unwrap();
        let used = first.local_addr().unwrap().port();
        assert!(bind(ip, Some(used), 8046).is_err());
        let second = bind(ip, None, used).unwrap();
        assert_ne!(used, second.local_addr().unwrap().port());
    }
}
