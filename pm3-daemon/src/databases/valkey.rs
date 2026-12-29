//! Valkey: a configuration and an ACL file written before each start. The
//! `default` user is off; the application has its own user without the
//! dangerous commands, and pm3 one for itself (health, backups, shutdown).

use super::{Runtime, Secrets, app_role, megabytes, owned_file, private_dir, unquote};
use anyhow::anyhow;
use pm3_common::database::is_loopback;
use std::sync::atomic::Ordering;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub async fn prepare(rt: &mut Runtime, secrets: &mut Secrets) -> anyhow::Result<()> {
    let owner = rt.owner.clone();
    private_dir(&rt.conf_dir(), &owner)?;
    private_dir(&rt.run_dir(), &owner)?;
    private_dir(&rt.data, &owner)?;
    let db = rt.settings.clone();
    let mut bind = vec!["127.0.0.1".to_string()];
    if std::net::TcpListener::bind("[::1]:0").is_ok() {
        bind.push("-::1".into());
    }
    for a in &db.listen {
        if !bind.contains(a) {
            bind.push(a.clone());
        }
    }
    let outside = db.listen.iter().any(|a| !is_loopback(a));
    let memory = db
        .memory
        .or(db.engine.default_memory())
        .unwrap_or(128 << 20);
    let mut c =
        String::from("# Written by pm3 before each start; edit the project file instead.\n");
    let mut set = |k: &str, v: String| c.push_str(&format!("{k} {v}\n"));
    set("bind", bind.join(" "));
    set("port", rt.port.unwrap_or(6379).to_string());
    set("protected-mode", if outside { "no" } else { "yes" }.into());
    set("daemonize", "no".into());
    set("supervised", "no".into());
    set("dir", format!("\"{}\"", rt.data.display()));
    set("logfile", "\"\"".into());
    set(
        "unixsocket",
        format!("\"{}\"", rt.run_dir().join("valkey.sock").display()),
    );
    set("unixsocketperm", "700".into());
    set("maxmemory", format!("{}mb", megabytes(memory)));
    set("maxmemory-policy", "noeviction".into());
    set(
        "aclfile",
        format!("\"{}\"", rt.conf_dir().join("users.acl").display()),
    );
    for (k, v) in &db.settings {
        let (value, _) = unquote(v);
        set(k, value);
    }
    owned_file(&rt.conf_dir().join("valkey.conf"), &c, &owner)?;

    write_acl(rt, secrets)?;

    let b = rt
        .build
        .as_ref()
        .ok_or_else(|| anyhow!("no valkey build"))?;
    rt.exec = Some(b.tool("valkey-server"));
    rt.args = vec![
        rt.conf_dir()
            .join("valkey.conf")
            .to_string_lossy()
            .into_owned(),
    ];
    rt.cwd = rt.data.clone();
    rt.provisioned.store(true, Ordering::Relaxed);
    Ok(())
}

/// The users: pm3's own, the application's, `default` off (or open with
/// `auth #false`).
pub fn write_acl(rt: &Runtime, secrets: &mut Secrets) -> anyhow::Result<()> {
    let db = &rt.settings;
    let owner = rt.owner.clone();
    let admin = secrets.get_or_make(&rt.state, "admin-password")?;
    let sha = |p: &str| pm3_common::net::sha256_hex(p.as_bytes());
    let user = app_role(&rt.project);
    let mut acl = String::new();
    acl.push_str(&format!("user pm3 on #{} ~* &* +@all\n", sha(&admin)));
    if db.auth {
        let password = secrets
            .get("password")
            .ok_or_else(|| anyhow!("no password for {}", rt.name))?
            .to_string();
        acl.push_str("user default off\n");
        acl.push_str(&format!(
            "user {user} on #{} ~* &* +@all -@dangerous\n",
            sha(&password)
        ));
    } else {
        // No password, as asked: everyone who reaches it may use it.
        acl.push_str("user default on nopass ~* &* +@all\n");
        acl.push_str(&format!("user {user} on nopass ~* &* +@all\n"));
    }
    owned_file(&rt.conf_dir().join("users.acl"), &acl, &owner)
}

/// One command as pm3's user; the first line of the answer.
pub async fn admin(rt: &Runtime, args: &[&str]) -> Result<String, String> {
    let admin = Secrets::read(&rt.state)
        .get("admin-password")
        .map(str::to_string)
        .ok_or("no admin password")?;
    command_after_auth(rt.port.unwrap_or(6379), &admin, args).await
}

/// `PING` as pm3's user: `+PONG` is ready, `-LOADING` is not yet.
pub async fn ready(rt: &Runtime) -> Result<(), String> {
    let admin = Secrets::read(&rt.state)
        .get("admin-password")
        .map(str::to_string)
        .ok_or("no admin password")?;
    let reply = command_after_auth(rt.port.unwrap_or(6379), &admin, &["PING"]).await?;
    if reply.starts_with("+PONG") {
        Ok(())
    } else {
        Err(reply.trim().to_string())
    }
}

fn resp(args: &[&str]) -> Vec<u8> {
    let mut out = format!("*{}\r\n", args.len()).into_bytes();
    for a in args {
        out.extend(format!("${}\r\n", a.len()).as_bytes());
        out.extend(a.as_bytes());
        out.extend(b"\r\n");
    }
    out
}

async fn command_after_auth(port: u16, admin: &str, args: &[&str]) -> Result<String, String> {
    let mut s = connect(port).await?;
    let mut req = resp(&["AUTH", "pm3", admin]);
    req.extend(resp(args));
    s.write_all(&req).await.map_err(|e| e.to_string())?;
    let auth = read_line(&mut s).await?;
    if !auth.starts_with("+OK") {
        return Err(auth.trim().to_string());
    }
    read_line(&mut s).await
}

async fn connect(port: u16) -> Result<tokio::net::TcpStream, String> {
    let addr = format!("127.0.0.1:{port}");
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        tokio::net::TcpStream::connect(&addr),
    )
    .await
    .map_err(|_| format!("{addr}: no answer"))?
    .map_err(|e| format!("{addr}: {e}"))
}

async fn read_line(s: &mut tokio::net::TcpStream) -> Result<String, String> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = tokio::time::timeout(std::time::Duration::from_secs(3), s.read(&mut byte))
            .await
            .map_err(|_| "no answer".to_string())?
            .map_err(|e| e.to_string())?;
        if n == 0 || byte[0] == b'\n' || buf.len() > 4096 {
            break;
        }
        buf.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}
