// A small in-browser model of pm3 for the interactive docs. Output follows
// what the real CLI prints; nothing here talks to a server.
import { COMMANDS, findCommand, splitWords, type CommandSpec } from '#lib/data/commands.ts';

export type Tone = 'ok' | 'err' | 'warn' | 'dim' | 'brand' | 'head' | 'cyan' | 'bold';
export type Seg = { text: string; tone?: Tone };
export type Line = Seg[];

export type Token = {
	text: string;
	role: 'binary' | 'command' | 'option' | 'value' | 'separator' | 'argument' | 'target' | 'error';
	note: string;
};

type Proc = {
	id: number;
	name: string;
	program: string;
	args: string[];
	interpreter?: string;
	maxSize?: number;
	cwd: string;
	env: Record<string, string>;
	running: boolean;
	pid: number;
	startedAt: number;
	mem: number;
	logs: string[];
};

const t = (text: string, tone?: Tone): Seg => ({ text, tone });
const line = (...segs: (Seg | string)[]): Line => segs.map((s) => (typeof s === 'string' ? t(s) : s));

const INTERPRETERS: Record<string, string> = {
	js: 'node',
	mjs: 'node',
	cjs: 'node',
	ts: 'ts-node',
	tsx: 'ts-node',
	py: 'python3',
	pyw: 'python3',
	sh: 'bash',
	bash: 'bash',
	zsh: 'zsh',
	fish: 'fish',
	rb: 'ruby',
	php: 'php',
	pl: 'perl',
	lua: 'lua'
};

function baseName(program: string) {
	const file = program.split('/').pop() || program;
	return file.includes('.') ? file.slice(0, file.lastIndexOf('.')) : file;
}

function interpreterFor(program: string) {
	const ext = program.includes('.') ? program.slice(program.lastIndexOf('.') + 1) : '';
	return INTERPRETERS[ext];
}

function uptime(ms: number) {
	const s = Math.max(1, Math.floor(ms / 1000));
	if (s < 60) return `${s}s`;
	if (s < 3600) return `${Math.floor(s / 60)}m`;
	return `${Math.floor(s / 3600)}h`;
}

const SAMPLE_LOGS = [
	'listening on 0.0.0.0:3000',
	'GET /health 200 1.2ms',
	'connected to postgres',
	'GET /api/users 200 8.4ms',
	'job email.send done in 41ms',
	'GET / 200 2.1ms'
];

export class Pm3Sim {
	procs: Proc[] = [];
	saved: Omit<Proc, 'id' | 'pid' | 'startedAt' | 'logs'>[] | null = null;
	nextId = 1;
	nextPid = 41820;
	cwd = '~/app';
	user = 'deploy';

	constructor(seed = true) {
		if (seed) {
			this.spawn('server.js', [], 'api');
			this.spawn('./bin/worker', ['--queue', 'emails'], 'worker');
			this.procs.forEach((p) => (p.startedAt -= 3 * 3600 * 1000 + p.id * 60000));
		}
	}

	private spawn(
		program: string,
		args: string[],
		name: string,
		interpreter?: string,
		maxSize?: number,
		cwd = this.cwd,
		env: Record<string, string> = {}
	) {
		const p: Proc = {
			id: this.nextId++,
			name,
			program,
			args,
			interpreter: interpreter ?? interpreterFor(program),
			maxSize,
			cwd,
			env: { ...this.baseEnv(), ...env },
			running: true,
			pid: (this.nextPid += 3 + Math.floor(Math.random() * 9)),
			startedAt: Date.now(),
			mem: 30 + Math.round(Math.random() * 300) / 10,
			logs: SAMPLE_LOGS.slice(0, 2 + (name.length % 4))
		};
		this.procs.push(p);
		return p;
	}

	/** What pm3 start writes into a new .env file before the --env values. */
	private baseEnv(): Record<string, string> {
		return {
			HOME: `/home/${this.user}`,
			LANG: 'C.UTF-8',
			LOGNAME: this.user,
			PATH: '/usr/local/bin:/usr/bin:/bin',
			PYTHONUNBUFFERED: '1',
			USER: this.user
		};
	}

