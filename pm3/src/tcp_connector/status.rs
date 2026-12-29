use crate::models::process::{Kind, PmProcessStatusInfo, ProcessStatus};
use crate::tcp_connector::{Result, send_command};
use crate::utils::{table, tree};
use pm3_common::protocol::Command;

/// Every process, as the daemon reports it.
pub fn fetch() -> Result<Vec<PmProcessStatusInfo>> {
    Ok(fetch_all()?.0)
}

/// What needs attention: a full disk, a failed backup, an update waiting.
#[derive(Debug, Clone)]
pub struct Notice {
    pub who: String,
    pub level: String,
    pub text: String,
    pub hint: Option<String>,
}

/// The processes and the notices.
pub fn fetch_all() -> Result<(Vec<PmProcessStatusInfo>, Vec<Notice>)> {
    let reply = send_command(Command::List)?;
    // First line: the count; then one `key=value&...` line per process,
    // then one `notice=...` line per notice.
    let mut processes = Vec::new();
    let mut notices = Vec::new();
    for l in reply.lines().skip(1) {
        if l.starts_with("notice=") {
            notices.extend(parse_notice(l));
        } else if let Some(p) = parse_process(l.as_bytes()) {
            processes.push(p);
        }
    }
    Ok((processes, notices))
}

fn parse_notice(line: &str) -> Option<Notice> {
    let mut n = Notice {
        who: String::new(),
        level: "warn".into(),
        text: String::new(),
        hint: None,
    };
    for field in line.split('&') {
        let (k, v) = field.split_once('=')?;
        let v = String::from_utf8_lossy(&percent_decode(v.as_bytes())).into_owned();
        match k {
            "who" => n.who = v,
            "level" => n.level = v,
            "text" => n.text = v,
            "hint" => n.hint = Some(v),
            _ => {}
        }
    }
    (!n.text.is_empty()).then_some(n)
}

/// `! db: disk 93% full (/var)` lines under the table, with the hint.
fn render_notices(notices: &[Notice]) -> String {
    use crossterm::style::Color;
    let mut out = String::new();
    for n in notices {
        let mark = match n.level.as_str() {
            "critical" => crate::ui::paint(crate::ui::glyphs().fail, Color::Red),
            "info" => crate::ui::dim(crate::ui::glyphs().dot),
            _ => crate::ui::paint(crate::ui::glyphs().warn, Color::Yellow),
        };
        out.push_str(&format!("{mark} {}: {}\n", n.who, n.text));
        if let Some(h) = &n.hint {
            out.push_str(&format!("  {}\n", crate::ui::dim(h)));
        }
    }
    out
}

pub struct ListOptions {
    pub targets: Vec<String>,
    pub compact: bool,
    pub flat: bool,
    pub projects: bool,
}

/// Whether `p` is one of `targets`: `@project`, a name, an id, `name:k`.
pub(crate) fn wanted(p: &PmProcessStatusInfo, targets: &[String]) -> bool {
    targets.is_empty()
        || targets.iter().any(|t| match t.strip_prefix('@') {
            Some(project) => p.project.as_deref() == Some(project),
            None => {
                *t == p.name
                    || *t == p.id.to_string()
                    || *t == p.display_name()
                    || *t == p.id_label()
                    || p.project
                        .as_ref()
                        .is_some_and(|pr| *t == format!("{pr}/{}", p.name))
            }
        })
}

/// `pm3 ls`.
pub fn list(opts: ListOptions) -> Result<()> {
    let (all, notices) = fetch_all()?;
    let processes: Vec<PmProcessStatusInfo> = all
        .into_iter()
        .filter(|p| wanted(p, &opts.targets))
        .collect();
    if !opts.targets.is_empty() && processes.is_empty() {
        let projects = opts.targets.iter().any(|t| t.starts_with('@'));
        return Err(pm3_common::protocol::ErrorReport::new(format!(
            "nothing matches {}",
            opts.targets.join(" ")
        ))
        .hint(if projects {
            "the projects are listed by: pm3 ls --projects"
        } else {
            "see everything: pm3 ls"
        }));
    }
    let width = crate::ui::width();
    if crate::ui::json() {
        if opts.flat {
            let rows: Vec<_> = processes.iter().map(table::json_row).collect();
            println!("{}", serde_json::Value::Array(rows));
        } else {
            println!("{}", tree::json(&processes));
        }
    } else if opts.flat {
        print!("{}", table::render(&processes, width));
    } else if opts.projects {
        print!("{}", tree::render_projects(&processes, width));
    } else {
        print!("{}", tree::render(&processes, width, opts.compact));
    }
    // Under the whole list only: `pm3 ls api` is about api.
    if !crate::ui::json() && opts.targets.is_empty() && !notices.is_empty() {
        print!("\n{}", render_notices(&notices));
    }
    Ok(())
}

