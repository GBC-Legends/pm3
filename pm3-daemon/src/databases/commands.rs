//! `pm3 db`: the address, a shell, a new password, trusting a changed build.

use super::{
    Runtime, Secrets, app_role, connection, mongodb, mysql, new_password, postgres, project_of,
    valkey,
};
use anyhow::{anyhow, bail};
use pm3_common::config::ProcessConfig;
use pm3_common::database::Engine;
use pm3_common::protocol::DbAction;
use serde_json::json;
use std::sync::Arc;

/// Carries out `action` for database `cfg`: `OK <json>`.
pub async fn run(
    action: DbAction,
    cfg: &ProcessConfig,
    reveal: bool,
    arg: Option<String>,
    from: Option<String>,
) -> anyhow::Result<String> {
    let project = project_of(cfg);
    let name = cfg.proc_name.to_string();
    let out = match action {
        DbAction::Url => {
            let c = connection(&project, &name)?;
            json!({
                "name": name,
                "url": c.url(reveal),
                "vars": c.vars(None).into_iter().map(|(k, _)| k).collect::<Vec<_>>(),
            })
        }
        DbAction::Shell => shell(cfg, &project, &name)?,
        DbAction::Rotate => {
            let rt = runtime(&name)?;
            json!({ "name": name, "note": rotate(&rt).await? })
        }
        DbAction::Trust => {
            let rt = runtime(&name)?;
            json!({ "name": name, "note": trust(&rt)? })
        }
        #[cfg(feature = "backups")]
        DbAction::Backup => {
            let rt = runtime(&name)?;
            let block = super::backup::block(&rt, arg.as_deref())?.clone();
            json!({ "name": name, "record": super::backup::run(&rt, &block).await? })
        }
        #[cfg(feature = "backups")]
        DbAction::Backups => {
            let state = super::state_dir(&project, &name);
            json!({
                "name": name,
                "engine": cfg.database.as_ref().map(|d| d.engine),
                "records": super::backup::records(&state),
            })
        }
        #[cfg(feature = "backups")]
        DbAction::Restore => {
            let rt = runtime(&name)?;
            let id = super::backup::restore(&rt, arg.as_deref(), from.as_deref()).await?;
            json!({ "name": name, "note": format!("restored backup {id}"), "engine": rt.engine })
        }
        #[cfg(feature = "backups")]
        DbAction::BackupLog => {
            let settings = cfg
                .database
                .as_ref()
                .ok_or_else(|| anyhow!("{name} is not a database"))?;
            let label = match arg.as_deref() {
                None => settings
                    .backups
                    .first()
                    .map(|b| b.label())
                    .unwrap_or_else(|| "backup".into()),
                Some(l) if l == "backup" || l.starts_with("backup:") => l.to_string(),
                Some(l) => format!("backup:{l}"),
            };
            let path = super::backup::log_path(&super::state_dir(&project, &name), &label);
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            // The last 400 lines.
            let lines: Vec<&str> = text.lines().collect();
            let from = lines.len().saturating_sub(400);
            json!({
                "name": name,
                "block": label,
                "path": path,
                "lines": &lines[from..],
            })
        }
        DbAction::Upgrade => {
            let rt = runtime(&name)?;
            let note = match arg.as_deref() {
                Some("finish") => super::upgrade::finish(&rt)?,
                Some(a) => {
                    let mut parts = a.strip_prefix("to:").unwrap_or(a).split(':');
                    let to = parts.next().unwrap_or_default();
                    let yes = parts.next() == Some("yes");
                    super::upgrade::run(&rt, to, yes).await?
                }
                None => anyhow::bail!("--to VERSION or --finish"),
            };
            json!({ "name": name, "note": note })
        }
        DbAction::Update => {
            let rt = runtime(&name)?;
            let note = super::update::run(&rt, arg.as_deref() == Some("now")).await?;
            json!({ "name": name, "note": note })
        }
        #[cfg(feature = "backups")]
        DbAction::Import => {
            let rt = runtime(&name)?;
            let from = from.ok_or_else(|| anyhow!("import needs --from or --from-file"))?;
            let note = match from.strip_prefix("file:") {
                Some(f) => {
                    super::import::import(&rt, None, Some(std::path::Path::new(f)), arg.as_deref())
                        .await?
                }
                None => super::import::import(&rt, Some(&from), None, arg.as_deref()).await?,
            };
            json!({ "name": name, "note": note, "engine": rt.engine })
        }
        #[cfg(not(feature = "backups"))]
        DbAction::Backup
        | DbAction::Backups
        | DbAction::Restore
        | DbAction::BackupLog
        | DbAction::Import => {
            let _ = (arg, from);
            bail!("this pm3 was built without backups (cargo feature backups)")
        }
    };
    Ok(out.to_string())
}

fn runtime(name: &str) -> anyhow::Result<Arc<Runtime>> {
    super::runtime(name).ok_or_else(|| {
        anyhow!("{name} has not been started by this daemon; start it first: pm3 start {name}")
    })
}

