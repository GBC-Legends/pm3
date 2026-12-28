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
        let path = pm3_home_dir_safe().join("daemon.kdl");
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
        let invalid = |why: String| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid daemon.kdl ({why}); restart this user's PM3 service"),
            )
        };
        let file = pm3_common::daemon_files::DaemonFile::parse(content).map_err(invalid)?;
        if URL_SAFE_NO_PAD.decode(&file.token).map(|v| v.len()).ok() != Some(32) {
            return Err(invalid("bad token".into()));
        }
        Ok(Self {
            port: file.port,
            key: file.token,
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
    fn reads_daemon_kdl() {
        let text = format!("port 8046\ntoken \"{TOKEN}\"\n");
        assert_eq!(Config::parse(&text).unwrap().port, 8046);
        let with_api = format!("{text}api \"[::1]:41235\"\n");
        assert_eq!(Config::parse(&with_api).unwrap().port, 8046);
    }
    #[test]
    fn corrupt_daemon_kdl_is_an_error_instead_of_a_panic() {
        for content in [
            "port 1".to_string(),
            "port 1\ntoken \"bad\"".to_string(),
            format!("port 0\ntoken \"{TOKEN}\""),
            format!("port=1\ntoken={TOKEN}"),
        ] {
            assert!(Config::parse(&content).is_err(), "{content}");
        }
    }
}
