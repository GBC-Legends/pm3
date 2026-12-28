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
import { DEFAULTS, DEMO_ENV_FILES, DEMO_INFRA, INFRA_FILE, renderInfra, settingsOf, type Def } from './infra.ts';

export type Tone = 'ok' | 'err' | 'warn' | 'dim' | 'brand' | 'head' | 'cyan' | 'bold';
/**
 * `pre` on the first segment keeps the line from wrapping (tables); `frame`
 * marks a line of a bordered table, drawn without gaps between the lines.
 */
export type Seg = { text: string; tone?: Tone; pre?: boolean; frame?: boolean };
export type Line = Seg[];

export type Token = {
	text: string;
	role: 'binary' | 'command' | 'option' | 'value' | 'separator' | 'argument' | 'target' | 'error';
	note: string;
};

/** `at` is when it was written (ms), for the search. */
type LogLine = { text: string; err: boolean; at?: number };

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
	maxRestarts: number;
	delayMs: number;
	stopExitCodes: number[];
	/** Bytes, or undefined for no limit. */
	maxMemory?: number;
	cron?: string;
	killTimeoutMs: number;
	logTimestamps: boolean;
	/** Absolute path, or undefined for ~/.pm3/processes/NAME. */
	logDir?: string;
	/** Absolute paths, for a process that pm3 apply created or took over. */
	infraFile?: string;
	envFile?: string;
	pid: number;
	startedAt: number;
	/** CPU and memory (MB) of the whole process tree. */
	cpu: number;
	mem: number;
	/** Processes in the tree, and the part of the first one. */
	tree: number;
	rootShare: number;
	restarts: number;
	lastExit?: string;
	lastRestart?: { reason: string; at: number };
	logs: LogLine[];
};

type Saved = Omit<Proc, 'pid' | 'startedAt' | 'logs' | 'cpu' | 'restarts' | 'lastExit' | 'lastRestart' | 'tree' | 'rootShare'>;

type Report = { message: string; details: [string, string][]; hints: string[] };

type Outcome = { target: string; id?: number; name?: string; ms: number; note?: string; error?: Report };

const t = (text: string, tone?: Tone): Seg => ({ text, tone });
const line = (...segs: (Seg | string)[]): Line => segs.map((s) => (typeof s === 'string' ? t(s) : s));
const pre = (segs: Seg[]): Line => (segs.length ? [{ ...segs[0], pre: true }, ...segs.slice(1)] : segs);
const framed = (segs: Seg[]): Line => (segs.length ? [{ ...segs[0], pre: true, frame: true }, ...segs.slice(1)] : segs);

type GridCell = { text: string; tone?: Tone };
type GridColumn = { head: string; right?: boolean };

/**
 * A bordered table as the CLI draws it for list, describe, metrics and the
 * apply plan: a header row (unless `header` is false), the rows (a cell may
 * hold several lines) and, under a rule, the footer lines. A long footer
 * widens the last left-aligned column so the frame stays closed.
 */
function grid(columns: GridColumn[], rows: GridCell[][], footer: Seg[][] = [], header = true): Line[] {
	const widths = columns.map((c, i) =>
		Math.max(header ? c.head.length : 0, ...rows.flatMap((r) => r[i].text.split('\n').map((l) => l.length)))
	);
	const outer = () => widths.reduce((a, w) => a + w, 0) + 3 * widths.length + 1;
	const footWidth = Math.max(0, ...footer.map((f) => f.reduce((a, s) => a + s.text.length, 0)));
	const short = footer.length ? footWidth + 4 - outer() : 0;
	if (short > 0) {
		const left = columns.map((c) => !c.right).lastIndexOf(true);
		widths[left < 0 ? columns.length - 1 : left] += short;
	}
	const rule = (l: string, m: string, r: string): Line => framed([t(l + widths.map((w) => '─'.repeat(w + 2)).join(m) + r, 'dim')]);
	const bar = t('│', 'dim');
	const row = (cells: GridCell[]): Line[] => {
		const lines = cells.map((c) => c.text.split('\n'));
		const height = Math.max(...lines.map((l) => l.length));
		return Array.from({ length: height }, (_, n) =>
			framed([
				bar,
				...cells.flatMap((c, i) => {
					const text = lines[i][n] ?? '';
					const pad = t(' '.repeat(widths[i] - text.length));
					const body = t(text, c.tone);
					return [t(' '), ...(columns[i].right ? [pad, body] : [body, pad]), t(' '), bar];
				})
			])
		);
	};
	const out: Line[] = [rule('┌', '┬', '┐')];
	if (header) {
		out.push(...row(columns.map((c) => ({ text: c.head, tone: 'cyan' }))));
		out.push(rule('├', '┼', '┤'));
	}
	for (const r of rows) out.push(...row(r));
	if (!footer.length) {
		out.push(rule('└', '┴', '┘'));
		return out;
	}
	out.push(rule('├', '┴', '┤'));
	const inner = outer() - 4;
	for (const f of footer) {
		const used = f.reduce((a, s) => a + s.text.length, 0);
		out.push(framed([bar, t(' '), ...f, t(' '.repeat(inner - used)), t(' '), bar]));
	}
	out.push(framed([t(`└${'─'.repeat(inner + 2)}┘`, 'dim')]));
	return out;
}

/** Green, yellow from `warn`, red from `bad`: the colour of a CPU or memory figure. */
const load = (value: number, warn: number, bad: number): Tone => (value >= bad ? 'err' : value >= warn ? 'warn' : 'ok');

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
const PATH_COMMANDS = ['node', 'npm', 'python3', 'bash', 'bun', 'ruby', 'redis-server', 'sleep'];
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
	const m = /^(\d+)(ms|s|m|h|d)?$/.exec(v);
	if (!m) return undefined;
	const n = Number(m[1]);
	return n * { ms: 1, s: 1000, m: 60000, h: 3600000, d: 86400000 }[(m[2] ?? 's') as 'ms' | 's' | 'm' | 'h' | 'd'];
}

const KIB = 1024;
const MIB = 1024 * KIB;
const GIB = 1024 * MIB;

/** `500M`, `1.5G`, `512k`, `200MB`, `2GiB` or bytes, as max-memory takes them. */
function parseSize(v: string): number | string {
	const m = /^(\d+(?:\.\d+)?)\s*([kmgt]?)(i?b)?$/i.exec(v.trim());
	if (!m || (m[3] && !m[2] && m[3].toLowerCase() !== 'b')) return `'${v}' is not a size; write it like 500M or 1G`;
	const unit = { '': 1, k: KIB, m: MIB, g: GIB, t: 1024 * GIB }[m[2].toLowerCase() as '' | 'k' | 'm' | 'g' | 't'];
	const bytes = Math.round(Number(m[1]) * unit);
	if (bytes < MIB) return `max-memory must be between 1M and 1P, not ${formatSize(bytes)}`;
	return bytes;
}

/** Bytes the way pm3 writes them back: `500M`, `1G`. */
function formatSize(bytes: number) {
	for (const [unit, size] of [['G', GIB], ['M', MIB], ['K', KIB]] as const) {
		if (bytes >= size && bytes % size === 0) return `${bytes / size}${unit}`;
	}
	return String(bytes);
}

const two = (n: number) => String(n).padStart(2, '0');
const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];

