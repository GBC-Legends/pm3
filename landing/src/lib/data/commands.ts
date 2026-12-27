// One description of the pm3 CLI, shared by the command builder, the
// interactive terminal and llms.txt. Keep it in step with docs/reference/cli.md.

export type OptionSpec = {
	/** Long flag, e.g. `--name`. */
	flag: string;
	short?: string;
	/** Placeholder for the value; absent for boolean flags. */
	value?: string;
	kind: 'text' | 'number';
	placeholder: string;
	help: string;
};

export type ArgSpec = {
	name: string;
	/** `one` takes exactly one value, `many` takes a list (space separated). */
	kind: 'program' | 'targets' | 'target' | 'args';
	required: boolean;
	placeholder: string;
	help: string;
};

export type CommandSpec = {
	name: string;
	aliases: string[];
	group: 'Processes' | 'Logs and monitoring' | 'Persistence' | 'Daemon';
	summary: string;
	details: string;
	args: ArgSpec[];
	options: OptionSpec[];
	examples: { command: string; note: string }[];
	docs: string;
	/** Not in the current release yet. */
	upcoming?: string;
};

const targets = (help: string, required = true): ArgSpec => ({
	name: 'TARGET...',
	kind: 'targets',
	required,
	placeholder: 'api worker',
	help
});

