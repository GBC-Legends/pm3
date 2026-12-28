//! `pm3 import`: moves PM2 apps to pm3 one at a time. For each app: stop it
//! in PM2 (freeing its port), start the same command, directory and
//! environment under pm3, check that it stays up, and on failure remove it
//! from pm3 and start it in PM2 again. The PM2 definitions are left in place
//! (stopped) unless `--delete-from-pm2`.

use crate::tcp_connector::{Result, batch, export, send_command, start};
use crate::ui;
use crate::utils::start_helpers::search_in_path;
use crossterm::style::Color;
use pm3_common::config::{
    Kind, MAX_INSTANCES, MAX_KILL_TIMEOUT_MS, MAX_MIN_UPTIME_MS, MAX_RESTART_DELAY_MS,
    MAX_RESTARTS_LIMIT, ProcessConfig, parse_size, validate_env, validate_max_memory,
    validate_proc_name, validate_stop_exit_codes,
};
use pm3_common::protocol::{Command, ErrorReport};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command as Proc;
use std::time::Instant;

pub struct ImportOptions {
    pub apps: Vec<String>,
    pub dry_run: bool,
    pub from: Option<PathBuf>,
    pub delete_from_pm2: bool,
    pub pm2: String,
    pub yes: bool,
    /// Write an infra file instead of moving anything.
    pub to: Option<export::Target>,
}

/// One PM2 app, translated.
#[derive(Debug)]
pub struct Plan {
    pub pm2_id: Option<u64>,
    pub pm2_name: String,
    pub online: bool,
    pub config: ProcessConfig,
    /// Settings pm3 does not have, or values that were changed.
    pub warnings: Vec<String>,
}

/// Keys PM2 adds to an app's environment for its own use.
fn pm2_internal(key: &str, app: &str) -> bool {
    const EXACT: &[&str] = &[
        "NODE_APP_INSTANCE",
        "unique_id",
        "km_link",
        "vizion_running",
        "PWD",
        "OLDPWD",
        "SHLVL",
        "_",
        "name",
        "namespace",
        "status",
        "exec_mode",
        "instances",
        "autorestart",
        "watch",
    ];
    key == app
        || EXACT.contains(&key)
        || key.starts_with("PM2_")
        || key.starts_with("pm2_")
        || key.starts_with("pm_")
        || key.starts_with("axm_")
}

fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a
            .iter()
            .map(|x| match x {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect(),
        Value::String(s) if !s.trim().is_empty() => {
            s.split_whitespace().map(String::from).collect()
        }
        _ => Vec::new(),
    }
}

/// `1000`, `"1000"`, `"10s"`, `"2m"` → milliseconds.
fn millis(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => {
            let s = s.trim();
            let (num, mult) = if let Some(n) = s.strip_suffix("ms") {
                (n, 1)
            } else if let Some(n) = s.strip_suffix('s') {
                (n, 1000)
            } else if let Some(n) = s.strip_suffix('m') {
                (n, 60_000)
            } else if let Some(n) = s.strip_suffix('h') {
                (n, 3_600_000)
            } else {
                (s, 1)
            };
            num.trim().parse::<u64>().ok().map(|n| n * mult)
        }
        _ => None,
    }
}

fn sanitize_name(name: &str) -> String {
    let n: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let n = n.trim_matches('-').to_string();
    if validate_proc_name(&n).is_ok() {
        n
    } else {
        "app".into()
    }
}

