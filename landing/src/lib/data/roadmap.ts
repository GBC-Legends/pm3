export type RoadmapStatus = 'shipped' | 'next' | 'planned';

export type RoadmapItem = {
	title: string;
	body: string;
	status: RoadmapStatus;
	tags: string[];
};

export const ROADMAP_STATUS: Record<RoadmapStatus, { label: string; note: string }> = {
	shipped: { label: 'Shipped', note: 'In the current release.' },
	next: { label: 'Next release', note: 'Merged into master, ships with the next release.' },
	planned: { label: 'Planned', note: 'Agreed on, not started.' }
};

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
		body: 'SIGTERM to the whole process group, a 10 second grace period, and remaining output drained into the logs.',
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
	}
];
