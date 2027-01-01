//! What `infra.pm3.kdl` and `pm3.kdl` take: nodes, values, defaults and a
//! line on each. `pm3 schema` prints it, `pm3 explain PATH` prints one node,
//! and the site's reference is made from `pm3 schema --json`. The tests
//! below hold it to the parser: every setting the parser takes is here, and
//! nothing else.

use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Node {
    pub name: &'static str,
    /// What the node's value is: `string`, `duration`, `size`, `bool`,
    /// `integer`, `cron`, `strings`; empty for a block with no value.
    #[serde(skip_serializing_if = "str::is_empty")]
    pub value: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<&'static str>,
    /// The values it takes, when there are only a few.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub values: &'static [&'static str],
    /// `key=value` properties after the value.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub props: &'static [&'static str],
    /// May be given more than once.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub repeat: bool,
    pub doc: &'static str,
    /// The pm3 version it came in, where that is after 0.7.
    #[serde(skip_serializing_if = "str::is_empty")]
    pub since: &'static str,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub children: &'static [Node],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub example: Option<&'static str>,
}

const fn n(name: &'static str, value: &'static str, doc: &'static str) -> Node {
    Node {
        name,
        value,
        default: None,
        values: &[],
        props: &[],
        repeat: false,
        doc,
        since: "",
        children: &[],
        example: None,
    }
}

impl Node {
    const fn def(mut self, d: &'static str) -> Self {
        self.default = Some(d);
        self
    }
    const fn vals(mut self, v: &'static [&'static str]) -> Self {
        self.values = v;
        self
    }
    const fn props(mut self, p: &'static [&'static str]) -> Self {
        self.props = p;
        self
    }
    const fn rep(mut self) -> Self {
        self.repeat = true;
        self
    }
    const fn new8(mut self) -> Self {
        self.since = "0.8.0";
        self
    }
    const fn new81(mut self) -> Self {
        self.since = "0.8.1";
        self
    }
    const fn kids(mut self, c: &'static [Node]) -> Self {
        self.children = c;
        self
    }
    const fn ex(mut self, e: &'static str) -> Self {
        self.example = Some(e);
        self
    }

    pub fn child(&self, name: &str) -> Option<&'static Node> {
        self.children.iter().find(|c| c.name == name)
    }
}

const HEALTH: &[Node] = &[
    n("interval", "duration", "Time between checks once it is up.").def("10s"),
    n("timeout", "duration", "How long one check may take.").def("3s"),
    n(
        "retries",
        "integer",
        "Failed checks in a row before it is unhealthy.",
    )
    .def("3"),
    n(
        "passes",
        "integer",
        "Good checks in a row before it is healthy.",
    )
    .def("1"),
    n(
        "start-period",
        "duration",
        "Time after a start when failed checks do not count.",
    )
    .def("30s"),
    n(
        "start-interval",
        "duration",
        "Time between checks during start-period.",
    )
    .def("1s"),
    n("method", "string", "HTTP method of an http check.").def("GET"),
    n(
        "expect-status",
        "string",
        "Status codes that pass: 200, \"2xx\", \"200-299\".",
    )
    .def("2xx"),
    n("body-regex", "string", "The response body must match it."),
    n(
        "headers",
        "",
        "Request headers, one per child: Authorization \"Bearer x\".",
    ),
    n(
        "max-response",
        "size",
        "Read no more of the body than this.",
    ),
    n(
        "on-unhealthy",
        "string",
        "What pm3 does when it turns unhealthy.",
    )
    .def("restart")
    .vals(&["restart", "none"]),
];

const ALERT_RULES: &[Node] = &[
    n(
        "memory",
        "size",
        "Above this for a while: a notice and an alert.",
    )
    .props(&["for"])
    .new8(),
    n("cpu", "string", "Above this share (\"90%\") for a while.")
        .props(&["for"])
        .new8(),
    n(
        "restarts",
        "integer",
        "More restarts than this in the window.",
    )
    .props(&["in"])
    .new8(),
    n(
        "disk",
        "string",
        "Its data's disk fuller than this (\"85%\").",
    )
    .new8(),
    n("backup-age", "duration", "No good backup for this long.").new8(),
];

