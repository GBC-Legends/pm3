//! MySQL and MariaDB: the data initialized once (`mysqld
//! --initialize-insecure`, `mariadb-install-db`), `my.cnf` written anew
//! before each start, readiness by the server's greeting, and the
//! application's user and databases made through the client as pm3's own
//! account.
//!
//! pm3's account (`pm3@localhost`) is set at each start by the server's
//! `init_file`, with the password in `secret.kdl`; `root@localhost` of
//! MySQL is locked (MariaDB's answers only to the system's root, through
//! `unix_socket`). The client reads that password from `conf/client.cnf`
//! (0600), never from its command line.

use super::{
    Runtime, Secrets, app_databases, app_role, megabytes, owned_file, private_dir, unquote,
};
use anyhow::{anyhow, bail};
use pm3_common::database::{Engine, Tls, is_loopback};
use std::sync::atomic::Ordering;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The names of the engine's programs.
pub struct Tools {
    pub server: &'static str,
    pub client: &'static str,
    #[cfg_attr(not(feature = "backups"), allow(dead_code))]
    pub dump: &'static str,
}

pub fn tools(engine: Engine) -> Tools {
    match engine {
        Engine::Mariadb => Tools {
            server: "mariadbd",
            client: "mariadb",
            dump: "mariadb-dump",
        },
        _ => Tools {
            server: "mysqld",
            client: "mysql",
            dump: "mysqldump",
        },
    }
}

/// A string for SQL: `'it''s'`, backslashes doubled (both engines read
/// them as escapes by default).
pub fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
}

pub fn ident(s: &str) -> String {
    format!("`{}`", s.replace('`', "``"))
}

fn conf_file(rt: &Runtime) -> std::path::PathBuf {
    rt.conf_dir().join("my.cnf")
}

pub fn client_file(rt: &Runtime) -> std::path::PathBuf {
    rt.conf_dir().join("client.cnf")
}

fn socket(rt: &Runtime) -> std::path::PathBuf {
    rt.run_dir().join("mysqld.sock")
}