	private resolve(words: string[]): Proc[] | Line[] {
		if (words.length === 0) return [line(t('pm3: no programs found', 'err'))];
		if (words.includes('all')) return [...this.procs];
		const found = this.procs.filter((p) => words.includes(p.name) || words.includes(String(p.id)));
		if (found.length === 0) return [line(t('pm3: no programs found', 'err'))];
		return found;
	}

	/** Run one line. Returns output lines, or 'clear'. */
	run(input: string): Line[] | 'clear' {
		const words = splitWords(input.trim());
		if (words.length === 0) return [];
		const [bin, ...rest] = words;

		if (bin === 'clear' || bin === 'cls') return 'clear';
		if (bin === 'help' || bin === '?') return this.help();
		if (bin === 'pwd') return [line(`/home/${this.user}/app`)];
		if (bin === 'whoami') return [line(this.user)];
		if (bin === 'ls') return [line(t('server.js', 'bold'), '  ', t('bin/', 'cyan'), '  package.json  app.py')];
		if (bin === 'reset') {
			Object.assign(this, new Pm3Sim());
			return [line(t('Demo state reset: api and worker are running.', 'dim'))];
		}
		if (bin === 'pm2') {
			return [line(t('pm2: command not found', 'err')), line(t('Tip: the pm3 verbs are the same — try ', 'dim'), t(`pm3 ${rest.join(' ')}`, 'brand'))];
		}
		if (bin !== 'pm3') {
			return [line(t(`${bin}: command not found`, 'err')), line(t('This terminal runs pm3 commands. Type ', 'dim'), t('help', 'brand'), t(' to see them.', 'dim'))];
		}

		if (rest.length === 0 || rest[0] === '--help' || rest[0] === '-h' || rest[0] === 'help') {
			const sub = rest[0] === 'help' ? rest[1] : undefined;
			const spec = sub ? findCommand(sub) : undefined;
			return spec ? this.commandHelp(spec) : this.usage();
		}

		const spec = findCommand(rest[0]);
		if (!spec) {
			const near = COMMANDS.map((c) => c.name).find((n) => n.startsWith(rest[0].slice(0, 2)));
			return [
				line(t('error:', 'err'), ` unrecognized subcommand '${rest[0]}'`),
				...(near ? [line(''), line(`  tip: a similar subcommand exists: '`, t(near, 'ok'), `'`)] : []),
				line(''),
				line(t('Usage:', 'bold'), ' pm3 <COMMAND>'),
				line(''),
				line("For more information, try '--help'.")
			];
		}
		if (rest.includes('--help') || rest.includes('-h')) return this.commandHelp(spec);
		if (spec.upcoming) {
			return [
				line(t('error:', 'err'), ` unrecognized subcommand '${rest[0]}'`),
				line(t(`pm3 ${spec.name} is not in the current release. ${spec.upcoming}`, 'dim'))
			];
		}
		return this.exec(spec, rest.slice(1));
	}

	private exec(spec: CommandSpec, args: string[]): Line[] {
		switch (spec.name) {
			case 'ping':
				return [line('Response from daemon: ', t('OK pong', 'ok'))];
			case 'start':
				return this.start(args);
			case 'list':
				return this.list();
			case 'describe':
				return this.describe(args);
			case 'stop':
			case 'restart':
			case 'delete': {
				const found = this.resolve(args);
				if (!isProcs(found)) return found;
				for (const p of found) {
					if (spec.name === 'stop') p.running = false;
					if (spec.name === 'restart') {
						p.running = true;
						p.pid = this.nextPid += 5;
						p.startedAt = Date.now();
					}
				}
				if (spec.name === 'delete') this.procs = this.procs.filter((p) => !found.includes(p));
				const verb = { stop: 'Stopped', restart: 'Restarted', delete: 'Deleted' }[spec.name];
				return [line(t('OK', 'ok'), ` ${verb} ${found.map((p) => p.id).join(', ')} successfully`)];
			}
			case 'logs':
				return this.logs(args);
			case 'flush': {
				const found = args.length ? this.resolve(args) : [...this.procs];
				if (!isProcs(found)) return found;
				found.forEach((p) => (p.logs = []));
				return [line(t('OK', 'ok'), ` Flushed ${found.length} log entries`)];
			}
			case 'save': {
				this.saved = this.procs.map(({ name, program, args, interpreter, maxSize, cwd, env, running, mem }) => ({
					name,
					program,
					args,
					interpreter,
					maxSize,
					cwd,
					env,
					running,
					mem
				}));
				return [
					line(t('OK', 'ok'), ` ${this.saved.length} configs saved to ~/.pm3/configs (backup created in ~/.pm3/configs.old)`)
				];
			}
			case 'revive': {
				if (!this.saved) return [line(t('pm3: no saved configs in ~/.pm3/configs', 'err'))];
				this.procs = [];
				this.nextId = 1;
				for (const s of this.saved) {
					const p = this.spawn(s.program, s.args, s.name, s.interpreter, s.maxSize, s.cwd, s.env);
					p.running = s.running;
				}
				return [line(t('OK', 'ok'), ` PM3 has started ${this.saved.length} processes from ~/.pm3/configs`)];
			}
			case 'monit':
				return [
					line(t('pm3 monit opens a full-screen view: process list, CPU and memory charts, logs.', 'dim')),
					line(t('It needs a real terminal — see ', 'dim'), t('/docs/monitoring/monit/', 'brand'))
				];
		}
		return [];
	}

