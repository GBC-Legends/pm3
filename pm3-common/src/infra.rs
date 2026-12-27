//! `infra.pm3.kdl`: the processes of one project, in its repository.
//!
//! ```kdl
//! process "api" format=3 {
//!     exec "node"
//!     args "server.js" "--port" "3000"
//!     cwd "."
//!     active #true
//!     restart autorestart=#true max-restarts=15 min-uptime-ms=1000
//!     kill-timeout-ms 5000
//!     max-log-size-mb 10
//!     env-file ".env"
//! }
//! ```
//!
//! The same strict blocks as the saved files (see [`crate::kdl_config`]), with
//! two things left out because they are not the project's to say: `id` (the
//! daemon numbers processes) and `infra-file` (it is this file).
//!
//! `cwd`, `env-file` and an `exec` with a slash are relative to the file's
//! directory; an `exec` without one is a command, looked up in PATH. `args`
//! are passed as they are written.
//!
//! With `pm3 apply --env NAME`, `env-file "X"` means the file `X.NAME`
//! instead of `X`. It must exist; the two are never merged.

use crate::config::{ProcessConfig, validate_proc_name};
use crate::kdl_config::{Ctx, FORMAT, Layout, Problem, parse_document, quote, settings_of};
use kdl::KdlNode;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

/// The file `pm3 apply` and `pm3 export` use when none is named.
pub const FILE_NAME: &str = "infra.pm3.kdl";

/// Settings of a `process` block in an infra file.
pub const SETTINGS: &[&str] = &[
    "exec",
    "args",
    "cwd",
    "active",
    "restart",
    "kill-timeout-ms",
    "max-log-size-mb",
    "env-file",
];

/// Where a file is read from, and how.
pub struct Source<'a> {
    /// The infra file itself: absolute, symlinks resolved.
    pub file: &'a Path,
    /// `--env NAME`.
    pub env: Option<&'a str>,
    /// Finds a command in PATH.
    pub which: &'a dyn Fn(&str) -> Option<PathBuf>,
}

/// `--env` names end up in file names: letters, digits, `.`, `_`, `-`.
pub fn validate_env_name(name: &str) -> Result<(), String> {
    validate_proc_name(name).map_err(|_| {
        format!("'{name}' is not an environment name (letters, digits, '.', '_', '-')")
    })
}

/// Resolves `.` and `..` without touching the disk.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            // `..` of the root is the root.
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// `X` and `--env NAME` → `X.NAME`.
fn variant(file: &Path, env: &str) -> PathBuf {
    let mut name = file.as_os_str().to_os_string();
    name.push(".");
    name.push(env);
    PathBuf::from(name)
}

/// Reads a whole infra file: every process with absolute paths, the variables
/// of its env file in `env` and the file as its owner; or every problem there
/// is, in the order of the lines. Programs, directories and env files must exist.
pub fn parse(text: &str, source: &Source) -> Result<Vec<ProcessConfig>, Vec<Problem>> {
    let doc = parse_document(text).map_err(|e| vec![e])?;
    let ctx = Ctx { text };
    let mut problems = Vec::new();
    let mut all = Vec::new();
    let mut lines: HashMap<String, usize> = HashMap::new();
    for node in doc.nodes() {
        match process(&ctx, node, source, &mut problems) {
            Some(cfg) => {
                let line = ctx.err(node, "").line;
                if let Some(first) = lines.insert(cfg.proc_name.clone(), line) {
                    problems.push(ctx.err(
                        node,
                        format!(
                            "process \"{}\" is already defined on line {first}",
                            cfg.proc_name
                        ),
                    ));
                }
                all.push(cfg);
            }
            None => continue,
        }
    }
    if doc.nodes().is_empty() {
        problems.push(Problem {
            line: 1,
            message: "no 'process' in the file".into(),
        });
    }
    if problems.is_empty() {
        Ok(all)
    } else {
        problems.sort_by_key(|p| p.line);
        Err(problems)
    }
}

