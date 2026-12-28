// One description of the pm3 CLI, shared by the command builder, the
// interactive terminal and llms.txt. Keep it in step with docs/reference/cli.md.

export type OptionSpec = {
	/** Long flag, e.g. `--name`. */
	flag: string;
	short?: string;
	/** Placeholder for the value; absent for boolean flags. */
	value?: string;
	/** `flag` is a switch that takes no value. */
	kind: 'text' | 'number' | 'flag';
	placeholder?: string;
	help: string;
};

export type ArgSpec = {
	name: string;
	/**
	 * `program` and `args` belong to pm3 start; `targets`/`target` are process
	 * names or ids; `words`/`word` are other free values (files, app names, a shell).
	 */
	kind: 'program' | 'targets' | 'target' | 'args' | 'words' | 'word';
	required: boolean;
	placeholder: string;
	help: string;
};

export type CommandGroup = 'Processes' | 'Logs and monitoring' | 'Persistence' | 'Projects' | 'Moving from PM2' | 'Daemon and shell';

export type CommandSpec = {
	name: string;
	aliases: string[];
	group: CommandGroup;
	summary: string;
	details: string;
	args: ArgSpec[];
	options: OptionSpec[];
	examples: { command: string; note: string }[];
	docs: string;
	/** Not in the current release yet; the terminal simulates it with a note. */
	upcoming?: string;
};

const targets = (help: string, required = true): ArgSpec => ({
	name: 'TARGET...',
	kind: 'targets',
	required,
	placeholder: 'api worker',
	help
});

const BATCH =
	'One line per process with the result and how long it took; a process that fails gets the reason and a hint under its line. The exit status is 1 if any target failed.';

