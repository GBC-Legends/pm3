//! MongoDB: `mongod.conf` (YAML) written before each start, the server a
//! replica set of one member (`rs0`), so applications have transactions
//! and change streams.
//!
//! - pm3's own user, `pm3` in `admin` with the role `root`, is made at the
//!   first start under MongoDB's localhost exception, through the server's
//!   unix socket in `run/` (0700, the database's account only). With
//!   `auth`, the members of the set authenticate to each other with a key
//!   in `conf/keyfile` (MongoDB needs one whenever access control is on).
//! - The application's user is made in its first database, with
//!   `readWrite` and `dbAdmin` on each database of `databases`. MongoDB
//!   has no empty databases: each appears with its first write.
//! - `mongosh` runs pm3's scripts from its standard input, so no password
//!   is ever in a command line; `mongodump` and `mongorestore` read theirs
//!   from `conf/tools.yaml` (0600).
//! - Readiness is MongoDB's own `hello` over the port, asked by pm3 itself:
//!   the server answers and is the writable primary.
//! - `auth #false` runs it without access control, as asked; `check` says
//!   what that means.

use super::{Runtime, Secrets, app_databases, app_role, megabytes, owned_file, private_dir};
use anyhow::{Context, anyhow, bail};
use pm3_common::database::{Tls, url_part};
use std::sync::atomic::Ordering;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The replica set's name.
pub const SET: &str = "rs0";

/// `mongod.conf`, as written.
fn conf_file(rt: &Runtime) -> std::path::PathBuf {
    rt.conf_dir().join("mongod.conf")
}

/// What `mongodump` and `mongorestore` read: how to reach the server as pm3.
pub fn tools_file(rt: &Runtime) -> std::path::PathBuf {
    rt.conf_dir().join("tools.yaml")
}

/// The server's unix socket (MongoDB names it after the port).
fn socket(rt: &Runtime) -> std::path::PathBuf {
    rt.run_dir()
        .join(format!("mongodb-{}.sock", rt.port.unwrap_or(27017)))
}

/// A connection string to the socket, as pm3 (`admin`) or nobody.
fn socket_url(rt: &Runtime, auth: Option<&str>) -> String {
    let who = match auth {
        Some(p) => format!("pm3:{}@", url_part(p)),
        None => String::new(),
    };
    let tail = if auth.is_some() {
        "?authSource=admin&directConnection=true"
    } else {
        "?directConnection=true"
    };
    format!(
        "mongodb://{who}{}/{tail}",
        url_part(&socket(rt).to_string_lossy())
    )
}

/// The host the set's one member is known by.
fn member(rt: &Runtime) -> String {
    format!("127.0.0.1:{}", rt.port.unwrap_or(27017))
}

/// A value for `mongod.conf`: YAML reads a JSON string as a string.
fn yaml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// A `settings` value as YAML: strings quoted, `#true`/`#false` booleans,
/// numbers as they are.
fn yaml_value(v: &str) -> String {
    match v {
        "#true" => "true".into(),
        "#false" => "false".into(),
        "#null" => "null".into(),
        _ => {
            let (value, quoted) = super::unquote(v);
            if quoted { yaml_str(&value) } else { value }
        }
    }
}

/// Nested YAML from dotted keys; a later key replaces an earlier one.
#[derive(Default)]
struct Yaml(Vec<(String, Node)>);

enum Node {
    Leaf(String),
    Map(Yaml),
}

impl Yaml {
    fn set(&mut self, path: &str, value: String) {
        let (head, rest) = match path.split_once('.') {
            Some((h, r)) => (h, Some(r)),
            None => (path, None),
        };
        let i = match self.0.iter().position(|(k, _)| k == head) {
            Some(i) => i,
            None => {
                self.0.push((head.to_string(), Node::Map(Yaml::default())));
                self.0.len() - 1
            }
        };
        match rest {
            None => self.0[i].1 = Node::Leaf(value),
            Some(r) => {
                if !matches!(self.0[i].1, Node::Map(_)) {
                    self.0[i].1 = Node::Map(Yaml::default());
                }
                if let Node::Map(m) = &mut self.0[i].1 {
                    m.set(r, value);
                }
            }
        }
    }