/// Translates one entry of `pm2 jlist` (or of a dump file) into a pm3
/// definition.
pub fn plan_app(item: &Value) -> std::result::Result<Plan, ErrorReport> {
    let env = item.get("pm2_env").unwrap_or(item);
    let pm2_name = item["name"]
        .as_str()
        .or_else(|| env["name"].as_str())
        .unwrap_or("app")
        .to_string();
    let mut warnings = Vec::new();
    let name = sanitize_name(&pm2_name);
    if name != pm2_name {
        warnings.push(format!(
            "renamed to '{name}' (pm3 names use letters, digits, '.', '_', '-')"
        ));
    }

    let script = env["pm_exec_path"].as_str().ok_or_else(|| {
        ErrorReport::new(format!(
            "PM2 app '{pm2_name}' has no script path (pm_exec_path)"
        ))
        .hint("re-create it in PM2, or start it by hand: pm3 start ...")
    })?;
    let cwd = env["pm_cwd"]
        .as_str()
        .map(PathBuf::from)
        .or_else(|| Path::new(script).parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("/"));
    let interpreter = env["exec_interpreter"].as_str().unwrap_or("node");
    let args = strings(&env["args"]);

    let (exec, exec_args) = if interpreter == "none" {
        (PathBuf::from(script), args)
    } else {
        let exec = if Path::new(interpreter).is_absolute() {
            PathBuf::from(interpreter)
        } else {
            search_in_path(interpreter).ok_or_else(|| {
                ErrorReport::new(format!(
                    "interpreter '{interpreter}' of PM2 app '{pm2_name}' is not in PATH"
                ))
                .detail("script", script)
                .hint("run pm3 import from the shell PM2 was started from (nvm/asdf change PATH)")
            })?
        };
        let mut a = strings(&env["node_args"]);
        a.extend(strings(&env["interpreter_args"]));
        a.dedup();
        a.push(script.to_string());
        a.extend(args);
        (exec, a)
    };

    let mut cfg = ProcessConfig::new(name, cwd, exec, exec_args);
    if let Some(auto) = env["autorestart"].as_bool() {
        cfg.restart.autorestart = auto;
    }
    if let Some(n) = env["max_restarts"].as_u64() {
        cfg.restart.max_restarts = n.min(MAX_RESTARTS_LIMIT as u64) as _;
    }
    if let Some(ms) = millis(&env["min_uptime"]) {
        cfg.restart.min_uptime_ms = ms.min(MAX_MIN_UPTIME_MS);
    }
    if let Some(ms) = millis(&env["kill_timeout"]) {
        cfg.kill_timeout_ms = ms.min(MAX_KILL_TIMEOUT_MS);
    }

    // The app's environment as PM2 gave it; each pm3 process has its own.
    let mut vars = BTreeMap::new();
    if let Some(map) = env["env"].as_object() {
        for (k, v) in map {
            let Some(v) = v.as_str().map(String::from).or_else(|| match v {
                Value::Number(n) => Some(n.to_string()),
                Value::Bool(b) => Some(b.to_string()),
                _ => None,
            }) else {
                continue;
            };
            if pm2_internal(k, &pm2_name) {
                continue;
            }
            match validate_env(k, &v) {
                Ok(()) => {
                    vars.insert(k.clone(), v);
                }
                Err(e) => warnings.push(format!("left out env {k}: {e}")),
            }
        }
    }
    cfg.env = vars;

    cluster(env, &mut cfg, &mut warnings);
    if let Some(ns) = env["namespace"]
        .as_str()
        .filter(|ns| *ns != "default" && !ns.is_empty())
    {
        match validate_proc_name(ns) {
            Ok(()) => cfg.project = Some(ns.to_string()),
            Err(_) => warnings.push(format!("namespace '{ns}' is not a project name; left out")),
        }
    }
    if env["wait_ready"].as_bool() == Some(true) {
        warnings.push(
            "wait_ready: pm3 does not hear process.send('ready'); it waits min-uptime. \
             To wait for readiness, add a health check: health \"http://127.0.0.1:{port}/health\" \
             or health \"notify\" with READY=1 (sd_notify)"
                .into(),
        );
    }
    if env["watch"].as_bool() == Some(true) || env["watch"].is_array() {
        warnings.push("watch mode is not supported; restart it with pm3 restart".into());
    }
    if let Some(ms) = millis(&env["restart_delay"]).filter(|ms| *ms > 0) {
        cfg.restart.delay_ms = ms.min(MAX_RESTART_DELAY_MS);
    }
    let memory = match &env["max_memory_restart"] {
        Value::Null => None,
        Value::Number(n) => n.as_u64(),
        Value::String(s) if s.trim().is_empty() => None,
        Value::String(s) => match parse_size(s) {
            Ok(b) => Some(b),
            Err(e) => {
                warnings.push(format!("max_memory_restart left out: {e}"));
                None
            }
        },
        other => {
            warnings.push(format!(
                "max_memory_restart left out: {other} is not a size"
            ));
            None
        }
    };
    if let Some(bytes) = memory {
        match validate_max_memory(bytes) {
            Ok(()) => cfg.max_memory = Some(bytes),
            Err(e) => warnings.push(format!("max_memory_restart left out: {e}")),
        }
    }
    let codes: Vec<i32> = match &env["stop_exit_codes"] {
        Value::Array(a) => a
            .iter()
            .filter_map(|v| v.as_i64())
            .map(|c| c as i32)
            .collect(),
        Value::Number(n) => n.as_i64().map(|c| vec![c as i32]).unwrap_or_default(),
        _ => Vec::new(),
    };
    match validate_stop_exit_codes(&codes) {
        Ok(()) => cfg.stop_exit_codes = codes,
        Err(e) => warnings.push(format!("stop_exit_codes left out: {e}")),
    }
    if let Some(expr) = env["cron_restart"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    {
        let fields: Vec<&str> = expr.split_whitespace().collect();
        // PM2 also takes a seconds field first; at second 0 it is the same.
        let five = match fields.as_slice() {
            [s, rest @ ..] if rest.len() == 5 && *s == "0" => rest.join(" "),
            _ => expr.trim().to_string(),
        };
        match pm3_common::cron::Cron::parse(&five) {
            Ok(_) => cfg.cron = Some(five),
            Err(e) => warnings.push(format!("cron_restart \"{expr}\" left out: {e}")),
        }
    }
    if !cfg.exec_name.is_file() {
        warnings.push(format!("{} does not exist here", cfg.exec_name.display()));
    }

    Ok(Plan {
        pm2_id: item["pm_id"].as_u64().or_else(|| env["pm_id"].as_u64()),
        online: env["status"].as_str() == Some("online"),
        pm2_name,
        config: cfg,
        warnings,
    })
}

/// PM2's `instances` (`4`, `"max"`, `0` or `-1` for one per core, `-2`
/// for all cores but two) and `increment_var` → a cluster and its port.
fn cluster(env: &Value, cfg: &mut ProcessConfig, warnings: &mut Vec<String>) {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as i64;
    let wanted = match &env["instances"] {
        Value::Number(n) => n.as_i64().unwrap_or(1),
        Value::String(s) if s == "max" => 0,
        Value::String(s) => s.trim().parse().unwrap_or(1),
        _ => 1,
    };
    let instances = if wanted <= 0 {
        (cores + wanted).max(1)
    } else {
        wanted
    } as u32;
    let mode = env["exec_mode"].as_str().unwrap_or("fork_mode");
    if instances <= 1 {
        if mode.starts_with("cluster") {
            warnings.push("PM2 ran one instance in cluster mode; pm3 runs it as a process".into());
        }
        return;
    }
    cfg.kind = Kind::Cluster;
    cfg.instances = instances.min(MAX_INSTANCES);
    let var = env["increment_var"].as_str().unwrap_or("PORT");
    let base = cfg.env.get(var).and_then(|v| v.trim().parse::<u16>().ok());
    match base {
        Some(port) => {
            cfg.port = Some(port);
            // The cluster gives each instance PORT itself: port + instance.
            cfg.env.remove(var);
            if var != "PORT" {
                warnings.push(format!(
                    "increment_var {var}: pm3 counts up PORT (and PM3_INSTANCE_PORT); read one of those"
                ));
            }
            if mode.starts_with("cluster") && env["increment_var"].is_null() {
                warnings.push(format!(
                    "PM2 shared port {port} among its {instances} instances; in pm3 each listens on its own: {port} to {}. Put a proxy (ferron, nginx) in front",
                    u32::from(port) + instances - 1
                ));
            }
        }
        None => warnings.push(format!(
            "a cluster of {instances}; no {var} to count up, so give each instance its port: port 3000 in the file"
        )),
    }
}

/// Finds `pm2` (pm2.cmd on Windows).
fn pm2_program(pm2: &str) -> std::result::Result<PathBuf, ErrorReport> {
    search_in_path(pm2).ok_or_else(|| {
        ErrorReport::new(format!("'{pm2}' was not found"))
            .detail("searched", "PATH")
            .hint("run pm3 import in the shell where pm2 works, or name it: --pm2 /path/to/pm2")
            .hint("or import from PM2's saved list: pm3 import --from ~/.pm2/dump.pm2")
    })
}

fn run_pm2(pm2: &Path, args: &[&str]) -> std::result::Result<String, String> {
    let out = Proc::new(pm2)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run {}: {e}", pm2.display()))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let text = if err.trim().is_empty() { stdout } else { err };
        Err(format!(
            "pm2 {} exited with {}: {}",
            args.join(" "),
            out.status,
            text.trim().lines().last().unwrap_or("")
        ))
    }
}