	private start(args: string[]): Line[] {
		let name: string | undefined;
		let interpreter: string | undefined;
		let maxSize: number | undefined;
		let cwd: string | undefined;
		const env: Record<string, string> = {};
		const positional: string[] = [];
		for (let i = 0; i < args.length; i++) {
			const a = args[i];
			if (a === '--') {
				positional.push(...args.slice(i + 1));
				break;
			}
			const valueName: Record<string, string> = {
				'--name': 'NAME',
				'--interpreter': 'INTERPRETER',
				'--max-size': 'MB',
				'-m': 'MB',
				'--env': 'KEY=VALUE',
				'-e': 'KEY=VALUE',
				'--cwd': 'DIR'
			};
			if (a in valueName) {
				const v = args[++i];
				if (v === undefined) return [line(t('error:', 'err'), ` a value is required for '${a} <${valueName[a]}>' but none was supplied`)];
				if (a === '--name') name = v;
				else if (a === '--interpreter') interpreter = v;
				else if (a === '--cwd') cwd = v.startsWith('/') || v.startsWith('~') ? v : `${this.cwd}/${v}`;
				else if (a === '--env' || a === '-e') {
					const eq = v.indexOf('=');
					if (eq <= 0) return [line(t('error:', 'err'), ` invalid value '${v}' for '--env <KEY=VALUE>': expected KEY=VALUE`)];
					env[v.slice(0, eq)] = v.slice(eq + 1);
				} else {
					maxSize = Number(v);
					if (!Number.isInteger(maxSize) || maxSize < 1 || maxSize > 65535)
						return [line(t('error:', 'err'), ` invalid value '${v}' for '--max-size <MB>': must be a whole number of at least 1`)];
				}
				continue;
			}
			if (a.startsWith('-') && positional.length > 0) {
				return [
					line(t('error:', 'err'), ` unexpected argument '${a}' found`),
					line(''),
					line(`  tip: to pass '${a}' as a value, use '-- ${a}'`)
				];
			}
			positional.push(a);
		}
		const [program, ...programArgs] = positional;
		if (!program) {
			return [
				line(t('error:', 'err'), ' the following required arguments were not provided:'),
				line(t('  <PROGRAM>', 'ok')),
				line(''),
				line(t('Usage:', 'bold'), ' pm3 start <PROGRAM> [ARGS]...')
			];
		}
		const finalName = name ?? baseName(program);
		const existing = this.procs.find((p) => p.name === finalName);
		if (existing) {
			Object.assign(existing.env, env);
			if (existing.running) {
				return [line(t(`pm3: process '${finalName}' already exists (${existing.id}); use \`pm3 restart ${finalName}\``, 'err'))];
			}
			existing.running = true;
			existing.pid = this.nextPid += 5;
			existing.startedAt = Date.now();
			return [line(t('OK', 'ok'), ` Started existing process ${finalName} (${existing.id})`)];
		}
		const p = this.spawn(program, programArgs, finalName, interpreter, maxSize, cwd, env);
		const how = p.interpreter ? `${p.interpreter} ${program}` : program;
		return [
			line(t('OK', 'ok'), ' Started successfully'),
			line(t(`# ${finalName} (id ${p.id}) runs \`${[how, ...programArgs].join(' ')}\` in ${p.cwd}`, 'dim'))
		];
	}