    fn write(&self, indent: usize, out: &mut String) {
        for (k, node) in &self.0 {
            match node {
                Node::Leaf(v) => out.push_str(&format!("{:indent$}{k}: {v}\n", "")),
                Node::Map(m) => {
                    out.push_str(&format!("{:indent$}{k}:\n", ""));
                    m.write(indent + 2, out);
                }
            }
        }
    }
}

/// The configuration of one start.
pub fn config_text(rt: &Runtime, tls_pem: Option<&str>) -> String {
    let db = &rt.settings;
    let mut bind = vec!["127.0.0.1".to_string()];
    if std::net::TcpListener::bind("[::1]:0").is_ok() {
        bind.push("::1".into());
    }
    for a in &db.listen {
        if !bind.contains(a) {
            bind.push(a.clone());
        }
    }
    let ipv6 = bind.iter().any(|a| a.contains(':'));
    let memory = db
        .memory
        .or(db.engine.default_memory())
        .unwrap_or(256 << 20);
    // WiredTiger takes no less than a quarter of a GB.
    let cache_gb = (megabytes(memory) as f64 / 1024.0).max(0.25);
    let mut y = Yaml::default();
    y.set("net.bindIp", yaml_str(&bind.join(",")));
    if ipv6 {
        y.set("net.ipv6", "true".into());
    }
    y.set("net.port", rt.port.unwrap_or(27017).to_string());
    y.set("net.unixDomainSocket.enabled", "true".into());
    y.set(
        "net.unixDomainSocket.pathPrefix",
        yaml_str(&rt.run_dir().to_string_lossy()),
    );
    y.set("net.unixDomainSocket.filePermissions", "0700".into());
    if let Some(pem) = tls_pem {
        // TLS for those who ask for it; the others, as before.
        y.set("net.tls.mode", yaml_str("preferTLS"));
        y.set("net.tls.certificateKeyFile", yaml_str(pem));
        y.set("net.tls.allowConnectionsWithoutCertificates", "true".into());
    }
    y.set("storage.dbPath", yaml_str(&rt.data.to_string_lossy()));
    y.set(
        "storage.wiredTiger.engineConfig.cacheSizeGB",
        format!("{cache_gb:.2}"),
    );
    if db.auth {
        y.set("security.authorization", yaml_str("enabled"));
        y.set(
            "security.keyFile",
            yaml_str(&rt.conf_dir().join("keyfile").to_string_lossy()),
        );
    } else {
        y.set("security.authorization", yaml_str("disabled"));
    }
    y.set("replication.replSetName", yaml_str(SET));
    // MongoDB's own default is 5% of the disk, up to 50 GB.
    y.set("replication.oplogSizeMB", "1024".into());
    for (k, v) in &db.settings {
        y.set(k, yaml_value(v));
    }
    let mut c =
        String::from("# Written by pm3 before each start; edit the project file instead.\n");
    y.write(0, &mut c);
    c
}

pub async fn prepare(rt: &mut Runtime, secrets: &mut Secrets) -> anyhow::Result<()> {
    let owner = rt.owner.clone();
    private_dir(&rt.conf_dir(), &owner)?;
    private_dir(&rt.run_dir(), &owner)?;
    private_dir(&rt.data, &owner)?;
    let ours = ["WiredTiger", "storage.bson", "mongod.lock"]
        .iter()
        .any(|f| rt.data.join(f).exists());
    if !ours && std::fs::read_dir(&rt.data)?.next().is_some() {
        bail!(
            "{} is not empty and holds no mongodb data; pm3 does not touch data it did not make",
            rt.data.display()
        );
    }
    let admin = secrets.get_or_make(&rt.state, "admin-password")?;
    // The key the members of the set prove themselves with: made once.
    let key = rt.conf_dir().join("keyfile");
    if !key.exists() {
        use base64::Engine as _;
        let mut bytes = [0u8; 756];
        rand::Rng::fill(&mut rand::thread_rng(), &mut bytes[..]);
        let text = base64::engine::general_purpose::STANDARD.encode(bytes);
        owned_file(&key, &text, &owner)?;
    }
    #[cfg(unix)]
    {
        // mongod takes a key only others cannot read.
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o400))?;
    }
    let pem = tls_pem(rt)?;
    owned_file(&conf_file(rt), &config_text(rt, pem.as_deref()), &owner)?;
    let uri = socket_url(rt, rt.settings.auth.then_some(admin.as_str()));
    owned_file(
        &tools_file(rt),
        &format!(
            "# Written by pm3: how its dump tools reach the server.\nuri: {}\n",
            yaml_str(&uri)
        ),
        &owner,
    )?;
    let b = rt
        .build
        .as_ref()
        .ok_or_else(|| anyhow!("no mongodb build"))?;
    rt.exec = Some(b.tool("mongod"));
    rt.args = vec![
        "--config".into(),
        conf_file(rt).to_string_lossy().into_owned(),
    ];
    rt.cwd = rt.data.clone();
    Ok(())
}