/// The JSON array in `pm2 jlist` output (which may start with notices).
fn json_array(text: &str) -> Option<Value> {
    let start = text.find('[')?;
    serde_json::from_str(&text[start..]).ok()
}

fn load(opts: &ImportOptions) -> Result<(Vec<Value>, Option<PathBuf>)> {
    if let Some(file) = &opts.from {
        let text = std::fs::read_to_string(file).map_err(|e| {
            ErrorReport::new("cannot read the PM2 dump file")
                .detail("file", file.display())
                .detail("cause", e)
        })?;
        let list = json_array(&text)
            .and_then(|v| v.as_array().cloned())
            .ok_or_else(|| {
                ErrorReport::new("the PM2 dump file is not a JSON list of apps")
                    .detail("file", file.display())
                    .hint("PM2 writes it with: pm2 save")
            })?;
        return Ok((list, None));
    }
    let pm2 = pm2_program(&opts.pm2)?;
    let text = run_pm2(&pm2, &["jlist"]).map_err(|e| {
        ErrorReport::new("cannot list PM2 apps")
            .detail("cause", e)
            .hint("is the PM2 daemon of this account running? (pm2 ls)")
            .hint("or import from PM2's saved list: pm3 import --from ~/.pm2/dump.pm2")
    })?;
    let list = json_array(&text)
        .and_then(|v| v.as_array().cloned())
        .ok_or_else(|| {
            ErrorReport::new("unexpected output from pm2 jlist")
                .detail("output", text.chars().take(300).collect::<String>())
        })?;
    Ok((list, Some(pm2)))
}