/// Every kind of entity takes these.
const RUN: Node = n(
    "run",
    "string",
    "The command: one line, split as a shell would, or the words one by one.",
)
.ex("run \"node server.js\"");
const CWD: Node = n("cwd", "string", "Where it runs.").def("the file's directory");
const ACTIVE: Node = n(
    "active",
    "bool",
    "#false: defined, but pm3 up does not start it.",
)
.def("#true");
const ENV_FILE: Node = n("env-file", "string", "A file of KEY=value lines for it.");
const KILL_TIMEOUT: Node = n(
    "kill-timeout",
    "duration",
    "How long a stop waits after SIGTERM before SIGKILL.",
)
.def("5s");
const STOP_CODES: Node = n(
    "stop-exit-codes",
    "integers",
    "Exit codes that mean it stopped on purpose: no restart.",
);
const MAX_MEMORY: Node = n(
    "max-memory",
    "size",
    "Restart it when its process tree uses more.",
);
const MAX_LOG: Node = n("max-log-size", "size", "Rotate its log at this size.").def("10MB");
const LOG_TS: Node = n(
    "log-timestamps",
    "bool",
    "Put the time before each log line.",
);
const LOG_DIR: Node = n("log-dir", "string", "Where its logs go.").def("~/.pm3/logs");
const DEPENDS: Node = n(
    "depends-on",
    "strings",
    "Started after these, and stopped before them.",
);
const USES: Node = n(
    "uses",
    "strings",
    "Databases it connects to: DATABASE_URL (or env=) and the engine's variables are set, and it starts after they are ready.",
)
.props(&["env"])
.rep()
.new8()
.ex("uses \"db\"");
const ALERTS: Node = n("alerts", "", "Rules of its own, over the ones in pm3.kdl.")
    .kids(ALERT_RULES)
    .new8();
const TIER: Node = n(
    "tier",
    "duration",
    "A tier of the metrics history: a point (average and maximum) every this long, kept keep=. Up to 4, each step a multiple of the one before; listing any replaces the defaults (1s/24h, 1m/30d, 15m/400d).",
)
.props(&["keep"])
.rep()
.new81()
.ex("tier \"1s\" keep=\"24h\"");
const METRICS: Node = n(
    "metrics",
    "",
    "Tiers of its metrics history of its own, over the ones in pm3.kdl.",
)
.kids(&[TIER])
.new81()
.ex("metrics { tier \"1s\" keep=\"365d\" }");

const RESTART: Node = n(
    "restart",
    "string",
    "Whether it is started again when it exits.",
)
.def("always")
.vals(&["always", "never"])
.props(&["autorestart", "max-restarts", "min-uptime-ms", "delay-ms"]);
const MAX_RESTARTS: Node = n(
    "max-restarts",
    "integer",
    "Quick exits in a row before pm3 gives up.",
)
.def("15");
const MIN_UPTIME: Node = n(
    "min-uptime",
    "duration",
    "A run shorter than this counts as a quick exit.",
)
.def("1s");
const RESTART_DELAY: Node = n("restart-delay", "duration", "Wait before each restart.");
const CRON: Node = n("cron", "cron", "Restart it on this schedule.");
const HEALTH_NODE: Node = n(
    "health",
    "string",
    "How pm3 knows it works: \"http://127.0.0.1:{port}/health\", \"tcp:{port}\", \"cmd: ./check.sh\" or \"notify\".",
)
.kids(HEALTH);
const PORT: Node = n(
    "port",
    "integer",
    "Its port, given to it as PORT; {port} in health.",
);