/// `tls`: mongod wants the certificate and its key in one file.
fn tls_pem(rt: &Runtime) -> anyhow::Result<Option<String>> {
    let (cert, key) = match &rt.settings.tls {
        None => return Ok(None),
        Some(Tls::SelfSigned) => super::self_signed(rt)?,
        Some(Tls::Files { cert, key }) => (
            cert.to_string_lossy().into_owned(),
            key.to_string_lossy().into_owned(),
        ),
    };
    let text = format!(
        "{}\n{}\n",
        std::fs::read_to_string(&cert)
            .with_context(|| format!("tls: cannot read {cert}"))?
            .trim_end(),
        std::fs::read_to_string(&key)
            .with_context(|| format!("tls: cannot read {key}"))?
            .trim_end()
    );
    let pem = rt.conf_dir().join("server.pem");
    owned_file(&pem, &text, &rt.owner)?;
    Ok(Some(pem.to_string_lossy().into_owned()))
}

/// A BSON document of `(key, value)` pairs, each an int32 or a string.
fn bson_doc(fields: &[(&str, Bson)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (k, v) in fields {
        match v {
            Bson::Int(n) => {
                body.push(0x10);
                body.extend(k.as_bytes());
                body.push(0);
                body.extend(n.to_le_bytes());
            }
            Bson::Str(s) => {
                body.push(0x02);
                body.extend(k.as_bytes());
                body.push(0);
                body.extend(((s.len() + 1) as i32).to_le_bytes());
                body.extend(s.as_bytes());
                body.push(0);
            }
        }
    }
    let mut doc = ((body.len() + 5) as i32).to_le_bytes().to_vec();
    doc.extend(body);
    doc.push(0);
    doc
}

enum Bson<'a> {
    Int(i32),
    Str(&'a str),
}

/// What `hello` says, of what pm3 reads: `ok`, and whether the server is
/// the writable primary.
#[derive(Debug, Default, PartialEq)]
pub struct Hello {
    pub ok: bool,
    pub primary: bool,
}

/// Reads the top-level `ok` and `isWritablePrimary` of a BSON document.
pub fn read_hello(doc: &[u8]) -> Option<Hello> {
    let len = i32::from_le_bytes(doc.get(..4)?.try_into().ok()?) as usize;
    let doc = doc.get(..len)?;
    let mut at = 4;
    let mut h = Hello::default();
    while at < doc.len() {
        let t = doc[at];
        if t == 0 {
            break;
        }
        at += 1;
        let end = at + doc[at..].iter().position(|&b| b == 0)?;
        let key = std::str::from_utf8(&doc[at..end]).ok()?;
        at = end + 1;
        let i32_at = |p: usize| -> Option<usize> {
            Some(i32::from_le_bytes(doc.get(p..p + 4)?.try_into().ok()?) as usize)
        };
        let size = match t {
            0x01 => {
                if key == "ok" {
                    h.ok = f64::from_le_bytes(doc.get(at..at + 8)?.try_into().ok()?) == 1.0;
                }
                8
            }
            0x02 | 0x0D | 0x0E => 4 + i32_at(at)?,
            0x03 | 0x04 => i32_at(at)?,
            0x05 => 5 + i32_at(at)?,
            0x07 => 12,
            0x08 => {
                if key == "isWritablePrimary" {
                    h.primary = *doc.get(at)? == 1;
                }
                1
            }
            0x09 | 0x11 | 0x12 => 8,
            0x0A | 0x06 | 0xFF | 0x7F => 0,
            0x10 => {
                if key == "ok" {
                    h.ok = i32_at(at)? == 1;
                }
                4
            }
            0x13 => 16,
            _ => return Some(h),
        };
        at += size;
    }
    Some(h)
}

/// `hello` over the port (OP_MSG), without credentials: MongoDB answers
/// it to anyone.
pub async fn hello(port: u16) -> Result<Hello, String> {
    let addr = format!("127.0.0.1:{port}");
    let mut s = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        tokio::net::TcpStream::connect(&addr),
    )
    .await
    .map_err(|_| format!("{addr}: no answer"))?
    .map_err(|e| format!("{addr}: {e}"))?;
    let doc = bson_doc(&[("hello", Bson::Int(1)), ("$db", Bson::Str("admin"))]);
    let mut msg = Vec::new();
    let total = 16 + 4 + 1 + doc.len();
    msg.extend((total as i32).to_le_bytes());
    msg.extend(1i32.to_le_bytes()); // requestID
    msg.extend(0i32.to_le_bytes()); // responseTo
    msg.extend(2013i32.to_le_bytes()); // OP_MSG
    msg.extend(0u32.to_le_bytes()); // flags
    msg.push(0); // a body section
    msg.extend(doc);
    let io = async {
        s.write_all(&msg).await?;
        let mut head = [0u8; 16];
        s.read_exact(&mut head).await?;
        let len = i32::from_le_bytes(head[..4].try_into().unwrap_or_default()) as usize;
        if !(21..=16 << 20).contains(&len) {
            return Err(std::io::Error::other("a reply of no sensible size"));
        }
        let mut rest = vec![0u8; len - 16];
        s.read_exact(&mut rest).await?;
        let _ = s.shutdown().await;
        Ok::<_, std::io::Error>((head, rest))
    };
    let (head, rest) = tokio::time::timeout(std::time::Duration::from_secs(5), io)
        .await
        .map_err(|_| "no reply to hello".to_string())?
        .map_err(|e| e.to_string())?;
    if i32::from_le_bytes(head[12..16].try_into().unwrap_or_default()) != 2013 || rest.len() < 5 {
        return Err("not a MongoDB reply".into());
    }
    // Flags, then the body section (kind 0).
    if rest[4] != 0 {
        return Err("an unexpected reply section".into());
    }
    read_hello(&rest[5..]).ok_or_else(|| "a reply pm3 cannot read".to_string())
}

