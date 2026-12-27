// A small in-browser model of pm3 for the interactive docs. Output follows
// what the real CLI prints; nothing here talks to a server.
import {
	COMMANDS,
	GLOBAL_OPTIONS,
	findCommand,
	optionLabel,
	splitWords,
	type CommandSpec,
	type OptionSpec
} from '#lib/data/commands.ts';

export type Tone = 'ok' | 'err' | 'warn' | 'dim' | 'brand' | 'head' | 'cyan' | 'bold';
/** `pre` on the first segment keeps the line from wrapping (tables). */
export type Seg = { text: string; tone?: Tone; pre?: boolean };
export type Line = Seg[];

export type Token = {
	text: string;
	role: 'binary' | 'command' | 'option' | 'value' | 'separator' | 'argument' | 'target' | 'error';
	note: string;
};

type LogLine = { text: string; err: boolean };

type Proc = {
	id: number;
	name: string;
	/** Absolute path of the script or binary, or a command found in PATH. */
	program: string;
	args: string[];
	/** Absolute path of the interpreter, for scripts. */
	interpreter?: string;
	maxSize?: number;
	cwd: string;
	env: Record<string, string>;
	running: boolean;
	autorestart: boolean;
	killTimeoutMs: number;
	pid: number;
	startedAt: number;
	cpu: number;
	mem: number;
	restarts: number;
	logs: LogLine[];
};

type Saved = Omit<Proc, 'pid' | 'startedAt' | 'logs' | 'cpu' | 'restarts'>;

type Report = { message: string; details: [string, string][]; hints: string[] };

type Outcome = { target: string; id?: number; name?: string; ms: number; note?: string; error?: Report };

const t = (text: string, tone?: Tone): Seg => ({ text, tone });
const line = (...segs: (Seg | string)[]): Line => segs.map((s) => (typeof s === 'string' ? t(s) : s));
const pre = (segs: Seg[]): Line => (segs.length ? [{ ...segs[0], pre: true }, ...segs.slice(1)] : segs);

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