const PROCESS: &[Node] = &[
    RUN,
    CWD,
    ACTIVE,
    ENV_FILE,
    KILL_TIMEOUT,
    STOP_CODES,
    MAX_MEMORY,
    MAX_LOG,
    LOG_TS,
    LOG_DIR,
    DEPENDS,
    USES,
    ALERTS,
    METRICS,
    RESTART,
    MAX_RESTARTS,
    MIN_UPTIME,
    RESTART_DELAY,
    CRON,
    HEALTH_NODE,
    PORT,
];

const CLUSTER: &[Node] = &[
    RUN,
    CWD,
    ACTIVE,
    ENV_FILE,
    KILL_TIMEOUT,
    STOP_CODES,
    MAX_MEMORY,
    MAX_LOG,
    LOG_TS,
    LOG_DIR,
    DEPENDS,
    USES,
    ALERTS,
    METRICS,
    RESTART,
    MAX_RESTARTS,
    MIN_UPTIME,
    RESTART_DELAY,
    CRON,
    HEALTH_NODE,
    n(
        "port",
        "integer",
        "The first instance's port; each next one gets the next port.",
    ),
    n(
        "instances",
        "integer",
        "How many copies run; INSTANCE is 0, 1, ...",
    )
    .def("1"),
];

const JOB: &[Node] = &[
    RUN,
    CWD,
    ACTIVE,
    ENV_FILE,
    KILL_TIMEOUT,
    STOP_CODES,
    MAX_MEMORY,
    MAX_LOG,
    LOG_TS,
    LOG_DIR,
    DEPENDS,
    USES,
    ALERTS,
    METRICS,
    n(
        "schedule",
        "cron",
        "When it runs: cron (5 or 6 fields) or \"@daily\".",
    )
    .ex("schedule \"0 3 * * *\""),
    n(
        "timezone",
        "string",
        "The zone of the schedule: \"Europe/Berlin\".",
    )
    .def("the system's"),
    n(
        "timeout",
        "duration",
        "A run that takes longer is stopped and failed.",
    ),
    n(
        "retries",
        "integer",
        "Runs again after a failure, this many times.",
    )
    .def("0"),
    n("retry-delay", "duration", "Wait before a retry."),
    n(
        "concurrency",
        "string",
        "When it is due while the last run goes on.",
    )
    .def("forbid")
    .vals(&["forbid", "replace", "allow"]),
    n(
        "catch-up",
        "bool",
        "Run once at start when a time was missed while pm3 was down.",
    )
    .def("#false"),
    n("keep-runs", "integer", "Runs kept in its history.").def("50"),
    n("on", "string", "Also run on each pm3 up.").vals(&["up"]),
];

const KEEP: &[Node] = &[
    n(
        "daily",
        "integer",
        "One backup for each of the last N days.",
    ),
    n("weekly", "integer", "One for each of the last N weeks."),
    n("monthly", "integer", "One for each of the last N months."),
];

const BACKUP: &[Node] = &[
    n("schedule", "cron", "When it runs.").ex("schedule \"0 3 * * *\""),
    n("timezone", "string", "The zone of the schedule.").def("the system's"),
    n(
        "format",
        "string",
        "postgres: custom, sql, tar, directory; mysql/mariadb: sql; valkey: rdb; sqlite: db, sql.",
    )
    .vals(&["custom", "sql", "tar", "directory", "rdb", "db"]),
    n("compress", "string", "How the file is packed.")
        .def("zstd")
        .vals(&["zstd", "gzip", "none"]),
    n("keep", "integer", "How many to keep, or a block of daily/weekly/monthly.")
        .def("7")
        .kids(KEEP),
    n("keep-local", "integer", "How many to keep here when `to` has them."),
    n(
        "to",
        "string",
        "Where copies go: a directory, s3://bucket/path, ssh://host/path, dsync://host/path.",
    )
    .props(crate::database::TARGET_PROPS)
    .rep()
    .ex("to \"s3://backups/shop\" region=\"eu-central-1\" access-key-env=\"S3_KEY\" secret-key-env=\"S3_SECRET\""),
    n(
        "encrypt-env",
        "string",
        "A variable (in ~/.pm3/.env) whose value encrypts each file.",
    ),
    n(
        "verify",
        "string",
        "How each backup is checked; read, not run yet in this release.",
    ),
    n("run", "string", "Your own backup command; it writes {file}."),
    n("restore", "string", "Your own restore command; it reads {file}."),
    n("before", "string", "A command run before each backup."),
    n("after", "string", "A command run after each backup; {status} is ok or failed."),
    n("timeout", "duration", "A backup that takes longer fails.").def("1h"),
    n("jobs", "integer", "Parallel workers (postgres directory format)."),
];