/// Provisioning one database at a time: `mongosh` takes seconds, and a
/// health check may come again meanwhile.
static PROVISIONING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

use super::PROVISIONING as PROVISIONING_ERROR;

pub async fn ready(rt: &Runtime) -> Result<(), String> {
    let port = rt.port.unwrap_or(27017);
    let h = hello(port).await?;
    if !h.ok {
        return Err("hello was refused".into());
    }
    if !rt.provisioned.load(Ordering::Relaxed) {
        let _one = PROVISIONING.lock().await;
        if !rt.provisioned.load(Ordering::Relaxed) {
            provision(rt)
                .await
                .map_err(|e| format!("{PROVISIONING_ERROR}{e:#}"))?;
            rt.provisioned.store(true, Ordering::Relaxed);
        }
        return Ok(());
    }
    if h.primary {
        Ok(())
    } else {
        Err("not the writable primary of its replica set (yet)".into())
    }
}

/// A JavaScript string.
fn js(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// Runs a script in `mongosh` as the database's account, connected to the
/// socket as `admin` (the variable), pm3 signed in when it can. The script
/// comes on stdin; `PM3-OK` at the end says it ran through.
pub async fn script(rt: &Runtime, body: &str) -> anyhow::Result<String> {
    let admin = Secrets::read(&rt.state)
        .get("admin-password")
        .map(str::to_string)
        .ok_or_else(|| anyhow!("no admin password"))?;
    let text = format!(
        r#"try {{
const admin = connect({url}).getSiblingDB("admin");
const PM3_PASSWORD = {pw};
let signedIn = false;
try {{ signedIn = admin.auth("pm3", PM3_PASSWORD).ok === 1; }} catch (e) {{}}
{body}
print("PM3-OK");
}} catch (e) {{ print("PM3-ERROR " + (e.codeName ? e.codeName + ": " : "") + e.message); quit(3); }}
quit(0);
"#,
        url = js(&socket_url(rt, None)),
        pw = js(&admin),
    );
    quiet_mongosh(rt)?;
    let mut cmd = rt.tool("mongosh")?;
    cmd.args(["--nodb", "--quiet", "--norc"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| anyhow!("mongosh: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes()).await?;
    }
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        child.wait_with_output(),
    )
    .await
    .map_err(|_| anyhow!("mongosh did not finish in 2 minutes"))??;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if let Some(line) = stdout.lines().find(|l| l.contains("PM3-ERROR")) {
        bail!(
            "{}",
            line.split_once("PM3-ERROR ")
                .map_or(line, |(_, e)| e)
                .trim()
        );
    }
    if !stdout.contains("PM3-OK") {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().chain(stdout.lines()).rev().take(4).collect();
        bail!(
            "mongosh: {}",
            tail.into_iter().rev().collect::<Vec<_>>().join(" / ")
        );
    }
    Ok(stdout)
}