	private describe(args: string[]): Line[] {
		if (args.length !== 1 || args[0] === 'all') return [line(t('pm3: describe takes one process id or name', 'err'))];
		const found = this.resolve(args);
		if (!isProcs(found)) return [line(t(`pm3: ${args[0]}: not found`, 'err'))];
		const p = found[0];
		const dir = `~/.pm3/processes/${p.name}`;
		const command = [p.interpreter ? `/usr/bin/${p.interpreter}` : p.program, ...(p.interpreter ? [p.program] : []), ...p.args].join(' ');
		const mb = p.maxSize ?? 10;
		const rows: [string, string][] = [
			['name', p.name],
			['id', String(p.id)],
			['status', p.running ? 'running' : 'stopped'],
			['pid', p.running ? String(p.pid) : '-'],
			['restarts', '0'],
			['last exit code', '-'],
			['memory', p.running ? `${p.mem.toFixed(1)} MiB` : '-'],
			['user', this.user],
			['command', command],
			['cwd', p.cwd],
			['env', Object.keys(p.env).sort().join(', ') || '- (empty environment)'],
			['env file', `${dir}/.env`],
			['autorestart', 'true (max 15 quick restarts, min uptime 1000 ms)'],
			['kill timeout', '5000 ms'],
			['stdout log', `${dir}/stdout.log`],
			['stderr log', `${dir}/stderr.log`],
			['log rotation', `at ${mb} MiB, keeps 5 gzip archives`]
		];
		const width = Math.max(...rows.map(([k]) => k.length));
		return rows.map(([k, v]) => line(t(k.padStart(width), 'cyan'), `  ${v}`));
	}

	list(): Line[] {
		const head = ['ID', 'NAME', 'PID', 'STATUS', 'CPU%', 'MEM', 'USER', 'UPTIME'];
		const rows = this.procs.map((p) =>
			p.running
				? [String(p.id), p.name, String(p.pid), 'RUNNING', (Math.random() * 2).toFixed(2), `${p.mem.toFixed(1)} MB`, this.user, uptime(Date.now() - p.startedAt)]
				: [String(p.id), p.name, '-', 'STOPPED', '-', '-', '-', '-']
		);
		const widths = head.map((h, i) => Math.max(h.length, ...rows.map((r) => r[i].length)));
		const right = new Set([0, 2, 4, 5]);
		const pad = (s: string, i: number) => (right.has(i) ? s.padStart(widths[i]) : s.padEnd(widths[i]));
		const rule = (l: string, m: string, r: string) => line(t(l + widths.map((w) => '─'.repeat(w + 2)).join(m) + r, 'dim'));
		const out: Line[] = [line('Process status:'), rule('╭', '┬', '╮')];
		out.push([
			t('│', 'dim'),
			...head.flatMap((h, i) => {
				const left = Math.floor((widths[i] - h.length) / 2);
				return [t(' ' + ' '.repeat(left)), t(h, 'cyan'), t(' '.repeat(widths[i] - h.length - left) + ' '), t('│', 'dim')];
			})
		]);
		rows.forEach((r, ri) => {
			out.push(rule('├', '┼', '┤'));
			out.push([
				t('│', 'dim'),
				...r.flatMap((cell, i) => [
					t(' '),
					t(pad(cell, i), i === 3 ? (cell === 'RUNNING' ? 'ok' : 'warn') : undefined),
					t(' '),
					t('│', 'dim')
				])
			]);
			void ri;
		});
		out.push(rule('╰', '┴', '╯'));
		if (this.procs.length === 0) return [line(t('No processes. Start one with ', 'dim'), t('pm3 start server.js', 'brand'))];
		return out;
	}

