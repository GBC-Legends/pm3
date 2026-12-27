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
		status: 'planned',
		title: 'pm3.toml ecosystem file',
		body: 'Describe command, arguments, working directory, environment and log limits in one file and start everything with one command.',
		tags: ['config']
	},
	{
		status: 'planned',
		title: 'JSON output',
		body: 'A --json flag for pm3 list and friends, so scripts and monitoring tools read state without parsing tables.',
		tags: ['cli', 'automation']
	}
];