/** Local time as describe prints it: `2026-12-28 03:00`. */
function localTime(ms: number) {
	const d = new Date(ms);
	return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())} ${two(d.getHours())}:${two(d.getMinutes())}`;
}

/** Local time with milliseconds and offset, as `log-timestamps` writes it. */
function isoLocal(ms: number) {
	const d = new Date(ms);
	const off = -d.getTimezoneOffset();
	const sign = off >= 0 ? '+' : '-';
	const zone = `${sign}${two(Math.floor(Math.abs(off) / 60))}:${two(Math.abs(off) % 60)}`;
	return `${localTime(ms).replace(' ', 'T')}:${two(d.getSeconds())}.${String(d.getMilliseconds()).padStart(3, '0')}${zone}`;
}

// A small cron, the way the daemon reads it: five fields, lists, ranges,
// steps, month and day names, Sunday as 0 or 7, and the @ shortcuts.
const CRON_FIELDS = [
	{ name: 'minute', min: 0, max: 59 },
	{ name: 'hour', min: 0, max: 23 },
	{ name: 'day', min: 1, max: 31 },
	{ name: 'month', min: 1, max: 12 },
	{ name: 'weekday', min: 0, max: 7 }
];
const CRON_NAMES: Record<number, string[]> = {
	3: ['jan', 'feb', 'mar', 'apr', 'may', 'jun', 'jul', 'aug', 'sep', 'oct', 'nov', 'dec'],
	4: ['sun', 'mon', 'tue', 'wed', 'thu', 'fri', 'sat']
};
const CRON_MACROS: Record<string, string> = {
	'@hourly': '0 * * * *',
	'@daily': '0 0 * * *',
	'@midnight': '0 0 * * *',
	'@weekly': '0 0 * * 0',
	'@monthly': '0 0 1 * *',
	'@yearly': '0 0 1 1 *',
	'@annually': '0 0 1 1 *'
};

type Cron = { sets: Set<number>[]; anyDay: boolean; anyWeekday: boolean };

function parseCron(text: string): Cron | string {
	const expr = CRON_MACROS[text.trim().toLowerCase()] ?? text.trim();
	const parts = expr.split(/\s+/).filter(Boolean);
	if (parts.length !== 5) {
		return `a schedule has 5 fields (minute hour day month weekday), like "0 3 * * *"; '${text}' has ${parts.length}`;
	}
	const sets: Set<number>[] = [];
	for (const [i, part] of parts.entries()) {
		const { name, min, max } = CRON_FIELDS[i];
		const value = (s: string) => {
			const named = CRON_NAMES[i]?.indexOf(s.toLowerCase()) ?? -1;
			if (named >= 0) return named + (i === 3 ? 1 : 0);
			if (!/^\d+$/.test(s)) return `'${s}' is not a ${name} (${min}-${max})`;
			const n = Number(s);
			return n < min || n > max ? `${name} ${n} is out of range (${min}-${max})` : n;
		};
		const set = new Set<number>();
		for (const item of part.split(',')) {
			const [range, stepText] = item.split('/');
			const step = stepText === undefined ? 1 : Number(stepText);
			if (!Number.isInteger(step) || step < 1) return `'${stepText}' is not a step in the ${name} field`;
			let from = min;
			let to = max;
			if (range !== '*') {
				const [a, b] = range.split('-');
				const lo = value(a);
				if (typeof lo === 'string') return lo;
				const hi = b === undefined ? (stepText === undefined ? lo : max) : value(b);
				if (typeof hi === 'string') return hi;
				[from, to] = [lo, hi];
			}
			for (let n = from; n <= to; n += step) set.add(i === 4 && n === 7 ? 0 : n);
		}
		sets.push(set);
	}
	return { sets, anyDay: parts[2] === '*', anyWeekday: parts[4] === '*' };
}

/** The next `count` runs after `from`, in local time, minute by minute. */
function cronRuns(c: Cron, from: number, count: number): number[] {
	const out: number[] = [];
	const d = new Date(from);
	d.setSeconds(0, 0);
	for (let i = 0; i < 366 * 24 * 60 && out.length < count; i++) {
		d.setMinutes(d.getMinutes() + 1);
		const [mi, h, day, mo, wd] = c.sets;
		if (!mi.has(d.getMinutes()) || !h.has(d.getHours()) || !mo.has(d.getMonth() + 1)) continue;
		const dayOk = day.has(d.getDate());
		const wdOk = wd.has(d.getDay());
		const ok = c.anyDay || c.anyWeekday ? dayOk && wdOk : dayOk || wdOk;
		if (ok) out.push(d.getTime());
	}
	return out;
}

/** The next runs of a valid schedule as local times; none if it never runs. */
function nextRuns(cron: string, count: number, days = false): string[] {
	const parsed = parseCron(cron);
	if (typeof parsed === 'string') return [];
	return cronRuns(parsed, Date.now(), count).map((ms) => (days ? `${DAYS[new Date(ms).getDay()]} ` : '') + localTime(ms));
}

const report = (message: string, details: [string, string][] = [], hints: string[] = []): Report => ({
	message,
	details,
	hints
});

const SAMPLE_LOGS: LogLine[] = [
	{ text: 'listening on 0.0.0.0:3000', err: false },
	{ text: 'GET /health 200 1.2ms', err: false },
	{ text: 'error: redis 10.0.0.5:6379 refused the connection, retrying', err: true },
	{ text: 'connected to postgres', err: false },
	{ text: 'warn: slow query (412 ms): SELECT * FROM users', err: true },
	{ text: 'GET /api/users 200 8.4ms', err: false },
	{ text: 'job email.send done in 41ms', err: false }
];

export class Pm3Sim {
	procs: Proc[] = [];
	saved: Saved[] | null = null;
	/** The demo's infra.pm3.kdl and the env files next to it. */
	infra: Def[] = [...DEMO_INFRA];
	envFiles: Record<string, Record<string, string>> = { ...DEMO_ENV_FILES };
	nextId = 1;
	nextPid = 41820;
	user = 'deploy';
	home = '/home/deploy';
	cwd = '/home/deploy/app';
	/** `--json` was given for the command being run. */
	private json = false;

	constructor(seed = true) {
		if (seed) {
			const api = this.spawn({
				program: `${this.cwd}/server.js`,
				args: [],
				name: 'api',
				interpreter: '/usr/bin/node',
				maxMemory: 500 * MIB,
				cron: '0 3 * * *'
			});
			// node server.js with two children of its own.
			Object.assign(api, { tree: 3, rootShare: 0.3, mem: 118.6 });
			const worker = this.spawn({ program: `${this.cwd}/bin/worker`, args: ['--queue', 'emails'], name: 'worker' });
			this.procs.forEach((p) => {
				p.startedAt -= 3 * 3600 * 1000 + p.id * 60000;
				p.logs.forEach((l, i) => (l.at = p.startedAt + i * 41000));
			});
			// The worker crashed once and was started again.
			const crash = Date.now() - 3 * 3600 * 1000 - 2 * 60000;
			Object.assign(worker, { restarts: 1, lastExit: '1', lastRestart: { reason: 'exited with code 1', at: crash } });
			worker.logs.unshift({ text: '[pm3] restarted: exited with code 1', err: false, at: crash });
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
			maxRestarts: o.maxRestarts ?? 15,
			delayMs: o.delayMs ?? 0,
			stopExitCodes: o.stopExitCodes ?? [],
			maxMemory: o.maxMemory,
			cron: o.cron,
			killTimeoutMs: o.killTimeoutMs ?? 5000,
			logTimestamps: o.logTimestamps ?? false,
			logDir: o.logDir,
			infraFile: o.infraFile,
			envFile: o.envFile,
			pid: (this.nextPid += 3 + Math.floor(Math.random() * 9)),
			startedAt: Date.now(),
			cpu: Math.round(Math.random() * 25) / 10,
			mem: o.mem ?? 30 + Math.round(Math.random() * 300) / 10,
			tree: 1,
			rootShare: 1,
			restarts: 0,
			logs: SAMPLE_LOGS.slice(0, 2 + (o.name.length % 4) + 1).map((l, i) => ({ ...l, at: Date.now() - (6 - i) * 1000 }))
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
		const out: Line[] = [line(t('× pm3: ', 'err'), t(r.message, 'err'))];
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
				const segs: Seg[] = [t('√ ', 'ok'), ...label, t(` ${action}`)];
				if (o.ms >= 1) segs.push(t(` in ${o.ms} ms`, 'dim'));
				if (o.note) segs.push(t(` · ${o.note}`, 'dim'));
				out.push(segs);
				continue;
			}
			const e = o.error;
			out.push([t('× ', 'err'), ...label, t('  '), t(e.message, 'err')]);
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

	/** Every restart has a reason: in describe, and as a line in the stdout log. */
	private recordRestart(p: Proc, reason: string) {
		const at = Date.now();
		p.lastRestart = { reason, at };
		p.logs.push({ text: `[pm3] restarted: ${reason}`, err: false, at });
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
		if (bin === 'ls') return [line(t('server.js', 'bold'), '  ', t('bin/', 'cyan'), `  package.json  app.py  ${INFRA_FILE}`)];
		if (bin === 'cat') return this.cat(all);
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

		if (rest[0] === '--version' || rest[0] === '-V') return [line('pm3 0.6.1')];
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
		if (spec.name === 'start') {
			// pm3 start parses its own words: options may follow the program.
			return this.start(rest.slice(1));
		}
		if (spec.name === 'init' && !rest.includes('--help') && !rest.includes('-h')) {
			const extra = rest.slice(1).filter((w) => !['--add', '--yes', '-y', '--json', '--no-color'].includes(w));
			if (extra.some((w) => w.startsWith('-'))) return this.unexpected(spec, extra.find((w) => w.startsWith('-'))!);
			return this.init(extra[0], rest.includes('--add'), rest.includes('--yes') || rest.includes('-y'));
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
		const out = this.exec(spec, pos, opts);
		if (spec.upcoming && !this.json) out.push(line(t(`# A preview of pm3 ${spec.name}. ${spec.upcoming}`, 'dim')));
		return out;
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
			case 'reset':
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
			case 'apply':
				return this.apply(args, opts);
			case 'export':
				return this.export(args, opts);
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

	private targets(action: 'stop' | 'restart' | 'delete' | 'flush' | 'reset', args: string[], yes: boolean): Line[] {
		const done = { stop: 'stopped', restart: 'restarted', delete: 'deleted', flush: 'flushed', reset: 'reset' }[action];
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
				if (p.running) this.recordRestart(p, 'pm3 restart');
				else o.note = 'was stopped';
				p.running = true;
				p.pid = this.nextPid += 5;
				p.startedAt = Date.now();
			} else if (action === 'reset') {
				p.restarts = 0;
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
		let maxRestarts: number | undefined;
		let delayMs: number | undefined;
		const stopExitCodes: number[] = [];
		let maxMemory: number | undefined;
		let cron: string | undefined;
		let logTimestamps = false;
		let logDir: string | undefined;
		let wait = true;
		const env: Record<string, string> = {};
		let fileEnv: Record<string, string> | undefined;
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
				if (a === '--log-timestamps') logTimestamps = true;
				continue;
			}
			const v = inline ?? args[++i];
			if (v === undefined) return this.missingValue(o);
			const invalid = (why: string) => [line(t('error:', 'err'), ` invalid value '${v}' for '${o.flag} <${o.value}>': ${why}`)];
			switch (o.flag) {
				case '--max-restarts': {
					const n = Number(v);
					if (!/^\d+$/.test(v) || n > 10000) return invalid('0..=10000');
					maxRestarts = n;
					break;
				}
				case '--restart-delay': {
					const ms = parseDuration(v);
					if (ms === undefined) return invalid('use a number with ms, s, m, h or d');
					if (ms > 3600000) return invalid('at most 1h');
					delayMs = ms;
					break;
				}
				case '--stop-exit-codes': {
					// `0,2`, or `0 2`: every number that follows belongs to it.
					const words = [v];
					while (inline === undefined && /^\d+$/.test(args[i + 1] ?? '')) words.push(args[++i]);
					for (const w of words.flatMap((w) => w.split(','))) {
						const n = Number(w);
						if (!/^\d+$/.test(w) || n > 255) return [line(t('error:', 'err'), ` invalid value '${w}' for '${o.flag} <${o.value}>': 0..=255`)];
						if (!stopExitCodes.includes(n)) stopExitCodes.push(n);
					}
					break;
				}
				case '--max-memory': {
					const bytes = parseSize(v);
					if (typeof bytes === 'string') return invalid(bytes);
					maxMemory = bytes;
					break;
				}
				case '--cron': {
					const parsed = parseCron(v);
					if (typeof parsed === 'string') return invalid(parsed);
					cron = v.trim();
					break;
				}
				case '--log-dir':
					logDir = this.abs(v);
					break;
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
					fileEnv = this.envFiles[this.inProject(v) ?? ''];
					if (!fileEnv) {
						return this.error(
							report('cannot read the --env-file', [
								['file', v],
								['cause', 'No such file or directory (os error 2)']
							])
						);
					}
					break;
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

		if (logDir) {
			const parent = logDir.slice(0, logDir.lastIndexOf('/')) || '/';
			const known = [this.home, this.cwd, '/srv', '/tmp', '/var/log'];
			if (!known.some((d) => logDir === d || parent === d || parent.startsWith(`${d}/`))) {
				return this.error(
					report(`'log-dir' ${logDir} does not exist, and neither does its parent directory`, [], ['create it first: mkdir -p ' + logDir])
				);
			}
			const user = this.procs.find((p) => p.logDir === logDir && p.name !== finalName);
			if (user) {
				return this.error(
					report(
						`cannot start ${finalName}: another process writes its logs to that directory`,
						[
							['log-dir', logDir],
							['used by', `${user.name} (${user.id})`]
						],
						['give each process its own --log-dir']
					)
				);
			}
		}

		const existing = this.procs.find((p) => p.name === finalName);
		if (existing) {
			Object.assign(existing.env, fileEnv, env);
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
			env: { ...this.baseEnv(), ...fileEnv, ...env },
			autorestart,
			maxRestarts,
			delayMs,
			stopExitCodes,
			maxMemory,
			cron,
			logTimestamps,
			logDir,
			killTimeoutMs
		});
		const out = this.batch('started', [{ target: finalName, id: p.id, name: finalName, ms: between(5, 15) }]);
		if (this.json) return out;
		const how = [p.interpreter ?? p.program, ...(p.interpreter ? [p.program] : []), ...programArgs].join(' ');
		out.push(line(t(`# runs \`${how}\` in ${p.cwd}${wait ? '; pm3 watched the first second and it stayed up' : ''}`, 'dim')));
		const extras = [
			maxMemory !== undefined && `restarts when its process tree stays above ${formatSize(maxMemory)}`,
			cron && `restarts on "${cron}"${nextRuns(cron, 1).map((r) => `, next ${r}`).join('')}`,
			stopExitCodes.length > 0 && `exit code ${stopExitCodes.join(' or ')} means done`
		].filter(Boolean);
		if (extras.length) out.push(line(t(`# ${extras.join('; ')}. See pm3 describe ${p.name}`, 'dim')));
		return out;
	}

	private describe(args: string[]): Line[] {
		if (args.length !== 1 || args[0] === 'all') {
			return this.error(report('describe takes one process', [['usage', 'pm3 describe NAME|ID']], ['see the names with: pm3 list']));
		}
		const p = this.procs.find((p) => p.name === args[0] || String(p.id) === args[0]);
		if (!p) return this.error(this.notFound(args[0]));
		const dir = `~/.pm3/processes/${p.name}`;
		const logs = this.logFiles(p);
		const command = [p.interpreter ?? p.program, ...(p.interpreter ? [p.program] : []), ...p.args].join(' ');
		const mb = p.maxSize ?? 10;
		const next = p.cron ? nextRuns(p.cron, 1)[0] : undefined;
		if (this.json) {
			return [
				line(
					JSON.stringify({
						id: p.id,
						name: p.name,
						status: p.running ? 'running' : 'stopped',
						pid: p.running ? p.pid : null,
						restarts: p.restarts,
						last_exit: p.lastExit ?? null,
						last_restart: p.lastRestart ? { reason: p.lastRestart.reason, at: Math.floor(p.lastRestart.at / 1000) } : null,
						procs: p.running ? p.tree : null,
						cpu: p.running ? p.cpu : null,
						mem: p.running ? Math.round(p.mem * MIB) : null,
						cwd: p.cwd,
						env: Object.keys(p.env).sort(),
						max_memory: p.maxMemory ?? null,
						cron: p.cron ?? null,
						logs: { stdout: logs.stdout, stderr: logs.stderr }
					})
				)
			];
		}
		const delay = p.delayMs ? `, ${p.delayMs} ms before each restart` : '';
		const rows: [string, string][] = [
			['name', p.name],
			['id', String(p.id)],
			['status', p.running ? 'running' : 'stopped'],
			['pid', p.running ? String(p.pid) : '-'],
			['started', p.running ? `${localTime(p.startedAt)} (${uptime(Date.now() - p.startedAt)} ago)` : '-'],
			['restarts', String(p.restarts)],
			['last exit', p.lastExit ?? '-'],
			...(p.lastRestart
				? ([['last restart', `${p.lastRestart.reason} · ${uptime(Date.now() - p.lastRestart.at)} ago`]] as [string, string][])
				: []),
			...(p.running
				? ([
						['cpu', `${p.cpu.toFixed(1)}%${p.tree > 1 ? ` (first process ${(p.cpu * p.rootShare).toFixed(1)}%)` : ''}`],
						[
							'memory',
							`${p.mem.toFixed(1)} MiB${p.tree > 1 ? ` for ${p.tree} processes (first one ${(p.mem * p.rootShare).toFixed(1)} MiB)` : ''}`
						]
					] as [string, string][])
				: []),
			['user', this.user],
			['command', command],
			['cwd', p.cwd],
			['env', Object.keys(p.env).sort().join(', ') || '- (empty environment)'],
			['env file', `${dir}/.env`],
			...(p.infraFile
				? ([
						['infra file', p.infraFile],
						['variables from', p.envFile ?? '- (no env-file)']
					] as [string, string][])
				: []),
			['autorestart', `${p.autorestart} (max ${p.maxRestarts} quick restarts, min uptime 1000 ms${delay})`],
			...(p.stopExitCodes.length ? ([['stop exit codes', p.stopExitCodes.join(' ')]] as [string, string][]) : []),
			...(p.maxMemory !== undefined
				? ([['max memory', `${formatSize(p.maxMemory)} (restart after 3 samples in a row above it)`]] as [string, string][])
				: []),
			...(p.cron ? ([['cron', `${p.cron}${next ? ` · next ${next}` : ''}`]] as [string, string][]) : []),
			['kill timeout', `${p.killTimeoutMs} ms`],
			...(p.logTimestamps ? ([['log timestamps', 'yes (local time at the start of each line)']] as [string, string][]) : []),
			['stdout log', logs.stdout],
			['stderr log', logs.stderr],
			['log rotation', `at ${mb} MiB, keeps 5 gzip archives`]
		];
		const tone = (k: string): Tone | undefined => (k === 'name' ? 'bold' : k === 'status' ? (p.running ? 'ok' : 'dim') : undefined);
		return grid(
			[{ head: '' }, { head: '' }],
			rows.map(([k, v]) => [{ text: k, tone: 'dim' }, { text: v, tone: tone(k) }]),
			[],
			false
		);
	}

	/** Where a process's log files are. */
	private logFiles(p: Proc) {
		const dir = p.logDir ?? `~/.pm3/processes/${p.name}`;
		return { stdout: `${dir}/stdout.log`, stderr: `${dir}/stderr.log` };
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
		const head = ['ID', 'NAME', 'STATUS', 'RST', 'CPU', 'MEM', 'UPTIME', 'PID', 'USER'];
		const right = new Set(['ID', 'RST', 'CPU', 'MEM', 'PID']);
		const dash: GridCell = { text: '-', tone: 'dim' };
		const rows: GridCell[][] = this.procs.map((p) => {
			const live = p.running;
			return [
				{ text: String(p.id), tone: 'dim' },
				{ text: p.name, tone: 'bold' },
				{ text: live ? '● running' : '○ stopped', tone: live ? 'ok' : 'dim' },
				{ text: String(p.restarts), tone: p.restarts > 0 ? 'warn' : 'dim' },
				live ? { text: `${p.cpu.toFixed(1)}%`, tone: load(p.cpu, 50, 85) } : dash,
				live ? { text: `${p.mem.toFixed(1)} MB`, tone: load(p.mem, 512, 2048) } : dash,
				live ? { text: uptime(Date.now() - p.startedAt) } : dash,
				live ? { text: String(p.pid) } : dash,
				live ? { text: this.user } : dash
			];
		});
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
		const totals = [...counts, t('   CPU ', 'dim'), t(`${cpu.toFixed(1)}%`), t('   MEM ', 'dim'), t(`${mem.toFixed(1)} MB`)];
		return grid(
			head.map((h) => ({ head: h, right: right.has(h) })),
			rows,
			[totals]
		);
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
		if (opts['--ignore-case'] && opts['--grep'] === undefined) {
			return [line(t('error:', 'err'), " the following required arguments were not provided:"), line(t('  --grep <TEXT>', 'ok'))];
		}
		if (opts['--since'] !== undefined || opts['--grep'] !== undefined) return this.searchLogs(procs, opts, only);
		const width = Math.max(...procs.map((p) => p.name.length));
		const out: Line[] = [];
		for (const p of procs) {
			const outLines = p.logs.filter((l) => !l.err).slice(-n);
			const errLines = p.logs.filter((l) => l.err).slice(-n);
			const shown = p.logs.filter(
				(l) => (only !== 'err' && outLines.includes(l)) || (only !== 'out' && errLines.includes(l))
			);
			for (const l of shown) {
				const body = t(this.inFile(p, l), l.err ? 'err' : undefined);
				if (opts['--raw']) {
					out.push([body]);
					continue;
				}
				out.push([
					...(opts['--timestamp'] ? [t('--:--:-- ', 'dim')] : []),
					t(p.name.padEnd(width), NAME_TONES[(p.id - 1) % NAME_TONES.length]),
					t(' '),
					l.err ? t('║', 'err') : t('│', 'dim'),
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

	/** A log line as it is in the file: with the time in front under log-timestamps. */
	private inFile(p: Proc, l: LogLine) {
		return p.logTimestamps && l.at !== undefined ? `${isoLocal(l.at)} ${l.text}` : l.text;
	}

	/** `pm3 logs --since/--grep`: the files and their archives, then exit. */
	private searchLogs(procs: Proc[], opts: Record<string, string | true>, only: 'err' | 'out' | undefined): Line[] {
		let cutoff: number | undefined;
		if (typeof opts['--since'] === 'string') {
			const ms = parseDuration(opts['--since']);
			if (ms === undefined) {
				return [
					line(t('error:', 'err'), ` invalid value '${opts['--since']}' for '--since <DURATION>': use a number with ms, s, m, h or d`)
				];
			}
			cutoff = Date.now() - ms;
		}
		const grep = typeof opts['--grep'] === 'string' ? opts['--grep'] : undefined;
		const ignoreCase = opts['--ignore-case'] === true;
		const has = (text: string) =>
			grep === undefined || (ignoreCase ? text.toLowerCase().includes(grep.toLowerCase()) : text.includes(grep));
		const width = Math.max(4, ...procs.map((p) => p.name.length));
		const out: Line[] = [];
		const matches: { name: string; stream: string; line: string }[] = [];
		const approximate: string[] = [];
		for (const p of procs) {
			// Without times in the file, --since can only keep whole files by
			// their modification time; the demo's files were all written lately.
			if (cutoff !== undefined && !p.logTimestamps) approximate.push(p.name);
			for (const stream of ['out', 'err'] as const) {
				if (only && only !== stream) continue;
				for (const l of p.logs) {
					if (l.err !== (stream === 'err')) continue;
					if (cutoff !== undefined && p.logTimestamps && (l.at ?? 0) < cutoff) continue;
					const text = this.inFile(p, l);
					if (!has(text)) continue;
					matches.push({ name: p.name, stream: stream === 'err' ? 'stderr' : 'stdout', line: text });
					const body = t(text, l.err ? 'err' : undefined);
					out.push(
						opts['--raw']
							? [body]
							: [
									t(p.name.padEnd(width), NAME_TONES[(p.id - 1) % NAME_TONES.length]),
									t(' '),
									l.err ? t('║', 'err') : t('│', 'dim'),
									t(' '),
									body
								]
					);
				}
			}
		}
		if (this.json) return [line(JSON.stringify({ ok: true, matches, approximate }))];
		const n = matches.length;
		const rough = approximate.length
			? ` · ${approximate.join(', ')}: lines without a time (log-timestamps #false), so --since kept whole files written in that time; the result is approximate`
			: '';
		out.push(line(t(`${n} line${n === 1 ? '' : 's'}${rough}`, 'dim')));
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
		const out: Line[] = [];
		const shown = samples.slice(-10);
		if (samples.length > shown.length) out.push(line(t(`… ${samples.length - shown.length} earlier rows (the demo shows the last 10)`, 'dim')));
		const avg = samples.reduce((a, s) => a + s.cpu, 0) / samples.length;
		const peak = Math.max(...samples.map((s) => s.cpu));
		out.push(
			...grid(
				[{ head: 'TIME (UTC)' }, { head: 'CPU', right: true }, { head: 'MEM', right: true }],
				shown.map((s) => [
					{ text: clock(s.ts) },
					{ text: `${s.cpu.toFixed(1)}%`, tone: load(s.cpu, 50, 85) },
					{ text: `${s.mem.toFixed(1)} MB`, tone: load(s.mem, 512, 2048) }
				]),
				[
					[t(`${samples.length} samples`, 'dim')],
					[t('CPU avg ', 'dim'), t(`${avg.toFixed(1)}%`), t(' peak ', 'dim'), t(`${peak.toFixed(1)}%`)],
					[t('MEM peak ', 'dim'), t(`${maxMem.toFixed(1)} MB`)]
				]
			)
		);
		return out;
	}

	private snapshot({
		pid: _pid,
		startedAt: _at,
		logs: _logs,
		cpu: _cpu,
		restarts: _n,
		lastExit: _exit,
		lastRestart: _why,
		tree: _tree,
		rootShare: _share,
		...saved
	}: Proc): Saved {
		return { ...saved, env: { ...saved.env }, stopExitCodes: [...saved.stopExitCodes] };
	}

	private save(): Line[] {
		this.saved = this.procs.map((p) => this.snapshot(p));
		if (this.json) return [line(JSON.stringify({ ok: true, saved: this.saved.length }))];
		return [
			line(
				t('√ ', 'ok'),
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
		const wanted = files.length ? files.map((f) => (this.inProject(f) === INFRA_FILE ? INFRA_FILE : (f.split('/').pop() ?? f))) : saved.map((s) => `${s.name}.kdl`);
		if (wanted.length === 0) return [line(t('no saved definitions in ~/.pm3/configs', 'dim'))];
		const results: { file: string; ok: boolean; name?: string; error?: string }[] = [];
		const out: Line[] = [];
		for (const file of wanted) {
			if (file === INFRA_FILE) {
				const bad = this.missingEnvFiles(this.infra, undefined);
				results.push({ file, ok: !bad, ...(bad ? { error: bad.message } : {}) });
				if (bad && !this.json) out.push(...this.error(bad));
				else out.push(line(t('√ ', 'ok'), file, t(`  infra file · ${this.infra.map((d) => d.name).join(', ')}`, 'dim')));
				continue;
			}
			const s = saved.find((s) => `${s.name}.kdl` === file);
			if (s) {
				results.push({ file, ok: true, name: s.name });
				out.push(line(t('√ ', 'ok'), file, t(`  ${s.interpreter ?? s.program} · ${s.running ? 'active' : 'saved as stopped'}`, 'dim')));
			} else {
				const error = 'No such file or directory (os error 2)';
				results.push({ file, ok: false, error });
				out.push(line(t('× ', 'err'), file), line('    ', t(error, 'err')));
			}
		}
		const failed = results.filter((r) => !r.ok).length;
		if (this.json) return [line(JSON.stringify({ ok: failed === 0, dir: `${this.home}/.pm3/configs`, files: results }))];
		out.push(
			line(t(`${wanted.length} checked, ${failed} invalid${failed ? ' · pm3 revive and pm3 apply change nothing while a file is invalid' : ''}`, 'dim'))
		);
		return out;
	}

	// ── infra.pm3.kdl ──────────────────────────────────────────────

	/** `path` relative to the project directory, if it is directly in it. */
	private inProject(path: string): string | undefined {
		const full = this.abs(path);
		const rel = full.slice(this.cwd.length + 1);
		return full.startsWith(`${this.cwd}/`) && !rel.includes('/') ? rel : undefined;
	}

	private cat(files: string[]): Line[] {
		if (files.length === 0) return [line(t('usage: cat FILE', 'dim'))];
		return files.flatMap((f) => {
			const name = this.inProject(f) ?? '';
			if (name === INFRA_FILE) return renderInfra(this.infra).map((l) => pre([t(l, l.startsWith('//') ? 'dim' : undefined)]));
			const vars = this.envFiles[name];
			if (vars) return Object.entries(vars).map(([k, v]) => line(`${k}=${v}`));
			return [line(t(`cat: ${f}: only ${INFRA_FILE} and the .env files have contents in this demo`, 'err'))];
		});
	}

	/** The env file a definition uses under `--env`, by name. */
	private envFileOf(d: Def, env: string | undefined): string | undefined {
		if (d.envFile === null) return undefined;
		return d.envFile.replace(/^\.\//, '') + (env ? `.${env}` : '');
	}

	private missingEnvFiles(defs: readonly Def[], env: string | undefined): Report | undefined {
		const text = renderInfra(defs);
		const details: [string, string][] = [];
		for (const d of defs) {
			const file = this.envFileOf(d, env);
			if (file === undefined || this.envFiles[file]) continue;
			const from = text.findIndex((l) => l.startsWith(`process "${d.name}" `));
			const at = text.findIndex((l, i) => i > from && l.trimStart().startsWith('env-file '));
			const why = env ? ` (--env ${env} of "${d.envFile}")` : '';
			details.push([`line ${at + 1}`, `${d.name}: env file ${this.cwd}/${file} does not exist${why}`]);
		}
		if (!details.length) return undefined;
		return report(
			`${INFRA_FILE} is not valid (${details.length} problem${details.length === 1 ? '' : 's'}); nothing was changed`,
			details
		);
	}

	/** A process as a definition with absolute paths, to compare with. */
	private definition(p: Proc): Def {
		return {
			name: p.name,
			exec: p.interpreter ?? p.program,
			args: p.interpreter ? [p.program, ...p.args] : p.args,
			cwd: p.cwd,
			active: p.running,
			autorestart: p.autorestart,
			maxRestarts: p.maxRestarts,
			delayMs: p.delayMs,
			stopExitCodes: p.stopExitCodes,
			killTimeoutMs: p.killTimeoutMs,
			maxMemory: p.maxMemory === undefined ? null : formatSize(p.maxMemory),
			cron: p.cron ?? null,
			maxSize: p.maxSize ?? 10,
			logTimestamps: p.logTimestamps,
			logDir: p.logDir ?? null,
			envFile: p.envFile ?? null
		};
	}

	/** `defs` and `showPlan` are for pm3 init, which shows the plan itself. */
	private apply(args: string[], opts: Record<string, string | true>, defs: readonly Def[] = this.infra, showPlan = true): Line[] {
		const given = args[0] ?? INFRA_FILE;
		if (this.inProject(given) !== INFRA_FILE) {
			return this.error(
				report(
					`cannot read ${given}`,
					[['cause', 'No such file or directory (os error 2)']],
					[`this demo has one infra file: pm3 apply ${INFRA_FILE}`]
				)
			);
		}
		const env = typeof opts['--env'] === 'string' ? opts['--env'] : undefined;
		const bad = this.missingEnvFiles(defs, env);
		if (bad) return this.error(bad);
		const infraFile = `${this.cwd}/${INFRA_FILE}`;

		const taken = this.procs.filter((p) => p.infraFile !== infraFile && defs.some((d) => d.name === p.name));
		if (taken.length && !opts['--adopt']) {
			return this.error(
				report(
					`${taken.length === 1 ? 'a process name is' : `${taken.length} process names are`} already taken; nothing was changed`,
					taken.map((p) => [`${p.name} (${p.id})`, 'it was started by hand']),
					[
						'if they are the same processes, let this file take them over: pm3 apply --adopt (add --dry-run to see what would change)',
						'if not, use other names in the infra file, or remove the old ones: pm3 delete NAME'
					]
				)
			);
		}

		type Step = {
			sign: '+' | '~' | '=' | '-' | '?';
			name: string;
			existing?: Proc;
			fact: string;
			settings: { setting: string; from: string; to: string }[];
			vars: { added: string[]; changed: string[]; removed: string[] };
			envFile?: string;
			envKeys: string[];
			restart: boolean;
			run?: () => Outcome;
		};
		const steps: Step[] = [];
		const none = { added: [], changed: [], removed: [] };
		for (const d of defs) {
			const file = this.envFileOf(d, env);
			const own = file ? this.envFiles[file] : {};
			const vars = { ...this.baseEnv(), ...own };
			const want: Def = {
				...d,
				exec: d.exec.includes('/') ? this.abs(d.exec) : `/usr/bin/${d.exec}`,
				cwd: this.abs(d.cwd),
				logDir: d.logDir === null ? null : this.abs(d.logDir),
				envFile: file ? `${this.cwd}/${file}` : null
			};
			const memory = want.maxMemory === null ? undefined : parseSize(want.maxMemory);
			const target = {
				program: want.exec,
				args: want.args,
				interpreter: undefined,
				cwd: want.cwd,
				autorestart: want.autorestart,
				maxRestarts: want.maxRestarts,
				delayMs: want.delayMs,
				stopExitCodes: [...want.stopExitCodes],
				maxMemory: typeof memory === 'number' ? memory : undefined,
				cron: want.cron ?? undefined,
				killTimeoutMs: want.killTimeoutMs,
				maxSize: want.maxSize,
				logTimestamps: want.logTimestamps,
				logDir: want.logDir ?? undefined,
				envFile: want.envFile ?? undefined,
				infraFile,
				env: vars
			};
			const p = this.procs.find((p) => p.name === d.name);
			const common = { name: d.name, envFile: file, envKeys: Object.keys(own).sort() };
			if (!p) {
				steps.push({
					...common,
					sign: '+',
					fact: d.active ? 'new' : 'new, not started (active #false)',
					settings: [],
					vars: none,
					restart: d.active,
					run: () => {
						const made = this.spawn({ ...target, name: d.name, running: d.active });
						const note = d.active ? 'created and started' : 'created; not started (active #false)';
						return { target: d.name, id: made.id, name: d.name, ms: between(4, 12), note };
					}
				});
				continue;
			}
			const now = settingsOf(this.definition(p));
			const settings = settingsOf(want).flatMap(([setting, to], i) =>
				now[i][1] === to ? [] : [{ setting, from: now[i][1], to }]
			);
			const changes = {
				added: Object.keys(vars).filter((k) => !(k in p.env)),
				changed: Object.keys(vars).filter((k) => k in p.env && p.env[k] !== vars[k]),
				removed: Object.keys(p.env).filter((k) => !(k in vars))
			};
			const differs = settings.length + changes.added.length + changes.changed.length + changes.removed.length > 0;
			if (p.infraFile !== infraFile) settings.push({ setting: 'infra-file', from: '#null', to: `"${infraFile}"` });
			const forced = !differs && opts['--restart'] === true && d.active;
			const restart = d.active && (differs || forced);
			const update = settings.length > 0 || differs;
			const verdict = !update ? 'unchanged' : restart ? 'changed, restarts' : 'changed, no restart';
			steps.push({
				...common,
				sign: update ? '~' : '=',
				existing: p,
				fact: forced ? `${verdict} · restarted because of --restart` : verdict,
				settings,
				vars: changes,
				restart,
				run:
					update || forced
						? () => {
								const wasRunning = p.running;
								Object.assign(p, target, { running: d.active });
								if (restart && wasRunning) this.recordRestart(p, 'pm3 apply');
								if (restart) Object.assign(p, { pid: (this.nextPid += 5), startedAt: Date.now() });
								const note = restart ? 'restarted' : wasRunning && !d.active ? 'stopped (active #false)' : 'updated; not restarted';
								const ms = wasRunning && (restart || !d.active) ? between(180, 460) : restart ? between(4, 12) : 0;
								return { target: p.name, id: p.id, name: p.name, ms, note };
							}
						: undefined
			});
		}
		const prune = opts['--prune'] === true;
		for (const p of this.procs) {
			if (p.infraFile !== infraFile || defs.some((d) => d.name === p.name)) continue;
			steps.push({
				sign: prune ? '-' : '?',
				name: p.name,
				existing: p,
				fact: prune ? 'not in the file any more: deleted' : 'not in the file any more: kept (--prune deletes it)',
				settings: [],
				vars: none,
				envKeys: [],
				restart: false,
				run: prune
					? () => {
							this.procs = this.procs.filter((x) => x !== p);
							return { target: p.name, id: p.id, name: p.name, ms: p.running ? between(180, 460) : 0, note: 'deleted' };
						}
					: undefined
			});
		}

		const changeName = { '+': 'create', '~': 'update', '=': 'unchanged', '-': 'remove', '?': 'orphan' } as const;
		const plan = steps.map((s) => ({
			name: s.name,
			id: s.existing?.id ?? null,
			change: changeName[s.sign],
			restart: s.restart,
			settings: s.settings,
			env: s.vars,
			env_file: s.envFile ? `${this.cwd}/${s.envFile}` : null,
			env_keys: s.envKeys
		}));
		const head = { infra_file: infraFile, env: env ?? null };

		const tones = { '+': 'ok', '~': 'warn', '=': 'dim', '-': 'err', '?': 'warn' } as const;
		const out: Line[] = [line(t(infraFile, 'bold'), t(env ? ` · --env ${env}` : '', 'dim'))];
		const rows: GridCell[][] = steps.map((s) => {
			const keys = s.sign === '+' && s.envKeys.length ? ` (${s.envKeys.join(', ')})` : '';
			const lines = [s.fact + (s.envFile ? ` · env ${s.envFile}${keys}` : '')];
			if (s.sign === '~') {
				const vars = [
					...s.vars.added.map((n) => `+${n}`),
					...s.vars.changed.map((n) => `~${n}`),
					...s.vars.removed.map((n) => `-${n}`)
				];
				const width = Math.max(vars.length ? 9 : 0, ...s.settings.map((c) => c.setting.length));
				for (const c of s.settings) lines.push(`  ${c.setting.padEnd(width)}  ${c.from || '(empty)'} → ${c.to || '(empty)'}`);
				if (vars.length) lines.push(`  ${'variables'.padEnd(width)}  ${vars.join(' ')}`);
			}
			return [
				{ text: s.sign, tone: tones[s.sign] },
				{ text: s.name + (s.existing ? ` (${s.existing.id})` : ''), tone: 'bold' },
				{ text: lines.join('\n'), tone: s.sign === '=' ? 'dim' : undefined }
			];
		});
		const count = (sign: Step['sign']) => steps.filter((s) => s.sign === sign).length;
		const deleted = count('-') ? `, ${count('-')} deleted` : '';
		out.push(
			...grid([{ head: ' ' }, { head: 'PROCESS' }, { head: 'CHANGE' }], rows, [
				[t(`plan: ${count('+')} new, ${count('~')} changed, ${count('=')} unchanged${deleted}`, 'dim')]
			])
		);

		if (opts['--dry-run']) {
			if (this.json) return [line(JSON.stringify({ ok: true, ...head, dry_run: true, plan }))];
			out.push(line(t('dry run: nothing was changed', 'dim')));
			return out;
		}

		const results = steps.flatMap((s) => (s.run ? [s.run()] : []));
		// Like the real one, it saves its own processes and leaves the rest alone.
		const mine = this.procs.filter((p) => p.infraFile === infraFile && defs.some((d) => d.name === p.name));
		const touched = new Set([...mine.map((p) => p.name), ...steps.filter((s) => s.sign === '-').map((s) => s.name)]);
		this.saved = [...(this.saved ?? []).filter((s) => !touched.has(s.name)), ...mine.map((p) => this.snapshot(p))];
		if (this.json) {
			return [line(JSON.stringify({ ok: true, ...head, dry_run: false, plan, action: 'applied', results }))];
		}
		if (!showPlan) out.length = 0;
		if (!results.length) {
			out.push(line(t('√ ', 'ok'), 'nothing to do: the processes already match the file'));
			return out;
		}
		if (showPlan) out.push(line(''));
		out.push(...this.batch('applied', results));
		out.push(line(t('saved to ~/.pm3/configs; they start at boot with pm3', 'dim')));
		return out;
	}

	/**
	 * `pm3 init`. The real one asks in the terminal (arrow keys, Enter); the demo
	 * plays a recording of one run and then does what that run would do.
	 */
	private init(file: string | undefined, add: boolean, yes: boolean): Line[] {
		const given = file ?? INFRA_FILE;
		if (this.inProject(given) !== INFRA_FILE) {
			return this.error(report(`this demo can only write ${INFRA_FILE}`, [['given', given]], ['run it without a file name: pm3 init']));
		}
		const path = `${this.cwd}/${INFRA_FILE}`;
		const present = this.infra.map((d) => d.name);
		const free = (n: string) => !present.includes(n) && !this.procs.some((p) => p.name === n && p.infraFile !== path);
		let name = 'app';
		for (let n = 2; !free(name); n++) name = `app-${n}`;
		// What the demo project has: package.json with a start script, server.js and app.py.
		const found = ['npm run start', 'node server.js', 'python3 app.py'];
		const base: Def = { ...DEFAULTS, stopExitCodes: [], name, exec: 'npm', args: ['run', 'start'], envFile: './.env' };

		if (yes) {
			const defs = [...this.infra, base];
			this.infra = defs;
			const applied = this.apply([], {}, defs, false);
			if (this.json) return applied;
			return [line(t('√ ', 'ok'), `${path} written: ${name} (${found[0]})`), ...applied];
		}

		const def: Def = { ...base, maxMemory: '512M', cron: '0 3 * * *' };
		const defs = [...this.infra, def];
		const bar = t('│', 'dim');
		const gap = line(bar);
		const ask = (question: string, answer: string, aside = ''): Line[] => [
			line(t('√', 'ok'), '  ', t(question, 'bold')),
			line(bar, '  ', t(answer), ...(aside ? [t(`  ${aside}`, 'dim')] : [])),
			gap
		];
		const note = (title: string, body: Line[]): Line[] => [
			line(t('√', 'ok'), '  ', t(title, 'bold'), t(` ${'─'.repeat(Math.max(4, 44 - title.length))}`, 'dim')),
			gap,
			...body.map((l) => (l[0]?.frame ? framed : pre)([t('│  ', 'dim'), ...l])),
			gap,
			line(t(`├${'─'.repeat(47)}`, 'dim')),
			gap
		];
		const plan = this.apply([], { '--dry-run': true }, defs).filter(
			(l) => !l.some((s) => s.text === 'dry run: nothing was changed')
		);
		const out: Line[] = [
			line(t('# A recording of one pm3 init. In a real terminal you pick each answer with the arrow keys and Enter.', 'dim')),
			line(t('┌', 'dim'), '  ', t('pm3 init', 'brand')),
			gap,
			...(add ? [] : ask(`${INFRA_FILE} exists (${present.join(', ')}). What now?`, 'Add a process')),
			...ask('Process name', name, '(the name of the directory)'),
			...ask('What to run?', found[0], `(found: ${found.join(', ')}, Custom command…)`),
			...ask('Restart', 'Always', '(recommended: after a crash or exit)'),
			...ask('Memory limit (restart above it)', '512M', '(None, 256M, 512M, 1G, Other…)'),
			...ask('Restart on a schedule', 'Every night at 03:00', '(No, Every night at 03:00, Own cron…)'),
			line(bar, '  ', t(`next restarts: ${nextRuns('0 3 * * *', 3, true).join(' · ')}`, 'dim')),
			gap,
			...ask('Variables file', '.env', '(.env, .env.production, No file)'),
			...ask('Add another process?', 'No'),
			...note(INFRA_FILE, renderInfra(defs).map((l) => [t(l, l.startsWith('//') ? 'dim' : undefined)])),
			...note('pm3 apply --dry-run', plan),
			...ask('What next?', `Write ${INFRA_FILE} and run pm3 apply`, '(Only write it, Cancel)').slice(0, 2),
			line(t('└', 'dim'), '  ', `${INFRA_FILE} written · applying`),
			line('')
		];
		this.infra = defs;
		out.push(...this.apply([], {}, defs, false));
		out.push(line(t(`# cat ${INFRA_FILE} shows the file; pm3 describe ${name} shows its memory limit and next restart`, 'dim')));
		return out;
	}

	private export(args: string[], opts: Record<string, string | true>): Line[] {
		const given = args[0] ?? INFRA_FILE;
		const stdout = given === '-';
		const withEnv = opts['--with-env'] === true;
		if (stdout && withEnv) {
			return this.error(
				report('--with-env needs a file to put the env files next to', [], ['name the infra file instead of -'])
			);
		}
		let procs = this.procs;
		if (typeof opts['--only'] === 'string') {
			const found = this.resolve(opts['--only'].split(',').filter(Boolean));
			if (found.missing.length) return this.error(found.missing[0].error!);
			procs = found.procs;
		}
		if (!procs.length) {
			return this.error(
				report(
					'pm3 manages no processes; there is nothing to export',
					[],
					['start some first (pm3 start ...), or take them from PM2: pm3 import --to infra.pm3.kdl']
				)
			);
		}

		const near = (path: string) =>
			path === this.cwd ? '.' : path.startsWith(`${this.cwd}/`) ? `.${path.slice(this.cwd.length)}` : path;
		const base = this.baseEnv();
		const envFiles: [string, Record<string, string>][] = [];
		const missing: [string, string[]][] = [];
		const defs = procs.map((p): Def => {
			const d = this.definition(p);
			const own = Object.fromEntries(Object.entries(p.env).filter(([k, v]) => base[k] !== v));
			let envFile = p.envFile ? near(p.envFile) : null;
			if (!envFile && Object.keys(own).length) {
				const file = `.env.${p.name}`;
				envFile = `./${file}`;
				if (withEnv) envFiles.push([file, own]);
				else if (!this.envFiles[file]) missing.push([file, Object.keys(own).sort()]);
			}
			return {
				...d,
				exec: d.exec.startsWith('/usr/bin/') ? d.exec.slice('/usr/bin/'.length) : near(d.exec),
				args: d.args.map(near),
				cwd: near(d.cwd),
				logDir: d.logDir === null ? null : near(d.logDir),
				envFile
			};
		});
		if (stdout) return renderInfra(defs).map((l) => pre([t(l, l.startsWith('//') ? 'dim' : undefined)]));

		if (this.inProject(given) !== INFRA_FILE) {
			return this.error(report(`this demo can only write ${INFRA_FILE}`, [['given', given]], ['print it instead: pm3 export -']));
		}
		if (!opts['--force']) {
			const exist = [INFRA_FILE, ...envFiles.map(([f]) => f).filter((f) => this.envFiles[f])];
			return this.error(
				report(
					'already exists; nothing was written',
					[['files', exist.map((f) => `${this.cwd}/${f}`).join('\n')]],
					['write somewhere else, or replace them: --force']
				)
			);
		}
		for (const [file, vars] of envFiles) this.envFiles = { ...this.envFiles, [file]: vars };
		this.infra = defs;
		const file = `${this.cwd}/${INFRA_FILE}`;
		const names = defs.map((d) => d.name);
		if (this.json) {
			const json = {
				ok: true,
				file,
				processes: names,
				env_files: envFiles.map(([f]) => `${this.cwd}/${f}`),
				missing_env_files: missing.map(([f, variables]) => ({ file: `${this.cwd}/${f}`, variables }))
			};
			return [line(JSON.stringify(json))];
		}
		const out: Line[] = [line(t('√ ', 'ok'), `${file} written: ${names.join(', ')}`)];
		for (const [f, vars] of envFiles) {
			const n = Object.keys(vars).length;
			out.push(line(t('▲ ', 'warn'), `${this.cwd}/${f} written (${n} variable${n === 1 ? '' : 's'}) · keep it out of git`));
		}
		for (const [f, keys] of missing) {
			out.push(line(t('▲ ', 'warn'), `${this.cwd}/${f} does not exist yet; it needs: ${keys.join(', ')}`));
		}
		if (missing.length) {
			out.push(line('  pm3 apply needs these files; --with-env --force writes them with the current values'));
		}
		out.push(line(t('next:', 'cyan'), ' pm3 apply --adopt --dry-run   shows what changes when the file takes these processes over'));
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
			line('  ', t('pm3 describe api', 'brand'), '             memory limit, schedule, why it last restarted'),
			line('  ', t('pm3 logs api --grep error', 'brand'), '    search the log files and their archives'),
			line('  ', t('pm3 init', 'brand'), '                     write a project file by answering questions'),
			line('  ', t(`cat ${INFRA_FILE}`, 'brand'), '            a project file: every process in one place'),
			line('  ', t('pm3 apply --dry-run', 'brand'), '          what it would change; drop --dry-run to do it'),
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
		if (words.length === 0) return ['pm3', 'help', 'cat', 'clear', 'reset'].filter((w) => w.startsWith(current));
		if (words[0] === 'cat') return [INFRA_FILE, ...Object.keys(this.envFiles)].filter((f) => f.startsWith(current));
		if (words[0] !== 'pm3') return [];
		const rest = words.slice(1).filter((w) => w !== '--json' && w !== '--no-color');
		if (rest.length === 0) {
			if (current.startsWith('-')) return GLOBAL_OPTIONS.map((o) => o.flag).filter((f) => f.startsWith(current));
			return COMMANDS.flatMap((c) => [c.name, ...c.aliases]).filter((n) => n.startsWith(current));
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
		if (spec.name === 'apply' || spec.name === 'export' || spec.name === 'init') {
			return [INFRA_FILE].filter((n) => n.startsWith(current) && !words.includes(n));
		}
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
			if (['help', 'cat', 'clear', 'reset', 'ls', 'pwd', 'whoami'].includes(bin)) return [{ text: bin, role: 'command', note: 'A built-in of this demo shell.' }];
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
			note: `${spec.summary}${sub !== spec.name ? ` (alias of ${spec.name})` : ''}${spec.upcoming ? ` ${spec.upcoming}` : ''}`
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
					// --stop-exit-codes 0 2: every number that follows belongs to it.
					while (opt.flag === '--stop-exit-codes' && /^\d+$/.test(rest[j + 1] ?? '')) {
						tokens.push({ text: rest[++j], role: 'value', note: `Another exit code for ${opt.flag}.` });
					}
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