fn preview(plan: &Plan) -> String {
    let mut out = format!(
        "{} {}  {}\n",
        ui::paint(ui::glyphs().running, Color::Cyan),
        ui::bold(&plan.config.proc_name),
        ui::dim(format!(
            "from PM2 '{}'{} · {}",
            plan.pm2_name,
            plan.pm2_id.map(|i| format!(" ({i})")).unwrap_or_default(),
            if plan.online { "online" } else { "not running" }
        ))
    );
    for line in pm3_common::kdl_config::to_kdl(&plan.config).lines() {
        out.push_str(&format!("    {}\n", ui::dim(line)));
    }
    let keys: Vec<&str> = plan.config.env.keys().map(String::as_str).collect();
    out.push_str(&format!(
        "    {} {}\n",
        ui::dim(".env:"),
        if keys.is_empty() {
            "(nothing beyond pm3's base variables)".to_string()
        } else {
            keys.join(", ")
        }
    ));
    for w in &plan.warnings {
        out.push_str(&format!(
            "    {} {w}\n",
            ui::paint(ui::warn_mark(), Color::Yellow)
        ));
    }
    out
}

fn confirm(n: usize, live: bool) -> Result<()> {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        return Err(ErrorReport::new("import needs confirmation")
            .hint("check the plan first: pm3 import --dry-run")
            .hint("then run it without asking: pm3 import --yes"));
    }
    let what = if live {
        "stop each in PM2 and start it under pm3"
    } else {
        "create them under pm3"
    };
    eprint!(
        "{} move {n} app{} ({what})? [y/N] ",
        ui::paint_err(ui::warn_mark(), Color::Yellow),
        if n == 1 { "" } else { "s" }
    );
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    if matches!(answer.trim(), "y" | "Y" | "yes") {
        Ok(())
    } else {
        Err(ErrorReport::new("cancelled; nothing was changed"))
    }
}

