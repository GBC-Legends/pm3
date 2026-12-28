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
	{ version: '0.7.0', theme: 'Zero downtime' },
	{ version: '0.8.0', theme: 'Alerts and metrics, free' },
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
		status: 'planned',
		release: '0.7.0',
		title: 'Several instances of one app',
		body: 'instances 4 (or -i 4) runs copies with PM3_INSTANCE set, each on its own port or sharing one with SO_REUSEPORT.',
		tags: ['scale']
	},
	{
		status: 'planned',
		release: '0.7.0',
		title: 'Readiness checks',
		body: 'A process counts as started when its TCP port answers, an HTTP URL returns 2xx or it signals ready, for any language.',
		tags: ['reliability', 'deploy']
	},
	{
		status: 'planned',
		release: '0.7.0',
		title: 'Rolling reload',
		body: 'pm3 reload starts a new copy, waits until it is ready, then stops the old one, instance by instance; pm3 apply uses it for changed processes.',
		tags: ['deploy', 'scale']
	},
	{
		status: 'planned',
		release: '0.7.0',
		title: 'Cluster for Node.js',
		body: 'A small built-in wrapper on the cluster module: one shared port, no changes to the application code.',
		tags: ['node', 'scale']
	},
	{
		status: 'planned',
		release: '0.7.0',
		title: 'Watch mode and groups',
		body: 'Restart on file changes with a delay and ignore list; group processes and address them as @api in every command. pm3 scale api 8 changes the instance count.',
		tags: ['cli', 'dev']
	},

	// 0.8.0
	{
		status: 'planned',
		release: '0.8.0',
		title: 'Crash notifications',
		body: 'Webhook, Telegram and Slack messages on crashes, errored processes and failed deploys, with the exit code and last stderr lines. Sent by a separate helper, not the daemon.',
		tags: ['alerts']
	},
	{
		status: 'planned',
		release: '0.8.0',
		title: 'Prometheus and Grafana',
		body: 'pm3 metrics --prometheus and an optional local endpoint, with a ready Grafana dashboard. What PM2 sells in Plus, free.',
		tags: ['metrics']
	},
	{
		status: 'planned',
		release: '0.8.0',
		title: 'Health checks and alert rules',
		body: 'The readiness check kept running after start, with restarts on failure, and thresholds for memory, CPU and restarts in KDL.',
		tags: ['alerts', 'reliability']
	},
	{
		status: 'planned',
		release: '0.8.0',
		title: 'A year of metrics',
		body: 'A second ring file with minute averages next to the 24 hours of seconds, about 5 MB per process, plus server CPU, memory and disk in monit.',
		tags: ['metrics']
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
		title: 'macOS, Windows and Alpine',
		body: 'Builds with a launchd agent on macOS, a Windows service, and OpenRC for Alpine and other non-systemd systems.',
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