/** Files in the demo's ~/app directory. */
const FILES = ['server.js', 'app.py', 'package.json', 'bin/worker', 'bin/sync'];
/** Commands found in the demo's PATH. */
const PATH_COMMANDS = ['node', 'python3', 'bash', 'bun', 'ruby', 'redis-server', 'sleep'];
const PATH_DIRS = '/usr/local/bin\n/usr/bin\n/bin';
const SHELLS = ['bash', 'zsh', 'fish', 'powershell', 'elvish'];
const COMPLETION_INSTALL: Record<string, string> = {
	bash: 'pm3 completions bash | sudo tee /etc/bash_completion.d/pm3 > /dev/null',
	zsh: 'pm3 completions zsh > ~/.zfunc/_pm3      # any directory in $fpath',
	fish: 'pm3 completions fish > ~/.config/fish/completions/pm3.fish',
	powershell: 'pm3 completions powershell >> $PROFILE',
	elvish: 'pm3 completions elvish >> ~/.config/elvish/rc.elv'
};
const NAME_TONES: Tone[] = ['brand', 'cyan', 'ok', 'warn'];
const SPARKS = '▁▂▃▄▅▆▇█';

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
	if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`;
	if (s < 86400) return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
	return `${Math.floor(s / 86400)}d ${Math.floor((s % 86400) / 3600)}h`;
}

function spark(v: number, max: number) {
	if (max <= 0) return SPARKS[0];
	return SPARKS[Math.min(SPARKS.length - 1, Math.max(0, Math.round((v / max) * (SPARKS.length - 1))))];
}

function between(a: number, b: number) {
	return a + Math.floor(Math.random() * (b - a + 1));
}

/** Edit distance, for "did you mean". */
function distance(a: string, b: string) {
	const d = Array.from({ length: a.length + 1 }, (_, i) => [i, ...Array(b.length).fill(0)]);
	for (let j = 1; j <= b.length; j++) d[0][j] = j;
	for (let i = 1; i <= a.length; i++)
		for (let j = 1; j <= b.length; j++)
			d[i][j] = Math.min(d[i - 1][j] + 1, d[i][j - 1] + 1, d[i - 1][j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
	return d[a.length][b.length];
}

function nearest(word: string, candidates: string[]) {
	let best: string | undefined;
	let score = Infinity;
	for (const c of candidates) {
		const s = distance(word, c);
		if (s < score) [best, score] = [c, s];
	}
	return score <= Math.max(2, Math.floor(word.length / 3)) ? best : undefined;
}

function parseDuration(v: string): number | undefined {
	const m = /^(\d+)(ms|s|m|h)?$/.exec(v);
	if (!m) return undefined;
	const n = Number(m[1]);
	return n * { ms: 1, s: 1000, m: 60000, h: 3600000 }[(m[2] ?? 's') as 'ms' | 's' | 'm' | 'h'];
}

const report = (message: string, details: [string, string][] = [], hints: string[] = []): Report => ({
	message,
	details,
	hints
});

const SAMPLE_LOGS: LogLine[] = [
	{ text: 'listening on 0.0.0.0:3000', err: false },
	{ text: 'GET /health 200 1.2ms', err: false },
	{ text: 'connected to postgres', err: false },
	{ text: 'warn: slow query (412 ms): SELECT * FROM users', err: true },
	{ text: 'GET /api/users 200 8.4ms', err: false },
	{ text: 'job email.send done in 41ms', err: false }
];

export class Pm3Sim {
	procs: Proc[] = [];
	saved: Saved[] | null = null;
	nextId = 1;
	nextPid = 41820;
	user = 'deploy';
	home = '/home/deploy';
	cwd = '/home/deploy/app';
	/** `--json` was given for the command being run. */
	private json = false;

	constructor(seed = true) {
		if (seed) {
			this.spawn({ program: `${this.cwd}/server.js`, args: [], name: 'api', interpreter: '/usr/bin/node' });
			this.spawn({ program: `${this.cwd}/bin/worker`, args: ['--queue', 'emails'], name: 'worker' });
			this.procs.forEach((p) => (p.startedAt -= 3 * 3600 * 1000 + p.id * 60000));
		}
	}

	private spawn(o: Partial<Saved> & { program: string; args: string[]; name: string }) {
		const id = o.id ?? this.nextId;
		this.nextId = Math.max(this.nextId, id + 1);
		const p: Proc = {
			id,
			name: o.name,
			program: o.program,
			args: o.args,
			interpreter: o.interpreter,
			maxSize: o.maxSize,
			cwd: o.cwd ?? this.cwd,
			env: o.env ?? this.baseEnv(),
			running: o.running ?? true,
			autorestart: o.autorestart ?? true,
			killTimeoutMs: o.killTimeoutMs ?? 5000,
			pid: (this.nextPid += 3 + Math.floor(Math.random() * 9)),
			startedAt: Date.now(),
			cpu: Math.round(Math.random() * 25) / 10,
			mem: o.mem ?? 30 + Math.round(Math.random() * 300) / 10,
			restarts: 0,
			logs: SAMPLE_LOGS.slice(0, 2 + (o.name.length % 4) + 1)
		};
		this.procs.push(p);
		this.procs.sort((a, b) => a.id - b.id);
		return p;
	}

	/** What pm3 start writes into a new .env file before the --env values. */
	private baseEnv(): Record<string, string> {
		return {
			HOME: this.home,
			LANG: 'C.UTF-8',
			LOGNAME: this.user,
			PATH: '/usr/local/bin:/usr/bin:/bin',
			PYTHONUNBUFFERED: '1',
			USER: this.user
		};
	}

	private abs(path: string, base = this.cwd) {
		if (path.startsWith('/')) return path;
		if (path === '~' || path.startsWith('~/')) return this.home + path.slice(1);
		const parts = `${base}/${path}`.split('/');
		const out: string[] = [];
		for (const part of parts) {
			if (part === '' || part === '.') continue;
			if (part === '..') out.pop();
			else out.push(part);
		}
		return '/' + out.join('/');
	}

	// ── Output helpers ─────────────────────────────────────────────

	private error(r: Report): Line[] {
		if (this.json) return [line(JSON.stringify({ error: r, ok: false }))];
		const width = Math.min(24, Math.max(0, ...r.details.map(([k]) => k.length)));
		const out: Line[] = [line(t('✖ pm3: ', 'err'), t(r.message, 'err'))];
		for (const [k, v] of r.details) {
			v.split('\n').forEach((l, i) => out.push(line('  ', t((i === 0 ? k : '').padEnd(width), 'dim'), `  ${l}`)));
		}
		for (const h of r.hints) out.push(line('  ', t('hint:', 'cyan'), ` ${h}`));
		return out;
	}

	private batch(action: string, results: Outcome[]): Line[] {
		const failed = results.filter((o) => o.error).length;
		if (this.json) {
			const json = results.map((o) => ({
				target: o.target,
				id: o.id ?? null,
				name: o.name ?? null,
				ms: o.ms,
				...(o.note ? { note: o.note } : {}),
				...(o.error ? { error: o.error } : {})
			}));
			return [line(JSON.stringify({ ok: failed === 0, action, results: json }))];
		}
		const out: Line[] = [];
		for (const o of results) {
			const label: Seg[] =
				o.name !== undefined && o.id !== undefined ? [t(o.name, 'bold'), t(` (${o.id})`, 'dim')] : [t(o.target, 'bold')];
			if (!o.error) {
				const segs: Seg[] = [t('✔ ', 'ok'), ...label, t(` ${action}`)];
				if (o.ms >= 1) segs.push(t(` in ${o.ms} ms`, 'dim'));
				if (o.note) segs.push(t(` · ${o.note}`, 'dim'));
				out.push(segs);
				continue;
			}
			const e = o.error;
			out.push([t('✖ ', 'err'), ...label, t('  '), t(e.message, 'err')]);
			const width = Math.min(24, Math.max(0, ...e.details.map(([k]) => k.length)));
			for (const [k, v] of e.details) {
				v.split('\n').forEach((l, i) => out.push(line('    ', t((i === 0 ? k : '').padEnd(width), 'dim'), `  ${l}`)));
			}
			for (const h of e.hints) out.push(line('    ', t('hint:', 'cyan'), ` ${h}`));
		}
		if (results.length === 0) {
			out.push(line(t(`no processes; nothing ${action}`, 'dim')));
		} else if (results.length > 2 || (failed > 0 && results.length > 1)) {
			out.push(line(t('─'.repeat(24), 'dim')));
			out.push(line(`${results.length - failed} ${action}`, ...(failed ? [t(', '), t(`${failed} failed`, 'err')] : [])));
		}
		return out;
	}

	private notFound(word: string): Report {
		const names = this.procs.map((p) => `${p.name} (${p.id})`).join(', ') || '(none)';
		const near = nearest(
			word,
			this.procs.map((p) => p.name)
		);
		return report(
			/^\d+$/.test(word) ? `no process with id ${word}` : `no process named '${word}'`,
			[['processes', names]],
			near ? [`did you mean '${near}'?`] : this.procs.length ? [] : ['start one: pm3 start app.js']
		);
	}

	/** Every word as a process (or `all`), with an outcome for words that match nothing. */
	private resolve(words: string[]): { procs: Proc[]; missing: Outcome[] } {
		if (words.includes('all')) return { procs: [...this.procs], missing: [] };
		const procs: Proc[] = [];
		const missing: Outcome[] = [];
		for (const w of words) {
			const p = this.procs.find((p) => p.name === w || String(p.id) === w);
			if (p) {
				if (!procs.includes(p)) procs.push(p);
			} else missing.push({ target: w, ms: 0, error: this.notFound(w) });
		}
		return { procs, missing };
	}

	// ── Running a line ─────────────────────────────────────────────

	/** Run one line. Returns output lines, or 'clear'. */
	run(input: string): Line[] | 'clear' {
		const words = splitWords(input.trim());
		if (words.length === 0) return [];
		const [bin, ...all] = words;
		this.json = false;

		if (bin === 'clear' || bin === 'cls') return 'clear';
		if (bin === 'help' || bin === '?') return this.help();
		if (bin === 'pwd') return [line(this.cwd)];
		if (bin === 'whoami') return [line(this.user)];
		if (bin === 'ls') return [line(t('server.js', 'bold'), '  ', t('bin/', 'cyan'), '  package.json  app.py')];
		if (bin === 'reset') {
			Object.assign(this, new Pm3Sim());
			return [line(t('Demo state reset: api and worker are running.', 'dim'))];
		}
		if (bin === 'pm2') {
			return [
				line(t('pm2: command not found', 'err')),
				line(t('Tip: the pm3 verbs are the same — try ', 'dim'), t(`pm3 ${all.join(' ')}`, 'brand'))
			];
		}
		if (bin !== 'pm3') {
			return [
				line(t(`${bin}: command not found`, 'err')),
				line(t('This terminal runs pm3 commands. Type ', 'dim'), t('help', 'brand'), t(' to see them.', 'dim'))
			];
		}

		// Global options before the command.
		let i = 0;
		for (; i < all.length; i++) {
			const w = all[i];
			if (w === '--json') this.json = true;
			else if (w === '--no-color') continue;
			else if (w === '--timeout') i++;
			else break;
		}
		const rest = all.slice(i);

		if (rest[0] === '--version' || rest[0] === '-V') return [line('pm3 0.4.0')];
		if (rest.length === 0 || rest[0] === '--help' || rest[0] === '-h' || rest[0] === 'help') {
			const sub = rest[0] === 'help' ? rest[1] : undefined;
			const spec = sub ? findCommand(sub) : undefined;
			return spec ? this.commandHelp(spec) : this.usage();
		}

		const spec = findCommand(rest[0]);
		if (!spec) {
			const near = nearest(
				rest[0],
				COMMANDS.flatMap((c) => [c.name, ...c.aliases])
			);
			return [
				line(t('error:', 'err'), ` unrecognized subcommand '${rest[0]}'`),
				...(near ? [line(''), line(`  tip: a similar subcommand exists: '`, t(near, 'ok'), `'`)] : []),
				line(''),
				line(t('Usage:', 'bold'), ' pm3 [OPTIONS] <COMMAND>'),
				line(''),
				line("For more information, try '--help'.")
			];
		}
		if (spec.upcoming) {
			return [
				line(t('error:', 'err'), ` unrecognized subcommand '${rest[0]}'`),
				line(t(`pm3 ${spec.name} is not in the current release. ${spec.upcoming}`, 'dim'))
			];
		}
		if (spec.name === 'start') {
			// pm3 start parses its own words: options may follow the program.
			return this.start(rest.slice(1));
		}
		if (rest.includes('--help') || rest.includes('-h')) return this.commandHelp(spec);

		// Split the remaining words into options and positionals.
		const opts: Record<string, string | true> = {};
		const pos: string[] = [];
		const words2 = rest.slice(1);
		for (let j = 0; j < words2.length; j++) {
			const w = words2[j];
			if (w === '--json') {
				this.json = true;
				continue;
			}
			if (w === '--no-color') continue;
			if (w === '--timeout') {
				j++;
				continue;
			}
			if (w.startsWith('-') && w !== '-') {
				const o = spec.options.find((o) => o.flag === w || o.short === w);
				if (!o) return this.unexpected(spec, w);
				if (o.kind === 'flag') opts[o.flag] = true;
				else {
					const v = words2[++j];
					if (v === undefined) return this.missingValue(o);
					opts[o.flag] = v;
				}
				continue;
			}
			pos.push(w);
		}
		return this.exec(spec, pos, opts);
	}

	private unexpected(spec: CommandSpec, w: string): Line[] {
		return [
			line(t('error:', 'err'), ` unexpected argument '${w}' found`),
			line(''),
			line(t('Usage:', 'bold'), ` ${this.usageLine(spec)}`),
			line(''),
			line("For more information, try '--help'.")
		];
	}

	private missingValue(o: OptionSpec): Line[] {
		return [line(t('error:', 'err'), ` a value is required for '${o.flag} <${o.value}>' but none was supplied`)];
	}

	private exec(spec: CommandSpec, args: string[], opts: Record<string, string | true>): Line[] {
		switch (spec.name) {
			case 'ping':
				return this.json ? [line('{"ok":true}')] : [line('Response from daemon: ', t('OK pong', 'ok'))];
			case 'list':
				return this.list();
			case 'describe':
				return this.describe(args);
			case 'stop':
			case 'restart':
			case 'delete':
			case 'flush':
				return this.targets(spec.name, args, opts['--yes'] === true);
			case 'logs':
				return this.logs(args, opts);
			case 'metrics':
				return this.metrics(args, opts);
			case 'save':
				return this.save();
			case 'revive':
				return this.revive();
			case 'check':
				return this.check(args);
			case 'import':
				return this.import(opts);
			case 'completions':
				return this.completions(args);
			case 'monit':
				return [
					line(t('pm3 monit opens a full-screen view: process list, CPU and memory charts, logs.', 'dim')),
					line(t('It needs a real terminal — see ', 'dim'), t('/docs/monitoring/monit/', 'brand'))
				];
		}
		return [];
	}

	private targets(action: 'stop' | 'restart' | 'delete' | 'flush', args: string[], yes: boolean): Line[] {
		const done = { stop: 'stopped', restart: 'restarted', delete: 'deleted', flush: 'flushed' }[action];
		if (args.length === 0 && action !== 'flush') {
			return this.error(
				report(`${action} needs a process`, [['usage', `pm3 ${action} NAME|ID ... | all`]], ['see the names with: pm3 list'])
			);
		}
		if (action === 'delete' && args.includes('all') && !yes && this.procs.length > 0) {
			return this.error(
				report(
					'delete all needs confirmation',
					[['would delete', this.procs.map((p) => p.name).join(', ')]],
					['add --yes to delete every process without asking']
				)
			);
		}
		const { procs, missing } = args.length ? this.resolve(args) : { procs: [...this.procs], missing: [] };
		const results: Outcome[] = [];
		for (const p of procs) {
			const o: Outcome = { target: p.name, id: p.id, name: p.name, ms: 0 };
			if (action === 'stop') {
				if (p.running) o.ms = between(180, 460);
				else o.note = 'was not running';
				p.running = false;
			} else if (action === 'restart') {
				o.ms = p.running ? between(300, 650) : between(6, 14);
				if (!p.running) o.note = 'was stopped';
				p.running = true;
				p.pid = this.nextPid += 5;
				p.startedAt = Date.now();
			} else if (action === 'delete') {
				if (p.running) o.ms = between(180, 460);
				this.procs = this.procs.filter((x) => x !== p);
			} else {
				p.logs = [];
			}
			results.push(o);
		}
		return this.batch(done, [...results, ...missing]);
	}

	private start(args: string[]): Line[] {
		let name: string | undefined;
		let interpreter: string | undefined;
		let maxSize: number | undefined;
		let cwd: string | undefined;
		let killTimeoutMs = 5000;
		let autorestart = true;
		let wait = true;
		const env: Record<string, string> = {};
		let program: string | undefined;
		let programArgs: string[] = [];
		const spec = findCommand('start')!;
		const opts = [...spec.options, ...GLOBAL_OPTIONS];

		// Like PM2: pm3's own options count anywhere before `--`, before or after the
		// program. Other flags, and everything after `--`, go to the program.
		const words: string[] = [];
		for (let i = 0; i < args.length; i++) {
			let a = args[i];
			if (a === '--') {
				words.push(...args.slice(i + 1));
				break;
			}
			if (!a.startsWith('-') || a === '-') {
				words.push(a);
				continue;
			}
			if (words.length === 0 && (a === '--help' || a === '-h')) return this.commandHelp(spec);
			let inline: string | undefined;
			const eqAt = a.indexOf('=');
			if (a.startsWith('--') && eqAt > 2) {
				inline = a.slice(eqAt + 1);
				a = a.slice(0, eqAt);
			}
			const o = opts.find((o) => o.flag === a || o.short === a);
			if (!o) {
				if (words.length === 0) return this.unexpected(spec, args[i]);
				words.push(args[i]);
				continue;
			}
			if (o.kind === 'flag') {
				if (a === '--json') this.json = true;
				if (a === '--no-autorestart') autorestart = false;
				if (a === '--no-wait') wait = false;
				continue;
			}
			const v = inline ?? args[++i];
			if (v === undefined) return this.missingValue(o);
			switch (o.flag) {
				case '--name':
					name = v;
					break;
				case '--interpreter':
					interpreter = v;
					break;
				case '--cwd':
					cwd = this.abs(v);
					break;
				case '--env': {
					const eq = v.indexOf('=');
					if (eq <= 0) return [line(t('error:', 'err'), ` invalid value '${v}' for '--env <KEY=VALUE>': expected KEY=VALUE`)];
					env[v.slice(0, eq)] = v.slice(eq + 1);
					break;
				}
				case '--env-file':
					return this.error(
						report(
							'cannot read the --env-file',
							[
								['file', v],
								['cause', 'No such file or directory (os error 2)']
							],
							['this demo has no env files; try -e KEY=VALUE']
						)
					);
				case '--max-size':
					maxSize = Number(v);
					if (!Number.isInteger(maxSize) || maxSize < 1 || maxSize > 65535)
						return [line(t('error:', 'err'), ` invalid value '${v}' for '--max-size <MB>': 1..=65535`)];
					break;
				case '--kill-timeout': {
					const ms = parseDuration(v);
					if (ms === undefined)
						return [line(t('error:', 'err'), ` invalid value '${v}' for '--kill-timeout <DURATION>': use a number with ms, s, m or h`)];
					killTimeoutMs = ms;
					break;
				}
			}
		}
		[program, ...programArgs] = words;

		if (!program) {
			return [
				line(t('error:', 'err'), ' the following required arguments were not provided:'),
				line(t('  <PROGRAM [ARGS]>...', 'ok')),
				line(''),
				line(t('Usage:', 'bold'), ' pm3 start [OPTIONS] <PROGRAM [ARGS]>...'),
				line(''),
				line("For more information, try '--help'.")
			];
		}

		const base = cwd ?? this.cwd;
		const runner = interpreter ?? interpreterFor(program);
		// Relative paths are looked up in the demo's files whatever the directory.
		const local = (p: string) => {
			const full = this.abs(p, base);
			const rel =
				p.startsWith('/') || p.startsWith('~')
					? full.startsWith(this.cwd + '/')
						? full.slice(this.cwd.length + 1)
						: undefined
					: this.abs(p, '/').slice(1);
			return rel && FILES.includes(rel) ? full : undefined;
		};
		let exec: string;
		if (runner) {
			const script = local(program);
			if (!script) {
				return this.error(
					report(
						`script '${program}' does not exist`,
						[['looked at', this.abs(program, base)]],
						["check the file name, or run pm3 start from the script's directory (or pass --cwd DIR)"]
					)
				);
			}
			exec = script;
		} else if (program.includes('/')) {
			const file = local(program);
			if (!file) {
				return this.error(
					report(
						`'${program}' does not exist`,
						[['looked at', this.abs(program, base)]],
						['check the path; it is relative to the current directory']
					)
				);
			}
			exec = file;
		} else if (PATH_COMMANDS.includes(program)) {
			exec = `/usr/bin/${program}`;
		} else {
			const here = FILES.includes(program);
			return this.error(
				report(
					`command '${program}' was not found`,
					[['searched PATH', PATH_DIRS], ...(here ? ([['but found', `${this.cwd}/${program}`]] as [string, string][]) : [])],
					here
						? [`to run the file in this directory: pm3 start ./${program}`]
						: ['check the spelling, or give the full path: pm3 start /path/to/program']
				)
			);
		}

		const finalName = name ?? baseName(program);
		if (!/^[A-Za-z0-9._-]+$/.test(finalName)) {
			return this.error(
				report(
					`'${finalName}' cannot be a process name`,
					[['cause', `process name '${finalName}' contains characters other than letters, digits, '.', '_' or '-'`]],
					["names use letters, digits, '.', '_' and '-' (for example --name api-v2)"]
				)
			);
		}

		const existing = this.procs.find((p) => p.name === finalName);
		if (existing) {
			Object.assign(existing.env, env);
			if (existing.running) {
				return this.error(
					report(
						`process '${finalName}' already exists and is running`,
						[
							['id', String(existing.id)],
							['command', existing.interpreter ?? existing.program],
							['cwd', existing.cwd]
						],
						[`restart it: pm3 restart ${finalName}`, `or run a second copy under another name: pm3 start --name ${finalName}-2 ...`]
					)
				);
			}
			existing.running = true;
			existing.pid = this.nextPid += 5;
			existing.startedAt = Date.now();
			return this.batch('started', [
				{ target: finalName, id: existing.id, name: finalName, ms: between(6, 14), note: 'was stopped; started its saved definition' }
			]);
		}

		const p = this.spawn({
			program: exec,
			args: programArgs,
			name: finalName,
			interpreter: runner ? (runner.startsWith('/') ? runner : `/usr/bin/${runner}`) : undefined,
			maxSize,
			cwd: base,
			env: { ...this.baseEnv(), ...env },
			autorestart,
			killTimeoutMs
		});
		const out = this.batch('started', [{ target: finalName, id: p.id, name: finalName, ms: between(5, 15) }]);
		if (this.json) return out;
		const how = [p.interpreter ?? p.program, ...(p.interpreter ? [p.program] : []), ...programArgs].join(' ');
		out.push(line(t(`# runs \`${how}\` in ${p.cwd}${wait ? '; pm3 watched the first second and it stayed up' : ''}`, 'dim')));
		return out;
	}

	private describe(args: string[]): Line[] {
		if (args.length !== 1 || args[0] === 'all') {
			return this.error(report('describe takes one process', [['usage', 'pm3 describe NAME|ID']], ['see the names with: pm3 list']));
		}
		const p = this.procs.find((p) => p.name === args[0] || String(p.id) === args[0]);
		if (!p) return this.error(this.notFound(args[0]));
		const dir = `~/.pm3/processes/${p.name}`;
		const command = [p.interpreter ?? p.program, ...(p.interpreter ? [p.program] : []), ...p.args].join(' ');
		const mb = p.maxSize ?? 10;
		if (this.json) {
			return [
				line(
					JSON.stringify({
						id: p.id,
						name: p.name,
						status: p.running ? 'running' : 'stopped',
						pid: p.running ? p.pid : null,
						restarts: p.restarts,
						cwd: p.cwd,
						env: Object.keys(p.env).sort()
					})
				)
			];
		}
		const rows: [string, string][] = [
			['name', p.name],
			['id', String(p.id)],
			['status', p.running ? 'running' : 'stopped'],
			['pid', p.running ? String(p.pid) : '-'],
			['restarts', String(p.restarts)],
			['last exit code', '-'],
			['memory', p.running ? `${p.mem.toFixed(1)} MB` : '-'],
			['user', this.user],
			['command', command],
			['cwd', p.cwd],
			['env', Object.keys(p.env).sort().join(', ') || '- (empty environment)'],
			['env file', `${dir}/.env`],
			['autorestart', p.autorestart ? 'true (max 15 quick restarts, min uptime 1000 ms)' : 'false'],
			['kill timeout', `${p.killTimeoutMs} ms`],
			['stdout log', `${dir}/stdout.log`],
			['stderr log', `${dir}/stderr.log`],
			['log rotation', `at ${mb} MiB, keeps 5 gzip archives`]
		];
		const width = Math.max(...rows.map(([k]) => k.length));
		return rows.map(([k, v]) => line(t(k.padStart(width), 'cyan'), `  ${v}`));
	}

	list(): Line[] {
		if (this.json) {
			return [
				line(
					JSON.stringify(
						this.procs.map((p) => ({
							id: p.id,
							name: p.name,
							status: p.running ? 'running' : 'stopped',
							pid: p.running ? p.pid : null,
							restarts: p.restarts,
							cpu: p.running ? p.cpu : null,
							mem: p.running ? Math.round(p.mem * 1_000_000) : null
						}))
					)
				)
			];
		}
		if (this.procs.length === 0) {
			return [
				line(t('no processes', 'dim')),
				line(t('hint:', 'cyan'), ' start one: pm3 start app.js   ·   bring back saved ones: pm3 revive')
			];
		}
		for (const p of this.procs) if (p.running) p.cpu = Math.max(0, Math.round((p.cpu + (Math.random() - 0.5) * 0.6) * 10) / 10);
		const maxMem = Math.max(...this.procs.filter((p) => p.running).map((p) => p.mem), 1);
		type Cell = { text: string; tone?: Tone; right?: boolean };
		const head = ['ID', 'NAME', 'STATUS', '↺', 'CPU', 'MEM', 'UPTIME', 'PID', 'USER'];
		const rows: Cell[][] = this.procs.map((p) => {
			const live = p.running;
			return [
				{ text: String(p.id), right: true },
				{ text: p.name, tone: 'bold' },
				{ text: live ? '● running' : '○ stopped', tone: live ? 'ok' : 'dim' },
				{ text: String(p.restarts), right: true },
				{ text: live ? `${spark(p.cpu, 100)} ${p.cpu.toFixed(1).padStart(5)}%` : '-' },
				{ text: live ? `${spark(p.mem, maxMem)} ${`${p.mem.toFixed(1)} MB`.padStart(9)}` : '-' },
				{ text: live ? uptime(Date.now() - p.startedAt) : '-' },
				{ text: live ? String(p.pid) : '-' },
				{ text: live ? this.user : '-' }
			];
		});
		const widths = head.map((h, i) => Math.max(h.length, ...rows.map((r) => r[i].text.length)));
		const out: Line[] = [
			pre([t(' '), ...head.flatMap((h, i) => [t((i === 0 ? h.padStart(widths[i]) : h.padEnd(widths[i])) + '  ', 'dim')])])
		];
		for (const r of rows) {
			out.push(
				pre([
					t(' '),
					...r.map((c, i) => t((c.right ? c.text.padStart(widths[i]) : c.text.padEnd(widths[i])) + '  ', c.tone))
				])
			);
		}
		const running = this.procs.filter((p) => p.running);
		const counts: Seg[] = [];
		const add = (n: number, label: string, tone: Tone) => {
			if (!n) return;
			if (counts.length) counts.push(t(' · ', 'dim'));
			counts.push(t(`${n} ${label}`, tone));
		};
		add(running.length, 'running', 'ok');
		add(this.procs.length - running.length, 'stopped', 'dim');
		const cpu = running.reduce((s, p) => s + p.cpu, 0);
		const mem = running.reduce((s, p) => s + p.mem, 0);
		out.push(pre([...counts, t('   '), t('CPU', 'dim'), t(` ${cpu.toFixed(1)}%   `), t('MEM', 'dim'), t(` ${mem.toFixed(1)} MB`)]));
		return out;
	}

	private logs(args: string[], opts: Record<string, string | true>): Line[] {
		const n = Math.min(10000, Number(opts['--lines'] ?? 25) || 25);
		const only = opts['--err'] ? 'err' : opts['--out'] ? 'out' : undefined;
		if (this.procs.length === 0) {
			return this.error(
				report('there are no processes, so there are no logs', [], ['start one: pm3 start app.js', 'bring back saved ones: pm3 revive'])
			);
		}
		let procs: Proc[] = [...this.procs];
		if (args.length && !args.includes('all')) {
			const { procs: found, missing } = this.resolve(args);
			if (missing.length) return this.error(missing[0].error!);
			procs = found;
		}
		const width = Math.max(...procs.map((p) => p.name.length));
		const out: Line[] = [];
		for (const p of procs) {
			const outLines = p.logs.filter((l) => !l.err).slice(-n);
			const errLines = p.logs.filter((l) => l.err).slice(-n);
			const shown = p.logs.filter(
				(l) => (only !== 'err' && outLines.includes(l)) || (only !== 'out' && errLines.includes(l))
			);
			for (const l of shown) {
				const body = t(l.text, l.err ? 'err' : undefined);
				if (opts['--raw']) {
					out.push([body]);
					continue;
				}
				out.push([
					...(opts['--timestamp'] ? [t('--:--:-- ', 'dim')] : []),
					t(p.name.padEnd(width), NAME_TONES[(p.id - 1) % NAME_TONES.length]),
					t(' '),
					l.err ? t('┃', 'err') : t('│', 'dim'),
					t(' '),
					body
				]);
			}
		}
		if (!opts['--nostream']) {
			out.push(
				line(
					t(
						`… following new output, Ctrl+C to stop (the demo stops here)${opts['--timestamp'] ? '; live lines get the time they were written' : ''}`,
						'dim'
					)
				)
			);
		}
		return out;
	}

	private metrics(args: string[], opts: Record<string, string | true>): Line[] {
		if (args.length !== 1) return this.error(report('metrics takes one process', [['usage', 'pm3 metrics NAME|ID [--since SECS]']]));
		const p = this.procs.find((p) => p.name === args[0] || String(p.id) === args[0]);
		if (!p) return this.error(this.notFound(args[0]));
		const since = Math.max(1, Number(opts['--since'] ?? 60) || 60);
		if (!p.running) return [line(t(`no samples in the last ${since} s (is it running?)`, 'dim'))];
		const count = Math.min(since, Math.floor((Date.now() - p.startedAt) / 1000));
		if (count < 1) return [line(t(`no samples in the last ${since} s (it started less than a second ago)`, 'dim'))];
		const now = Math.floor(Date.now() / 1000);
		const samples = Array.from({ length: count }, (_, i) => ({
			ts: now - count + 1 + i,
			cpu: Math.max(0, p.cpu + (Math.random() - 0.5) * 1.5),
			mem: p.mem + (Math.random() - 0.5) * 0.4
		}));
		if (this.json) {
			return [
				line(
					JSON.stringify(
						samples.slice(-5).map((s) => ({ ts: s.ts, cpu_percent: +s.cpu.toFixed(1), mem_bytes: Math.round(s.mem * 1_000_000) }))
					) + ' …'
				)
			];
		}
		const maxMem = Math.max(...samples.map((s) => s.mem));
		const clock = (ts: number) => {
			const d = ts % 86400;
			return [Math.floor(d / 3600), Math.floor(d / 60) % 60, d % 60].map((x) => String(x).padStart(2, '0')).join(':');
		};
		const out: Line[] = [pre([t('TIME (UTC)   CPU            MEM', 'cyan')])];
		const shown = samples.slice(-10);
		if (samples.length > shown.length) out.push(line(t(`… ${samples.length - shown.length} earlier rows (the demo shows the last 10)`, 'dim')));
		for (const s of shown) {
			out.push(
				pre([
					t(`${clock(s.ts)}     `),
					t(spark(s.cpu, 100), s.cpu > 85 ? 'err' : s.cpu > 50 ? 'warn' : 'ok'),
					t(` ${s.cpu.toFixed(1).padStart(6)}%   ${spark(s.mem, maxMem)} ${`${s.mem.toFixed(1)} MB`.padStart(9)}`)
				])
			);
		}
		const avg = samples.reduce((a, s) => a + s.cpu, 0) / samples.length;
		const peak = Math.max(...samples.map((s) => s.cpu));
		out.push(line(t(`${samples.length} samples · CPU avg ${avg.toFixed(1)}% peak ${peak.toFixed(1)}% · MEM peak ${maxMem.toFixed(1)} MB`, 'dim')));
		return out;
	}

	private save(): Line[] {
		this.saved = this.procs.map(({ id, name, program, args, interpreter, maxSize, cwd, env, running, autorestart, killTimeoutMs, mem }) => ({
			id,
			name,
			program,
			args,
			interpreter,
			maxSize,
			cwd,
			env: { ...env },
			running,
			autorestart,
			killTimeoutMs,
			mem
		}));
		if (this.json) return [line(JSON.stringify({ ok: true, saved: this.saved.length }))];
		return [
			line(
				t('✔ ', 'ok'),
				`saved ${this.saved.length} process${this.saved.length === 1 ? '' : 'es'} to ~/.pm3/configs`,
				t(' · one .kdl file each, the previous set is in ~/.pm3/configs.old', 'dim')
			)
		];
	}

	private revive(): Line[] {
		if (!this.saved || this.saved.length === 0) {
			return this.error(report('no saved definitions in ~/.pm3/configs', [], ['save the current list first: pm3 save']));
		}
		this.procs = [];
		const results: Outcome[] = [];
		for (const s of this.saved) {
			const p = this.spawn({ ...s, env: { ...s.env } });
			results.push({
				target: p.name,
				id: p.id,
				name: p.name,
				ms: s.running ? between(5, 15) : 0,
				note: s.running ? undefined : 'saved as stopped'
			});
		}
		return this.batch('restored', results);
	}

	private check(files: string[]): Line[] {
		const saved = this.saved ?? [];
		const wanted = files.length ? files.map((f) => f.split('/').pop() ?? f) : saved.map((s) => `${s.name}.kdl`);
		if (wanted.length === 0) return [line(t('no saved definitions in ~/.pm3/configs', 'dim'))];
		const results: { file: string; ok: boolean; name?: string; error?: string }[] = [];
		const out: Line[] = [];
		for (const file of wanted) {
			const s = saved.find((s) => `${s.name}.kdl` === file);
			if (s) {
				results.push({ file, ok: true, name: s.name });
				out.push(line(t('✔ ', 'ok'), file, t(`  ${s.interpreter ?? s.program} · ${s.running ? 'active' : 'saved as stopped'}`, 'dim')));
			} else {
				const error = 'No such file or directory (os error 2)';
				results.push({ file, ok: false, error });
				out.push(line(t('✖ ', 'err'), file), line('    ', t(error, 'err')));
			}
		}
		const failed = results.filter((r) => !r.ok).length;
		if (this.json) return [line(JSON.stringify({ ok: failed === 0, dir: `${this.home}/.pm3/configs`, files: results }))];
		out.push(
			line(t(`${wanted.length} checked, ${failed} invalid${failed ? ' · pm3 revive changes nothing while a file is invalid' : ''}`, 'dim'))
		);
		return out;
	}

	private import(opts: Record<string, string | true>): Line[] {
		const from = opts['--from'];
		const out =
			typeof from === 'string'
				? this.error(
						report(
							'cannot read the PM2 dump file',
							[
								['file', from],
								['cause', 'No such file or directory (os error 2)']
							],
							['PM2 writes it with: pm2 save']
						)
					)
				: this.error(
						report(
							`'${typeof opts['--pm2'] === 'string' ? opts['--pm2'] : 'pm2'}' was not found`,
							[['searched', 'PATH']],
							[
								'run pm3 import in the shell where pm2 works, or name it: --pm2 /path/to/pm2',
								"or import from PM2's saved list: pm3 import --from ~/.pm2/dump.pm2"
							]
						)
					);
		if (!this.json) {
			out.push(line(''), line(t('This demo has no PM2. How a real import goes: ', 'dim'), t('/docs/getting-started/migrating-from-pm2/', 'brand')));
		}
		return out;
	}

	private completions(args: string[]): Line[] {
		const shell = args[0];
		if (!shell || !SHELLS.includes(shell)) {
			return [
				line(
					t('error:', 'err'),
					shell ? ` invalid value '${shell}' for '<SHELL>'` : ' the following required arguments were not provided:'
				),
				line(`  [possible values: ${SHELLS.join(', ')}]`),
				line(''),
				line("For more information, try '--help'.")
			];
		}
		return [
			line(t(`# pm3 completions ${shell} prints the completion script to standard output. Install it with:`, 'dim')),
			line(t(COMPLETION_INSTALL[shell], 'brand'))
		];
	}

	// ── Help ───────────────────────────────────────────────────────

	private usageLine(spec: CommandSpec) {
		return ['pm3', spec.name, '[OPTIONS]', ...spec.args.filter((a) => a.kind !== 'args').map((a) => {
			if (spec.name === 'start') return '<PROGRAM [ARGS]>...';
			return a.required ? `<${a.name}>` : `[${a.name}]`;
		})].join(' ');
	}

	private usage(): Line[] {
		const groups = new Map<string, CommandSpec[]>();
		for (const c of COMMANDS) groups.set(c.group, [...(groups.get(c.group) ?? []), c]);
		const out: Line[] = [line(t('Usage:', 'bold'), ' pm3 [OPTIONS] <COMMAND>'), line('')];
		for (const [group, cmds] of groups) {
			out.push(line(t(group, 'bold')));
			for (const c of cmds) {
				out.push(line('  ', t(c.name.padEnd(12), c.upcoming ? 'dim' : 'brand'), c.summary, c.upcoming ? t('  (upcoming)', 'dim') : ''));
			}
			out.push(line(''));
		}
		out.push(line(t('Options:', 'bold')));
		for (const o of GLOBAL_OPTIONS) out.push(line('  ', t(optionLabel(o).padEnd(24), 'brand'), o.help));
		out.push(line(''));
		out.push(line(t('Try ', 'dim'), t('pm3 help start', 'brand'), t(' for options and examples.', 'dim')));
		return out;
	}

	private help(): Line[] {
		return [
			line(t('This is a simulated shell with a pm3 daemon that already runs two apps.', 'dim')),
			line(''),
			line('  ', t('pm3 list', 'brand'), '                     see what is running'),
			line('  ', t('pm3 start --name ml app.py', 'brand'), '   start something (python3 is picked for .py)'),
			line('  ', t('pm3 logs api', 'brand'), '                 read logs'),
			line('  ', t('pm3 stop api wrker', 'brand'), '           one result line per process'),
			line('  ', t('pm3 describe api', 'brand'), '             command, cwd, env names and log files'),
			line('  ', t('pm3 help <command>', 'brand'), '           options and examples'),
			line('  ', t('clear', 'brand'), ', ', t('reset', 'brand'), '                 clear the screen / reset the demo'),
			line(''),
			line(t('Tab completes, ↑ and ↓ walk the history.', 'dim'))
		];
	}

	commandHelp(spec: CommandSpec): Line[] {
		const out: Line[] = [line(spec.summary), line('')];
		out.push(line(t('Usage:', 'bold'), ' ', this.usageLine(spec)));
		if (spec.aliases.length) out.push(line(t('Aliases:', 'bold'), ' ', spec.aliases.join(', ')));
		if (spec.args.length) {
			out.push(line(''), line(t('Arguments:', 'bold')));
			for (const a of spec.args) out.push(line('  ', t(`<${a.name}>`.padEnd(16), 'brand'), a.help));
		}
		out.push(line(''), line(t('Options:', 'bold')));
		for (const o of [...spec.options, ...GLOBAL_OPTIONS]) out.push(line('  ', t(optionLabel(o).padEnd(28), 'brand'), o.help));
		out.push(line(''), line(t('Examples:', 'bold')));
		for (const e of spec.examples) out.push(line('  ', t(e.command, 'ok'), t(`  # ${e.note}`, 'dim')));
		return out;
	}

	// ── Completion and explanation ─────────────────────────────────

	/** Tab completion candidates for the current line. */
	complete(input: string): string[] {
		const endsWithSpace = /\s$/.test(input);
		const words = splitWords(input);
		const current = endsWithSpace ? '' : (words.pop() ?? '');
		if (words.length === 0) return ['pm3', 'help', 'clear', 'reset'].filter((w) => w.startsWith(current));
		if (words[0] !== 'pm3') return [];
		const rest = words.slice(1).filter((w) => w !== '--json' && w !== '--no-color');
		if (rest.length === 0) {
			if (current.startsWith('-')) return GLOBAL_OPTIONS.map((o) => o.flag).filter((f) => f.startsWith(current));
			return COMMANDS.filter((c) => !c.upcoming)
				.flatMap((c) => [c.name, ...c.aliases])
				.filter((n) => n.startsWith(current));
		}
		const spec = findCommand(rest[0]);
		if (!spec) return [];
		const after = rest.slice(1);
		// After `--`, words belong to the program; pm3's options still complete before it.
		if (spec.name === 'start' && after.includes('--')) return [];
		if (current.startsWith('-')) {
			return [...spec.options, ...GLOBAL_OPTIONS]
				.flatMap((o) => [o.flag, ...(o.short ? [o.short] : [])])
				.filter((f) => f.startsWith(current) && !words.includes(f));
		}
		if (spec.args.some((a) => a.kind === 'targets' || a.kind === 'target')) {
			return [...this.procs.map((p) => p.name), 'all'].filter((n) => n.startsWith(current) && !words.includes(n));
		}
		if (spec.name === 'completions') return SHELLS.filter((s) => s.startsWith(current));
		if (spec.name === 'check') return (this.saved ?? []).map((s) => `${s.name}.kdl`).filter((n) => n.startsWith(current));
		if (spec.name === 'start') return ['server.js', 'app.py', './bin/worker'].filter((n) => n.startsWith(current));
		return [];
	}

	/** Explain every word of a command line. */
	explain(input: string): Token[] {
		const words = splitWords(input);
		if (words.length === 0) return [];
		const tokens: Token[] = [];
		const [bin, ...all] = words;
		if (bin !== 'pm3') {
			if (['help', 'clear', 'reset', 'ls', 'pwd', 'whoami'].includes(bin)) return [{ text: bin, role: 'command', note: 'A built-in of this demo shell.' }];
			return [{ text: bin, role: 'error', note: 'Not a pm3 command. Commands here start with pm3.' }];
		}
		tokens.push({ text: 'pm3', role: 'binary', note: 'The CLI. It sends the command to the daemon of your Unix user over an encrypted localhost connection.' });

		const global = (w: string) => GLOBAL_OPTIONS.find((o) => o.flag === w);
		let i = 0;
		for (; i < all.length; i++) {
			const g = global(all[i]);
			if (!g) break;
			tokens.push({ text: all[i], role: 'option', note: g.help });
			if (g.kind !== 'flag' && all[i + 1] !== undefined) tokens.push({ text: all[++i], role: 'value', note: `Value for ${g.flag} (${g.value}).` });
		}
		const sub = all[i];
		const rest = all.slice(i + 1);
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
		let programSeen = false;
		let afterSeparator = false;
		let positional = 0;
		for (let j = 0; j < rest.length; j++) {
			const w = rest[j];
			if (afterSeparator) {
				tokens.push({ text: w, role: 'argument', note: 'After --: passed to your program unchanged, even if pm3 has an option of that name.' });
				continue;
			}
			if (w === '--' && spec.name === 'start') {
				afterSeparator = true;
				tokens.push({ text: w, role: 'separator', note: 'Ends pm3 options. Everything after it goes to the program unchanged.' });
				continue;
			}
			const flag = w.startsWith('--') && w.indexOf('=') > 2 ? w.slice(0, w.indexOf('=')) : w;
			const opt = [...spec.options, ...GLOBAL_OPTIONS].find((o) => o.flag === flag || o.short === flag);
			if (opt) {
				tokens.push({ text: w, role: 'option', note: opt.help });
				if (opt.kind !== 'flag' && flag === w && rest[j + 1] !== undefined) {
					tokens.push({ text: rest[++j], role: 'value', note: `Value for ${opt.flag} (${opt.value}).` });
				}
				continue;
			}
			if (programSeen) {
				tokens.push({
					text: w,
					role: 'argument',
					note: w.startsWith('-')
						? 'Not a pm3 option, so it goes to your program.'
						: 'Passed to your program.'
				});
				continue;
			}
			if (w.startsWith('-')) {
				tokens.push({ text: w, role: 'error', note: `pm3 ${spec.name} has no ${w} option.` });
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
				programSeen = true;
				const interp = interpreterFor(w);
				tokens.push({
					text: w,
					role: 'argument',
					note: `${arg.help}${interp ? ` Runs with ${interp}.` : ' Run directly, so it must be executable.'} pm3's own options may still follow it; other words go to the program.`
				});
			} else if (arg.kind === 'word' && spec.name === 'completions') {
				tokens.push({ text: w, role: SHELLS.includes(w) ? 'argument' : 'error', note: arg.help });
			} else {
				tokens.push({ text: w, role: 'argument', note: arg.help });
			}
		}
		return tokens;
	}
}
