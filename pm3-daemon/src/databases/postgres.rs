//! PostgreSQL: `initdb` once, the configuration and `pg_hba.conf` written
//! anew before each start, readiness by the protocol itself, and the
//! application's role, databases and extensions through `psql` as the
//! superuser (peer authentication over the unix socket).

use super::{
    Runtime, Secrets, app_databases, app_role, megabytes, owned_file, private_dir, unquote,
};
use anyhow::{anyhow, bail};
use pm3_common::database::{Tls, is_loopback};
use std::sync::atomic::Ordering;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn quote_conf(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
}

pub fn ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

pub fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn major(rt: &Runtime) -> String {
    rt.build
        .as_ref()
        .map(|b| pm3_common::database::major_of(b.engine, &b.version))
        .unwrap_or_default()
}

pub async fn prepare(rt: &mut Runtime, secrets: &mut Secrets) -> anyhow::Result<()> {
    let _ = secrets;
    #[cfg(unix)]
    {
        rt.stop_signal = libc::SIGINT;
    }
    let owner = rt.owner.clone();
    private_dir(&rt.conf_dir(), &owner)?;
    private_dir(&rt.run_dir(), &owner)?;
    private_dir(&rt.data, &owner)?;
    let major = major(rt);
    let version_file = rt.data.join("PG_VERSION");
    if !version_file.exists() {
        init(rt).await?;
    } else {
        let have = std::fs::read_to_string(&version_file).unwrap_or_default();
        let have = have.trim();
        if have != major {
            bail!(
                "{} holds postgres {have} data, and the engine is postgres {major}; to move the data: pm3 db upgrade {} --to {major}",
                rt.data.display(),
                rt.name
            );
        }
    }
    write_config(rt)?;
    let b = rt
        .build
        .as_ref()
        .ok_or_else(|| anyhow!("no postgres build"))?;
    if let Some(b) = &rt.build {
        for (var, dir) in [
            ("PROJ_DATA", "usr/share/proj"),
            ("GDAL_DATA", "usr/share/gdal"),
        ] {
            if b.dir.join(dir).is_dir() {
                rt.env
                    .insert(var.into(), b.dir.join(dir).to_string_lossy().into_owned());
            }
        }
    }
    rt.exec = Some(b.tool("postgres"));
    rt.args = vec![
        "-c".into(),
        format!(
            "config_file={}",
            rt.conf_dir().join("postgresql.conf").display()
        ),
    ];
    rt.cwd = rt.data.clone();
    Ok(())
}

async fn init(rt: &Runtime) -> anyhow::Result<()> {
    // A directory with something else in it is not ours to fill.
    if std::fs::read_dir(&rt.data)?.next().is_some() {
        bail!(
            "{} is not empty and holds no postgres data (no PG_VERSION); pm3 does not touch data it did not make",
            rt.data.display()
        );
    }
    let mut cmd = rt.tool("initdb")?;
    cmd.arg("-D")
        .arg(&rt.data)
        .args(["-U", &rt.owner.name])
        .args([
            "--auth-local=peer",
            "--auth-host=scram-sha-256",
            "--encoding=UTF8",
            "--locale-provider=builtin",
            "--builtin-locale=C.UTF-8",
            "--locale=C",
            "--no-instructions",
        ]);
    let out = cmd.output().await.map_err(|e| anyhow!("initdb: {e}"))?;
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::write(rt.state.join("init.log"), &log);
    if !out.status.success() {
        let tail: Vec<&str> = log.lines().rev().take(6).collect();
        bail!(
            "initdb failed: {}",
            tail.into_iter().rev().collect::<Vec<_>>().join(" / ")
        );
    }
    Ok(())
}