/// `None` when not even the name could be read; otherwise what was read, with
/// the rest in `problems`.
fn process(
    ctx: &Ctx,
    node: &KdlNode,
    source: &Source,
    problems: &mut Vec<Problem>,
) -> Option<ProcessConfig> {
    let name = match ctx.process_name(node) {
        Ok(name) => name,
        Err(e) => {
            problems.push(e);
            return None;
        }
    };
    if Ctx::property(node, "id").is_some() {
        problems.push(ctx.err(
            node,
            format!("process \"{name}\": remove id=; the daemon numbers processes itself"),
        ));
    }
    match ctx.format(node) {
        Ok(Some(FORMAT)) => {}
        Ok(found) => {
            let found = found.map_or("no format".to_string(), |n| format!("format={n}"));
            problems.push(ctx.err(
                node,
                format!("process \"{name}\" has {found}; an infra file needs: process \"{name}\" format={FORMAT} {{ ... }}"),
            ));
            // Its settings follow other rules; more errors would only mislead.
            return None;
        }
        Err(e) => {
            problems.push(e);
            return None;
        }
    }

    let layout = Layout {
        settings: SETTINGS,
        optional: &[],
    };
    let before = problems.len();
    let mut block = ctx.block(node, name.clone(), &layout, problems);
    let readable = problems.len() == before;
    let dir = source.file.parent().unwrap_or(source.file);
    let mut complain = |key: &str, e: String| {
        let at = block.nodes.get(key).copied().unwrap_or(node);
        problems.push(ctx.err(at, format!("{name}: {e}")));
    };

    // Paths are only looked at where the setting itself could be read.
    let cfg = &mut block.cfg;
    if !cfg.exec_name.as_os_str().is_empty() {
        let written = cfg.exec_name.to_string_lossy().into_owned();
        if written.contains(['/', '\\']) {
            cfg.exec_name = normalize(&dir.join(&written));
            if !cfg.exec_name.is_file() {
                complain(
                    "exec",
                    format!("'exec' does not exist: {}", cfg.exec_name.display()),
                );
            }
        } else if let Some(found) = (source.which)(&written) {
            cfg.exec_name = found;
        } else {
            complain(
                "exec",
                format!(
                    "'exec' names the command '{written}', which is not in PATH (a file next to the infra file is written \"./{written}\")"
                ),
            );
            cfg.exec_name = dir.join(&written);
        }
    } else if readable {
        complain("exec", "'exec' is empty".into());
    }
    if !cfg.exec_dir.as_os_str().is_empty() {
        cfg.exec_dir = normalize(&dir.join(&cfg.exec_dir));
        if !cfg.exec_dir.is_dir() {
            complain(
                "cwd",
                format!("'cwd' is not a directory: {}", cfg.exec_dir.display()),
            );
        }
    } else if readable {
        complain(
            "cwd",
            "'cwd' is empty (\".\" is the infra file's directory)".into(),
        );
    }
    if let Some(written) = cfg.env_file.take() {
        let base = normalize(&dir.join(&written));
        let path = match source.env {
            Some(env) => variant(&base, env),
            None => base,
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => match crate::envfile::parse(&text) {
                Ok(vars) => cfg.env = vars,
                Err(e) => complain("env-file", format!("env file {}: {e}", path.display())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let why = match source.env {
                    Some(env) => format!(" (--env {env} of \"{}\")", written.display()),
                    None => String::new(),
                };
                complain(
                    "env-file",
                    format!("env file {} does not exist{why}", path.display()),
                );
            }
            Err(e) => complain(
                "env-file",
                format!("cannot read env file {}: {e}", path.display()),
            ),
        }
        cfg.env_file = Some(path);
    }
    cfg.infra_file = Some(source.file.to_path_buf());
    // Missing paths were reported above.
    problems.extend(
        ctx.invalid_values(node, &block)
            .into_iter()
            .filter(|p| !p.message.starts_with("exec_")),
    );
    Some(block.cfg)
}

/// Writes an infra file for `processes`. Their `exec_name`, `exec_dir` and
/// `env_file` are written as they are, so make them relative first
/// (see [`relative_to`]).
pub fn render(processes: &[ProcessConfig]) -> String {
    let mut out = String::from(
        "// The processes of this project. Start or update them with: pm3 apply\n\
         // Every setting is required. Paths are relative to this file.\n",
    );
    for cfg in processes {
        out.push_str(&format!(
            "\nprocess {} format={FORMAT} {{\n",
            quote(&cfg.proc_name)
        ));
        for (key, value) in settings_of(cfg) {
            if SETTINGS.contains(&key) {
                out.push_str(format!("    {key} {value}").trim_end());
                out.push('\n');
            }
        }
        out.push_str("}\n");
    }
    out
}

/// `path` as an infra file in `dir` writes it: `.`, `./x/y`, or unchanged
/// when it is not inside `dir`.
pub fn relative_to(dir: &Path, path: &Path) -> PathBuf {
    match path.strip_prefix(dir) {
        Ok(rest) if rest.as_os_str().is_empty() => PathBuf::from("."),
        Ok(rest) => {
            let parts: Vec<_> = rest
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            PathBuf::from(format!("./{}", parts.join("/")))
        }
        Err(_) => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project directory with `bin/run`, `.env` and `.env.production`.
    struct Project(PathBuf);

    impl Project {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("pm3-infra-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            std::fs::write(dir.join("bin/run"), "").unwrap();
            std::fs::write(dir.join(".env"), "A=1\n").unwrap();
            std::fs::write(dir.join(".env.production"), "A=2\nB=3\n").unwrap();
            Self(dir)
        }

        fn parse(&self, text: &str, env: Option<&str>) -> Result<Vec<ProcessConfig>, Vec<String>> {
            let node = self.0.join("bin/run");
            parse(
                text,
                &Source {
                    file: &self.0.join(FILE_NAME),
                    env,
                    which: &|c| (c == "node").then(|| node.clone()),
                },
            )
            .map_err(|all| all.iter().map(Problem::to_string).collect())
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn block(name: &str) -> String {
        format!(
            "process \"{name}\" format=3 {{\n    exec \"node\"\n    args \"app.js\"\n    cwd \".\"\n    active #true\n    restart autorestart=#true max-restarts=15 min-uptime-ms=1000\n    kill-timeout-ms 5000\n    max-log-size-mb 10\n    env-file \".env\"\n}}\n"
        )
    }

    #[test]
    fn paths_are_relative_to_the_file() {
        let p = Project::new("paths");
        let text = format!(
            "{}{}",
            block("api"),
            block("worker")
                .replace("\"node\"", "\"./sub/../bin/run\"")
                .replace("cwd \".\"", "cwd \"bin\"")
                .replace("env-file \".env\"", "env-file #null")
        );
        let all = p.parse(&text, None).unwrap();
        assert_eq!(all[0].exec_name, p.0.join("bin/run"));
        assert_eq!(all[0].exec_dir, p.0);
        assert_eq!(all[0].exec_args, ["app.js"]);
        assert_eq!(all[0].infra_file, Some(p.0.join(FILE_NAME)));
        assert_eq!(all[0].env_file, Some(p.0.join(".env")));
        assert_eq!(all[0].env["A"], "1");
        assert_eq!(all[1].exec_name, p.0.join("bin/run"));
        assert_eq!(all[1].exec_dir, p.0.join("bin"));
        assert!(all[1].env_file.is_none() && all[1].env.is_empty());
        assert!(all.iter().all(|c| c.validate().is_ok() && c.id.is_none()));
    }

    #[test]
    fn env_picks_the_variant_and_never_falls_back() {
        let p = Project::new("env");
        let all = p.parse(&block("api"), Some("production")).unwrap();
        assert_eq!(all[0].env_file, Some(p.0.join(".env.production")));
        assert_eq!(all[0].env.len(), 2);
        assert_eq!(all[0].env["A"], "2");
        let err = p.parse(&block("api"), Some("staging")).unwrap_err();
        assert_eq!(err.len(), 1, "{err:?}");
        assert!(err[0].starts_with("line 9: api: env file "), "{err:?}");
        assert!(err[0].contains(".env.staging does not exist"), "{err:?}");
        assert!(validate_env_name("../x").is_err() && validate_env_name("").is_err());
    }

    #[test]
    fn every_lost_line_is_an_error() {
        let p = Project::new("lost");
        for key in SETTINGS {
            let text: String = block("api")
                .lines()
                .filter(|l| !l.trim_start().starts_with(key))
                .map(|l| format!("{l}\n"))
                .collect();
            let err = p.parse(&text, None).unwrap_err();
            assert_eq!(err.len(), 1, "{key}: {err:?}");
            assert!(err[0].contains(&format!("missing '{key}'")), "{err:?}");
        }
    }

    #[test]
    fn all_problems_are_reported_at_once() {
        let p = Project::new("all");
        let text = format!(
            "{}{}{}",
            block("a")
                .replace("\"node\"", "\"nod\"")
                .replace("kill-timeout-ms 5000", "kill-timeout-ms 99999999"),
            block("b")
                .replace("cwd \".\"", "cwd \"nowhere\"")
                .replace("    active #true\n", "    active yes\n    colour 1\n"),
            block("a"),
        );
        let err = p.parse(&text, None).unwrap_err();
        let want = [
            "line 2: a: 'exec' names the command 'nod'",
            "line 7: kill-timeout-ms must be at most",
            "line 14: b: 'cwd' is not a directory",
            "line 15: active must be #true or #false",
            "line 16: unknown setting 'colour'",
            "line 22: process \"a\" is already defined on line 1",
        ];
        assert_eq!(err.len(), want.len(), "{err:#?}");
        for (e, w) in err.iter().zip(want) {
            assert!(e.starts_with(w), "{e} / {w}");
        }
    }

    #[test]
    fn what_belongs_to_the_daemon_is_refused() {
        let p = Project::new("refused");
        for (from, to, want) in [
            ("format=3", "format=3 id=1", "remove id="),
            ("format=3", "format=2", "has format=2; an infra file needs"),
            (" format=3", "", "has no format; an infra file needs"),
            ("format=3", "format=9", "newer pm3"),
            (
                "env-file \".env\"",
                "env-file \".env\"\n infra-file \"/x\"",
                "unknown setting 'infra-file'",
            ),
        ] {
            let err = p.parse(&block("api").replace(from, to), None).unwrap_err();
            assert!(err.len() == 1 && err[0].contains(want), "{want}: {err:?}");
        }
        assert!(p.parse("// nothing\n", None).is_err());
        assert!(p.parse(&block("api")[..60], None).is_err());
    }

    #[test]
    fn rendered_files_read_back() {
        let p = Project::new("render");
        let mut all = p
            .parse(&format!("{}{}", block("a"), block("b")), None)
            .unwrap();
        all[1].exec_args = vec!["x \"y\"".into(), "".into()];
        let written: Vec<ProcessConfig> = all
            .iter()
            .cloned()
            .map(|mut c| {
                c.exec_name = relative_to(&p.0, &c.exec_name);
                c.exec_dir = relative_to(&p.0, &c.exec_dir);
                c.env_file = c.env_file.map(|f| relative_to(&p.0, &f));
                c
            })
            .collect();
        let text = render(&written);
        assert!(text.contains("    cwd \".\"\n"), "{text}");
        assert!(text.contains("    exec \"./bin/run\"\n"), "{text}");
        assert_eq!(p.parse(&text, None).unwrap(), all, "{text}");
    }
}