/// An option file value: quoted, as both engines read it.
fn opt(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

pub async fn prepare(rt: &mut Runtime, secrets: &mut Secrets) -> anyhow::Result<()> {
    let owner = rt.owner.clone();
    private_dir(&rt.conf_dir(), &owner)?;
    private_dir(&rt.run_dir(), &owner)?;
    private_dir(&rt.data, &owner)?;
    let admin = secrets.get_or_make(&rt.state, "admin-password")?;
    write_config(rt, &admin)?;
    let initialized = rt.data.join("mysql").is_dir();
    if !initialized {
        init(rt).await?;
    }
    let b = rt
        .build
        .as_ref()
        .ok_or_else(|| anyhow!("no {} build", rt.engine))?;
    rt.exec = Some(b.tool(tools(rt.engine).server));
    rt.args = vec![format!("--defaults-file={}", conf_file(rt).display())];
    rt.cwd = rt.data.clone();
    Ok(())
}

fn write_config(rt: &Runtime, admin: &str) -> anyhow::Result<()> {
    let db = &rt.settings;
    let build = rt
        .build
        .as_ref()
        .ok_or_else(|| anyhow!("no {} build", rt.engine))?;
    let mut bind = vec!["127.0.0.1".to_string()];
    if std::net::TcpListener::bind("[::1]:0").is_ok() {
        bind.push("::1".into());
    }
    for a in &db.listen {
        if !bind.contains(a) {
            bind.push(a.clone());
        }
    }
    let memory = db
        .memory
        .or(db.engine.default_memory())
        .unwrap_or(256 << 20);
    let mut c =
        String::from("# Written by pm3 before each start; edit the project file instead.\n");
    c.push_str("[mysqld]\n");
    let mut set = |k: &str, v: String| c.push_str(&format!("{k} = {v}\n"));
    set("basedir", opt(&build.dir.to_string_lossy()));
    set("datadir", opt(&rt.data.to_string_lossy()));
    set(
        "lc_messages_dir",
        opt(&build.dir.join("share").to_string_lossy()),
    );
    if build.dir.join("lib/plugin").is_dir() {
        set(
            "plugin_dir",
            opt(&build.dir.join("lib/plugin").to_string_lossy()),
        );
    }
    set("port", rt.port.unwrap_or(3306).to_string());
    set("bind_address", bind.join(","));
    set("socket", opt(&socket(rt).to_string_lossy()));
    set(
        "pid_file",
        opt(&rt.run_dir().join("mysqld.pid").to_string_lossy()),
    );
    set("skip_name_resolve", "ON".into());
    set("local_infile", "0".into());
    set("general_log", "0".into());
    set("slow_query_log", "0".into());
    set("innodb_buffer_pool_size", format!("{}M", megabytes(memory)));
    set(
        "init_file",
        opt(&rt.conf_dir().join("init.sql").to_string_lossy()),
    );
    if rt.engine == Engine::Mariadb {
        // Not a warning per health check ("aborted connection").
        set("log_warnings", "1".into());
    }
    if rt.engine == Engine::Mysql {
        // The X protocol would open a second port (33060).
        set("mysqlx", "OFF".into());
        // A standalone server needs no binary log; it would fill the disk.
        c.push_str("skip_log_bin\n");
        let mut set = |k: &str, v: String| c.push_str(&format!("{k} = {v}\n"));
        set("secure_file_priv", "NULL".into());
    }
    let mut set = |k: &str, v: String| c.push_str(&format!("{k} = {v}\n"));
    match &db.tls {
        Some(Tls::Files { cert, key }) => {
            set("ssl_cert", opt(&cert.to_string_lossy()));
            set("ssl_key", opt(&key.to_string_lossy()));
        }
        Some(Tls::SelfSigned) => {
            let (cert, key) = super::self_signed(rt)?;
            set("ssl_cert", opt(&cert));
            set("ssl_key", opt(&key));
        }
        None => {}
    }
    for (k, v) in &db.settings {
        let (value, _) = unquote(v);
        set(k, value);
    }
    owned_file(&conf_file(rt), &c, &rt.owner)?;

    // pm3's own account, set at each start; MySQL's root locked.
    let mut init = String::new();
    init.push_str(&format!(
        "CREATE USER IF NOT EXISTS 'pm3'@'localhost' IDENTIFIED BY {};\n",
        literal(admin)
    ));
    init.push_str(&format!(
        "ALTER USER 'pm3'@'localhost' IDENTIFIED BY {};\n",
        literal(admin)
    ));
    init.push_str("GRANT ALL PRIVILEGES ON *.* TO 'pm3'@'localhost' WITH GRANT OPTION;\n");
    if rt.engine == Engine::Mysql {
        init.push_str("ALTER USER IF EXISTS 'root'@'localhost' ACCOUNT LOCK;\n");
    }
    owned_file(&rt.conf_dir().join("init.sql"), &init, &rt.owner)?;

    let client = format!(
        "# Written by pm3: how it reaches the server as its own account.\n[client]\nuser = pm3\npassword = {}\nsocket = {}\n",
        opt(admin),
        opt(&socket(rt).to_string_lossy())
    );
    owned_file(&client_file(rt), &client, &rt.owner)
}

async fn init(rt: &Runtime) -> anyhow::Result<()> {
    if std::fs::read_dir(&rt.data)?.next().is_some() {
        bail!(
            "{} is not empty and holds no {} data; pm3 does not touch data it did not make",
            rt.data.display(),
            rt.engine
        );
    }
    let build = rt
        .build
        .as_ref()
        .ok_or_else(|| anyhow!("no {} build", rt.engine))?;
    let mut cmd = match rt.engine {
        Engine::Mariadb => {
            let mut c = rt.tool("mariadb-install-db")?;
            // Its own options only: the server's init_file is for later starts.
            c.arg("--no-defaults")
                .arg(format!("--basedir={}", build.dir.display()))
                .arg(format!("--datadir={}", rt.data.display()))
                .args([
                    "--auth-root-authentication-method=socket",
                    "--skip-test-db",
                    "--skip-name-resolve",
                ]);
            c
        }
        _ => {
            let mut c = rt.tool("mysqld")?;
            c.arg(format!("--defaults-file={}", conf_file(rt).display()))
                // pm3's account comes from init_file, run at the end.
                .arg("--initialize-insecure");
            c
        }
    };
    let out = cmd
        .output()
        .await
        .map_err(|e| anyhow!("initializing {}: {e}", rt.engine))?;
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::write(rt.state.join("init.log"), &log);
    if !out.status.success() {
        let tail: Vec<&str> = log.lines().rev().take(6).collect();
        // Let the next start try again from an empty directory.
        if let Ok(rd) = std::fs::read_dir(&rt.data) {
            for e in rd.flatten() {
                let p = e.path();
                let _ = if p.is_dir() {
                    std::fs::remove_dir_all(&p)
                } else {
                    std::fs::remove_file(&p)
                };
            }
        }
        bail!(
            "initializing {} failed: {}",
            rt.engine,
            tail.into_iter().rev().collect::<Vec<_>>().join(" / ")
        );
    }
    Ok(())
}

/// The server's greeting on its port: any packet means it takes
/// connections (an error packet too: "too many connections" is an answer).
pub async fn probe(port: u16) -> Result<(), String> {
    let addr = format!("127.0.0.1:{port}");
    let mut s = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        tokio::net::TcpStream::connect(&addr),
    )
    .await
    .map_err(|_| format!("{addr}: no answer"))?
    .map_err(|e| format!("{addr}: {e}"))?;
    let mut head = [0u8; 5];
    tokio::time::timeout(std::time::Duration::from_secs(5), s.read_exact(&mut head))
        .await
        .map_err(|_| "no greeting".to_string())?
        .map_err(|e| e.to_string())?;
    let _ = s.shutdown().await;
    match head[4] {
        10 | 0xff => Ok(()),
        other => Err(format!("unexpected greeting {other}")),
    }
}

use super::PROVISIONING;

pub async fn ready(rt: &Runtime) -> Result<(), String> {
    probe(rt.port.unwrap_or(3306)).await?;
    if rt.provisioned.load(Ordering::Relaxed) {
        return Ok(());
    }
    provision(rt)
        .await
        .map_err(|e| format!("{PROVISIONING}{e:#}"))?;
    rt.provisioned.store(true, Ordering::Relaxed);
    Ok(())
}

