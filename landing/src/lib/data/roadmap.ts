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
		body: 'pm3 save writes the list to ~/.pm3/configs; the service restores it on every start, stopped processes included.',
		tags: ['persistence']
	},
	{
		status: 'shipped',
		title: 'Logs with size-based rotation',
		body: 'stdout and stderr per process as plain files, pm3 logs to follow them and --max-size to cap them.',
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
		status: 'planned',
		title: 'pm3.toml ecosystem file',
		body: 'Describe command, arguments, working directory, environment and log limits in one file and start everything with one command.',
		tags: ['config']
	},
	{
		status: 'planned',
		title: 'Per-process environment variables',
		body: 'Set variables for one process from the command line or pm3.toml. Today every process of an account shares ~/.pm3/pm3.env.',
		tags: ['config']
	},
	{
		status: 'planned',
		title: 'pm3 describe',
		body: 'A detailed view of one process: full command, working directory, log paths, restart count and recent exit codes.',
		tags: ['cli']
	},
	{
		status: 'planned',
		title: 'JSON output',
		body: 'A --json flag for pm3 list and friends, so scripts and monitoring tools read state without parsing tables.',
		tags: ['cli', 'automation']
	}
];