const BUILD: &[Node] = &[
    n(
        "source",
        "string",
        "The engine's source archive or repository.",
    )
    .props(&["sha256", "ref", "commit"]),
    n("patch", "string", "A patch applied to the source.").rep(),
    n("configure", "strings", "Options of configure."),
    n("cmake-options", "strings", "Options of cmake."),
    n("env", "string", "A variable for the build.").rep(),
    n("jobs", "integer", "Parallel compile jobs."),
];

const DATABASE: &[Node] = &[
    n(
        "engine",
        "string",
        "The engine and version: \"postgres 18\" follows 18.x, \"postgres 18.1\" stays.",
    )
    .vals(&[
        "postgres", "mysql", "mariadb", "valkey", "mongodb", "sqlite",
    ])
    .ex("engine \"postgres 18\""),
    n("file", "string", "sqlite: the database file."),
    n(
        "image",
        "string",
        "Your own build of the engine: a URL of an archive.",
    )
    .props(&["sha256"]),
    n("build", "", "Build the engine from source.").kids(BUILD),
    n(
        "extensions",
        "strings",
        "postgres extensions: vector, postgis, pg_cron, ...",
    ),
    n("extension", "string", "An extension of your own.")
        .props(&["from", "sha256", "preload", "build"])
        .rep(),
    n("port", "integer", "Its port.").def("the engine's, or the next free one"),
    n("data", "string", "Where its data lives.").def("/var/lib/pm3/.../data/PROJECT/NAME"),
    n("memory", "size", "Memory the engine is tuned for."),
    n("databases", "strings", "Databases made in it.").def("the entity's name"),
    n(
        "password-env",
        "string",
        "A variable of the project's env file that holds the app's password.",
    ),
    n("auth", "bool", "#false: no password (valkey).").def("#true"),
    n(
        "listen",
        "strings",
        "Addresses to listen on besides loopback.",
    ),
    n("tls", "", "A certificate for outside connections.").kids(&[
        n("cert", "string", "The certificate file."),
        n("key", "string", "Its key file."),
    ]),
    n(
        "allow",
        "strings",
        "Networks that may connect from outside: \"10.0.0.0/8\".",
    ),
    n(
        "settings",
        "",
        "The engine's own parameters, one per child: max_connections 200.",
    ),
    n(
        "update",
        "string",
        "When and how minor releases are installed: a cron, or \"off\".",
    )
    .def("\"0 4 * * 0\", auto for a version that follows")
    .kids(&[
        n("schedule", "cron", "When.").def("0 4 * * 0"),
        n("mode", "string", "auto installs, notify only tells.").vals(&["auto", "notify", "off"]),
        n("backup", "bool", "Back up first, when backups are set up.").def("#true"),
    ]),
    n("backup", "cron", "A backup: its schedule, or a block.")
        .rep()
        .kids(BACKUP)
        .ex("backup \"0 3 * * *\""),
    ACTIVE,
    KILL_TIMEOUT,
    MAX_LOG,
    LOG_TS,
    n("log-dir", "string", "Where its logs go.").def("<state>/logs"),
    DEPENDS,
    ALERTS,
    METRICS,
];

