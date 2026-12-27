use crate::utils::pm3_safe_dir::pm3_home_dir_safe;
use pm3_common::protocol::ErrorReport;
use std::path::PathBuf;
use std::{fs, io};

pub struct Config {
    pub port: u16,
    pub key: String,
    /// Where it was read from.
    pub path: PathBuf,
}

impl Config {
    pub fn load() -> Result<Self, ErrorReport> {
        let path = pm3_home_dir_safe().join("config.proc");
        let user = crate::tcp_connector::user_name();
        let content = fs::read_to_string(&path).map_err(|e| {
            let mut r = ErrorReport::new("cannot find this account's pm3 daemon")
                .detail("looked for", path.display())
                .detail("cause", &e)
                .detail("account", &user);
            if e.kind() == io::ErrorKind::NotFound {
                r = r.detail(
                    "meaning",
                    "the daemon of this account has never started, or HOME points elsewhere",
                );
            }
            if cfg!(windows) {
                r.hint("start the daemon: pm3-daemon (in another terminal)")
            } else {
                r.hint(format!("start it: sudo systemctl start pm3-{user}"))
                    .hint(format!(
                        "not installed for this account? sudo sh install.sh --user {user}"
                    ))
                    .hint("with sudo, use the target account's HOME: sudo -H -u USER pm3 ...")
            }
        })?;
        let mut cfg = Self::parse(&content).map_err(|e| {
            ErrorReport::new("this account's daemon file is damaged")
                .detail("file", path.display())
                .detail("cause", e)
                .hint(format!(
                    "restart the daemon to rewrite it: sudo systemctl restart pm3-{user}"
                ))
        })?;
        cfg.path = path;
        Ok(cfg)
    }

    fn parse(content: &str) -> io::Result<Self> {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid config.proc; restart this user's PM3 service",
            )
        };
        let mut port = None;
        let mut token = None;
        for line in content.lines() {
            if let Some((name, value)) = line.split_once('=') {
                match name.trim() {
                    "port" => port = value.trim().parse::<u16>().ok().filter(|p| *p != 0),
                    "token" => token = Some(value.trim().to_owned()),
                    // Written by daemons built with the optional `http-api` feature
                    // and by older releases; the CLI no longer talks HTTP.
                    "api_addr" => {}
                    _ => {}
                }
            }
        }
        let key = token.ok_or_else(invalid)?;
        if URL_SAFE_NO_PAD.decode(&key).map(|v| v.len()).ok() != Some(32) {
            return Err(invalid());
        }
        Ok(Self {
            port: port.ok_or_else(invalid)?,
            key,
            path: PathBuf::new(),
        })
    }

    pub fn key(&self) -> [u8; 32] {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        URL_SAFE_NO_PAD
            .decode(&self.key)
            .expect("validated key")
            .try_into()
            .expect("validated key length")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TOKEN: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    #[test]
    fn reads_discovery_with_or_without_legacy_api_addr() {
        let current = format!("port=8046\ntoken={TOKEN}");
        assert_eq!(Config::parse(&current).unwrap().port, 8046);
        let legacy = Config::parse(&format!("{current}\napi_addr=[::1]:41235")).unwrap();
        assert_eq!(legacy.port, 8046);
    }
    #[test]
    fn corrupt_discovery_is_an_error_instead_of_a_panic() {
        for content in [
            "port=1",
            "port=1\ntoken=bad",
            &format!("port=0\ntoken={TOKEN}"),
        ] {
            assert!(Config::parse(content).is_err());
        }
    }
}