export const COMMANDS: CommandSpec[] = [
	{
		name: 'start',
		aliases: [],
		group: 'Processes',
		summary: 'Start a program and keep it running.',
		details:
			"The daemon launches the program in the background, in the directory you ran pm3 start from (or --cwd), and captures its output. Known script extensions get the matching interpreter: .js runs with node, .py with python3, .sh with bash. Like PM2, pm3's own options work before or after the program; flags pm3 does not know, and everything after --, are passed to the program. pm3 start then watches the first second and, if the program exits, prints its status, exit code and last stderr lines.",
		args: [
			{
				name: 'PROGRAM',
				kind: 'program',
				required: true,
				placeholder: 'server.js',
				help: 'Executable or script to run, looked up in PATH. Script paths are stored as absolute paths.'
			},
			{
				name: 'ARGS...',
				kind: 'args',
				required: false,
				placeholder: '--port 3000',
				help: 'Arguments for the program. Flags pm3 does not know go to it; put a flag pm3 also has after -- (app.js --name api -- --name x).'
			}
		],
		options: [
			{
				flag: '--name',
				short: '-n',
				value: 'NAME',
				kind: 'text',
				placeholder: 'api',
				help: 'Process name, unique per daemon. Defaults to the file name without its extension.'
			},
			{
				flag: '--interpreter',
				value: 'PROGRAM',
				kind: 'text',
				placeholder: 'bun',
				help: 'Run the script with this interpreter. It is looked up on your PATH now and stored as an absolute path.'
			},
			{
				flag: '--max-size',
				short: '-m',
				value: 'MB',
				kind: 'number',
				placeholder: '50',
				help: 'Rotate stdout.log and stderr.log into gzip archives when one would grow past this many megabytes (1 to 65535). Default 10.'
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
				flag: '--env-file',
				value: 'FILE',
				kind: 'text',
				placeholder: '.env.production',
				help: 'Add the KEY=value lines of this file to the .env file. --env values win over it.'
			},
			{
				flag: '--cwd',
				value: 'DIR',
				kind: 'text',
				placeholder: '/srv/api',
				help: 'Working directory for the process. Defaults to the current directory; it must exist.'
			},
			{
				flag: '--no-autorestart',
				kind: 'flag',
				help: 'Do not restart the program when it exits on its own.'
			},
			{
				flag: '--max-restarts',
				value: 'N',
				kind: 'number',
				placeholder: '5',
				help: 'Give up after this many quick crashes in a row and mark the process errored. Default 15.'
			},
			{
				flag: '--restart-delay',
				value: 'DURATION',
				kind: 'text',
				placeholder: '5s',
				help: 'Wait at least this long before each automatic restart, e.g. 5s. Default 0, at most 1h.'
			},
			{
				flag: '--stop-exit-codes',
				value: 'CODE...',
				kind: 'text',
				placeholder: '0,2',
				help: 'Exit codes that mean "done": not restarted, shown as stopped. Write 0 2 or 0,2.'
			},
			{
				flag: '--max-memory',
				value: 'SIZE',
				kind: 'text',
				placeholder: '500M',
				help: 'Restart when the whole process tree stays above this memory for 3 samples in a row, e.g. 500M or 1G.'
			},
			{
				flag: '--cron',
				value: 'SCHEDULE',
				kind: 'text',
				placeholder: '0 3 * * *',
				help: 'Restart a running process on this schedule, in server time. "0 3 * * *" is every night at 3:00.'
			},
			{
				flag: '--log-timestamps',
				kind: 'flag',
				help: 'Start every line in the log files with the local time, so pm3 logs --since is exact.'
			},
			{
				flag: '--log-dir',
				value: 'DIR',
				kind: 'text',
				placeholder: '/srv/api/logs',
				help: 'Keep stdout.log, stderr.log and their archives in this directory instead of ~/.pm3/processes/NAME.'
			},
			{
				flag: '--kill-timeout',
				value: 'DURATION',
				kind: 'text',
				placeholder: '10s',
				help: 'How long stop waits after SIGTERM before SIGKILL, e.g. 10s or 500ms. Default 5s.'
			},
			{
				flag: '--no-wait',
				kind: 'flag',
				help: 'Return at once instead of watching the first second for a crash.'
			}
		],
		examples: [
			{ command: 'pm3 start --name api server.js', note: 'Node app, runs with node' },
			{ command: 'pm3 start server.js --port 3000', note: '--port 3000 goes to server.js' },
			{ command: 'pm3 start --name worker ./bin/worker --queue emails', note: 'Binary with its own flags' },
			{ command: 'pm3 start --interpreter /opt/venv/bin/python app.py', note: 'Python from a virtualenv' },
			{ command: 'pm3 start --name api -e PORT=3000 --cwd /srv/api server.js', note: 'With a variable and a working directory' },
			{ command: 'pm3 start server.js --max-memory 500M --cron "0 3 * * *"', note: 'Memory limit and a nightly restart' },
			{ command: 'pm3 start job.sh --stop-exit-codes 0 --restart-delay 5s', note: 'Exit 0 means done; at least 5s between restarts' }
		],
		docs: '/docs/process-management/start/'
	},
	{
		name: 'stop',
		aliases: [],
		group: 'Processes',
		summary: 'Stop processes and keep them in the list.',
		details: `PM3 sends SIGTERM to the whole process group, waits up to the kill timeout (5 seconds by default), then kills what is left. The process stays in pm3 list as stopped. ${BATCH}`,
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
		details: `Stops the process if it is running and starts it again with the same command, arguments and working directory, reading its .env file again. Also starts stopped, exited and errored processes. reload is an alias, not a zero-downtime reload. ${BATCH}`,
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
			'Only the live list changes. Run pm3 save afterwards, or the process comes back when the saved list is restored. Its .env and metrics files are removed; log files stay in ~/.pm3/processes/NAME/. delete all asks for confirmation on a terminal and needs --yes otherwise.',
		args: [targets('Names, IDs, or all.')],
		options: [
			{
				flag: '--yes',
				short: '-y',
				kind: 'flag',
				help: 'Do not ask before delete all.'
			}
		],
		examples: [
			{ command: 'pm3 delete old-worker', note: 'Then run pm3 save' },
			{ command: 'pm3 delete all --yes', note: 'Everything, without asking' }
		],
		docs: '/docs/process-management/delete/'
	},
	{
		name: 'list',
		aliases: ['ls', 'status'],
		group: 'Processes',
		summary: 'Show every process with its state, CPU and memory.',
		details:
			'Prints a bordered table with ID, NAME, STATUS, RST (restarts), CPU, MEM, UPTIME, PID and USER. STATUS is ● running, ○ stopped, ○ exited, ◊ restarting or × errored, with the last exit code in parentheses where there is one. CPU and MEM turn yellow and red when they are high. The last row counts the statuses and adds up CPU and memory. On a narrow terminal PID and USER are left out, then long names are cut. TERM=dumb, a locale without UTF-8 or PM3_GLYPHS=ascii gives a plain ASCII table. With --json it prints the list as JSON.',
		args: [],
		options: [],
		examples: [
			{ command: 'pm3 list', note: 'Same as pm3 ls' },
			{ command: 'pm3 --json list', note: 'For scripts' }
		],
		docs: '/docs/process-management/list/'
	},
	{
		name: 'describe',
		aliases: ['show'],
		group: 'Processes',
		summary: 'Show the details of one process.',
		details:
			'Prints status, PID, restarts, last exit and the reason of the last restart, CPU and memory of the whole process tree (and of the first process), the command line, working directory, the names of its environment variables (not their values), its .env file, restart settings, memory limit, cron schedule with its next run, and log files.',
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
		name: 'reset',
		aliases: [],
		group: 'Processes',
		summary: 'Set the restart counters back to zero.',
		details: `Clears the restart count shown in pm3 list and the count of quick crashes that leads to errored. Nothing is started, stopped or restarted. A daemon older than 0.6 does not know it and is reported with a hint to restart it. ${BATCH}`,
		args: [targets('Names, IDs, or all.')],
		options: [],
		examples: [
			{ command: 'pm3 reset api', note: 'After fixing a crash loop' },
			{ command: 'pm3 reset all', note: 'Every process' }
		],
		docs: '/docs/process-management/stop-and-restart/#reset'
	},
	{
		name: 'logs',
		aliases: [],
		group: 'Logs and monitoring',
		summary: 'Print recent log lines and follow new output.',
		details:
			'Each line is prefixed with the process name and │, in a colour that stays the same for each process; stderr lines are marked with a red ║. Press Ctrl+C to stop following. With no targets, every process is shown. With --since or --grep it searches the current files and their gzip archives instead, prints the matching lines and exits.',
		args: [targets('Names or IDs. Leave empty for every process.', false)],
		options: [
			{
				flag: '--lines',
				short: '-n',
				value: 'N',
				kind: 'number',
				placeholder: '100',
				help: 'How many past lines to print per stream before following. Default 25, at most 10 000.'
			},
			{
				flag: '--timestamp',
				short: '-t',
				kind: 'flag',
				help: 'Prefix live lines with the time they were written (HH:MM:SS, UTC).'
			},
			{ flag: '--err', kind: 'flag', help: 'Only stderr.' },
			{ flag: '--out', kind: 'flag', help: 'Only stdout.' },
			{ flag: '--nostream', kind: 'flag', help: 'Print the past lines and exit instead of following.' },
			{ flag: '--raw', kind: 'flag', help: 'Lines only, without the name prefix.' },
			{
				flag: '--since',
				value: 'DURATION',
				kind: 'text',
				placeholder: '2h',
				help: 'Search: lines of the last 30s, 15m, 2h or 7d, archives included. Exact with --log-timestamps, approximate without.'
			},
			{
				flag: '--grep',
				value: 'TEXT',
				kind: 'text',
				placeholder: 'error',
				help: 'Search: lines that contain TEXT, in the current files and the gzip archives.'
			},
			{ flag: '--ignore-case', short: '-i', kind: 'flag', help: 'With --grep: ignore case.' }
		],
		examples: [
			{ command: 'pm3 logs api -n 100', note: 'Last 100 lines, then follow' },
			{ command: 'pm3 logs api --err --nostream', note: 'Recent errors, then exit' },
			{ command: 'pm3 logs api --since 2h --grep error', note: 'Search the files and archives' },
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
		details:
			'A full-screen view with the process list, live CPU and memory charts and log output. ? shows the keys, / filters the logs, o changes the sort order; stop, restart and delete ask for confirmation. Press q to quit.',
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
			'The daemon records one sample per second for the whole process tree and keeps 24 hours of history in a fixed-size file per process, ~/.pm3/processes/NAME/metrics.pm3m. Prints a table: one row per sample with the time (UTC), CPU and memory, and the average and peak in its last rows.',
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
				placeholder: '300',
				help: 'How many seconds of history to print. Default 60.'
			}
		],
		examples: [{ command: 'pm3 metrics api --since 300', note: 'The last 5 minutes' }],
		docs: '/docs/reference/cli/#metrics'
	},
	{
		name: 'save',
		aliases: ['dump'],
		group: 'Persistence',
		summary: 'Save the current process list.',
		details:
			'Writes each process definition to ~/.pm3/configs/NAME.kdl, keeping the previous set in configs.old/. Every setting is written out; the files can be edited, checked with pm3 check and applied with pm3 revive. The systemd service restores this list at boot.',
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
		details:
			'Stops what is running now and starts the saved processes. Unsaved changes to the list are lost. If any saved file is invalid, nothing is stopped or changed and every bad file is listed with its line.',
		args: [],
		options: [],
		examples: [{ command: 'pm3 revive', note: 'Roll back to the saved list' }],
		docs: '/docs/process-management/save-and-revive/#revive-manually'
	},
	{
		name: 'check',
		aliases: [],
		group: 'Persistence',
		summary: 'Check the saved process files without the daemon.',
		details:
			'Reads ~/.pm3/configs/*.kdl, or the files you name, the way pm3 revive will, and reports each mistake with its line: a missing or unknown setting, a value out of range, a process name that does not match the file name.',
		args: [
			{
				name: 'FILES...',
				kind: 'words',
				required: false,
				placeholder: '~/.pm3/configs/api.kdl',
				help: 'Files to check. Leave empty for every saved file.'
			}
		],
		options: [],
		examples: [
			{ command: 'pm3 check', note: 'Every saved file' },
			{ command: 'pm3 check ~/.pm3/configs/api.kdl', note: 'One file after editing it' }
		],
		docs: '/docs/process-management/save-and-revive/'
	},
	{
		name: 'init',
		aliases: [],
		group: 'Projects',
		summary: 'Write infra.pm3.kdl by answering a few questions.',
		details:
			'Looks at the project (package.json scripts, Python, Cargo, Go, executable scripts) and asks: the process name, what to run, restarts, a memory limit, a restart schedule and the variables file. Each answer is checked on the spot, as pm3 apply would. Then it shows the whole file and the plan of pm3 apply --dry-run, and writes and applies it if you say so. If the file exists, it adds a process or changes one.',
		args: [
			{
				name: 'FILE',
				kind: 'word',
				required: false,
				placeholder: 'infra.pm3.kdl',
				help: 'The file to write. Default: infra.pm3.kdl in the current directory.'
			}
		],
		options: [
			{ flag: '--add', kind: 'flag', help: 'Go straight to adding a process to the file that exists.' },
			{
				flag: '--yes',
				short: '-y',
				kind: 'flag',
				help: 'Ask nothing: the first command found and every default, then write the file and apply it.'
			}
		],
		examples: [
			{ command: 'pm3 init', note: 'Answer the questions' },
			{ command: 'pm3 init --add', note: 'One more process in the file' },
			{ command: 'pm3 init --yes', note: 'Every default, no questions' }
		],
		docs: '/docs/process-management/infra-file/#start-with-pm3-init'
	},
	{
		name: 'apply',
		aliases: [],
		group: 'Projects',
		summary: 'Make the processes match infra.pm3.kdl.',
		details:
			'Checks the whole file first: any mistake is reported with its line and nothing changes. Then it prints a plan (+ new, ~ changed, = unchanged, - deleted), saves the new definitions and restarts only what changed. It never touches processes started by hand or by another file. The exit status is 1 on any error, so it can end a deploy script.',
		args: [
			{
				name: 'FILE',
				kind: 'word',
				required: false,
				placeholder: 'infra.pm3.kdl',
				help: 'The infra file. Default: infra.pm3.kdl in the current directory.'
			}
		],
		options: [
			{ flag: '--dry-run', kind: 'flag', help: 'Show the plan and change nothing.' },
			{
				flag: '--env',
				value: 'NAME',
				kind: 'text',
				placeholder: 'production',
				help: 'Use the env files of this environment: .env.production instead of .env. They must exist.'
			},
			{ flag: '--prune', kind: 'flag', help: 'Delete processes of this file that are no longer in it.' },
			{ flag: '--restart', kind: 'flag', help: 'Also restart processes whose definition did not change, for new code.' },
			{ flag: '--adopt', kind: 'flag', help: 'Take over processes of the same names started by hand or by another file.' },
			{ flag: '--no-wait', kind: 'flag', help: 'Do not watch the first second for a crash.' }
		],
		examples: [
			{ command: 'pm3 apply --dry-run', note: 'See the plan first' },
			{ command: 'pm3 apply --env production', note: 'With .env.production' },
			{ command: 'pm3 apply --restart', note: 'After git pull, for new code' }
		],
		docs: '/docs/process-management/infra-file/'
	},
	{
		name: 'export',
		aliases: [],
		group: 'Projects',
		summary: 'Write infra.pm3.kdl from the processes pm3 has now.',
		details:
			'Paths inside the directory of the file become relative. Values of variables never go into it: a process with its own variables gets env-file "./.env.NAME", and --with-env writes those files too. Existing files are kept unless you pass --force.',
		args: [
			{
				name: 'FILE',
				kind: 'word',
				required: false,
				placeholder: 'infra.pm3.kdl',
				help: 'Where to write; - prints it instead. Default: infra.pm3.kdl.'
			}
		],
		options: [
			{ flag: '--only', value: 'NAME,...', kind: 'text', placeholder: 'api,worker', help: 'Only these processes. Default: all.' },
			{ flag: '--with-env', kind: 'flag', help: 'Also write the variables of each process to .env.NAME next to the file.' },
			{ flag: '--force', kind: 'flag', help: 'Replace files that exist.' }
		],
		examples: [
			{ command: 'pm3 export -', note: 'Print it' },
			{ command: 'pm3 export --only api,worker', note: 'Two processes' }
		],
		docs: '/docs/process-management/infra-file/#start-from-what-you-have'
	},
	{
		name: 'import',
		aliases: [],
		group: 'Moving from PM2',
		summary: 'Move processes from PM2 to pm3, one at a time.',
		details:
			'Reads the apps from pm2 jlist (or a PM2 dump file), shows what will be created and asks once. max_memory_restart, cron_restart, restart_delay and stop_exit_codes are carried over. Then, for each app: stops it in PM2, starts it under pm3 with the same command, directory and environment, and watches the first second. If it fails, pm3 removes it again and restarts it in PM2. At the end pm3 saves the new list.',
		args: [
			{
				name: 'APPS...',
				kind: 'words',
				required: false,
				placeholder: 'api worker',
				help: 'Only these PM2 apps, by name. Leave empty for all of them.'
			}
		],
		options: [
			{ flag: '--dry-run', kind: 'flag', help: 'Show what would be imported, change nothing.' },
			{
				flag: '--from',
				value: 'FILE',
				kind: 'text',
				placeholder: '~/.pm2/dump.pm2',
				help: 'Read the app list from a PM2 dump file instead of asking pm2.'
			},
			{
				flag: '--pm2',
				value: 'PROGRAM',
				kind: 'text',
				placeholder: '/usr/local/bin/pm2',
				help: 'The pm2 command to use. Default pm2.'
			},
			{
				flag: '--delete-from-pm2',
				kind: 'flag',
				help: 'Delete each app from PM2 once it runs under pm3. By default it is left stopped there.'
			},
			{ flag: '--yes', short: '-y', kind: 'flag', help: 'Do not ask before stopping PM2 apps.' },
			{
				flag: '--to',
				value: 'FILE',
				kind: 'text',
				placeholder: 'infra.pm3.kdl',
				help: 'Write an infra file from the PM2 apps and stop or start nothing.'
			},
			{ flag: '--with-env', kind: 'flag', help: 'With --to: also write the variables of each app to .env.NAME.' },
			{ flag: '--force', kind: 'flag', help: 'With --to: replace files that exist.' }
		],
		examples: [
			{ command: 'pm3 import --dry-run', note: 'See the plan first' },
			{ command: 'pm3 import api', note: 'Move one app' },
			{ command: 'pm3 import --from ~/.pm2/dump.pm2', note: 'When the PM2 daemon is not running' }
		],
		docs: '/docs/getting-started/migrating-from-pm2/'
	},
	{
		name: 'ping',
		aliases: [],
		group: 'Daemon and shell',
		summary: 'Check that your daemon is reachable.',
		details:
			'Answers when the daemon of your account is running. If it is not, the error shows the address and port file it tried and the systemctl and journalctl commands to run.',
		args: [],
		options: [],
		examples: [{ command: 'pm3 ping', note: 'Health check' }],
		docs: '/docs/configuration/systemd/#managing-the-service'
	},
	{
		name: 'completions',
		aliases: [],
		group: 'Daemon and shell',
		summary: 'Print a shell completion script.',
		details: 'Prints a completion script for bash, zsh, fish, PowerShell or elvish to standard output. Save it where your shell loads completions.',
		args: [
			{
				name: 'SHELL',
				kind: 'word',
				required: true,
				placeholder: 'bash',
				help: 'bash, zsh, fish, powershell or elvish.'
			}
		],
		options: [],
		examples: [
			{ command: 'pm3 completions bash | sudo tee /etc/bash_completion.d/pm3', note: 'bash, for every account' },
			{ command: 'pm3 completions fish > ~/.config/fish/completions/pm3.fish', note: 'fish' }
		],
		docs: '/docs/reference/cli/#shell-completions'
	}
];