/// The blocks of `infra.pm3.kdl`.
pub const INFRA: &[Node] = &[
    n("project", "string", "The project's name; one per file.").ex("project \"shop\""),
    n("process", "string", "A program kept running.")
        .rep()
        .kids(PROCESS)
        .ex("process \"api\" {\n    run \"node server.js\"\n    port 3000\n    health \"http://127.0.0.1:{port}/health\"\n}"),
    n("cluster", "string", "Copies of one program, each on its own port.")
        .rep()
        .kids(CLUSTER)
        .ex("cluster \"web\" {\n    run \"node server.js\"\n    instances 2\n    port 4000\n}"),
    n("job", "string", "A command run on a schedule.")
        .rep()
        .kids(JOB)
        .ex("job \"report\" {\n    run \"./report.sh\"\n    schedule \"0 6 * * *\"\n}"),
    n("database", "string", "A database pm3 installs, runs, backs up and updates.")
        .rep()
        .kids(DATABASE)
        .new8()
        .ex("database \"db\" {\n    engine \"postgres 18\"\n    memory \"1G\"\n}"),
];

/// `~/.pm3/pm3.kdl`.
pub const DAEMON: &[Node] = &[
    n("port", "integer", "The daemon's API port on loopback."),
    n("api-ip", "string", "The address the API listens on."),
    n("api-port", "integer", "The API port (as port)."),
    n("env", "", "Variables for every process."),
    n("disk", "", "Disk fullness thresholds.").new8().kids(&[
        n("warn", "string", "A notice.").def("85%"),
        n("free", "string", "Old log archives and sent backups go.").def("92%"),
        n(
            "critical",
            "string",
            "No new local backups; engines are not installed.",
        )
        .def("97%"),
    ]),
    n(
        "logs-max-total",
        "size",
        "All logs together stay under this.",
    )
    .def("1G")
    .new8(),
    n("notify", "string", "Where alerts go.")
        .vals(crate::watch::CHANNEL_KINDS)
        .props(&["token-env", "chat", "webhook-env", "url-env"])
        .rep()
        .new8()
        .ex("notify \"telegram\" token-env=\"TG_TOKEN\" chat=\"-100123\""),
    n(
        "metrics",
        "",
        "Tiers of the metrics history; export to Prometheus, VictoriaMetrics or OTLP.",
    )
    .new8()
    .kids(&[
        TIER,
        n(
            "prometheus",
            "string",
            "Serve GET /metrics here: \"127.0.0.1:9209\".",
        ),
        n("otlp", "string", "Push OTLP/HTTP JSON to this URL.").props(&["headers-env", "interval"]),
        n("victoria", "string", "Push to VictoriaMetrics at this URL.")
            .props(&["headers-env", "interval"]),
    ]),
    n("alerts", "", "Rules for every entity.")
        .kids(ALERT_RULES)
        .new8(),
];

/// The node at `database.backup.to`, or `pm3.kdl.notify`.
pub fn find(path: &str) -> Result<&'static Node, String> {
    let (roots, rest, file) = match path
        .strip_prefix("pm3.kdl.")
        .or_else(|| path.strip_prefix("daemon."))
    {
        Some(rest) => (DAEMON, rest, "pm3.kdl"),
        None => (INFRA, path, "infra.pm3.kdl"),
    };
    let mut level = roots;
    let mut found: Option<&'static Node> = None;
    let mut walked = Vec::new();
    for part in rest.split('.').filter(|p| !p.is_empty()) {
        match level.iter().find(|n| n.name == part) {
            Some(node) => {
                found = Some(node);
                level = node.children;
                walked.push(part);
            }
            None => {
                let names: Vec<&str> = level.iter().map(|n| n.name).collect();
                let at = if walked.is_empty() {
                    file.to_string()
                } else {
                    walked.join(".")
                };
                let mut msg = format!("{at} has no '{part}'");
                if let Some(near) = crate::suggest::closest(part, names.iter().copied()) {
                    msg.push_str(&format!(" (did you mean '{near}'?)"));
                }
                if !names.is_empty() {
                    msg.push_str(&format!("; it takes: {}", names.join(", ")));
                }
                return Err(msg);
            }
        }
    }
    found.ok_or_else(|| "name a node: database.backup.to, process.health, pm3.kdl.notify".into())
}