	private logs(args: string[]): Line[] {
		let lines = 25;
		const names: string[] = [];
		for (let i = 0; i < args.length; i++) {
			if (args[i] === '--lines') lines = Number(args[++i]) || 25;
			else names.push(args[i]);
		}
		const found = names.length && !names.includes('all') ? this.resolve(names) : [...this.procs];
		if (!isProcs(found)) return found;
		const out: Line[] = [];
		for (const p of found) {
			for (const l of p.logs.slice(-lines)) out.push(line(t(`[${p.id}:${p.name}] `, 'cyan'), t(l, 'ok')));
		}
		out.push(line(t('… following new output, Ctrl+C to stop (the demo stops here)', 'dim')));
		return out;
	}

	private usage(): Line[] {
		const groups = new Map<string, CommandSpec[]>();
		for (const c of COMMANDS) groups.set(c.group, [...(groups.get(c.group) ?? []), c]);
		const out: Line[] = [line(t('Usage:', 'bold'), ' pm3 <COMMAND>'), line('')];
		for (const [group, cmds] of groups) {
			out.push(line(t(group, 'bold')));
			for (const c of cmds) {
				out.push(line('  ', t(c.name.padEnd(9), c.upcoming ? 'dim' : 'brand'), c.summary, c.upcoming ? t('  (upcoming)', 'dim') : ''));
			}
			out.push(line(''));
		}
		out.push(line(t('Try ', 'dim'), t('pm3 help start', 'brand'), t(' for options and examples.', 'dim')));
		return out;
	}

	private help(): Line[] {
		return [
			line(t('This is a simulated shell with a pm3 daemon that already runs two apps.', 'dim')),
			line(''),
			line('  ', t('pm3 list', 'brand'), '                 see what is running'),
			line('  ', t('pm3 start app.py', 'brand'), '         start something (python3 is picked for .py)'),
			line('  ', t('pm3 logs api', 'brand'), '             read logs'),
			line('  ', t('pm3 describe api', 'brand'), '         command, cwd, env names and log files'),
			line('  ', t('pm3 help <command>', 'brand'), '       options and examples'),
			line('  ', t('clear', 'brand'), ', ', t('reset', 'brand'), '             clear the screen / reset the demo'),
			line(''),
			line(t('Tab completes, ↑ and ↓ walk the history.', 'dim'))
		];
	}

	commandHelp(spec: CommandSpec): Line[] {
		const usage = ['pm3', spec.name, ...spec.args.map((a) => (a.required ? `<${a.name}>` : `[${a.name}]`)), spec.options.length ? '[OPTIONS]' : '']
			.filter(Boolean)
			.join(' ');
		const out: Line[] = [line(spec.summary), line('')];
		out.push(line(t('Usage:', 'bold'), ' ', usage));
		if (spec.aliases.length) out.push(line(t('Aliases:', 'bold'), ' ', spec.aliases.join(', ')));
		if (spec.args.length) {
			out.push(line(''), line(t('Arguments:', 'bold')));
			for (const a of spec.args) out.push(line('  ', t(`<${a.name}>`.padEnd(14), 'brand'), a.help));
		}
		if (spec.options.length) {
			out.push(line(''), line(t('Options:', 'bold')));
			for (const o of spec.options) {
				const flag = `${o.short ? o.short + ', ' : ''}${o.flag} <${o.value}>`;
				out.push(line('  ', t(flag.padEnd(24), 'brand'), o.help));
			}
		}
		out.push(line(''), line(t('Examples:', 'bold')));
		for (const e of spec.examples) out.push(line('  ', t(e.command, 'ok'), t(`  # ${e.note}`, 'dim')));
		return out;
	}

	/** Tab completion candidates for the current line. */
	complete(input: string): string[] {
		const endsWithSpace = /\s$/.test(input);
		const words = splitWords(input);
		const current = endsWithSpace ? '' : (words.pop() ?? '');
		if (words.length === 0) return ['pm3', 'help', 'clear', 'reset'].filter((w) => w.startsWith(current));
		if (words[0] !== 'pm3') return [];
		if (words.length === 1) {
			return COMMANDS.filter((c) => !c.upcoming)
				.flatMap((c) => [c.name, ...c.aliases])
				.filter((n) => n.startsWith(current));
		}
		const spec = findCommand(words[1]);
		if (!spec) return [];
		if (current.startsWith('-')) {
			return spec.options.flatMap((o) => [o.flag, ...(o.short ? [o.short] : [])]).filter((f) => f.startsWith(current) && !words.includes(f));
		}
		if (spec.args.some((a) => a.kind === 'targets' || a.kind === 'target')) {
			return [...this.procs.map((p) => p.name), 'all'].filter((n) => n.startsWith(current) && !words.includes(n));
		}
		if (spec.name === 'start') return ['server.js', 'app.py', './bin/worker'].filter((n) => n.startsWith(current));
		return [];
	}