pub fn run(opts: ImportOptions) -> Result<()> {
    let (list, pm2) = load(&opts)?;
    let mut plans = Vec::new();
    let mut problems = Vec::new();
    for item in &list {
        let name = item["name"]
            .as_str()
            .or_else(|| item["pm2_env"]["name"].as_str())
            .unwrap_or("?");
        if !opts.apps.is_empty() && !opts.apps.iter().any(|a| a == name) {
            continue;
        }
        match plan_app(item) {
            Ok(p) => plans.push(p),
            Err(e) => problems.push(e),
        }
    }
    for wanted in &opts.apps {
        if !plans.iter().any(|p| &p.pm2_name == wanted)
            && !problems.iter().any(|e| e.message.contains(wanted.as_str()))
        {
            let names: Vec<&str> = list
                .iter()
                .filter_map(|i| i["name"].as_str().or_else(|| i["pm2_env"]["name"].as_str()))
                .collect();
            let mut r = ErrorReport::new(format!("PM2 has no app named '{wanted}'")).detail(
                "PM2 apps",
                if names.is_empty() {
                    "(none)".into()
                } else {
                    names.join(", ")
                },
            );
            if let Some(near) = pm3_common::suggest::closest(wanted, names.iter().copied()) {
                r = r.hint(format!("did you mean '{near}'?"));
            }
            problems.push(r);
        }
    }
    if let Some(target) = &opts.to {
        return write_infra(plans, problems, target);
    }
    // Names already taken in pm3 would start the old pm3 definition instead.
    let existing: Vec<String> = super::status::fetch()?
        .into_iter()
        .map(|p| p.name)
        .collect();
    plans.retain(|p| {
        if existing.contains(&p.config.proc_name) {
            problems.push(
                ErrorReport::new(format!(
                    "pm3 already has a process named '{}'",
                    p.config.proc_name
                ))
                .detail("PM2 app", &p.pm2_name)
                .hint(format!(
                    "to replace it: pm3 delete {} and import again",
                    p.config.proc_name
                )),
            );
            false
        } else {
            true
        }
    });

    if ui::json() && opts.dry_run {
        let rows: Vec<_> = plans
            .iter()
            .map(|p| serde_json::json!({ "pm2_name": p.pm2_name, "pm2_id": p.pm2_id, "online": p.online, "config": p.config, "warnings": p.warnings }))
            .collect();
        println!(
            "{}",
            serde_json::json!({ "ok": problems.is_empty(), "plan": rows, "problems": problems })
        );
        return Ok(());
    }
    if !ui::json() {
        let source = match &opts.from {
            Some(f) => format!("PM2 dump {}", f.display()),
            None => "PM2".into(),
        };
        println!(
            "{} → pm3: {} app{}\n",
            source,
            plans.len(),
            if plans.len() == 1 { "" } else { "s" }
        );
        for p in &plans {
            println!("{}", preview(p));
        }
        for e in &problems {
            eprintln!("{}\n", ui::render_error(e));
        }
    }
    if plans.is_empty() {
        return Err(ErrorReport::new("nothing to import").hint("list PM2 apps with: pm2 ls"));
    }
    if opts.dry_run {
        println!("{}", ui::dim("dry run: nothing was changed"));
        return Ok(());
    }
    if !opts.yes {
        confirm(plans.len(), pm2.is_some())?;
    }

    let mut results = Vec::new();
    for plan in plans {
        results.push(move_one(plan, pm2.as_deref(), opts.delete_from_pm2));
    }
    let moved = results.iter().filter(|o| o.ok()).count();
    if moved > 0 {
        // Make the new set survive a reboot.
        if let Err(e) = send_command(Command::Dump) {
            eprintln!("{}", ui::render_error(&e));
        }
    }
    let reply = pm3_common::protocol::BatchReply {
        action: "moved".into(),
        results,
    };
    if !ui::json() {
        println!();
        println!("{}", batch::render(&reply));
        if moved > 0 {
            println!();
            println!(
                "{} saved to ~/.pm3/configs (one .kdl file each); they start at boot with pm3",
                ui::paint(ui::ok_mark(), Color::Green)
            );
            if pm2.is_some() {
                let mut next =
                    vec!["pm2 save            keep the PM2 apps stopped across PM2 restarts"];
                if !opts.delete_from_pm2 {
                    next.push("pm2 delete NAME     remove an app from PM2 once you are happy");
                }
                next.push(
                    "pm2 unstartup       stop PM2 starting at boot, when nothing is left in it",
                );
                println!("{}", ui::paint("next:", Color::Cyan));
                for n in next {
                    println!("  {n}");
                }
            }
        }
        let failed = reply.results.len() - moved;
        if failed > 0 || !problems.is_empty() {
            std::process::exit(1);
        }
    } else {
        batch::finish(&reply);
    }
    Ok(())
}