/// The engine's own client, connected as the application.
fn shell(cfg: &ProcessConfig, project: &str, name: &str) -> anyhow::Result<serde_json::Value> {
    let c = connection(project, name)?;
    let rt = runtime(name)?;
    let build = rt
        .build
        .as_ref()
        .ok_or_else(|| anyhow!("{name} has no engine build"))?;
    let mut env: Vec<(String, String)> = vec![("LD_LIBRARY_PATH".into(), build.ld_path())];
    let (tool, args): (&str, Vec<String>) = match rt.engine {
        Engine::Postgres => {
            env.extend(
                c.vars(None)
                    .into_iter()
                    .filter(|(k, _)| k.starts_with("PG")),
            );
            ("psql", Vec::new())
        }
        Engine::Valkey => {
            if let Some(p) = &c.password {
                env.push(("REDISCLI_AUTH".into(), p.clone()));
            }
            (
                "valkey-cli",
                vec![
                    "-h".into(),
                    c.host.clone(),
                    "-p".into(),
                    c.port.unwrap_or(6379).to_string(),
                    "--user".into(),
                    c.user.clone(),
                ],
            )
        }
        Engine::Mysql | Engine::Mariadb => {
            if let Some(p) = &c.password {
                env.push(("MYSQL_PWD".into(), p.clone()));
            }
            (
                mysql::tools(rt.engine).client,
                vec![
                    "-h".into(),
                    c.host.clone(),
                    "-P".into(),
                    c.port.unwrap_or(3306).to_string(),
                    "-u".into(),
                    c.user.clone(),
                    c.database.clone(),
                ],
            )
        }
        Engine::Mongodb => {
            // The password stays out of the command line: mongosh reads the
            // address from its environment.
            env.push(("PM3_MONGODB_URI".into(), c.url(true)));
            (
                "mongosh",
                vec![
                    "--nodb".into(),
                    "--quiet".into(),
                    "--shell".into(),
                    "--eval".into(),
                    "db = connect(process.env.PM3_MONGODB_URI)".into(),
                ],
            )
        }
        Engine::Sqlite => (
            "sqlite3",
            vec![
                c.file
                    .as_ref()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ],
        ),
    };
    let program = build.tool(tool);
    if !program.exists() {
        bail!("{} has no {tool}", cfg.proc_name);
    }
    Ok(json!({ "program": program, "args": args, "env": env }))
}

/// A new password for the application's user, set in the running engine.
/// The processes that use the database get it when they restart.
async fn rotate(rt: &Runtime) -> anyhow::Result<String> {
    if !rt.settings.auth {
        bail!("{} has no password (auth #false)", rt.name);
    }
    if rt.settings.password_env.is_some() {
        bail!(
            "the password of {} comes from its env file (password-env); change it there",
            rt.name
        );
    }
    let mut secrets = Secrets::read(&rt.state);
    let password = new_password();
    match rt.engine {
        Engine::Postgres => {
            let sql = format!(
                "ALTER ROLE {} WITH PASSWORD {};\n",
                postgres::ident(&app_role(&rt.project)),
                postgres::literal(&password)
            );
            postgres::psql(rt, "postgres", &sql).await?;
            secrets.set(&rt.state, "password", &password)?;
        }
        Engine::Valkey => {
            let old = secrets.get("password").map(str::to_string);
            secrets.set(&rt.state, "password", &password)?;
            valkey::write_acl(rt, &mut secrets)?;
            if let Err(e) = valkey::admin(rt, &["ACL", "LOAD"]).await {
                if let Some(old) = old {
                    secrets.set(&rt.state, "password", &old)?;
                    valkey::write_acl(rt, &mut secrets)?;
                }
                bail!("valkey did not take the new password: {e}");
            }
        }
        Engine::Mysql | Engine::Mariadb => {
            mysql::set_password(rt, &password).await?;
            secrets.set(&rt.state, "password", &password)?;
        }
        Engine::Mongodb => {
            mongodb::set_password(rt, &password).await?;
            secrets.set(&rt.state, "password", &password)?;
        }
        Engine::Sqlite => bail!("sqlite has no password"),
    }
    Ok("new password set".into())
}

/// Accepts the files of the build as they are now.
fn trust(rt: &Runtime) -> anyhow::Result<String> {
    let build = rt
        .build
        .as_ref()
        .ok_or_else(|| anyhow!("{} has no engine build", rt.name))?;
    let store = crate::engines::store::Store::new(&pm3_common::paths::pm3_home_dir());
    let changed = store.trust(build)?;
    Ok(if changed.is_empty() {
        format!("{} {} has not changed", build.engine, build.version)
    } else {
        format!(
            "{} {}: {} changed file{} accepted",
            build.engine,
            build.version,
            changed.len(),
            if changed.len() == 1 { "" } else { "s" }
        )
    })
}