fn write_config(rt: &Runtime) -> anyhow::Result<()> {
    let db = &rt.settings;
    let mut listen = vec!["127.0.0.1".to_string()];
    if std::net::TcpListener::bind("[::1]:0").is_ok() {
        listen.push("::1".into());
    }
    for a in &db.listen {
        if !listen.contains(a) {
            listen.push(a.clone());
        }
    }
    let memory = db
        .memory
        .or(db.engine.default_memory())
        .unwrap_or(128 << 20);
    let mut preload: Vec<String> = Vec::new();
    for x in &db.extensions {
        let (_, ext, needs) = crate::engines::sources::extension_package(x, &major(rt));
        if needs && !preload.contains(&ext) {
            preload.push(ext);
        }
    }
    for x in &db.custom_extensions {
        if x.preload && !preload.contains(&x.name) {
            preload.push(x.name.clone());
        }
    }
    let mut c =
        String::from("# Written by pm3 before each start; edit the project file instead.\n");
    let mut set = |k: &str, v: String| c.push_str(&format!("{k} = {v}\n"));
    set("data_directory", quote_conf(&rt.data.to_string_lossy()));
    set(
        "hba_file",
        quote_conf(&rt.conf_dir().join("pg_hba.conf").to_string_lossy()),
    );
    set(
        "ident_file",
        quote_conf(&rt.data.join("pg_ident.conf").to_string_lossy()),
    );
    set("listen_addresses", quote_conf(&listen.join(",")));
    set("port", rt.port.unwrap_or(5432).to_string());
    set(
        "unix_socket_directories",
        quote_conf(&rt.run_dir().to_string_lossy()),
    );
    set("unix_socket_permissions", "0700".into());
    set("password_encryption", "'scram-sha-256'".into());
    set("shared_buffers", format!("'{}MB'", megabytes(memory)));
    set("max_wal_size", "'512MB'".into());
    set("temp_file_limit", "'2GB'".into());
    set("logging_collector", "off".into());
    set("log_destination", "'stderr'".into());
    set("jit", "off".into());
    if !preload.is_empty() {
        set("shared_preload_libraries", quote_conf(&preload.join(",")));
    }
    if preload.iter().any(|p| p == "pg_cron") {
        let first = app_databases(db, &rt.project)[0].clone();
        set("cron.database_name", quote_conf(&first));
    }
    match &db.tls {
        Some(Tls::Files { cert, key }) => {
            set("ssl", "on".into());
            set("ssl_cert_file", quote_conf(&cert.to_string_lossy()));
            set("ssl_key_file", quote_conf(&key.to_string_lossy()));
        }
        Some(Tls::SelfSigned) => {
            let (cert, key) = self_signed(rt)?;
            set("ssl", "on".into());
            set("ssl_cert_file", quote_conf(&cert));
            set("ssl_key_file", quote_conf(&key));
        }
        None => set("ssl", "off".into()),
    }
    for (k, v) in &db.settings {
        let (value, was_string) = unquote(v);
        let value =
            if was_string || value.contains(|ch: char| !ch.is_ascii_alphanumeric() && ch != '.') {
                quote_conf(&value)
            } else {
                value
            };
        set(k, value);
    }
    owned_file(&rt.conf_dir().join("postgresql.conf"), &c, &rt.owner)?;

    // Who may connect, and how.
    let method = if db.auth { "scram-sha-256" } else { "trust" };
    let mut hba =
        String::from("# Written by pm3 before each start.\n# TYPE DATABASE USER ADDRESS METHOD\n");
    hba.push_str(&format!("local all {} peer\n", ident(&rt.owner.name)));
    hba.push_str(&format!("local all all {method}\n"));
    hba.push_str(&format!("host all all 127.0.0.1/32 {method}\n"));
    hba.push_str(&format!("host all all ::1/128 {method}\n"));
    if db.listen.iter().any(|a| !is_loopback(a)) {
        let kind = if db.tls.is_some() { "hostssl" } else { "host" };
        let nets: Vec<String> = if db.allow.is_empty() {
            vec!["0.0.0.0/0".into(), "::/0".into()]
        } else {
            db.allow
                .iter()
                .map(|a| {
                    if a.contains('/') {
                        a.clone()
                    } else if a.contains(':') {
                        format!("{a}/128")
                    } else {
                        format!("{a}/32")
                    }
                })
                .collect()
        };
        for n in nets {
            hba.push_str(&format!("{kind} all all {n} {method}\n"));
        }
    }
    owned_file(&rt.conf_dir().join("pg_hba.conf"), &hba, &rt.owner)
}

/// A certificate of its own for `tls "self-signed"`, made once with openssl.
fn self_signed(rt: &Runtime) -> anyhow::Result<(String, String)> {
    let cert = rt.conf_dir().join("server.crt");
    let key = rt.conf_dir().join("server.key");
    if !cert.exists() || !key.exists() {
        let out = std::process::Command::new("openssl")
            .args([
                "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "3650", "-subj",
            ])
            .arg(format!("/CN={}", rt.name))
            .arg("-keyout")
            .arg(&key)
            .arg("-out")
            .arg(&cert)
            .output()
            .map_err(|e| anyhow!("tls \"self-signed\" needs openssl: {e}"))?;
        if !out.status.success() {
            bail!(
                "openssl could not make a certificate: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        #[cfg(unix)]
        for f in [&cert, &key] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o600))?;
            if rt.owner.switch {
                std::os::unix::fs::chown(f, Some(rt.owner.uid), Some(rt.owner.gid))?;
            }
        }
    }
    Ok((
        cert.to_string_lossy().into_owned(),
        key.to_string_lossy().into_owned(),
    ))
}