/// The whole schema, for `pm3 schema --json`.
pub fn json() -> serde_json::Value {
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "files": {
            "infra.pm3.kdl": INFRA,
            "pm3.kdl": DAEMON,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Kind;
    use crate::format::{Mode, settings_for};

    /// Older spellings the parser still takes; the schema shows the new one.
    const OLDER: &[&str] = &["exec", "args", "kill-timeout-ms", "max-log-size-mb"];

    fn names(nodes: &[Node]) -> Vec<&'static str> {
        let mut v: Vec<&str> = nodes.iter().map(|n| n.name).collect();
        v.sort();
        v
    }

    fn sorted(keys: &[&'static str]) -> Vec<&'static str> {
        let mut v: Vec<&str> = keys
            .iter()
            .copied()
            .filter(|k| !OLDER.contains(k))
            .collect();
        v.sort();
        v.dedup();
        v
    }

    #[test]
    fn every_kind_has_the_settings_the_parser_takes() {
        for (kind, name) in [
            (Kind::Process, "process"),
            (Kind::Cluster, "cluster"),
            (Kind::Job, "job"),
            (Kind::Database, "database"),
        ] {
            let node = INFRA.iter().find(|n| n.name == name).unwrap();
            assert_eq!(
                names(node.children),
                sorted(&settings_for(kind, Mode::Project)),
                "{name}"
            );
        }
    }

    #[test]
    fn blocks_have_the_children_the_parser_takes() {
        let db = find("database").unwrap();
        let pairs: [(&str, &[&str]); 5] = [
            ("database.backup", crate::format::BACKUP_KEYS),
            ("database.update", crate::format::UPDATE_KEYS),
            ("database.tls", crate::format::TLS_KEYS),
            ("database.build", crate::format::BUILD_KEYS),
            ("process.health", &crate::format::HEALTH_KEYS),
        ];
        for (path, keys) in pairs {
            assert_eq!(names(find(path).unwrap().children), sorted(keys), "{path}");
        }
        assert!(db.child("engine").is_some());
        assert_eq!(names(find("pm3.kdl.alerts").unwrap().children), {
            let mut v = crate::watch::RULES.to_vec();
            v.sort();
            v
        });
        assert_eq!(names(DAEMON), sorted(crate::daemon_files::KEYS));
    }

    #[test]
    fn examples_parse() {
        let mut file = String::from("project \"schema\"\n");
        for node in INFRA.iter().skip(1) {
            file.push_str(node.example.unwrap());
            file.push('\n');
        }
        let dir = std::env::temp_dir().join(format!("pm3-schema-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("report.sh"), "").unwrap();
        let node = dir.join("node");
        let read = crate::infra::parse(
            &file,
            &crate::infra::Source {
                file: &dir.join(crate::infra::FILE_NAME),
                env: None,
                which: &|_| Some(node.clone()),
            },
        );
        let _ = std::fs::remove_dir_all(&dir);
        let problems: Vec<String> = read
            .err()
            .unwrap_or_default()
            .iter()
            .map(|p| p.to_string())
            .collect();
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn find_walks_and_suggests() {
        assert_eq!(find("database.backup.to").unwrap().name, "to");
        assert_eq!(find("pm3.kdl.notify").unwrap().name, "notify");
        let e = find("database.bakup").unwrap_err();
        assert!(e.contains("did you mean 'backup'"), "{e}");
        assert!(find("").is_err());
    }
}