/// `--to`: the plans as an infra file. Nothing is started or stopped, and
/// the pm3 daemon is not needed. An app that cannot be translated is an
/// error, not a gap in the file.
fn write_infra(
    plans: Vec<Plan>,
    problems: Vec<ErrorReport>,
    target: &export::Target,
) -> Result<()> {
    if !problems.is_empty() {
        let mut report =
            ErrorReport::new("not every PM2 app can be translated; nothing was written");
        for p in &problems {
            report = report.detail("problem", p);
            report.hints.extend(p.hints.iter().cloned());
        }
        report.hints.dedup();
        return Err(report.hint("or name the apps to take: pm3 import APP ... --to FILE"));
    }
    if plans.is_empty() {
        return Err(ErrorReport::new("nothing to import").hint("list PM2 apps with: pm2 ls"));
    }
    let mut processes: Vec<ProcessConfig> = Vec::new();
    for plan in plans {
        let mut cfg = plan.config;
        cfg.active = plan.online;
        let name = cfg.proc_name.clone();
        for w in &plan.warnings {
            eprintln!(
                "{} {name}: {w}",
                ui::paint_err(ui::warn_mark(), Color::Yellow)
            );
        }
        match processes.iter().find(|p| p.proc_name == name) {
            None => processes.push(cfg),
            // PM2 lists every instance of a cluster as an app of its own.
            Some(first) if first.exec_name == cfg.exec_name && first.exec_args == cfg.exec_args => {
                eprintln!(
                    "{} {name}: PM2 lists each instance; the file has the cluster once",
                    ui::paint_err(ui::warn_mark(), Color::Yellow)
                );
            }
            Some(_) => {
                return Err(ErrorReport::new(format!(
                    "two different PM2 apps would both be named '{name}'; nothing was written"
                ))
                .hint("rename one in PM2 first: pm2 restart ID --name NEW"));
            }
        }
    }
    export::write(processes, target)?;
    if !ui::json() && target.file.as_os_str() != "-" {
        println!(
            "{} stop the apps in PM2, then: pm3 up",
            ui::paint("next:", Color::Cyan)
        );
    }
    Ok(())
}

