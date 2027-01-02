export type RoadmapStatus = 'shipped' | 'next' | 'planned';

export type RoadmapItem = {
	title: string;
	body: string;
	status: RoadmapStatus;
	tags: string[];
	/** The release it is planned for, when there is one. */
	release?: string;
};

export const ROADMAP_STATUS: Record<RoadmapStatus, { label: string; note: string }> = {
	shipped: { label: 'Shipped', note: 'In the current release.' },
	next: { label: 'In progress', note: 'Being built for the next release.' },
	planned: { label: 'Planned', note: 'Agreed on, in release order.' }
};

/** What each planned release is about. */
export const RELEASES: { version: string; theme: string }[] = [
	{ version: '0.8.4', theme: 'Windows' },
	{ version: '0.8.x', theme: 'Databases, further' },
	{ version: 'Platforms', theme: 'Beyond Linux with systemd' },
	{ version: 'Later', theme: 'Many servers' }
];

export const ROADMAP: RoadmapItem[] = [
	{
		status: 'shipped',
		title: 'One daemon per Linux user',
		body: 'The installer creates a pm3-USER systemd service for each account, so teams on one server never share a process list.',
		tags: ['daemon', 'systemd']
	},
	{
		status: 'shipped',
		title: 'Save and restore at boot',
		body: 'pm3 save writes one file per process to ~/.pm3/configs; the service restores them on every start, stopped processes included.',
		tags: ['persistence']
	},
	{
		status: 'shipped',
		title: 'Logs with size-based rotation',
		body: 'stdout and stderr per process as plain files, pm3 logs to follow them, rotated into gzip archives at 10 MiB or the --max-size you set.',
		tags: ['logs']
	},
	{
		status: 'shipped',
		title: 'Terminal monitor',
		body: 'pm3 monit shows processes, CPU and memory charts and logs in one full-screen view that works over SSH.',
		tags: ['tui']
	},
	{
		status: 'shipped',
		title: 'Graceful stops',
		body: "SIGTERM to the whole process group, each process's kill timeout (5 s by default), and remaining output drained into the logs.",
		tags: ['signals']
	},
	{
		status: 'shipped',
		title: 'Encrypted control channel',
		body: 'The CLI talks to the daemon over localhost with ChaCha20-Poly1305 and a per-user key.',
		tags: ['security']
	},
	{
		status: 'shipped',
		title: 'Automatic restarts',
		body: 'Exited processes restart with exponential back-off and give up as ERRORED after max_restarts short runs. A restart counter appears in pm3 list.',
		tags: ['reliability', 'protocol v2']
	},
	{
		status: 'shipped',
		title: 'Protocol v2',
		body: 'JSON requests inside the encrypted line, a 30 second timestamp window and replay rejection. Older CLIs are told to update.',
		tags: ['security', 'protocol v2']
	},
	{
		status: 'shipped',
		title: 'Configurable kill timeout',
		body: 'stop and restart send SIGTERM, then SIGKILL after kill_timeout, without blocking other commands.',
		tags: ['signals', 'protocol v2']
	},
	{
		status: 'shipped',
		title: 'TUI-only daemon and pm3 metrics',
		body: 'The web dashboard and HTTP API are compiled out by default, so the daemon opens no extra port. pm3 metrics reads 24 hours of samples over the CLI channel.',
		tags: ['daemon', 'metrics']
	},
	{
		status: 'shipped',
		title: 'Cargo workspace',
		body: 'One workspace with a shared pm3-common crate for the wire encryption and paths, plus round-trip and tamper tests.',
		tags: ['internals']
	},
	{
		status: 'shipped',
		title: 'Readable pm3 monit',
		body: 'A larger log panel with wrapping, level colours and a stderr marker, logs of every process at once, scrolling that holds still, and per-process CPU and memory in the list.',
		tags: ['monitor']
	},
	{
		status: 'shipped',
		title: 'Per-process environment',
		body: 'Each process gets only the variables in its own ~/.pm3/processes/NAME/.env, set with pm3 start --env and read again at every restart. Nothing leaks in from the daemon or other processes.',
		tags: ['config', '0.3.0']
	},
	{
		status: 'shipped',
		title: 'pm3 describe',
		body: 'One process in detail: status, last exit code, command line, working directory, the names of its variables and its log files.',
		tags: ['cli', '0.3.0']
	},
	{
		status: 'shipped',
		title: 'KDL process definitions',
		body: 'pm3 save writes ~/.pm3/configs/NAME.kdl, a small file you can read and edit. Errors are reported with a line number; 0.2 JSON files are converted automatically.',
		tags: ['config', '0.3.0']
	},
	{
		status: 'shipped',
		title: 'Columnar metrics files',
		body: '24 hours of per-second CPU and memory in a fixed-size 864 KiB ring file per process. SQLite is gone; the file never grows and needs no cleanup.',
		tags: ['metrics', '0.3.0']
	},
	{
		status: 'shipped',
		title: 'Stable ids and gzip log archives',
		body: 'Process ids survive save, revive and daemon restarts. Rotated logs are kept as five gzip archives, and pm3 start takes --cwd.',
		tags: ['reliability', 'logs', '0.3.0']
	},
	{
		status: 'shipped',
		title: 'Errors that explain themselves',
		body: 'Every failure is a block: what happened, the details pm3 checked (address, searched PATH, file and line, exit code and last stderr lines) and a hint with the command to run next.',
		tags: ['cli', '0.4.0']
	},
	{
		status: 'shipped',
		title: 'One result line per process',
		body: 'start, stop, restart, delete, flush and revive report each target on its own line with the time it took, suggest a name for a typo and exit 1 if any target failed. delete all asks first.',
		tags: ['cli', '0.4.0']
	},
	{
		status: 'shipped',
		title: 'A new pm3 list',
		body: 'Status symbols with exit codes, CPU and memory bars, and a footer with totals. PID and USER give way on narrow terminals.',
		tags: ['cli', '0.4.0']
	},
	{
		status: 'shipped',
		title: 'pm3 start catches early crashes',
		body: 'Options work before or after the program, like PM2; unknown flags and everything after -- go to the program. New --env-file, --no-autorestart, --kill-timeout and --no-wait. The first second is watched, and a program that exits at once is reported with its exit code and stderr.',
		tags: ['cli', '0.4.0']
	},
	{
		status: 'shipped',
		title: 'pm3 logs flags',
		body: 'A coloured name │ prefix per process, stderr marked in red, and --timestamp, --err, --out, --nostream and --raw. Recent output is flushed before the tail is read.',
		tags: ['logs', '0.4.0']
	},
	{
		status: 'shipped',
		title: '--json, --no-color and --timeout',
		body: 'Machine-readable output for list, describe, metrics, check and the batch commands, errors included. Colours follow NO_COLOR and the terminal.',
		tags: ['cli', 'automation', '0.4.0']
	},
	{
		status: 'shipped',
		title: 'Shell completions',
		body: 'pm3 completions prints a script for bash, zsh, fish, PowerShell or elvish.',
		tags: ['cli', '0.4.0']
	},
	{
		status: 'shipped',
		title: 'Strict KDL files and pm3 check',
		body: 'Every setting is required, so a file that lost a line is an error with its line number, never a different process. Files are written atomically, revive is all or nothing, and pm3 check validates them without the daemon.',
		tags: ['config', 'reliability', '0.4.0']
	},
	{
		status: 'shipped',
		title: 'pm3 import from PM2',
		body: 'Moves PM2 apps one at a time: stop in PM2, start under pm3 with the same command, directory and environment, check, and roll back to PM2 if the app does not stay up.',
		tags: ['migration', '0.4.0']
	},
	{
		status: 'shipped',
		title: 'pm3 monit: help, filter, sort',
		body: 'A help screen, a log filter, sorting by CPU, memory or name, a stdout/stderr switch, and confirmations before stop, restart and delete.',
		tags: ['monitor', '0.4.0']
	},

	{
		status: 'shipped',
		title: 'infra.pm3.kdl',
		body: 'One file in your repository describes every process of the project, in the same strict KDL as the saved files: every setting required, a lost line is an error with its line number. Paths are relative to the file, so a checkout anywhere works.',
		tags: ['config', 'deploy', '0.5.0']
	},
	{
		status: 'shipped',
		title: 'pm3 apply with a plan',
		body: 'pm3 apply reads infra.pm3.kdl, checks all of it first, then shows what changes: + new, ~ changed (and which setting), = unchanged. Only changed processes restart. --dry-run shows the plan and stops; nothing runs if any part of the file is invalid.',
		tags: ['deploy', 'cli', '0.5.0']
	},
	{
		status: 'shipped',
		title: 'Ownership and --prune',
		body: 'pm3 remembers which processes came from which infra file. pm3 apply --prune removes the ones you deleted from the file and never touches processes started by hand or by another project.',
		tags: ['deploy', '0.5.0']
	},
	{
		status: 'shipped',
		title: 'Environments without secrets in git',
		body: 'Each process names its env file (.env, .env.production) relative to the infra file; pm3 apply --env production picks the variant. Values stay out of the repository; the process still sees only its own variables.',
		tags: ['config', 'deploy', '0.5.0']
	},
	{
		status: 'shipped',
		title: 'pm3 export and import into a file',
		body: 'pm3 export writes infra.pm3.kdl from what runs now, and pm3 import --to infra.pm3.kdl turns a PM2 setup into one. Start from the server you have instead of a blank file.',
		tags: ['deploy', 'migration', '0.5.0']
	},
	{
		status: 'shipped',
		title: 'One-click deploy recipe',
		body: 'git pull && pm3 apply as the whole deploy: a documented GitHub Actions workflow over SSH, exit codes and --json output for CI, and a plan printed in the job log.',
		tags: ['deploy', 'automation', '0.5.0']
	},

	{
		status: 'shipped',
		title: 'CPU and memory of the whole process tree',
		body: 'pm3 list, metrics and monit add up the process and everything it started, read in one /proc pass per second, so npm start or a shell wrapper shows what the app really uses. pm3 describe shows the tree and the first process apart.',
		tags: ['metrics', '0.6.0']
	},
	{
		status: 'shipped',
		title: 'Memory limit with restart',
		body: 'max-memory 500M restarts a process whose whole tree stays above the limit for 3 samples in a row: SIGTERM, the kill timeout, then SIGKILL. The reason is in describe and the log.',
		tags: ['reliability', '0.6.0']
	},
	{
		status: 'shipped',
		title: 'Restarts on a schedule',
		body: 'cron "0 3 * * *" restarts a running process at set times, in server time, with a parser inside the daemon: lists, ranges, steps, names and @daily. describe shows the next run.',
		tags: ['reliability', '0.6.0']
	},
	{
		status: 'shipped',
		title: 'Restart policy flags',
		body: '--max-restarts, --restart-delay and --stop-exit-codes 0 2 on pm3 start and in KDL, and pm3 reset to clear the restart counters. Every restart records its reason, shown in describe and written to the log.',
		tags: ['reliability', 'cli', '0.6.0']
	},
	{
		status: 'shipped',
		title: 'Log search and timestamps on disk',
		body: 'pm3 logs --since 2h --grep error searches the current files and the gzip archives. --log-timestamps writes the local time at the start of each line, and --log-dir puts the files where you want them.',
		tags: ['logs', '0.6.0']
	},
	{
		status: 'shipped',
		title: 'Stop timeouts honoured at shutdown',
		body: 'systemctl stop, a restart of the service or a reboot give each process its own kill-timeout-ms instead of a fixed 10 seconds. The daemon asks systemd for the time it needs.',
		tags: ['signals', 'systemd', '0.6.0']
	},
	{
		status: 'shipped',
		title: 'format=4 process files',
		body: 'Saved and infra files gain stop-exit-codes, max-memory, cron, log-timestamps, log-dir and delay-ms, all required; #null turns one off. format=3 and format=2 files are still read and rewritten on the next save or apply.',
		tags: ['config', '0.6.0']
	},
	{
		status: 'shipped',
		title: 'pm3 init',
		body: 'An interactive builder for infra.pm3.kdl: it finds what the project can run, asks about restarts, a memory limit and a schedule, checks every answer on the spot, shows the file and the plan, and applies it.',
		tags: ['deploy', 'cli', '0.6.0']
	},
	{
		status: 'shipped',
		title: 'A table that reads everywhere',
		body: 'pm3 list is a bordered table again, with the totals in its last row; describe, the apply plan and metrics use the same frame. Only characters that the console fonts of Windows and PuTTY have, so nothing shows as an empty box over SSH. The restarts column is RST, the small bars are gone, and colour marks high CPU and memory. TERM=dumb and locales without UTF-8 get plain ASCII.',
		tags: ['cli', '0.6.1']
	},

	// 0.7.0
	{
		status: 'shipped',
		title: 'Projects: pm3 up and pm3 down',
		body: 'A project groups processes, jobs and clusters. pm3 up starts it in depends-on order, pm3 down stops it; @shop and shop/api address it in every command. pm3 ls shows the projects as a tree.',
		tags: ['deploy', 'cli', '0.7.0']
	},
	{
		status: 'shipped',
		title: 'A short project file',
		body: 'Only run is needed; every other setting has a default. The parser is strict: a typo, a repeated or mistyped setting is an error with its line and a hint. pm3 up shows each change as before → after. Files of 0.3 to 0.6.1 are read and rewritten in the new form.',
		tags: ['config', '0.7.0']
	},
	{
		status: 'shipped',
		title: 'Clusters with a port per instance',
		body: 'cluster "web" { instances 4; port 3000 } runs four copies; instance k gets PORT = 3000 + k. pm3 scale web +1, pm3 reload one instance after another, pm3 stop web:2 for one copy.',
		tags: ['scale', '0.7.0']
	},
	{
		status: 'shipped',
		title: 'Scheduled jobs',
		body: 'job blocks with schedule (cron with seconds, @every 10m, time zones), retries, timeout, concurrency forbid|replace|allow and catch-up. Every run is recorded: pm3 job history, pm3 job run, pm3 logs backup --run last.',
		tags: ['jobs', '0.7.0']
	},
	{
		status: 'shipped',
		title: 'A scheduler of its own',
		body: 'A hierarchical timer wheel with millisecond resolution, a TZif reader for time zones and DST, and cron checked against brute force over ten years. Timers survive clock jumps.',
		tags: ['jobs', 'internals', '0.7.0']
	},
	{
		status: 'shipped',
		title: 'Health checks',
		body: 'health "http://127.0.0.1:{port}/health", tcp:{port}, cmd: ./check.sh or notify (sd_notify READY=1). starting → healthy ↔ unhealthy; an unhealthy app is restarted, and depends-on, pm3 up and reload wait for healthy.',
		tags: ['reliability', '0.7.0']
	},
	{
		status: 'shipped',
		title: 'pm3 init in five questions',
		body: 'Name, what to run, web app and port, instances, a scheduled job: pm3 init writes a minimal project file with hints in comments, shows the plan and starts it.',
		tags: ['cli', 'deploy', '0.7.0']
	},
	{
		status: 'shipped',
		title: 'KDL everywhere',
		body: 'daemon.kdl and pm3.kdl replace config.proc and pm3.env; the .proc and .json files of 0.1 and 0.2 are gone. Servers on 0.1 update through 0.6.1.',
		tags: ['config', '0.7.0']
	},
	{
		status: 'shipped',
		title: 'pm3 update',
		body: 'pm3 update installs the latest release with its own installer: it checks the download, saves and restarts every pm3 service and goes back if one does not come up. --check only looks; --yes runs it from a job or cron.',
		tags: ['cli', 'systemd', '0.7.0']
	},

	// 0.8.0
	{
		status: 'shipped',
		title: 'Databases in the project file',
		body: 'Postgres, MySQL, MariaDB, Valkey and SQLite from the vendors\' own builds, no Docker: each runs as its own user on loopback, and the apps that use it get DATABASE_URL and start after it is ready.',
		tags: ['databases', '0.8.0']
	},
	{
		status: 'shipped',
		title: 'Backups',
		body: 'On a schedule, with daily, weekly and monthly retention, sent to a directory, S3, SSH or dsync, encrypted if you want. Restore, import from another database, and a log of every run.',
		tags: ['databases', 'backups', '0.8.0']
	},
	{
		status: 'shipped',
		title: 'Engine updates and upgrades',
		body: 'Minor releases on a schedule with a backup first and a rollback; pm3 db upgrade --to 18 moves the data to another major version and keeps the old copy until --finish.',
		tags: ['databases', '0.8.0']
	},
	{
		status: 'shipped',
		title: 'Alerts',
		body: 'Telegram, Slack and webhook messages on crashes, failed jobs and backups, a filling disk and rules for memory, CPU and restarts, with the same notices under pm3 ls.',
		tags: ['alerts', '0.8.0']
	},
	{
		status: 'shipped',
		title: 'Prometheus, VictoriaMetrics, OpenTelemetry',
		body: 'A /metrics endpoint, or a push to VictoriaMetrics or an OTLP collector, for every process and database. What PM2 sells in Plus, free.',
		tags: ['metrics', '0.8.0']
	},
	{
		status: 'shipped',
		title: 'pm3 schema and pm3 explain',
		body: 'Every setting with its values, default and version, offline; pm3 check --json gives each problem with its line and fix, for editors and AI tools.',
		tags: ['cli', 'automation', '0.8.0']
	},

	// 0.8.1
	{
		status: 'shipped',
		title: 'A year of metrics, in three tiers',
		body: 'Seconds for a day, minutes for a month, 15 minutes for a year, each point with its average and maximum. Step and retention of each tier are settings, down to a year of seconds; files of 0.8.0 are carried over to the second.',
		tags: ['metrics', '0.8.1']
	},
	{
		status: 'shipped',
		title: 'The server in pm3 monit',
		body: 'CPU, memory, load and disks of the machine as the first row of monit, with their own year of history, charts over 1 hour to 1 year, and pm3 metrics --server.',
		tags: ['metrics', 'monit', '0.8.1']
	},

	// 0.8.2
	{
		status: 'shipped',
		title: 'MongoDB',
		body: 'engine "mongodb 8": the build from MongoDB Inc., run as a replica set of one on loopback, the app user made for you, MONGODB_URI, mongodump backups, minor updates and pm3 db upgrade between series.',
		tags: ['databases', '0.8.2']
	},

	// 0.8.3
	{
		status: 'shipped',
		title: 'Memory that counts shared pages once',
		body: 'A tree of several processes shows the sum of their PSS, so the shared buffers of a database and the memory forked workers share count once. A postgres that showed 424 MB shows the 72 MB it takes; max-memory sees the same figure.',
		tags: ['metrics', '0.8.3']
	},
	{
		status: 'planned',
		release: '0.8.4',
		title: 'Windows 11',
		body: 'A release zip with install.ps1 and a Windows service for the daemon, processes, jobs and clusters, then databases and backups.',
		tags: ['platform', 'databases']
	},
	{
		status: 'planned',
		release: '0.8.x',
		title: 'Verified backups and engines from source',
		body: 'A backup restored aside on a schedule to prove it works, and engines built from source where the vendor ships no build for the system.',
		tags: ['databases', 'backups']
	},

	// Platforms
	{
		status: 'planned',
		release: 'Platforms',
		title: 'pm3 run in containers',
		body: 'Run in the foreground as PID 1 without systemd, forwarding signals and reaping children.',
		tags: ['platform', 'docker']
	},
	{
		status: 'planned',
		release: 'Platforms',
		title: 'macOS and Alpine',
		body: 'Builds with a launchd agent on macOS, and OpenRC for Alpine and other non-systemd systems.',
		tags: ['platform']
	},

	// Later
	{
		status: 'planned',
		release: 'Later',
		title: 'pm3-web for many servers',
		body: 'A separate web panel that collects state, logs and metrics from many hosts, so the daemon on each server stays small. Everything on one server stays free.',
		tags: ['web']
	}
];