	/** Explain every word of a command line. */
	explain(input: string): Token[] {
		const words = splitWords(input);
		if (words.length === 0) return [];
		const tokens: Token[] = [];
		const [bin, sub, ...rest] = words;
		if (bin !== 'pm3') {
			if (['help', 'clear', 'reset', 'ls', 'pwd', 'whoami'].includes(bin)) return [{ text: bin, role: 'command', note: 'A built-in of this demo shell.' }];
			return [{ text: bin, role: 'error', note: 'Not a pm3 command. Commands here start with pm3.' }];
		}
		tokens.push({ text: 'pm3', role: 'binary', note: 'The CLI. It sends the command to the daemon of your Unix user over an encrypted localhost connection.' });
		if (sub === undefined) return tokens;
		const spec = findCommand(sub);
		if (!spec) {
			if (sub === 'help' || sub === '--help') {
				tokens.push({ text: sub, role: 'command', note: 'Prints the commands, or the options of one command.' });
				return tokens;
			}
			tokens.push({ text: sub, role: 'error', note: 'Unknown command. Press Tab to see the valid ones.' });
			return tokens;
		}
		tokens.push({
			text: sub,
			role: 'command',
			note: `${spec.summary}${sub !== spec.name ? ` (alias of ${spec.name})` : ''}${spec.upcoming ? ` Upcoming: ${spec.upcoming}` : ''}`
		});
		let afterSeparator = false;
		let positional = 0;
		for (let i = 0; i < rest.length; i++) {
			const w = rest[i];
			if (afterSeparator) {
				tokens.push({ text: w, role: 'argument', note: 'Passed to your program unchanged.' });
				continue;
			}
			if (w === '--') {
				afterSeparator = true;
				tokens.push({ text: w, role: 'separator', note: 'Ends pm3 options. Everything after it goes to your program, dashes included.' });
				continue;
			}
			const opt = spec.options.find((o) => o.flag === w || o.short === w);
			if (opt) {
				tokens.push({ text: w, role: 'option', note: opt.help });
				if (rest[i + 1] !== undefined) {
					tokens.push({ text: rest[++i], role: 'value', note: `Value for ${opt.flag} (${opt.value}).` });
				}
				continue;
			}
			if (w.startsWith('-')) {
				tokens.push({
					text: w,
					role: spec.name === 'start' && positional > 0 ? 'argument' : 'error',
					note:
						spec.name === 'start' && positional > 0
							? `pm3 reads this as its own option and fails. Put -- before your program's flags: -- ${w}`
							: `pm3 ${spec.name} has no ${w} option.`
				});
				continue;
			}
			const arg = spec.args[Math.min(positional, spec.args.length - 1)];
			positional++;
			if (!arg) {
				tokens.push({ text: w, role: 'error', note: `pm3 ${spec.name} takes no arguments.` });
				continue;
			}
			if (arg.kind === 'targets' || arg.kind === 'target') {
				const known = w === 'all' || this.procs.some((p) => p.name === w || String(p.id) === w);
				tokens.push({
					text: w,
					role: 'target',
					note: w === 'all' ? 'Every process.' : known ? `The process ${w} in this demo.` : `${arg.help} No process called ${w} here yet.`
				});
			} else if (arg.kind === 'program') {
				const interp = interpreterFor(w);
				tokens.push({ text: w, role: 'argument', note: `${arg.help}${interp ? ` Runs with ${interp}.` : ' Run directly, so it must be executable.'}` });
			} else {
				tokens.push({ text: w, role: 'argument', note: arg.help });
			}
		}
		return tokens;
	}
}

function isProcs(x: Proc[] | Line[]): x is Proc[] {
	return x.length === 0 || 'pid' in (x[0] as object);
}