export const COMMAND_GROUPS: readonly CommandGroup[] = [
	'Processes',
	'Logs and monitoring',
	'Persistence',
	'Projects',
	'Moving from PM2',
	'Daemon and shell'
] as const;

/** Global options, accepted by every command. */
export const GLOBAL_OPTIONS: OptionSpec[] = [
	{ flag: '--json', kind: 'flag', help: 'Print machine-readable JSON instead of tables and text.' },
	{ flag: '--no-color', kind: 'flag', help: 'No colours (also NO_COLOR=1, TERM=dumb, or when output is not a terminal).' },
	{
		flag: '--timeout',
		value: 'DURATION',
		kind: 'text',
		placeholder: '30s',
		help: "How long to wait for the daemon's answer. Default 10s, 2m for stop, restart, delete, revive and apply."
	}
];

export function findCommand(word: string): CommandSpec | undefined {
	return COMMANDS.find((c) => c.name === word || c.aliases.includes(word));
}

/** How an option is written in help text: `-n, --name <NAME>` or `--no-wait`. */
export function optionLabel(o: OptionSpec): string {
	return `${o.short ? o.short + ', ' : ''}${o.flag}${o.value ? ` <${o.value}>` : ''}`;
}

/** Quote a shell word only when it needs it. */
export function shellQuote(word: string): string {
	if (word === '') return "''";
	return /^[\w@%+=:,./~-]+$/.test(word) ? word : `'${word.replace(/'/g, `'\\''`)}'`;
}

/** Split a line into words, honouring simple single and double quotes. */
export function splitWords(line: string): string[] {
	const words: string[] = [];
	const re = /"([^"]*)"|'([^']*)'|(\S+)/g;
	let m: RegExpExecArray | null;
	while ((m = re.exec(line))) words.push(m[1] ?? m[2] ?? m[3]);
	return words;
}