/// Stop in PM2 → start in pm3 → check → (roll back | optionally delete in PM2).
fn move_one(
    plan: Plan,
    pm2: Option<&Path>,
    delete_from_pm2: bool,
) -> pm3_common::protocol::TargetOutcome {
    let began = Instant::now();
    let name = plan.config.proc_name.clone();
    let pm2_ref = plan
        .pm2_id
        .map(|i| i.to_string())
        .unwrap_or_else(|| plan.pm2_name.clone());
    let mut outcome = pm3_common::protocol::TargetOutcome {
        target: name.clone(),
        id: None,
        name: Some(name.clone()),
        ms: 0,
        note: None,
        error: None,
    };
    let fail = |mut o: pm3_common::protocol::TargetOutcome, e: ErrorReport| {
        o.error = Some(e);
        o.ms = began.elapsed().as_millis() as u64;
        o
    };

    let stop_in_pm2 = plan.online && pm2.is_some();
    if let (true, Some(pm2)) = (stop_in_pm2, pm2)
        && let Err(e) = run_pm2(pm2, &["stop", &pm2_ref])
    {
        return fail(
            outcome,
            ErrorReport::new("could not stop it in PM2; pm3 did not start it").detail("cause", e),
        );
    }
    let rollback = |why: ErrorReport| -> ErrorReport {
        let _ = send_command(Command::Delete {
            targets: vec![name.clone()],
        });
        match (stop_in_pm2, pm2) {
            (true, Some(pm2)) => match run_pm2(pm2, &["restart", &pm2_ref]) {
                Ok(_) => why.hint(format!(
                    "rolled back: running in PM2 again (pm2 restart {pm2_ref})"
                )),
                Err(e) => why
                    .detail("rollback", e)
                    .hint(format!("start it in PM2 by hand: pm2 restart {pm2_ref}")),
            },
            _ => why.hint("removed from pm3 again; nothing else was changed"),
        }
    };

    let reply = match batch::request(
        Command::Start {
            config: plan.config.clone(),
        },
        &format!("starting {name}"),
    ) {
        Ok(r) => r,
        Err(e) => return fail(outcome, rollback(e)),
    };
    if let Some(e) = reply.results.into_iter().find_map(|o| {
        outcome.id = o.id.or(outcome.id);
        o.error
    }) {
        return fail(outcome, rollback(e));
    }
    if let Some(report) = start::watch_first_second(&name) {
        return fail(outcome, rollback(report));
    }
    if !plan.online {
        // It was not running under PM2: keep it stopped here too.
        let _ = send_command(Command::Stop {
            targets: vec![name.clone()],
        });
    }
    let mut notes = Vec::new();
    if stop_in_pm2 {
        notes.push("stopped in PM2".to_string());
    }
    if !plan.online {
        notes.push("saved as stopped, like in PM2".to_string());
    }
    if let (true, Some(pm2)) = (delete_from_pm2, pm2) {
        match run_pm2(pm2, &["delete", &pm2_ref]) {
            Ok(_) => notes.push("deleted from PM2".into()),
            Err(e) => notes.push(format!("still in PM2 ({e})")),
        }
    }
    if !plan.warnings.is_empty() {
        notes.push(format!(
            "{} warning{}",
            plan.warnings.len(),
            if plan.warnings.len() == 1 { "" } else { "s" }
        ));
    }
    outcome.note = (!notes.is_empty()).then(|| notes.join(", "));
    outcome.ms = began.elapsed().as_millis() as u64;
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_settings_come_along() {
        let item = |extra: serde_json::Value| {
            let mut env = serde_json::json!({ "pm_exec_path": "/srv/a.sh", "pm_cwd": "/srv", "exec_interpreter": "none" });
            env.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::json!({ "name": "a", "pm2_env": env })
        };
        let plan = plan_app(&item(serde_json::json!({
            "max_memory_restart": 524288000, "restart_delay": 2000,
            "stop_exit_codes": [0, 2], "cron_restart": "0 0 3 * * *"
        })))
        .unwrap();
        let c = &plan.config;
        assert_eq!(c.max_memory, Some(500 << 20));
        assert_eq!(c.restart.delay_ms, 2000);
        assert_eq!(c.stop_exit_codes, [0, 2]);
        assert_eq!(c.cron.as_deref(), Some("0 3 * * *"));
        let plan = plan_app(&item(serde_json::json!({
            "max_memory_restart": "1G", "stop_exit_codes": 3, "cron_restart": "*/5 * * *"
        })))
        .unwrap();
        assert_eq!(plan.config.max_memory, Some(1 << 30));
        assert_eq!(plan.config.stop_exit_codes, [3]);
        assert!(plan.config.cron.is_none());
        assert!(
            plan.warnings.iter().any(|w| w.contains("cron_restart")),
            "{:?}",
            plan.warnings
        );
    }

    #[test]
    fn translates_a_jlist_entry() {
        let node = if cfg!(windows) {
            "C:\\node.exe"
        } else {
            "/usr/bin/node"
        };
        let item = serde_json::json!({
            "name": "api server", "pm_id": 3,
            "pm2_env": {
                "pm_exec_path": "/srv/api/server.js", "pm_cwd": "/srv/api",
                "exec_interpreter": node, "node_args": ["--max-old-space-size=256"],
                "args": ["--port", "3000"], "status": "online",
                "exec_mode": "cluster_mode", "instances": 2, "namespace": "shop",
                "autorestart": false, "max_restarts": 99999, "min_uptime": "5s", "kill_timeout": 3000,
                "env": { "PORT": "3000", "DEBUG": 1, "PM2_HOME": "/root/.pm2", "pm_id": "3",
                         "api server": "{}", "NODE_APP_INSTANCE": "0", "unique_id": "x" }
            }
        });
        let plan = plan_app(&item).unwrap();
        let c = &plan.config;
        assert_eq!(c.proc_name, "api-server");
        assert_eq!(c.exec_name, PathBuf::from(node));
        assert_eq!(
            c.exec_args,
            [
                "--max-old-space-size=256",
                "/srv/api/server.js",
                "--port",
                "3000"
            ]
        );
        assert_eq!(c.exec_dir, PathBuf::from("/srv/api"));
        assert_eq!(c.project.as_deref(), Some("shop"));
        assert!(!c.restart.autorestart);
        assert_eq!(c.restart.max_restarts as u64, MAX_RESTARTS_LIMIT as u64);
        assert_eq!(c.restart.min_uptime_ms, 5000);
        assert_eq!(c.kill_timeout_ms, 3000);
        assert_eq!(c.env.keys().collect::<Vec<_>>(), ["DEBUG"]);
        assert_eq!(
            (c.kind, c.instances, c.port),
            (Kind::Cluster, 2, Some(3000))
        );
        assert!(plan.online && plan.pm2_id == Some(3));
        assert!(
            plan.warnings
                .iter()
                .any(|w| w.contains("each listens on its own: 3000 to 3001")),
            "{:?}",
            plan.warnings
        );
        assert!(
            plan.warnings.iter().any(|w| w.contains("renamed")),
            "{:?}",
            plan.warnings
        );
    }

    #[test]
    fn binaries_and_dump_entries() {
        let item = serde_json::json!({
            "name": "worker", "pm_exec_path": "/opt/worker", "exec_interpreter": "none",
            "args": "-v --once", "status": "stopped", "pm_cwd": "/opt"
        });
        let plan = plan_app(&item).unwrap();
        assert_eq!(plan.config.exec_name, PathBuf::from("/opt/worker"));
        assert_eq!(plan.config.exec_args, ["-v", "--once"]);
        assert!(!plan.online);
        assert_eq!(json_array("notice\n[1]").unwrap(), serde_json::json!([1]));
        assert_eq!(millis(&serde_json::json!("2m")), Some(120_000));
    }
}