pub(crate) fn parse_process(line: &[u8]) -> Option<PmProcessStatusInfo> {
    let mut id = 0;
    let mut name: Option<String> = None;
    let mut status = ProcessStatus::Stopped;
    let mut pid = None;
    let mut uptime = None;
    let mut cpu = None;
    let mut mem = None;
    let mut user = None;
    let mut exit_code = None;
    let mut restarts = 0;
    let mut last_exit = None;
    let mut procs = None;
    let mut kind = Kind::Process;
    let mut project = None;
    let mut file = None;
    let mut instance = None;
    let mut instances = 1;
    let mut port = None;
    let mut base_port = None;
    let mut active = true;
    let mut health = None;
    let mut declared = None;
    let mut job_last = None;
    let mut job_at = None;
    let mut job_next = None;
    let mut backups = Vec::new();
    let text = |v: &[u8]| Some(String::from_utf8_lossy(&percent_decode(v)).into_owned());

    for field in line.split(|b| *b == b'&') {
        let eq = match memchr::memchr(b'=', field) {
            Some(p) => p,
            None => continue,
        };

        let (key, value) = (&field[..eq], &field[eq + 1..]);

        match key {
            b"id" => {
                id = atoi(value);
            }
            b"name" => {
                name = text(value);
            }
            b"kind" => {
                kind = match value {
                    b"job" => Kind::Job,
                    b"cluster" => Kind::Cluster,
                    b"database" => Kind::Database,
                    _ => Kind::Process,
                }
            }
            b"project" => project = text(value),
            b"file" => file = text(value),
            b"inst" => instance = Some(atoi(value) as u32),
            b"insts" => instances = atoi(value) as u32,
            b"port" => port = Some(atoi(value) as u16),
            b"base_port" => base_port = Some(atoi(value) as u16),
            b"active" => active = value != b"0",
            b"health" => health = text(value),
            b"decl" => declared = Some(atoi(value) as u32),
            b"job_last" => job_last = text(value),
            b"job_at" => job_at = Some(atoi(value)),
            b"job_next" => job_next = Some(atoi(value) as i64),
            b"bk" => {
                if let Some(v) = text(value) {
                    backups.push(crate::models::process::BackupRow::parse(&v));
                }
            }
            b"status" => {
                status = match value {
                    b"running" => ProcessStatus::Running,
                    b"exited" => ProcessStatus::Exited,
                    b"restarting" => ProcessStatus::Restarting,
                    b"errored" => ProcessStatus::Errored,
                    b"ready" => ProcessStatus::Ready,
                    _ => ProcessStatus::Stopped,
                };
            }
            b"pid" => {
                pid = Some(atoi(value) as u32);
            }
            b"uptime" => {
                uptime = Some(atoi(value));
            }
            b"cpu" => {
                cpu = fast_atof(value);
            }
            b"mem" => {
                mem = Some(atoi(value));
            }
            b"user" => {
                user = Some(String::from_utf8_lossy(value).into_owned());
            }
            b"exit_code" => {
                exit_code = std::str::from_utf8(value).ok().and_then(|v| v.parse().ok());
            }
            b"restarts" => {
                restarts = atoi(value) as u32;
            }
            b"procs" => {
                procs = Some(atoi(value) as u32);
            }
            b"last_exit" => {
                last_exit = std::str::from_utf8(value).ok().and_then(|v| v.parse().ok());
            }
            _ => {}
        }
    }

    Some(PmProcessStatusInfo {
        id,
        name: name?,
        status,
        pid,
        uptime,
        cpu,
        mem,
        user,
        exit_code,
        restarts,
        last_exit,
        procs,
        kind,
        project,
        file,
        instance,
        instances,
        port,
        base_port,
        active,
        health,
        declared,
        job_last,
        job_at,
        job_next,
        backups,
    })
}

/// `%XX` escapes, as the daemon writes text values.
pub(crate) fn percent_decode(v: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len());
    let mut i = 0;
    while i < v.len() {
        if v[i] == b'%'
            && i + 2 < v.len()
            && let Ok(b) =
                u8::from_str_radix(std::str::from_utf8(&v[i + 1..i + 3]).unwrap_or("x"), 16)
        {
            out.push(b);
            i += 3;
        } else {
            out.push(v[i]);
            i += 1;
        }
    }
    out
}

#[inline]
fn atoi(bytes: &[u8]) -> u64 {
    let mut n = 0u64;
    for &b in bytes {
        if !b.is_ascii_digit() {
            break;
        }
        n = n * 10 + (b - b'0') as u64;
    }
    n
}

#[inline]
fn fast_atof(bytes: &[u8]) -> Option<f32> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}