export const COMMANDS: CommandSpec[] = [
	{
		name: 'start',
		aliases: [],
		group: 'Processes',
		summary: 'Start a program and keep track of it.',
		details:
			'The daemon launches the program in the background, in the directory you ran pm3 start from (or --cwd), and captures its output. Known script extensions get the matching interpreter: .js runs with node, .py with python3, .sh with bash. The process gets only the variables in its own ~/.pm3/processes/NAME/.env, which pm3 start creates.',
		args: [
			{
				name: 'PROGRAM',
				kind: 'program',
				required: true,
				placeholder: 'server.js',
				help: 'Executable or script to run. Relative paths resolve from the current directory.'
			},
			{
				name: 'ARGS...',
				kind: 'args',
				required: false,
				placeholder: '--port 3000',
				help: 'Arguments passed to the program. They go after --, so arguments that start with a dash reach your program.'
			}
		],
		options: [
			{
				flag: '--name',
				value: 'NAME',
				kind: 'text',
				placeholder: 'api',
				help: 'Process name, unique per daemon. Defaults to the file name without its extension.'
			},
			{
				flag: '--interpreter',
				value: 'PATH',
				kind: 'text',
				placeholder: 'bun',
				help: 'Run the program with this interpreter. It is looked up on your PATH now and stored as an absolute path.'
			},
			{
				flag: '--max-size',
				short: '-m',
				value: 'MB',
				kind: 'number',
				placeholder: '50',
				help: 'Rotate stdout.log and stderr.log into gzip archives when one would grow past this many megabytes. Default 10.'
			},
			{
				flag: '--env',
				short: '-e',
				value: 'KEY=VALUE',
				kind: 'text',
				placeholder: 'PORT=3000',
				help: "Set a variable in the process's .env file, its whole environment. Repeat the option for more variables."
			},
			{
				flag: '--cwd',
				value: 'DIR',
				kind: 'text',
				placeholder: '/srv/api',
				help: 'Working directory for the process. Defaults to the current directory; it must exist.'
			}
		],
		examples: [
			{ command: 'pm3 start server.js --name api', note: 'Node app, runs with node' },
			{ command: 'pm3 start ./bin/worker --name worker -- --queue emails', note: 'Binary with its own flags' },
			{ command: 'pm3 start app.py --interpreter /opt/venv/bin/python', note: 'Python from a virtualenv' },
			{ command: 'pm3 start server.js --name api --env PORT=3000 --cwd /srv/api', note: 'With a variable and a working directory' }
		],
		docs: '/docs/process-management/start/'
	},
	{
		name: 'stop',
		aliases: [],
		group: 'Processes',
		summary: 'Stop processes and keep them in the list.',
		details:
			'PM3 sends SIGTERM to the whole process group, waits up to 5 seconds (kill-timeout-ms), then kills what is left. The process stays in pm3 list as STOPPED.',
		args: [targets('Names, IDs, or all.')],
		options: [],
		examples: [
			{ command: 'pm3 stop api', note: 'One process by name' },
			{ command: 'pm3 stop all', note: 'Every process' }
		],
		docs: '/docs/process-management/stop-and-restart/'
	},
	{
		name: 'restart',
		aliases: ['reload'],
		group: 'Processes',
		summary: 'Restart processes, or start stopped ones.',
		details:
			'Stops the process if it is running and starts it again with the same command, arguments and working directory, reading its .env file again. reload is an alias, not a zero-downtime reload.',
		args: [targets('Names, IDs, or all.')],
		options: [],
		examples: [
			{ command: 'pm3 restart api', note: 'After a deploy' },
			{ command: 'pm3 restart all', note: 'Everything at once' }
		],
		docs: '/docs/process-management/stop-and-restart/'
	},
	{
		name: 'delete',
		aliases: ['remove', 'rm'],
		group: 'Processes',
		summary: 'Stop processes and remove them from the list.',
		details:
			'Only the live list changes. Run pm3 save afterwards, or the process comes back when the saved list is restored. Its .env and metrics files are removed; log files stay in ~/.pm3/processes/NAME/.',
		args: [targets('Names, IDs, or all.')],
		options: [],
		examples: [{ command: 'pm3 delete old-worker', note: 'Then run pm3 save' }],
		docs: '/docs/process-management/delete/'
	},
	{
		name: 'list',
		aliases: ['ls', 'status'],
		group: 'Processes',
		summary: 'Show every process with its state, CPU and memory.',
		details:
			'Prints a table with ID, NAME, PID, STATUS, restarts, CPU%, MEM, USER and UPTIME. STATUS is RUNNING, STOPPED, RESTARTING, ERRORED or EXITED, with the last exit code in parentheses where there is one.',
		args: [],
		options: [],
		examples: [{ command: 'pm3 list', note: 'Same as pm3 ls' }],
		docs: '/docs/process-management/list/'
	},
	{
		name: 'describe',
		aliases: ['show'],
		group: 'Processes',
		summary: 'Show the details of one process.',
		details:
			'Prints status, PID, restarts, last exit code, CPU and memory, the command line, working directory, the names of its environment variables (not their values), its .env file, restart settings and log files.',
		args: [
			{
				name: 'TARGET',
				kind: 'target',
				required: true,
				placeholder: 'api',
				help: 'One process name or ID.'
			}
		],
		options: [],
		examples: [{ command: 'pm3 describe api', note: 'Same as pm3 show api' }],
		docs: '/docs/reference/cli/#pm3-describe'
	},
	{
		name: 'logs',
		aliases: [],
		group: 'Logs and monitoring',
		summary: 'Print recent log lines and follow new output.',
		details:
			'Each line is prefixed with the process ID and name; stdout is green and stderr red. Press Ctrl+C to stop following. With no targets, every process is shown.',
		args: [targets('Names or IDs. Leave empty for every process.', false)],
		options: [
			{
				flag: '--lines',
				value: 'N',
				kind: 'number',
				placeholder: '100',
				help: 'How many recent lines to print before following. Default 25.'
			}
		],
		examples: [
			{ command: 'pm3 logs api --lines 100', note: 'Last 100 lines, then follow' },
			{ command: 'pm3 logs', note: 'Everything' }
		],
		docs: '/docs/monitoring/logs/'
	},
	{
		name: 'flush',
		aliases: ['clear'],
		group: 'Logs and monitoring',
		summary: 'Empty log files.',
		details: 'Truncates stdout.log and stderr.log of the given processes, or of all processes when no target is given.',
		args: [targets('Names or IDs. Leave empty for every process.', false)],
		options: [],
		examples: [{ command: 'pm3 flush api', note: 'One process' }],
		docs: '/docs/monitoring/logs/#clearing-logs'
	},
	{
		name: 'monit',
		aliases: ['monitor'],
		group: 'Logs and monitoring',
		summary: 'Open the terminal monitor.',
		details: 'A full-screen view with the process list, live CPU and memory charts and log output. Press q to quit.',
		args: [],
		options: [],
		examples: [{ command: 'pm3 monit', note: 'Works over SSH' }],
		docs: '/docs/monitoring/monit/'
	},
	{
		name: 'metrics',
		aliases: [],
		group: 'Logs and monitoring',
		summary: 'Print recent CPU and memory samples for one process.',
		details:
			'The daemon records one sample per second and keeps 24 hours of history in a fixed-size file per process, ~/.pm3/processes/NAME/metrics.pm3m. Output is TIME(unix), CPU% and MEM(MiB), oldest first.',
		args: [
			{
				name: 'TARGET',
				kind: 'target',
				required: true,
				placeholder: 'api',
				help: 'One process name or ID.'
			}
		],
		options: [
			{
				flag: '--since',
				value: 'SECS',
				kind: 'number',
				placeholder: '3600',
				help: 'How many seconds of history to print. Default 60.'
			}
		],
		examples: [{ command: 'pm3 metrics api --since 3600', note: 'The last hour' }],
		docs: '/docs/reference/cli/#metrics',
	},
	{
		name: 'save',
		aliases: ['dump'],
		group: 'Persistence',
		summary: 'Save the current process list.',
		details:
			'Writes each process definition to ~/.pm3/configs/NAME.kdl, keeping the previous set in configs.old/. The files can be edited and applied with pm3 revive. The systemd service restores this list at boot.',
		args: [],
		options: [],
		examples: [{ command: 'pm3 save', note: 'Run after changing the list' }],
		docs: '/docs/process-management/save-and-revive/'
	},
	{
		name: 'revive',
		aliases: ['resurrect'],
		group: 'Persistence',
		summary: 'Replace the current list with the saved one.',
		details: 'Stops what is running now and starts the saved processes. Unsaved changes to the list are lost.',
		args: [],
		options: [],
		examples: [{ command: 'pm3 revive', note: 'Roll back to the saved list' }],
		docs: '/docs/process-management/save-and-revive/#revive-manually'
	},
	{
		name: 'ping',
		aliases: [],
		group: 'Daemon',
		summary: 'Check that your daemon is reachable.',
		details: 'Prints "OK pong" when the daemon of your account answers. If it fails, check the pm3-USER systemd service.',
		args: [],
		options: [],
		examples: [{ command: 'pm3 ping', note: 'Health check' }],
		docs: '/docs/configuration/systemd/#managing-the-service'
	}
];

export const COMMAND_GROUPS = ['Processes', 'Logs and monitoring', 'Persistence', 'Daemon'] as const;

export function findCommand(word: string): CommandSpec | undefined {
	return COMMANDS.find((c) => c.name === word || c.aliases.includes(word));
}

/** Quote a shell word only when it needs it. */
export function shellQuote(word: string): string {
	if (word === '') return "''";
	return /^[\w@%+=:,./-]+$/.test(word) ? word : `'${word.replace(/'/g, `'\\''`)}'`;
}

/** Split a line into words, honouring simple single and double quotes. */
export function splitWords(line: string): string[] {
	const words: string[] = [];
	const re = /"([^"]*)"|'([^']*)'|(\S+)/g;
	let m: RegExpExecArray | null;
	while ((m = re.exec(line))) words.push(m[1] ?? m[2] ?? m[3]);
	return words;
}