/// mongosh's settings in the database's home (its state directory): no
/// usage data to MongoDB Inc. and no update checks from pm3's own runs.
/// Written before the first run, as mongosh would write it.
fn quiet_mongosh(rt: &Runtime) -> anyhow::Result<()> {
    let dir = rt.state.join(".mongodb").join("mongosh");
    let file = dir.join("config");
    if file.exists() {
        return Ok(());
    }
    private_dir(&rt.state.join(".mongodb"), &rt.owner)?;
    private_dir(&dir, &rt.owner)?;
    owned_file(
        &file,
        r#"{"enableTelemetry":false,"updateURL":"","disableGreetingMessage":true}"#,
        &rt.owner,
    )
}

/// The set, pm3's user, the application's user. Runs at each start; each
/// step leaves what is already there.
pub async fn provision(rt: &Runtime) -> anyhow::Result<()> {
    let db = &rt.settings;
    let names = app_databases(db, &rt.project);
    let user = app_role(&rt.project);
    let password = match (db.auth, Secrets::read(&rt.state).get("password")) {
        (true, Some(p)) => Some(p.to_string()),
        (true, None) => bail!("no password for {}", rt.name),
        (false, _) => None,
    };
    let roles: Vec<serde_json::Value> = names
        .iter()
        .flat_map(|d| {
            [
                serde_json::json!({"role": "readWrite", "db": d}),
                serde_json::json!({"role": "dbAdmin", "db": d}),
            ]
        })
        .collect();
    let app_user = match &password {
        Some(p) => format!(
            r#"const app = admin.getSiblingDB({first});
const spec = {{pwd: {pw}, roles: {roles}}};
if (app.getUser({user})) app.updateUser({user}, spec);
else app.createUser(Object.assign({{user: {user}}}, spec));"#,
            first = js(&names[0]),
            user = js(&user),
            pw = js(p),
            roles = serde_json::Value::Array(roles),
        ),
        None => String::new(),
    };
    let body = format!(
        r#"const AUTH = {auth};
const HOST = {host};
const waitPrimary = () => {{
  for (let i = 0; i < 600; i++) {{
    if (admin.runCommand({{hello: 1}}).isWritablePrimary) return;
    sleep(100);
  }}
  throw new Error("the server did not become the primary of its replica set in 60 s");
}};
const initiate = () => {{
  const r = admin.runCommand({{replSetInitiate: {{_id: {set}, members: [{{_id: 0, host: HOST}}]}}}});
  if (r.ok !== 1 && r.codeName !== "AlreadyInitialized") throw new Error("replSetInitiate: " + r.errmsg);
}};
// Another port than before: the one member is known by its new address.
const rehost = () => {{
  const cfg = admin.runCommand({{replSetGetConfig: 1}}).config;
  if (cfg && cfg.members[0].host !== HOST) {{
    cfg.members[0].host = HOST;
    cfg.version += 1;
    const r = admin.runCommand({{replSetReconfig: cfg, force: true}});
    if (r.ok !== 1) throw new Error("replSetReconfig: " + r.errmsg);
  }}
}};
if (signedIn) {{
  if (admin.runCommand({{replSetGetStatus: 1}}).codeName === "NotYetInitialized") initiate();
  rehost();
}} else {{
  // The first start: the localhost exception lets the socket set up the
  // set and pm3's user; without access control, anyone may.
  initiate();
  if (!AUTH) rehost();
}}
waitPrimary();
if (!signedIn) {{
  const r = admin.runCommand({{createUser: "pm3", pwd: PM3_PASSWORD, roles: ["root"]}});
  if (r.ok !== 1) {{
    if (r.code === 51003 && !AUTH) admin.runCommand({{updateUser: "pm3", pwd: PM3_PASSWORD}});
    else throw new Error("pm3's own user: " + r.errmsg);
  }}
  signedIn = admin.auth("pm3", PM3_PASSWORD).ok === 1;
  if (!signedIn) throw new Error("pm3 cannot sign in as its own user");
}}
{app_user}"#,
        host = js(&member(rt)),
        set = js(SET),
        auth = if db.auth { "true" } else { "false" },
    );
    script(rt, &body).await.map(|_| ())
}