/// Asks the server over TCP whether it takes connections: a startup
/// message; an authentication request (or any refusal but "starting up")
/// means it does.
pub async fn probe(port: u16) -> Result<(), String> {
    let addr = format!("127.0.0.1:{port}");
    let mut s = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        tokio::net::TcpStream::connect(&addr),
    )
    .await
    .map_err(|_| format!("{addr}: no answer"))?
    .map_err(|e| format!("{addr}: {e}"))?;
    let mut body = Vec::new();
    body.extend(196_608u32.to_be_bytes());
    for (k, v) in [("user", "pm3_probe"), ("database", "postgres")] {
        body.extend(k.as_bytes());
        body.push(0);
        body.extend(v.as_bytes());
        body.push(0);
    }
    body.push(0);
    let mut msg = ((body.len() + 4) as u32).to_be_bytes().to_vec();
    msg.extend(body);
    s.write_all(&msg).await.map_err(|e| e.to_string())?;
    let mut head = [0u8; 5];
    tokio::time::timeout(std::time::Duration::from_secs(3), s.read_exact(&mut head))
        .await
        .map_err(|_| "no answer to the startup message".to_string())?
        .map_err(|e| e.to_string())?;
    match head[0] {
        b'R' => {
            // Read the rest and close: an end without a reset is not logged.
            let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
            let mut rest = vec![0u8; len.saturating_sub(4).min(4096)];
            let _ = s.read_exact(&mut rest).await;
            let _ = s.shutdown().await;
            Ok(())
        }
        b'E' => {
            let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
            let mut rest = vec![0u8; len.saturating_sub(4).min(4096)];
            let _ = s.read_exact(&mut rest).await;
            let mut code = String::new();
            let mut text = String::new();
            for field in rest.split(|b| *b == 0) {
                match field.first() {
                    Some(b'C') => code = String::from_utf8_lossy(&field[1..]).into(),
                    Some(b'M') => text = String::from_utf8_lossy(&field[1..]).into(),
                    _ => {}
                }
            }
            if code == "57P03" { Err(text) } else { Ok(()) }
        }
        other => Err(format!("unexpected answer '{}'", other as char)),
    }
}

pub async fn ready(rt: &Runtime) -> Result<(), String> {
    probe(rt.port.unwrap_or(5432)).await?;
    if rt.provisioned.load(Ordering::Relaxed) {
        return Ok(());
    }
    provision(rt).await.map_err(|e| format!("{e:#}"))?;
    rt.provisioned.store(true, Ordering::Relaxed);
    Ok(())
}

/// The application's role, its databases and extensions. Runs at each
/// start; every statement leaves what is already there.
pub async fn provision(rt: &Runtime) -> anyhow::Result<()> {
    let db = &rt.settings;
    let role = app_role(&rt.project);
    let secrets = Secrets::read(&rt.state);
    let mut sql = String::from("\\set ON_ERROR_STOP on\n");
    sql.push_str(&format!(
        "SELECT 'CREATE ROLE ' || quote_ident({r}) || ' LOGIN' WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = {r})\\gexec\n",
        r = literal(&role)
    ));
    match (db.auth, secrets.get("password")) {
        (true, Some(p)) => sql.push_str(&format!(
            "ALTER ROLE {} WITH LOGIN NOSUPERUSER PASSWORD {};\n",
            ident(&role),
            literal(p)
        )),
        _ => sql.push_str(&format!(
            "ALTER ROLE {} WITH LOGIN NOSUPERUSER PASSWORD NULL;\n",
            ident(&role)
        )),
    }
    let names = app_databases(db, &rt.project);
    for name in &names {
        sql.push_str(&format!(
            "SELECT 'CREATE DATABASE ' || quote_ident({d}) || ' OWNER ' || quote_ident({r}) WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = {d})\\gexec\n",
            d = literal(name),
            r = literal(&role)
        ));
    }
    let major = major(rt);
    let mut exts: Vec<String> = db
        .extensions
        .iter()
        .map(|x| crate::engines::sources::extension_package(x, &major).1)
        .collect();
    exts.extend(db.custom_extensions.iter().map(|x| x.name.clone()));
    for (i, name) in names.iter().enumerate() {
        sql.push_str(&format!("\\connect {}\n", ident(name)));
        sql.push_str(&format!("ALTER SCHEMA public OWNER TO {};\n", ident(&role)));
        sql.push_str("REVOKE ALL ON SCHEMA public FROM PUBLIC;\n");
        for e in &exts {
            // pg_cron lives in one database (cron.database_name, the first).
            if e == "pg_cron" {
                if i == 0 {
                    sql.push_str("CREATE EXTENSION IF NOT EXISTS pg_cron;\n");
                    sql.push_str(&format!(
                        "GRANT USAGE ON SCHEMA cron TO {};\n",
                        ident(&role)
                    ));
                }
                continue;
            }
            sql.push_str(&format!("CREATE EXTENSION IF NOT EXISTS {};\n", ident(e)));
        }
    }
    psql(rt, "postgres", &sql).await.map(|_| ())
}

/// Runs SQL from stdin as the superuser; secrets never go on a command line.
pub async fn psql(rt: &Runtime, database: &str, sql: &str) -> anyhow::Result<String> {
    let mut cmd = rt.tool("psql")?;
    cmd.args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-h"])
        .arg(rt.run_dir())
        .args(["-p", &rt.port.unwrap_or(5432).to_string()])
        .args(["-U", &rt.owner.name, "-d", database, "-f", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| anyhow!("psql: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(sql.as_bytes()).await?;
    }
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        bail!(
            "psql: {}",
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .replace('\n', " / ")
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