/// The hosts the application's user may come from.
fn app_hosts(rt: &Runtime) -> Vec<String> {
    let db = &rt.settings;
    let mut hosts = vec!["localhost".to_string(), "127.0.0.1".into(), "::1".into()];
    if db.listen.iter().any(|a| !is_loopback(a)) {
        if db.allow.is_empty() {
            hosts.push("%".into());
        } else {
            for a in &db.allow {
                hosts.push(host_pattern(a));
            }
        }
    }
    hosts
}

/// `10.0.0.0/8` → `10.0.0.0/255.0.0.0`, the form both engines take.
pub fn host_pattern(cidr: &str) -> String {
    let Some((addr, bits)) = cidr.split_once('/') else {
        return cidr.to_string();
    };
    let (Ok(ip), Ok(bits)) = (addr.parse::<std::net::Ipv4Addr>(), bits.parse::<u32>()) else {
        return cidr.to_string();
    };
    let mask = if bits == 0 {
        0
    } else {
        u32::MAX << (32 - bits.min(32))
    };
    let net = u32::from(ip) & mask;
    format!(
        "{}/{}",
        std::net::Ipv4Addr::from(net),
        std::net::Ipv4Addr::from(mask)
    )
}

/// The application's user and databases. Runs at each start; every
/// statement leaves what is already there.
pub async fn provision(rt: &Runtime) -> anyhow::Result<()> {
    let db = &rt.settings;
    let user = app_role(&rt.project);
    let secrets = Secrets::read(&rt.state);
    let password = match (db.auth, secrets.get("password")) {
        (true, Some(p)) => p.to_string(),
        (true, None) => bail!("no password for {}", rt.name),
        (false, _) => String::new(),
    };
    let hosts = app_hosts(rt);
    let have = sql(
        rt,
        &format!(
            "SELECT Host FROM mysql.user WHERE User = {};\n",
            literal(&user)
        ),
    )
    .await?;
    let mut s = String::new();
    s.push_str("DROP USER IF EXISTS ''@'localhost';\n");
    s.push_str("DROP DATABASE IF EXISTS test;\n");
    for h in have.lines().map(str::trim).filter(|h| !h.is_empty()) {
        if !hosts.iter().any(|x| x == h) {
            s.push_str(&format!(
                "DROP USER IF EXISTS {}@{};\n",
                literal(&user),
                literal(h)
            ));
        }
    }
    let names = app_databases(db, &rt.project);
    for n in &names {
        s.push_str(&format!(
            "CREATE DATABASE IF NOT EXISTS {} CHARACTER SET utf8mb4;\n",
            ident(n)
        ));
    }
    for h in &hosts {
        let who = format!("{}@{}", literal(&user), literal(h));
        let local = h == "localhost" || h == "127.0.0.1" || h == "::1";
        let tls = if db.tls.is_some() && !local {
            " REQUIRE SSL"
        } else {
            ""
        };
        s.push_str(&format!(
            "CREATE USER IF NOT EXISTS {who} IDENTIFIED BY {};\n",
            literal(&password)
        ));
        s.push_str(&format!(
            "ALTER USER {who} IDENTIFIED BY {}{tls};\n",
            literal(&password)
        ));
        for n in &names {
            s.push_str(&format!(
                "GRANT ALL PRIVILEGES ON {}.* TO {who};\n",
                ident(n)
            ));
        }
    }
    sql(rt, &s).await.map(|_| ())
}

/// The new password of the application's user, on every host it has.
pub async fn set_password(rt: &Runtime, password: &str) -> anyhow::Result<()> {
    let user = app_role(&rt.project);
    let mut s = String::new();
    for h in app_hosts(rt) {
        s.push_str(&format!(
            "ALTER USER IF EXISTS {}@{} IDENTIFIED BY {};\n",
            literal(&user),
            literal(&h),
            literal(password)
        ));
    }
    sql(rt, &s).await.map(|_| ())
}

/// Runs SQL from stdin as pm3's account; tab-separated rows come back.
pub async fn sql(rt: &Runtime, statements: &str) -> anyhow::Result<String> {
    let mut cmd = rt.tool(tools(rt.engine).client)?;
    cmd.arg(format!("--defaults-file={}", client_file(rt).display()))
        .args(["--batch", "--skip-column-names"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| anyhow!("{}: {e}", rt.engine))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(statements.as_bytes()).await?;
    }
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        bail!(
            "{}: {}",
            tools(rt.engine).client,
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .replace('\n', " / ")
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_quoting() {
        assert_eq!(host_pattern("10.0.0.0/8"), "10.0.0.0/255.0.0.0");
        assert_eq!(host_pattern("192.168.1.77/24"), "192.168.1.0/255.255.255.0");
        assert_eq!(host_pattern("203.0.113.7"), "203.0.113.7");
        assert_eq!(literal("a'b\\c"), "'a''b\\\\c'");
        assert_eq!(ident("we`ird"), "`we``ird`");
    }
}