/// The new password of the application's user.
pub async fn set_password(rt: &Runtime, password: &str) -> anyhow::Result<()> {
    let names = app_databases(&rt.settings, &rt.project);
    let body = format!(
        r#"if (!signedIn) throw new Error("pm3 cannot sign in to the server");
admin.getSiblingDB({first}).updateUser({user}, {{pwd: {pw}}});"#,
        first = js(&names[0]),
        user = js(&app_role(&rt.project)),
        pw = js(password),
    );
    script(rt, &body).await.map(|_| ())
}

/// After `pm3 db upgrade`: the data takes on the new series' features.
pub async fn set_feature_version(rt: &Runtime, series: &str) -> anyhow::Result<()> {
    let body = format!(
        r#"if (!signedIn && {auth}) throw new Error("pm3 cannot sign in to the server");
const r = admin.runCommand({{setFeatureCompatibilityVersion: {v}, confirm: true}});
if (r.ok !== 1) throw new Error("setFeatureCompatibilityVersion: " + r.errmsg);"#,
        auth = if rt.settings.auth { "true" } else { "false" },
        v = js(series),
    );
    script(rt, &body).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_is_written_and_read() {
        let d = bson_doc(&[("hello", Bson::Int(1)), ("$db", Bson::Str("admin"))]);
        assert_eq!(
            i32::from_le_bytes(d[..4].try_into().unwrap()) as usize,
            d.len()
        );
        // A reply: {topologyVersion: {...}, hosts: ["a"], isWritablePrimary: true, ok: 1.0}
        let mut body = Vec::new();
        let inner = bson_doc(&[("counter", Bson::Int(0))]);
        body.push(0x03);
        body.extend(b"topologyVersion\0");
        body.extend(&inner);
        body.push(0x04);
        body.extend(b"hosts\0");
        body.extend(bson_doc(&[("0", Bson::Str("127.0.0.1:27017"))]));
        body.push(0x08);
        body.extend(b"isWritablePrimary\0");
        body.push(1);
        body.push(0x01);
        body.extend(b"ok\0");
        body.extend(1.0f64.to_le_bytes());
        let mut doc = ((body.len() + 5) as i32).to_le_bytes().to_vec();
        doc.extend(body);
        doc.push(0);
        assert_eq!(
            read_hello(&doc),
            Some(Hello {
                ok: true,
                primary: true
            })
        );
        assert_eq!(read_hello(&[1, 0]), None);
    }

    #[test]
    fn dotted_settings_become_nested_yaml() {
        let mut y = Yaml::default();
        y.set("net.port", "27017".into());
        y.set("storage.wiredTiger.engineConfig.cacheSizeGB", "0.25".into());
        y.set("net.maxIncomingConnections", yaml_value("100"));
        y.set("storage.wiredTiger.engineConfig.cacheSizeGB", "1.00".into());
        y.set("operationProfiling.mode", yaml_value("\"slowOp\""));
        y.set("security.javascriptEnabled", yaml_value("#false"));
        let mut out = String::new();
        y.write(0, &mut out);
        assert_eq!(
            out,
            "net:\n  port: 27017\n  maxIncomingConnections: 100\nstorage:\n  wiredTiger:\n    engineConfig:\n      cacheSizeGB: 1.00\noperationProfiling:\n  mode: \"slowOp\"\nsecurity:\n  javascriptEnabled: false\n"
        );
    }
}
