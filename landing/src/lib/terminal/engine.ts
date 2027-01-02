// A small in-browser model of pm3 0.7 for the interactive docs. Output follows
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
import {
	DEMO_ENV_FILES,
	DEMO_PROJECT,
	INFRA_FILE,
	appendInit,
	initKind,
	quote,
	type Def,
	type InitEntity,
	type Kind,
	type ProjectFile
} from './infra.ts';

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

/** What an entity is: one block of a project file, or what pm3 start made. */
type Conf = {
	kind: Kind;
	name: string;
	/** Absolute path of the program (an interpreter for scripts). */
	exec: string;
	args: string[];
	cwd: string;
	active: boolean;
	instances: number;
	port?: number;
	health?: string;
	autorestart: boolean;
	maxRestarts: number;
	minUptimeMs: number;
	delayMs: number;
	cron?: string;
	schedule?: string;
	killTimeoutMs: number;
	stopExitCodes: number[];
	/** Bytes. */
	maxMemory?: number;
	/** MiB. */
	maxSize: number;
	logTimestamps: boolean;
	logDir?: string;
	/** Absolute path of the env-file of a project entity. */
	envFile?: string;
	project?: string;
	infraFile?: string;
};

type RunResult = 'running' | 'succeeded' | 'failed' | 'skipped' | 'cancelled';
/** One run of a job; `until` is when a running one ends in the demo. */
type Run = { n: number; trigger: string; start: number; end?: number; until?: number; result: RunResult; code?: number; signal?: number };

/** One copy: a process, a job, or one instance of a cluster. */
type Proc = Conf & {
	id: number;
	/** k of a cluster's instance. */
	instance?: number;
	env: Record<string, string>;
	running: boolean;
	pid: number;
	startedAt: number;
	/** CPU and memory (MiB) of the whole process tree. */
	cpu: number;
	mem: number;
	/** Since when (ms) its metrics file has samples; startedAt when absent. */
	historyFrom?: number;
	/** Processes in the tree, and the part of the first one. */
	tree: number;
	rootShare: number;
	restarts: number;
	lastExit?: string;
	lastRestart?: { reason: string; at: number };
	logs: LogLine[];
	/** A job's runs, oldest first. */
	runs?: Run[];
};

type Saved = Conf & { id: number; instance?: number; env: Record<string, string>; runs?: Run[] };

type Report = { message: string; details: [string, string][]; hints: string[] };

type Outcome = { target: string; id?: number; name?: string; ms: number; note?: string; error?: Report };

const t = (text: string, tone?: Tone): Seg => ({ text, tone });
const line = (...segs: (Seg | string)[]): Line => segs.map((s) => (typeof s === 'string' ? t(s) : s));
const pre = (segs: Seg[]): Line => (segs.length ? [{ ...segs[0], pre: true }, ...segs.slice(1)] : segs);
const framed = (segs: Seg[]): Line => (segs.length ? [{ ...segs[0], pre: true, frame: true }, ...segs.slice(1)] : segs);
const width = (segs: Seg[]) => segs.reduce((a, s) => a + s.text.length, 0);

type GridCell = { text: string; tone?: Tone };
type GridColumn = { head: string; right?: boolean };
/** A line across all columns: `left` at the start, `right` at the end (a project in pm3 ls). */
type Section = { left: Seg[]; right: Seg[] };
/** A line between two groups of rows, the columns going on through it. */
const RULE = 'rule' as const;
type GridRow = GridCell[] | Section | typeof RULE;
/** Text under the rows: lines, and parts kept to the right of the first one. */
type Foot = { lines: Seg[][]; right?: Seg[] };

const isSection = (r: GridRow): r is Section => typeof r === 'object' && !Array.isArray(r);

function footWidth(f: Foot) {
	const right = f.right ? width(f.right) : 0;
	return Math.max(0, ...f.lines.map((l, i) => width(l) + (i === 0 && right > 0 ? right + 2 : 0)));
}

/** The footer's lines in `room` columns, as grid.rs `Footer::fit` lays them out. */
function fitFoot(f: Foot, room: number): Seg[][] {
	if (f.right?.length) {
		const l = width(f.lines[0]);
		const r = width(f.right);
		if (f.lines.length === 1 && l + r + 2 <= room) return [[...f.lines[0], t(' '.repeat(room - l - r)), ...f.right]];
		const first = [...f.lines[0], ...f.right.map((s) => ({ ...s, text: `  ${s.text.trimStart()}` }))];
		return fitFoot({ lines: [first, ...f.lines.slice(1)] }, room);
	}
	const out: Seg[][] = [];
	for (const parts of f.lines) {
		let current: Seg[] = [];
		for (const s of parts) {
			if (current.length && width(current) + s.text.length > room) {
				out.push(current);
				current = [];
			}
			// A line does not start with a separator.
			const text = current.length ? s.text : s.text.trimStart().replace(/^·/, '').trimStart();
			current.push({ ...s, text });
		}
		out.push(current);
	}
	return out;
}

/**
 * A bordered table as the CLI draws it (pm3/src/utils/grid.rs): a header row
 * (unless `header` is false), rows of cells (a cell may hold several lines)
 * or sections across all columns, and, under a rule, the footer. A long
 * footer or section widens the last left-aligned column so the frame stays closed.
 */
function grid(columns: GridColumn[], rows: GridRow[], footer?: Foot | Seg[][], header = true): Line[] {
	const foot: Foot | undefined = Array.isArray(footer) ? (footer.length ? { lines: footer } : undefined) : footer;
	const widths = columns.map((c, i) =>
		Math.max(
			header ? c.head.length : 0,
			...rows.flatMap((r) => (Array.isArray(r) ? r[i].text.split('\n').map((l) => l.length) : [0]))
		)
	);
	const outer = () => widths.reduce((a, w) => a + w, 0) + 3 * widths.length + 1;
	const footOuter = Math.max(
		foot ? footWidth(foot) + 4 : 0,
		...rows.map((r) => (isSection(r) ? footWidth({ lines: [r.left], right: r.right }) + 4 : 0))
	);
	const short = footOuter - outer();
	if (short > 0) {
		const left = columns.map((c) => !c.right).lastIndexOf(true);
		widths[left < 0 ? columns.length - 1 : left] += short;
	}
	const inner = outer() - 4;
	const rule = (l: string, m: string, r: string): Line => framed([t(l + widths.map((w) => '─'.repeat(w + 2)).join(m) + r, 'dim')]);
	const across = (l: string, r: string): Line => framed([t(`${l}${'─'.repeat(inner + 2)}${r}`, 'dim')]);
	const bar = t('│', 'dim');
	const cells = (row: GridCell[]): Line[] => {
		const lines = row.map((c) => c.text.split('\n'));
		const height = Math.max(...lines.map((l) => l.length));
		return Array.from({ length: height }, (_, n) =>
			framed([
				bar,
				...row.flatMap((c, i) => {
					const text = lines[i][n] ?? '';
					const pad = t(' '.repeat(widths[i] - text.length));
					const body = t(text, c.tone);
					return [t(' '), ...(columns[i].right ? [pad, body] : [body, pad]), t(' '), bar];
				})
			])
		);
	};
	const text = (f: Foot): Line[] =>
		fitFoot(f, inner).map((segs) => framed([bar, t(' '), ...segs, t(' '.repeat(Math.max(0, inner - width(segs)))), t(' '), bar]));
	const between = (above: boolean, below: boolean): Line =>
		above && below ? rule('├', '┼', '┤') : above ? rule('├', '┴', '┤') : below ? rule('├', '┬', '┤') : across('├', '┤');

	const out: Line[] = [header || !rows.length || !isSection(rows[0]) ? rule('┌', '┬', '┐') : across('┌', '┐')];
	let above: boolean | undefined;
	if (header) {
		out.push(...cells(columns.map((c) => ({ text: c.head, tone: 'cyan' }))));
		above = true;
	}
	rows.forEach((r, i) => {
		if (r === RULE) {
			// Only between something and rows of cells, which then follow it.
			if (above !== undefined) {
				out.push(between(above, true));
				above = true;
			}
			return;
		}
		const here = !isSection(r);
		if (above !== undefined && (!above || !here || (header && i === 0))) out.push(between(above, here));
		out.push(...(isSection(r) ? text({ lines: [r.left], right: r.right }) : cells(r)));
		above = here;
	});
	const last = above ?? true;
	if (foot) {
		out.push(between(last, false), ...text(foot), across('└', '┘'));
	} else {
		out.push(last ? rule('└', '┴', '┘') : across('└', '┘'));
	}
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
const FILES = ['server.js', 'web.js', 'app.py', 'backup.sh', 'package.json', 'bin/worker', 'bin/sync'];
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
const JOB_ACTIONS = ['run', 'history', 'runs', 'cancel'];
const DB_ACTIONS = ['url', 'shell', 'rotate', 'trust', 'backup', 'backups', 'restore', 'import', 'update', 'upgrade'];

type SchemaNode = { name: string; type: string; def?: string; since?: string; doc: string; children?: SchemaNode[]; example?: string };

/** A part of pm3-common/src/schema.rs, for pm3 schema and pm3 explain in the demo. */
const SCHEMA: { infra: SchemaNode[]; daemon: SchemaNode[] } = {
	infra: [
		{ name: 'project', type: 'string', doc: "The project's name; one per file." },
		{
			name: 'process',
			type: 'string · may repeat',
			doc: 'A program kept running.',
			children: [
				{ name: 'run', type: 'string', doc: 'The command: one line, split as a shell would, or the words one by one.' },
				{ name: 'depends-on', type: 'strings', doc: 'Started after these, and stopped before them.' },
				{ name: 'uses', type: 'strings · may repeat', since: '0.8.0', doc: "Databases it connects to: DATABASE_URL (or env=) and the engine's variables are set, and it starts after they are ready." }
			]
		},
		{
			name: 'job',
			type: 'string · may repeat',
			doc: 'A command run on a schedule.',
			children: [{ name: 'schedule', type: 'string', doc: 'Cron fields, @daily and the like, or @every 15m.' }]
		},
		{
			name: 'database',
			type: 'string · may repeat',
			since: '0.8.0',
			doc: 'A database pm3 installs, runs, backs up and updates.',
			example: 'database "db" {\n    engine "postgres 18"\n    backup "0 3 * * *"\n}',
			children: [
				{ name: 'engine', type: 'string', doc: 'postgres, mysql, mariadb, valkey, mongodb or sqlite, with a version: "postgres 18".' },
				{ name: 'memory', type: 'size', def: '128M or 256M', doc: 'The memory the engine is tuned for.' },
				{ name: 'extensions', type: 'strings', doc: 'Postgres extensions from PGDG packages: "vector" "postgis".' },
				{
					name: 'update',
					type: 'string or block',
					def: '"0 4 * * 0"',
					doc: 'When minor releases are installed, or "off".',
					children: [
						{ name: 'schedule', type: 'string', doc: 'When it looks for a newer release.' },
						{ name: 'mode', type: 'auto | notify | off', doc: 'Install, only say, or nothing.' }
					]
				},
				{
					name: 'backup',
					type: 'string or block · may repeat',
					doc: 'A schedule, or a block with where copies go and how many to keep.',
					example: 'backup {\n    schedule "0 3 * * *"\n    keep { daily 7; weekly 4 }\n    to "s3://backups/shop" access-key-env="S3_KEY" secret-key-env="S3_SECRET"\n}',
					children: [
						{ name: 'schedule', type: 'string', doc: 'Cron fields or @daily.' },
						{
							name: 'keep',
							type: 'integer',
							def: '7',
							doc: 'How many to keep, or a block of daily/weekly/monthly.',
							children: [
								{ name: 'daily', type: 'integer', doc: 'One backup for each of the last N days.' },
								{ name: 'weekly', type: 'integer', doc: 'One for each of the last N weeks.' },
								{ name: 'monthly', type: 'integer', doc: 'One for each of the last N months.' }
							]
						},
						{ name: 'to', type: 'string · may repeat', doc: 'A directory, s3://, ssh:// or dsync://.' },
						{ name: 'encrypt-env', type: 'string', doc: 'A variable of ~/.pm3/.env with the key that seals each file.' }
					]
				}
			]
		}
	],
	daemon: [
		{
			name: 'notify',
			type: 'string · may repeat',
			since: '0.8.0',
			doc: 'An alert channel: telegram, slack or webhook.',
			example: 'notify "telegram" token-env="TG_TOKEN" chat="-100123"'
		},
		{
			name: 'alerts',
			type: 'block',
			since: '0.8.0',
			doc: 'Rules for every entity.',
			children: [
				{ name: 'memory', type: 'size', doc: 'Above this for a while: a notice and an alert.' },
				{ name: 'cpu', type: 'percent', doc: 'Above this share ("90%") for a while.' },
				{ name: 'restarts', type: 'integer', doc: 'More restarts than this in the window.' },
				{ name: 'disk', type: 'percent', doc: 'Its data\'s disk fuller than this ("85%").' },
				{ name: 'backup-age', type: 'duration', doc: 'No good backup for this long.' }
			]
		},
		{
			name: 'metrics',
			type: 'block',
			since: '0.8.0',
			doc: 'Metrics export: prometheus, victoria, otlp.'
		}
	]
};

/** The width the demo lays tables out for, like an 80-column terminal. */
const COLUMNS = 80;
const MAX_INSTANCES = 1024;
const KEEP_RUNS = 50;

function baseName(program: string) {
	const file = program.split('/').pop() || program;
	return file.includes('.') ? file.slice(0, file.lastIndexOf('.')) : file;
}

function interpreterFor(program: string) {
	const ext = program.includes('.') ? program.slice(program.lastIndexOf('.') + 1) : '';
	return INTERPRETERS[ext];
}

/** ui.rs `fmt_duration`. */
function uptime(ms: number) {
	const s = Math.max(0, Math.floor(ms / 1000));
	if (s < 60) return `${s}s`;
	if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`;
	if (s < 86400) return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
	return `${Math.floor(s / 86400)}d ${Math.floor((s % 86400) / 3600)}h`;
}

/** jobs.rs `took`: `850ms`, `12s`, `4m 12s`, `2h 5m`. */
function took(ms: number) {
	ms = Math.max(0, ms);
	const s = Math.floor(ms / 1000);
	if (s === 0) return `${ms}ms`;
	if (s < 60) return `${s}s`;
	if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`;
	return `${Math.floor(s / 3600)}h ${Math.floor(s / 60) % 60}m`;
}

/** ui.rs `fmt_bytes`, from MiB. */
function bytes(mib: number) {
	return mib >= 1024 ? `${(mib / 1024).toFixed(2)} GB` : `${mib.toFixed(1)} MB`;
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

/** clap's "a similar subcommand exists". */
function nearest(word: string, candidates: string[]) {
	let best: string | undefined;
	let score = Infinity;
	for (const c of candidates) {
		const s = distance(word, c);
		if (s < score) [best, score] = [c, s];
	}
	return score <= Math.max(2, Math.floor(word.length / 3)) ? best : undefined;
}

/** pm3-common `suggest::closest`: a typo or a part of the name. */
function closest(target: string, candidates: string[]) {
	const tl = target.toLowerCase();
	const limit = Math.min(3, Math.max(1, Math.floor(target.length / 3)));
	let best: [number, string] | undefined;
	for (const c of candidates) {
		const lc = c.toLowerCase();
		const d = distance(tl, lc);
		const related = lc.includes(tl) || tl.includes(lc);
		if (!(d <= limit || (related && tl.length >= 2))) continue;
		if (!best || d < best[0] || (d === best[0] && c.length < best[1].length)) best = [d, c];
	}
	return best?.[1];
}

function parseDuration(v: string): number | undefined {
	const m = /^(\d+)(ms|s|m|h|d)?$/.exec(v);
	if (!m) return undefined;
	const n = Number(m[1]);
	return n * { ms: 1, s: 1000, m: 60000, h: 3600000, d: 86400000 }[(m[2] ?? 's') as 'ms' | 's' | 'm' | 'h' | 'd'];
}

/** metrics.rs `parse_span`: `90` (seconds), `15m`, `1h30m`, `30d` or `1y` (365 days), in seconds. */
function parseSpan(text: string): number | string {
	const v = text.trim();
	if (/^\d+$/.test(v)) return Number(v);
	const y = /^(\d+)y$/.exec(v);
	if (y) return Number(y[1]) * 365 * 86400;
	// config.rs `parse_duration_ms`
	const bad = `'${text}' is not a duration; write it like 500ms, 5s, 2m, 1h or 1h30m`;
	if (/^[\d.]+$/.test(v)) return `'${text}' has no unit; write it like 5s or 500ms`;
	const parts = v.match(/[\d.]+[^\d.]*/g) ?? [];
	if (!v || parts.join('') !== v) return bad;
	let ms = 0;
	for (const part of parts) {
		const m = /^(\d+(?:\.\d+)?)(ms|s|m|h|d)$/.exec(part);
		if (!m) return bad;
		ms += Number(m[1]) * { ms: 1, s: 1000, m: 60000, h: 3600000, d: 86400000 }[m[2] as 'ms' | 's' | 'm' | 'h' | 'd'];
	}
	if (ms < 1000) return `'${text}' is less than a second`;
	return Math.floor(ms / 1000);
}

/** ui.rs `fmt_duration`: `45s`, `5m 0s`, `3h 20m`, `30d 0h`. */
function fmtSpan(s: number) {
	if (s < 60) return `${s}s`;
	if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`;
	if (s < 86400) return `${Math.floor(s / 3600)}h ${Math.floor(s / 60) % 60}m`;
	return `${Math.floor(s / 86400)}d ${Math.floor(s / 3600) % 24}h`;
}

/** watch.rs `short_duration`, in seconds: `1s`, `1m`, `12h`, `146h`. */
function shortSpan(s: number) {
	for (const [unit, size] of [['d', 86400], ['h', 3600], ['m', 60]] as const) if (s >= size && s % size === 0) return `${s / size}${unit}`;
	return `${s}s`;
}

/** The daemon's metrics tiers by default: 1 s points for 24 h, 1 min for 30 days, 15 min for 400 days. */
const TIERS = [
	{ step: 1, keep: 86400 },
	{ step: 60, keep: 30 * 86400 },
	{ step: 900, keep: 400 * 86400 }
];

/**
 * ring.rs `pick_tier` and `query`: the step a read of the last `span` seconds
 * gets for `asked` seconds a point. The coarsest tier no coarser than that
 * which reaches back far enough, else the finest that does, else the one
 * that keeps longest; then a multiple of that tier's step.
 */
function metricsStep(span: number, asked: number) {
	const reach = TIERS.filter((t) => span < t.keep);
	const fit = reach.filter((t) => t.step <= Math.max(1, asked)).pop();
	const base = (fit ?? reach[0] ?? TIERS[TIERS.length - 1]).step;
	return Math.ceil(Math.max(asked, base) / base) * base;
}

/** A fixed fraction in [0, 1) for a seed and a second: history reads the same each time. */
function jitter(seed: number, ts: number) {
	let h = Math.imul(seed ^ 0x9e3779b9, 0x85ebca6b) ^ Math.imul(ts | 0, 0xc2b2ae35);
	h = Math.imul(h ^ (h >>> 15), 0x2c1b3c6d);
	h = Math.imul(h ^ (h >>> 12), 0x297a2d39);
	return ((h ^ (h >>> 15)) >>> 0) / 4294967296;
}

/** How busy the day is at `ts` (UTC), from 0.6 at night to 1.4 at 15:00; 1 over whole days. */
function busy(ts: number, step: number) {
	if (step >= 86400) return 1;
	const mid = ts + step / 2;
	return 1 + 0.4 * Math.cos((2 * Math.PI * ((mid % 86400) - 54000)) / 86400);
}

/** config.rs `format_duration_ms`: `5s`, `1m30s`, `0s`. */
function formatDurationMs(ms: number) {
	if (ms === 0) return '0s';
	let out = '';
	let rest = ms;
	for (const [unit, size] of [['d', 86400000], ['h', 3600000], ['m', 60000], ['s', 1000]] as const) {
		if (rest >= size && (rest % size === 0 || out.length < 8)) {
			const n = Math.floor(rest / size);
			if (n > 0) {
				out += `${n}${unit}`;
				rest -= n * size;
			}
		}
	}
	if (rest > 0) out += `${rest}ms`;
	return out;
}

const KIB = 1024;
const MIB = 1024 * KIB;
const GIB = 1024 * MIB;

/** `500M`, `1.5G`, `512k`, `200MB`, `2GiB` or bytes, as max-memory takes them. */
function parseSize(v: string): number | string {
	const m = /^(\d+(?:\.\d+)?)\s*([kmgt]?)(i?b)?$/i.exec(v.trim());
	if (!m || (m[3] && !m[2] && m[3].toLowerCase() !== 'b')) return `'${v}' is not a size; write it like 500M or 1G`;
	const unit = { '': 1, k: KIB, m: MIB, g: GIB, t: 1024 * GIB }[m[2].toLowerCase() as '' | 'k' | 'm' | 'g' | 't'];
	const n = Math.round(Number(m[1]) * unit);
	if (n < MIB) return `max-memory must be between 1M and 1P, not ${formatSize(n)}`;
	return n;
}

/** Bytes the way pm3 writes them back: `500M`, `1G`. */
function formatSize(n: number) {
	for (const [unit, size] of [['G', GIB], ['M', MIB], ['K', KIB]] as const) {
		if (n >= size && n % size === 0) return `${n / size}${unit}`;
	}
	return String(n);
}

/** words.rs `quote`: a shell word, quoted only when it needs it. */
function wordQuote(w: string) {
	return w !== '' && /^[A-Za-z0-9\-_./:=,@+%]+$/.test(w) ? w : `'${w.replace(/'/g, `'"'"'`)}'`;
}

const two = (n: number) => String(n).padStart(2, '0');
const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];

/** Local time as describe prints it: `2026-12-28 03:00`. */
function localTime(ms: number) {
	const d = new Date(ms);
	return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())} ${two(d.getHours())}:${two(d.getMinutes())}`;
}

/** With seconds, as job history prints it. */
function localSeconds(ms: number) {
	return `${localTime(ms)}:${two(new Date(ms).getSeconds())}`;
}

/** `+03:00`, the local offset at `ms`. */
function zoneOffset(ms: number) {
	const off = -new Date(ms).getTimezoneOffset();
	return `${off >= 0 ? '+' : '-'}${two(Math.floor(Math.abs(off) / 60))}:${two(Math.abs(off) % 60)}`;
}

/** Local time with milliseconds and offset, as `log-timestamps` writes it. */
function isoLocal(ms: number) {
	const d = new Date(ms);
	return `${localTime(ms).replace(' ', 'T')}:${two(d.getSeconds())}.${String(d.getMilliseconds()).padStart(3, '0')}${zoneOffset(ms)}`;
}

/** The server's time zone as job history names it. */
function zoneName() {
	try {
		return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
	} catch {
		return 'UTC';
	}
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

/** The next run of a valid schedule, in ms. */
function nextRun(cron: string): number | undefined {
	const parsed = parseCron(cron);
	return typeof parsed === 'string' ? undefined : cronRuns(parsed, Date.now(), 1)[0];
}

/** The next runs as init.rs `next_runs` writes them: `Mon 2026-12-28 03:00`. */
function nextRuns(cron: string, count: number): string[] {
	const parsed = parseCron(cron);
	if (typeof parsed === 'string') return [];
	return cronRuns(parsed, Date.now(), count).map((ms) => `${DAYS[new Date(ms).getDay()]} ${localTime(ms)}`);
}

const report = (message: string, details: [string, string][] = [], hints: string[] = []): Report => ({
	message,
	details,
	hints
});

const SAMPLE_LOGS: LogLine[] = [
	{ text: 'listening on 0.0.0.0:8080', err: false },
	{ text: 'GET /health 200 1.2ms', err: false },
	{ text: 'error: redis 10.0.0.5:6379 refused the connection, retrying', err: true },
	{ text: 'connected to postgres', err: false },
	{ text: 'warn: slow query (412 ms): SELECT * FROM users', err: true },
	{ text: 'GET /api/users 200 8.4ms', err: false },
	{ text: 'job email.send done in 41ms', err: false }
];

/** What a job's script prints in the demo. */
const BACKUP_OUTPUT = ['dumping postgres shop to /srv/backups/shop.sql.gz', 'written 412 MB, uploading', 'uploaded to s3://backups/shop'];

/** Defaults of every setting (format.rs `default_of`). */
function defaults(kind: Kind) {
	return {
		active: true,
		instances: 1,
		autorestart: kind !== 'job',
		maxRestarts: 15,
		minUptimeMs: 1000,
		delayMs: 0,
		killTimeoutMs: 5000,
		stopExitCodes: [] as number[],
		maxSize: 10,
		logTimestamps: false
	};
}

/** format.rs `health_value`: the check, with what differs from the defaults (all of them with `full`). */
function healthValue(spec: string, full: boolean) {
	if (!full) return quote(spec);
	const parts = [
		'interval "10s"',
		'timeout "3s"',
		'retries 3',
		'passes 1',
		'start-period "30s"',
		'start-interval "1s"',
		'method "GET"',
		'expect-status "200-299"',
		'body-regex #null',
		'max-response #null',
		'on-unhealthy "restart"'
	];
	return `${quote(spec)} { ${parts.join('; ')} }`;
}

/** format.rs `lines`: every setting as the saved state writes it; pm3 up compares these. */
function settingLines(c: Conf, full = true): [string, string][] {
	const dur = (ms: number) => quote(formatDurationMs(ms));
	const orNull = <T>(v: T | undefined, f: (v: T) => string) => (v === undefined ? '#null' : f(v));
	const run = c.args.length ? [quote(c.exec), ...c.args.map(quote)] : [quote(wordQuote(c.exec))];
	const out: [string, string][] = [
		['run', run.join(' ')],
		['cwd', quote(c.cwd)],
		['active', `#${c.active}`]
	];
	if (c.kind === 'job') {
		out.push(
			['schedule', quote(c.schedule ?? '')],
			['timezone', '#null'],
			['timeout', '#null'],
			['retries', '0'],
			['retry-delay', dur(0)],
			['concurrency', quote('forbid')],
			['catch-up', '#false'],
			['keep-runs', String(KEEP_RUNS)]
		);
	} else {
		if (c.kind === 'cluster') out.push(['instances', String(c.instances)]);
		out.push(
			['port', orNull(c.port, String)],
			['health', orNull(c.health, (h) => healthValue(h, full))],
			['restart', quote(c.autorestart ? 'always' : 'never')],
			['max-restarts', String(c.maxRestarts)],
			['min-uptime', dur(c.minUptimeMs)],
			['restart-delay', dur(c.delayMs)],
			['cron', orNull(c.cron, quote)]
		);
	}
	out.push(
		['kill-timeout', dur(c.killTimeoutMs)],
		['stop-exit-codes', c.stopExitCodes.length ? c.stopExitCodes.join(' ') : '#null'],
		['max-memory', orNull(c.maxMemory, (b) => quote(formatSize(b)))],
		['max-log-size', quote(`${c.maxSize}M`)],
		['log-timestamps', `#${c.logTimestamps}`],
		['log-dir', orNull(c.logDir, quote)],
		['env-file', orNull(c.envFile, quote)],
		['depends-on', '#null'],
		['project', orNull(c.project, quote)],
		['infra-file', orNull(c.infraFile, quote)]
	);
	return out;
}

/** format.rs `project_block`: one block with what differs from the defaults (everything with `full`). */
function projectBlock(c: Conf, full: boolean): string[] {
	const empty: Conf = { ...defaults(c.kind), kind: c.kind, name: '', exec: '', args: [], cwd: '', ...(c.kind === 'job' ? { schedule: '' } : {}) };
	const base = new Map(settingLines(empty, false));
	const out = [`${c.kind} ${quote(c.name)} {`, `    run ${quote([c.exec, ...c.args].map(wordQuote).join(' '))}`];
	for (const [key, value] of settingLines(c, full)) {
		if (key === 'run' || key === 'project' || key === 'infra-file') continue;
		if (key === 'cwd' && (c.cwd === '' || c.cwd === '.')) continue;
		if (key !== 'schedule' && !full && base.get(key) === value) continue;
		out.push(`    ${key} ${value}`);
	}
	out.push('}');
	return out;
}

/** infra.rs `render_with`. */
function renderProject(project: string, confs: Conf[], full: boolean): string[] {
	const out = [
		'// Start or update this project with: pm3 up',
		'// Settings left out take their defaults; pm3 check --effective shows them all.',
		`project ${quote(project)}`
	];
	for (const c of confs) out.push('', ...projectBlock(c, full));
	return out;
}

type Step = 'create' | 'restart' | 'start' | 'stop' | 'remove' | 'replace' | 'record';
type Change = 'create' | 'update' | 'unchanged' | 'remove' | 'orphan';
type PlanEntry = {
	name: string;
	id?: number;
	kind: Kind;
	change: Change;
	restart: boolean;
	settings: { setting: string; from: string; to: string }[];
	env: { added: string[]; changed: string[]; removed: string[] };
	envFile?: string;
	envKeys: string[];
	note?: string;
	step?: Step;
	existing: Proc[];
	conf?: Conf;
	vars?: Record<string, string>;
};

export class Pm3Sim {
	procs: Proc[] = [];
	saved: Saved[] | null = null;
	/** The demo's infra.pm3.kdl and the env files next to it. */
	file: ProjectFile = { ...DEMO_PROJECT, defs: [...DEMO_PROJECT.defs], text: [...DEMO_PROJECT.text] };
	envFiles: Record<string, Record<string, string>> = { ...DEMO_ENV_FILES };
	/** Instances of clusters as their project files say, for `pm3 scale` against the file. */
	manifest: Record<string, Record<string, number>> = {};
	nextId = 1;
	nextPid = 41820;
	user = 'deploy';
	home = '/home/deploy';
	cwd = '/home/deploy/app';
	/** `--json` was given for the command being run. */
	private json = false;

	constructor(seed = true) {
		if (seed) this.seed();
	}

	private get infraPath() {
		return `${this.cwd}/${INFRA_FILE}`;
	}

	/**
	 * Project shop has been up for three hours, from the file as it was before
	 * someone added `max-memory "500M"` to api (so `pm3 up --dry-run` has a
	 * change to show). worker was started by hand and crashed once.
	 */
	private seed() {
		const ago = 3 * 3600 * 1000;
		const project = { project: 'shop', infraFile: this.infraPath };
		const env = { ...this.baseEnv(), ...this.envFiles['.env'] };
		const api = this.spawn({
			...project,
			kind: 'process',
			name: 'api',
			exec: '/usr/bin/node',
			args: ['server.js'],
			cron: '0 3 * * *',
			envFile: `${this.cwd}/.env`,
			env
		})[0];
		// node server.js with two children of its own.
		Object.assign(api, { tree: 3, rootShare: 0.3, mem: 118.6 });
		const web = this.spawn({
			...project,
			kind: 'cluster',
			name: 'web',
			exec: '/usr/bin/node',
			args: ['web.js'],
			instances: 4,
			port: 3000,
			health: 'http://127.0.0.1:{port}/health'
		});
		const backup = this.spawn({ ...project, kind: 'job', name: 'backup', exec: `${this.cwd}/backup.sh`, args: [], schedule: '0 3 * * *' })[0];
		this.manifest.shop = { web: 4 };
		const worker = this.spawn({ kind: 'process', name: 'worker', exec: `${this.cwd}/bin/worker`, args: ['--queue', 'emails'] })[0];
		for (const p of this.procs) {
			p.startedAt -= ago + p.id * 60000;
			// Their metrics go back past the 400 days pm3 keeps.
			p.historyFrom = Date.now() - 500 * 86400000;
			p.logs.forEach((l, i) => (l.at = p.startedAt + i * 41000));
		}
		// One instance of web and the worker crashed once and were started again.
		const crash = Date.now() - 41 * 60000 - 12000;
		for (const p of [web[1], worker]) {
			Object.assign(p, { restarts: 1, lastExit: '1', lastRestart: { reason: 'exited with code 1', at: crash } });
			p.logs.push({ text: '[pm3] restarted: exited with code 1', err: false, at: crash });
		}
		web[1].startedAt = crash;
		// The backup ran the last two nights at 03:00.
		const night = new Date();
		night.setHours(3, 0, 0, 0);
		if (night.getTime() > Date.now()) night.setDate(night.getDate() - 1);
		backup.runs = [];
		backup.logs = [];
		for (const [i, length] of [258000, 252000].entries()) {
			const start = night.getTime() - (1 - i) * 86400000;
			this.recordRun(backup, { n: i + 1, trigger: 'schedule', start, result: 'running' });
			this.finishRun(backup, backup.runs[i], start + length, 'succeeded', 0);
		}
		backup.running = false;
		this.saved = this.procs.map((p) => this.snapshot(p));
	}

	/** Every copy of a new entity: one, or `instances` for a cluster. */
	private spawn(o: Partial<Proc> & { kind: Kind; name: string; exec: string; args: string[] }, id = this.nextId): Proc[] {
		this.nextId = Math.max(this.nextId, id + 1);
		const d = defaults(o.kind);
		const n = o.kind === 'cluster' ? (o.instances ?? 1) : 1;
		const out: Proc[] = [];
		for (let k = 0; k < n; k++) out.push(this.copy(o, id, o.kind === 'cluster' ? k : undefined, d));
		this.procs.push(...out);
		this.sort();
		return out;
	}

	private copy(o: Partial<Proc> & { kind: Kind; name: string; exec: string; args: string[] }, id: number, instance: number | undefined, d = defaults(o.kind)): Proc {
		const active = o.active ?? d.active;
		const running = o.kind !== 'job' && (o.running ?? active);
		const port = o.port !== undefined && instance !== undefined ? o.port : o.port;
		const p: Proc = {
			...d,
			...o,
			id,
			instance,
			port,
			instances: o.instances ?? d.instances,
			cwd: o.cwd ?? this.cwd,
			env: { ...(o.env ?? this.baseEnv()) },
			stopExitCodes: [...(o.stopExitCodes ?? d.stopExitCodes)],
			active,
			running,
			pid: running ? (this.nextPid += 3 + Math.floor(Math.random() * 9)) : 0,
			startedAt: Date.now(),
			cpu: running ? Math.round(Math.random() * 25) / 10 : 0,
			mem: o.mem ?? 30 + Math.round(Math.random() * 300) / 10,
			tree: 1,
			rootShare: 1,
			restarts: 0,
			logs: [],
			...(o.kind === 'job' ? { runs: o.runs ?? [] } : {})
		};
		delete (p as Partial<Proc>).lastRestart;
		delete (p as Partial<Proc>).lastExit;
		if (o.kind !== 'job') p.logs = this.sampleLogs(p);
		return p;
	}

	private sampleLogs(p: Proc): LogLine[] {
		const port = p.port !== undefined ? p.port + (p.instance ?? 0) : undefined;
		const lines = port !== undefined ? [{ text: `listening on 0.0.0.0:${port}`, err: false }, SAMPLE_LOGS[1]] : SAMPLE_LOGS.slice(0, 3 + (p.name.length % 4));
		return lines.map((l, i) => ({ ...l, at: Date.now() - (6 - i) * 1000 }));
	}

	private sort() {
		this.procs.sort((a, b) => a.id - b.id || (a.instance ?? 0) - (b.instance ?? 0));
	}

	/** What a new .env file holds before the variables of the process. */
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

	// ── Copies, entities, targets ──────────────────────────────────

	/** `web:2` for an instance, `api` otherwise. */
	private display(p: Proc) {
		return p.instance === undefined ? p.name : `${p.name}:${p.instance}`;
	}

	private idLabel(p: Proc) {
		return p.instance === undefined ? String(p.id) : `${p.id}:${p.instance}`;
	}

	/** Copies grouped by entity, in list order. */
	private entities(list = this.procs): Proc[][] {
		const out: Proc[][] = [];
		for (const p of list) {
			const e = out.find((e) => e[0].id === p.id);
			if (e) e.push(p);
			else out.push([p]);
		}
		for (const e of out) e.sort((a, b) => (a.instance ?? 0) - (b.instance ?? 0));
		return out;
	}

	/** runner.rs `find`: `@project`, `project/name`, `name:k`, `ID:k`, an id or a name. */
	private find(target: string): Proc[] {
		if (target.startsWith('@')) return this.procs.filter((p) => p.project === target.slice(1));
		let entity = target;
		let instance: number | undefined;
		const m = /^(.*):(\d+)$/.exec(target);
		if (m) [entity, instance] = [m[1], Number(m[2])];
		const slash = entity.indexOf('/');
		const project = slash >= 0 ? entity.slice(0, slash) : undefined;
		const name = slash >= 0 ? entity.slice(slash + 1) : entity;
		const id = project === undefined && /^\d+$/.test(name) ? Number(name) : undefined;
		const byId = id !== undefined && this.procs.some((p) => p.id === id);
		return this.procs.filter(
			(p) =>
				(byId ? p.id === id : p.name === name) &&
				(instance === undefined || p.instance === instance) &&
				(project === undefined || p.project === project)
		);
	}

	private projects() {
		return [...new Set(this.procs.flatMap((p) => (p.project ? [p.project] : [])))];
	}

	/** runner.rs `not_found`: why a target matched nothing. */
	private notFound(target: string): Report {
		if (target.startsWith('@')) {
			const name = target.slice(1);
			const projects = this.projects();
			const r = report(
				`no project named '${name}'`,
				[['projects', projects.length ? projects.join(', ') : 'none yet']],
				projects.length ? [] : ['start one where its infra.pm3.kdl is: pm3 up']
			);
			const near = closest(name, projects);
			if (near) r.hints.push(`did you mean '@${near}'?`);
			return r;
		}
		const m = /^(.*):(\d+)$/.exec(target);
		if (m) {
			const copies = this.find(m[1]);
			const first = copies[0];
			if (first) {
				const k = Number(m[2]);
				return first.instance === undefined
					? report(`${first.name} is a ${first.kind}, not a cluster: it has no instance ${k}`, [], [`name it without :${k}: ${first.name}`])
					: report(
							`${first.name} has no instance ${k}`,
							[['instances', `${first.name}:0 to ${first.name}:${copies.length - 1}`]],
							[`more instances: pm3 scale ${first.name} ${k + 1}`]
						);
			}
		}
		const r = report(/^\d+$/.test(target) ? `no process with id ${target}` : `no process named '${target}'`);
		if (!this.procs.length) {
			r.details.push(['processes', 'none: this daemon manages no processes yet']);
			r.hints.push('start one: pm3 start ./server.js --name api, or a project: pm3 up', 'or bring back the saved list: pm3 revive');
			return r;
		}
		r.details.push(['processes', this.entities().map((e) => `${e[0].name} (${e[0].id})`).join(', ')]);
		const near = closest(target.split('/').pop() ?? target, [...new Set(this.procs.map((p) => p.name))]);
		if (near) r.hints.push(`did you mean '${near}'?`);
		r.hints.push('names and ids are listed by: pm3 ls');
		return r;
	}

	/** The copies of every word (or `all`), and an outcome for each word that matches nothing. */
	private resolve(words: string[]): { procs: Proc[]; missing: Outcome[] } {
		if (!words.length || words.includes('all')) return { procs: [...this.procs], missing: [] };
		const procs: Proc[] = [];
		const missing: Outcome[] = [];
		for (const w of words) {
			const hits = this.find(w);
			if (!hits.length) missing.push({ target: w, ms: 0, error: this.notFound(w) });
			for (const p of hits) if (!procs.includes(p)) procs.push(p);
		}
		return { procs, missing };
	}

	private outcome(p: Proc, ms = 0, note?: string): Outcome {
		return { target: this.display(p), id: p.id, name: this.display(p), ms, ...(note ? { note } : {}) };
	}

	/** Every restart has a reason: in describe, and as a line in the stdout log. */
	private recordRestart(p: Proc, reason: string) {
		const at = Date.now();
		p.lastRestart = { reason, at };
		p.logs.push({ text: `[pm3] restarted: ${reason}`, err: false, at });
	}

	private launch(p: Proc) {
		p.running = p.kind !== 'job';
		p.pid = p.running ? (this.nextPid += 5) : 0;
		p.startedAt = Date.now();
		if (p.running) p.cpu = Math.round(Math.random() * 25) / 10;
	}

	// ── Jobs ───────────────────────────────────────────────────────

	private runHeader(r: Run) {
		return `[pm3] ── run #${r.n} · ${localSeconds(r.start)} ${zoneOffset(r.start)} · ${r.trigger} ──`;
	}

	/** A new run: blank lines, its header and the first output, as the daemon logs it. */
	private recordRun(p: Proc, r: Run) {
		p.runs = [...(p.runs ?? []), r].slice(-KEEP_RUNS);
		p.logs.push(...Array.from({ length: 4 }, () => ({ text: '', err: false, at: r.start })));
		p.logs.push({ text: this.runHeader(r), err: false, at: r.start });
		p.logs.push({ text: BACKUP_OUTPUT[0], err: false, at: r.start + 1000 });
		Object.assign(p, { running: true, pid: (this.nextPid += 5), startedAt: r.start, cpu: 21.4, mem: 64 });
	}

	private finishRun(p: Proc, r: Run, end: number, result: RunResult, code?: number, signal?: number) {
		Object.assign(r, { end, result, code, signal });
		delete r.until;
		if (result === 'succeeded') BACKUP_OUTPUT.slice(1).forEach((text, i) => p.logs.push({ text, err: false, at: end - 1000 + i }));
		const how = signal !== undefined ? ` · signal ${signal}` : code !== undefined ? ` · exit ${code}` : '';
		p.logs.push({ text: `[pm3] ── run #${r.n} ${result} · ${took(end - r.start)}${how} ──`, err: false, at: end });
		p.running = false;
	}

	/** Runs that ended since the last command. */
	private settle() {
		for (const p of this.procs) {
			const r = p.runs?.at(-1);
			if (r?.result === 'running' && r.until !== undefined && r.until <= Date.now()) this.finishRun(p, r, r.until, 'succeeded', 0);
		}
	}

	private cancelRun(p: Proc): number {
		const r = p.runs?.find((r) => r.result === 'running');
		if (!r) return 0;
		this.finishRun(p, r, Date.now(), 'cancelled', undefined, 15);
		return 1;
	}

	private jobNext(p: Proc) {
		return p.active && p.schedule ? nextRun(p.schedule) : undefined;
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

	/** batch.rs `render`: one line per outcome, and the error block under a failed one. */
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

	// ── Running a line ─────────────────────────────────────────────

	/** Run one line. Returns output lines, or 'clear'. */
	run(input: string): Line[] | 'clear' {
		const words = splitWords(input.trim());
		if (words.length === 0) return [];
		const [bin, ...all] = words;
		this.json = false;
		this.settle();

		if (bin === 'clear' || bin === 'cls') return 'clear';
		if (bin === 'help' || bin === '?') return this.help();
		if (bin === 'pwd') return [line(this.cwd)];
		if (bin === 'whoami') return [line(this.user)];
		if (bin === 'ls') {
			return [line(t('server.js', 'bold'), '  web.js  app.py  ', t('backup.sh', 'ok'), '  ', t('bin/', 'cyan'), `  package.json  ${INFRA_FILE}`)];
		}
		if (bin === 'cat') return this.cat(all);
		if (bin === 'reset') {
			Object.assign(this, new Pm3Sim());
			return [line(t('Demo state reset: project shop (api, web ×4, backup) and worker.', 'dim'))];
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

		if (rest[0] === '--version' || rest[0] === '-V') return [line('pm3 0.8.3')];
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
			// `pm3 scale web -1`: the count may start with a minus.
			if (w.startsWith('-') && w !== '-' && !(spec.name === 'scale' && /^-\d+$/.test(w))) {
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

	private missingArgs(spec: CommandSpec, names: string[]): Line[] {
		return [
			line(t('error:', 'err'), ' the following required arguments were not provided:'),
			...names.map((n) => line(t(`  <${n}>`, 'ok'))),
			line(''),
			line(t('Usage:', 'bold'), ` ${this.usageLine(spec)}`),
			line(''),
			line("For more information, try '--help'.")
		];
	}

	private conflict(a: string, b: string): Line[] {
		return [line(t('error:', 'err'), ` the argument '${a}' cannot be used with '${b}'`), line(''), line("For more information, try '--help'.")];
	}

	private exec(spec: CommandSpec, args: string[], opts: Record<string, string | true>): Line[] {
		switch (spec.name) {
			case 'ping':
				return this.json ? [line('{"ok":true,"reply":"pong"}')] : [line(t('√', 'ok'), ' daemon answers: pong')];
			case 'list': {
				const flags = ['--compact', '--flat', '--projects'].filter((f) => opts[f]);
				if (flags.length > 1) return this.conflict(flags[0], flags[1]);
				return this.list(args, opts);
			}
			case 'describe':
				if (args.length !== 1) return args.length ? this.unexpected(spec, args[1]) : this.missingArgs(spec, ['PROGRAM']);
				return this.describe(args[0]);
			case 'stop':
			case 'restart':
			case 'delete':
			case 'flush':
			case 'reset':
				return this.targets(spec.name, args, opts['--yes'] === true);
			case 'reload':
				return this.reload(args);
			case 'scale':
				if (args.length < 2) return this.missingArgs(spec, ['TARGET', 'COUNT'].slice(args.length));
				if (args.length > 2) return this.unexpected(spec, args[2]);
				return this.scale(args[0], args[1]);
			case 'up':
				return this.up(args, opts);
			case 'down':
				if (args.length && typeof opts['--file'] === 'string') return this.conflict('--file <FILE>', '[PROJECT]');
				return this.down(args[0], opts);
			case 'job':
				return this.job(spec, args);
			case 'init':
				return this.init(args[0], opts['--add'] === true, opts['--yes'] === true);
			case 'logs':
				if (opts['--run'] !== undefined) {
					const other = ['--since', '--grep'].find((f) => opts[f] !== undefined);
					if (other) return this.conflict('--run <RUN>', `${other} <${other === '--grep' ? 'TEXT' : 'DURATION'}>`);
					return this.runLogs(args, String(opts['--run']), opts['--raw'] === true);
				}
				return this.logs(args, opts);
			case 'metrics':
				if (opts['--server'] && args.length) return this.conflict('--server', '[PROGRAM]');
				if (!opts['--server'] && args.length !== 1) return args.length ? this.unexpected(spec, args[1]) : this.missingArgs(spec, ['PROGRAM']);
				return this.metrics(args[0], opts);
			case 'save':
				return this.save();
			case 'revive':
				return this.revive();
			case 'check':
				return opts['--effective'] ? this.effective(args) : this.check(args);
			case 'export':
				return this.export(args, opts);
			case 'import':
				return this.import(opts);
			case 'completions':
				return this.completions(args);
			case 'update':
				return this.update(args, opts);
			case 'db':
				return this.db(args);
			case 'engines':
				return this.engines(args);
			case 'notify':
				if (args[0] !== 'test') return this.missingArgs(spec, ['ACTION']);
				return this.error(
					report('no alert channel is set', [], [
						'add one to ~/.pm3/pm3.kdl: notify "telegram" token-env="TG_TOKEN" chat="-100123"',
						'put the secret in ~/.pm3/.env, then restart the daemon: sudo systemctl restart pm3-$USER'
					])
				);
			case 'schema':
				return this.schema();
			case 'explain':
				if (args.length !== 1) return args.length ? this.unexpected(spec, args[1]) : this.missingArgs(spec, ['PATH']);
				return this.explainPath(args[0]);
			case 'monit':
				return [
					line(t('pm3 monit opens a full-screen view: a server row (CPU, memory and disks of the machine),', 'dim')),
					line(t('the project tree, CPU and memory charts with average and peak, logs.', 'dim')),
					line(t('t (or 1–5) switches the charts: live, 1h, 24h, 30d, 1y.', 'dim')),
					line(t('It needs a real terminal — see ', 'dim'), t('/docs/monitoring/monit/', 'brand'))
				];
		}
		return [];
	}

	/** db.rs: the demo project has no database block, so every DB is unknown. */
	private db(args: string[]): Line[] {
		const [action, target] = args;
		if (!action || !DB_ACTIONS.includes(action)) {
			const near = action ? nearest(action, DB_ACTIONS) : undefined;
			return [
				line(t('error:', 'err'), action ? ` unrecognized subcommand '${action}'` : " 'pm3 db' requires a subcommand but one was not provided"),
				...(near ? [line(''), line(`  tip: a similar subcommand exists: '`, t(near, 'ok'), `'`)] : []),
				...(action ? [] : [line(`  [subcommands: ${DB_ACTIONS.join(', ')}, help]`)]),
				line(''),
				line(t('Usage:', 'bold'), ' pm3 db [OPTIONS] <COMMAND>'),
				line(''),
				line("For more information, try '--help'.")
			];
		}
		if (!target) {
			return [
				line(t('error:', 'err'), ' the following required arguments were not provided:'),
				line(t('  <DB>', 'ok')),
				line(''),
				line(t('Usage:', 'bold'), ` pm3 db ${action} [OPTIONS] <DB>`),
				line(''),
				line("For more information, try '--help'.")
			];
		}
		const found = this.find(target)[0];
		if (found) {
			return this.error(report(`${found.name} is a ${found.kind}, not a database`, [], ['pm3 db works on a database block of infra.pm3.kdl']));
		}
		return this.error(
			report(`no database '${target}'`, [], [
				`add one to ${INFRA_FILE}: database "${target}" { engine "postgres 18" }, then pm3 up`,
				'the demo has no server to install an engine on; see /docs/databases/databases/'
			])
		);
	}

	private engines(args: string[]): Line[] {
		const action = args[0];
		if (action === 'ls') {
			if (this.json) return [line(JSON.stringify({ builds: [], platform: 'debian-13-x86_64' }))];
			return [line('no engine builds yet (platform debian-13-x86_64)'), line(t('hint:', 'dim'), ' a database in infra.pm3.kdl gets its engine at pm3 up')];
		}
		if (action === 'gc') return [line(t('√', 'ok'), ' every build is in use; nothing removed')];
		if (action === 'repair') return [line(t('√', 'ok'), ' every build is as it was installed')];
		return [
			line(t('error:', 'err'), action ? ` unrecognized subcommand '${action}'` : " 'pm3 engines' requires a subcommand but one was not provided"),
			line('  [subcommands: ls, gc, repair, help]'),
			line(''),
			line(t('Usage:', 'bold'), ' pm3 engines [OPTIONS] <COMMAND>'),
			line(''),
			line("For more information, try '--help'.")
		];
	}

	/** schema.rs, the part the demo knows. */
	private schema(): Line[] {
		if (this.json) return [line(JSON.stringify(SCHEMA))];
		const out: Line[] = [];
		const walk = (prefix: string, nodes: SchemaNode[], depth: number) => {
			for (const n of nodes) {
				out.push(this.schemaHead(n, '  '.repeat(depth), depth === 0 ? prefix + n.name : n.name));
				out.push(line('  '.repeat(depth + 1), n.doc));
				if (n.children) walk(prefix, n.children, depth + 1);
			}
		};
		out.push(line(t('infra.pm3.kdl', 'bold')));
		walk('', SCHEMA.infra, 1);
		out.push(line(t('pm3.kdl', 'bold')));
		walk('', SCHEMA.daemon, 1);
		out.push(line(t('The demo shows a part; pm3 schema on a server lists every setting.', 'dim')));
		return out;
	}

	private schemaHead(n: SchemaNode, indent: string, label: string): Line {
		const meta = [n.type, n.def ? `default ${n.def}` : '', n.since ? `since ${n.since}` : ''].filter(Boolean).join(' · ');
		return line(indent, t(label, 'brand'), '  ', t(meta, 'dim'));
	}

	private explainPath(path: string): Line[] {
		const daemon = path.startsWith('pm3.kdl.') || path.startsWith('daemon.');
		const words = (daemon ? path.replace(/^(pm3\.kdl|daemon)\./, '') : path).split('.');
		let nodes = daemon ? SCHEMA.daemon : SCHEMA.infra;
		let node: SchemaNode | undefined;
		for (const w of words) {
			node = nodes.find((n) => n.name === w);
			if (!node) {
				const near = nearest(w, nodes.map((n) => n.name));
				const file = daemon ? 'pm3.kdl' : 'infra.pm3.kdl';
				return this.error(
					report(`pm3 explain ${path}`, [['because', `${file} has no '${w}'${near ? ` (did you mean '${near}'?)` : ''}; it takes: ${nodes.map((n) => n.name).join(', ')}`]], [
						'the whole list: pm3 schema'
					])
				);
			}
			nodes = node.children ?? [];
		}
		if (!node) return [];
		if (this.json) return [line(JSON.stringify(node))];
		const out: Line[] = [this.schemaHead(node, '', path), line('  ', node.doc)];
		if (node.children?.length) {
			const w = Math.max(...node.children.map((c) => c.name.length));
			out.push(line('  takes:'));
			for (const c of node.children) out.push(line('    ', t(c.name.padEnd(w), 'brand'), '  ', c.doc));
		}
		if (node.example) {
			out.push(line('  example:'));
			for (const l of node.example.split('\n')) out.push(pre([t(`    ${l}`, 'cyan')]));
		}
		return out;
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
		const { procs, missing } = this.resolve(args);
		const results: Outcome[] = [];
		for (const p of procs) {
			const o = this.outcome(p);
			if (action === 'stop') {
				// A pending automatic restart or a scheduled job counts as running.
				const was = p.running || p.active;
				if (p.kind === 'job') this.cancelRun(p);
				if (p.running) o.ms = between(180, 460);
				else if (!was) o.note = 'was not running';
				p.running = false;
				p.active = false;
			} else if (action === 'restart') {
				o.ms = p.running ? between(300, 650) : between(6, 14);
				if (p.running && p.kind !== 'job') this.recordRestart(p, 'pm3 restart');
				p.active = true;
				this.launch(p);
			} else if (action === 'reset') {
				p.restarts = 0;
			} else if (action === 'delete') {
				// An instance alone is not deleted: the cluster would come back with it.
				const whole = p.instance === undefined || args.every((a) => !/:\d+$/.test(a));
				if (!whole) {
					o.error = report(`${this.display(p)} is one instance of a cluster`, [], [
						`fewer instances: pm3 scale ${p.name} -1`,
						`the whole cluster: pm3 delete ${p.name}`
					]);
					results.push(o);
					continue;
				}
				if (p.running) o.ms = between(180, 460);
				this.procs = this.procs.filter((x) => x !== p);
			} else {
				p.logs = [];
			}
			results.push(o);
		}
		return this.batch(done, [...results, ...missing]);
	}

	/** projects.rs `reload`: one copy at a time, each after the one before is ready. */
	private reload(args: string[]): Line[] {
		if (!args.length) {
			return this.error(
				report('reload needs a process', [['usage', 'pm3 reload NAME|ID|@PROJECT ... | all']], ['see the names with: pm3 ls'])
			);
		}
		const { procs, missing } = this.resolve(args);
		const results: Outcome[] = [];
		for (const p of procs) {
			if (p.kind === 'job') {
				results.push(this.outcome(p, 0, 'a job: nothing runs to reload'));
				continue;
			}
			if (p.running) this.recordRestart(p, 'pm3 reload');
			p.active = true;
			this.launch(p);
			results.push(this.outcome(p, between(400, 900), 'restarted; ready'));
		}
		return this.batch('reloaded', [...results, ...missing]);
	}

	/** projects.rs `scale`: `6`, `+2` or `-1` instances. */
	private scale(target: string, count: string): Line[] {
		const copies = this.find(target);
		const first = copies[0];
		if (!first) return this.error(this.notFound(target));
		if (first.kind !== 'cluster') {
			return this.error(
				report(`${first.name} is a ${first.kind}, not a cluster`, [], [
					`in its project file write: cluster "${first.name}" { instances 2 ... }, then pm3 up`
				])
			);
		}
		const all = this.procs.filter((p) => p.id === first.id);
		const current = all.length;
		const bad = `'${count}' is not a number of instances; write 6, +2 or -1`;
		const m = /^([+-]?)(\d+)$/.exec(count);
		if (!m) return this.error(report(bad));
		const d = Number(m[2]);
		if (m[1] === '-' && d > current) return this.error(report(`it has ${current} instances; it cannot lose ${d}`));
		const n = m[1] === '+' ? current + d : m[1] === '-' ? current - d : d;
		if (n === 0) return this.error(report('a cluster keeps at least one instance; stop it instead: pm3 stop NAME'));
		if (n > MAX_INSTANCES) return this.error(report(`at most ${MAX_INSTANCES} instances`));
		for (const p of all) p.instances = n;
		const results: Outcome[] = [];
		for (let k = current; k < n; k++) {
			const p = this.copy({ ...first, running: undefined }, first.id, k);
			p.port = first.port;
			this.procs.push(p);
			results.push(this.outcome(p, first.active ? between(5, 15) : 0, first.active ? 'added and started' : 'added; not started (the cluster is stopped)'));
		}
		for (const p of all.filter((p) => (p.instance ?? 0) >= n).reverse()) {
			results.push(this.outcome(p, p.running ? between(180, 460) : 0, 'stopped and removed'));
			this.procs = this.procs.filter((x) => x !== p);
		}
		this.sort();
		this.saved = [...(this.saved ?? []).filter((s) => s.id !== first.id), ...this.procs.filter((p) => p.id === first.id).map((p) => this.snapshot(p))];
		return this.batch(`scaled to ${n}`, results);
	}

	/** projects.rs `down`: the project's copies stop (dependents first); --delete forgets them. */
	private down(project: string | undefined, opts: Record<string, string | true>): Line[] {
		let name = project?.replace(/^@+/, '');
		if (name === undefined) {
			const file = typeof opts['--file'] === 'string' ? opts['--file'] : INFRA_FILE;
			if (this.inProject(file) !== INFRA_FILE) {
				return this.error(
					report(
						`cannot read ${file}`,
						[['cause', 'No such file or directory (os error 2)']],
						[
							'run pm3 up where the file is, or name it: pm3 up path/to/infra.pm3.kdl',
							'write one from what runs now: pm3 export  (from PM2: pm3 import --to infra.pm3.kdl)',
							'or name the project: pm3 down NAME (pm3 ls --projects lists them)'
						]
					)
				);
			}
			name = this.file.project;
		}
		const copies = this.procs.filter((p) => p.project === name);
		if (!copies.length) return this.error(this.notFound(`@${name}`));
		const del = opts['--delete'] === true;
		const results: Outcome[] = [];
		for (const p of copies) {
			const was = p.running;
			if (p.kind === 'job') this.cancelRun(p);
			p.active = false;
			p.running = false;
			results.push(this.outcome(p, was ? between(180, 460) : 0, was ? 'stopped' : 'was not running'));
		}
		if (del) {
			this.procs = this.procs.filter((p) => p.project !== name);
			delete this.manifest[name];
			this.saved = (this.saved ?? []).filter((s) => s.project !== name);
		} else {
			// The stop is kept: a reboot leaves the project down.
			const ids = new Set(copies.map((p) => p.id));
			this.saved = [...(this.saved ?? []).filter((s) => !ids.has(s.id)), ...copies.map((p) => this.snapshot(p))];
		}
		return this.batch(del ? 'deleted' : 'stopped', results);
	}

	/** `pm3 job run|history|cancel NAME`. */
	private job(spec: CommandSpec, args: string[]): Line[] {
		const [action, target, extra] = args;
		if (!action) {
			return [
				line(t('error:', 'err'), " 'pm3 job' requires a subcommand but one was not provided"),
				line('  [subcommands: run, history, cancel, help]'),
				line(''),
				line(t('Usage:', 'bold'), ' pm3 job [OPTIONS] <COMMAND>'),
				line(''),
				line("For more information, try '--help'.")
			];
		}
		if (!JOB_ACTIONS.includes(action)) {
			const near = nearest(action, JOB_ACTIONS);
			return [
				line(t('error:', 'err'), ` unrecognized subcommand '${action}'`),
				...(near ? [line(''), line(`  tip: a similar subcommand exists: '`, t(near, 'ok'), `'`)] : []),
				line(''),
				line(t('Usage:', 'bold'), ' pm3 job [OPTIONS] <COMMAND>'),
				line(''),
				line("For more information, try '--help'.")
			];
		}
		if (!target) {
			return [
				line(t('error:', 'err'), ' the following required arguments were not provided:'),
				line(t('  <JOB>', 'ok')),
				line(''),
				line(t('Usage:', 'bold'), ` pm3 job ${action} [OPTIONS] <JOB>`),
				line(''),
				line("For more information, try '--help'.")
			];
		}
		if (extra) return this.unexpected(spec, extra);
		const p = this.find(target)[0];
		if (!p) return this.error(this.notFound(target));
		if (p.kind !== 'job') return this.error(report(`${p.name} is a ${p.kind}, not a job`));
		const runs = p.runs ?? [];
		const going = runs.find((r) => r.result === 'running');
		if (action === 'run') {
			const n = (runs.at(-1)?.n ?? 0) + 1;
			if (going) {
				const now = Date.now();
				p.runs = [...runs, { n, trigger: 'pm3 job run', start: now, end: now, result: 'skipped' as RunResult }].slice(-KEEP_RUNS);
				p.logs.push({ text: `[pm3] ── run #${n} skipped: run #${going.n} is still going ──`, err: false, at: now });
				return this.error(
					report(`${p.name}: run #${going.n} is still going; concurrency forbid skips this one`, [], [
						`stop it first: pm3 job cancel ${p.name}`
					])
				);
			}
			const start = Date.now();
			this.recordRun(p, { n, trigger: 'pm3 job run', start, until: start + 6000, result: 'running' });
			if (this.json) return [line(JSON.stringify({ job: p.name, run: n }))];
			return [
				line(t('√', 'ok'), ` ${p.name}: run #${n} started`),
				line(`  its output: pm3 logs ${p.name} --run ${n}`),
				line(t(`# in this demo a run takes about 6 seconds; pm3 job history ${p.name} shows it`, 'dim'))
			];
		}
		if (action === 'cancel') {
			if (!going) return this.error(report(`${p.name} has no run going on`, [], [`its runs: pm3 job history ${p.name}`]));
			const n = this.cancelRun(p);
			if (this.json) return [line(JSON.stringify({ job: p.name, cancelled: n }))];
			return [line(t('√', 'ok'), ` ${p.name}: ${n} run cancelled`)];
		}
		return this.history(p);
	}

	/** jobs.rs `history`. */
	private history(p: Proc): Line[] {
		const runs = p.runs ?? [];
		const next = this.jobNext(p);
		if (this.json) {
			return [
				line(
					JSON.stringify({
						job: p.name,
						schedule: p.schedule,
						timezone: zoneName(),
						next: next ?? null,
						runs: runs.map((r) => ({
							run: r.n,
							trigger: r.trigger,
							start: r.start,
							end: r.end ?? null,
							result: r.result,
							code: r.code ?? null,
							...(r.signal !== undefined ? { signal: r.signal } : {})
						}))
					})
				)
			];
		}
		const out: Line[] = [
			line(`${p.name}  schedule ${p.schedule ?? '-'} · ${zoneName()} · ${next !== undefined ? `next ${localSeconds(next)}` : 'not scheduled (stopped)'}`)
		];
		if (!runs.length) {
			out.push(line(`no runs yet; run it now: pm3 job run ${p.name}`));
			return out;
		}
		const rows = runs.map((r) => {
			const detail = r.signal !== undefined ? ` (signal ${r.signal})` : r.code ? ` (exit ${r.code})` : '';
			return [`#${r.n}`, localSeconds(r.start), took((r.end ?? Date.now()) - r.start), `${r.result}${detail}`, r.trigger];
		});
		const titles = ['RUN', 'STARTED', 'TOOK', 'RESULT', 'TRIGGER'];
		const widths = titles.map((h, i) => Math.max(h.length, ...rows.map((r) => r[i].length)));
		const row = (cells: string[]) => cells.map((c, i) => (i < 4 ? c.padEnd(widths[i]) : c)).join('  ').trimEnd();
		out.push(pre([t(row(titles), 'dim')]));
		const marks: Record<RunResult, [string, Tone]> = {
			succeeded: ['√', 'ok'],
			running: ['◊', 'brand'],
			skipped: ['○', 'dim'],
			cancelled: ['○', 'dim'],
			failed: ['×', 'err']
		};
		rows.forEach((r, i) => {
			const [sym, tone] = marks[runs[i].result];
			out.push(pre([t(sym, tone), t(` ${row(r)}`)]));
		});
		return out;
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
		let instances: number | undefined;
		let port: number | undefined;
		let wait = true;
		const env: Record<string, string> = {};
		let fileEnv: Record<string, string> | undefined;
		let program: string | undefined;
		let programArgs: string[] = [];
		let settings = false;
		const spec = findCommand('start')!;
		const opts = [...spec.options, ...GLOBAL_OPTIONS];

		// Like PM2: pm3's own options count anywhere before `--`, before or after the
		// program. Other flags, and everything after `--`, go to the program;
		// `--port` after the program is the program's own.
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
			if (!o || (words.length > 0 && o.flag === '--port')) {
				if (words.length === 0) return this.unexpected(spec, args[i]);
				words.push(args[i]);
				continue;
			}
			if (o.kind === 'flag') {
				if (a === '--json') this.json = true;
				if (a === '--no-autorestart') autorestart = false;
				if (a === '--no-wait') wait = false;
				if (a === '--log-timestamps') logTimestamps = true;
				if (a === '--no-autorestart' || a === '--log-timestamps') settings = true;
				continue;
			}
			const v = inline ?? args[++i];
			if (v === undefined) return this.missingValue(o);
			const invalid = (why: string) => [line(t('error:', 'err'), ` invalid value '${v}' for '${o.flag} <${o.value}>': ${why}`)];
			if (!['--name', '--json', '--timeout', '--env', '--env-file', '--cwd', '--interpreter', '--instances', '--port'].includes(o.flag)) settings = true;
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
					const codes = [v];
					while (inline === undefined && /^\d+$/.test(args[i + 1] ?? '')) codes.push(args[++i]);
					for (const w of codes.flatMap((w) => w.split(','))) {
						const n = Number(w);
						if (!/^\d+$/.test(w) || n > 255) return [line(t('error:', 'err'), ` invalid value '${w}' for '${o.flag} <${o.value}>': 0..=255`)];
						if (!stopExitCodes.includes(n)) stopExitCodes.push(n);
					}
					break;
				}
				case '--max-memory': {
					const size = parseSize(v);
					if (typeof size === 'string') return invalid(size);
					maxMemory = size;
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
				case '--instances': {
					const n = Number(v);
					if (!/^\d+$/.test(v) || n < 1 || n > MAX_INSTANCES) return invalid(`1..=${MAX_INSTANCES}`);
					instances = n;
					break;
				}
				case '--port': {
					const n = Number(v);
					if (!/^\d+$/.test(v) || n < 1 || n > 65535) return invalid('1..=65535');
					port = n;
					break;
				}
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

		// `pm3 start api` with a saved process named api: start that one, as before.
		const known = this.find(program);
		if (
			!programArgs.length &&
			name === undefined &&
			!settings &&
			instances === undefined &&
			port === undefined &&
			!program.includes('/') &&
			!FILES.includes(program) &&
			known.length
		) {
			const stopped = known.filter((p) => !p.running && p.kind !== 'job');
			if (!stopped.length) {
				const first = known[0];
				return this.error(
					report(
						`'${program}' is already running`,
						[
							['id', this.idLabel(first)],
							['pid', first.running ? String(first.pid) : '-']
						],
						[`to restart it: pm3 restart ${program}`]
					)
				);
			}
			const results = stopped.map((p) => {
				p.active = true;
				this.launch(p);
				return this.outcome(p, between(6, 14));
			});
			return this.batch('started', results);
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
		let script: string | undefined;
		let exec: string;
		if (runner) {
			script = local(program);
			if (!script) {
				return this.error(
					report(
						`script '${program}' does not exist`,
						[['looked at', this.abs(program, base)]],
						["check the file name, or run pm3 start from the script's directory (or pass --cwd DIR)"]
					)
				);
			}
			exec = runner.startsWith('/') ? runner : `/usr/bin/${runner}`;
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
			const dirs = [this.home, this.cwd, '/srv', '/tmp', '/var/log'];
			if (!dirs.some((d) => logDir === d || parent === d || parent.startsWith(`${d}/`))) {
				return this.error(report('--log-dir does not exist', [['--log-dir', logDir]], ['create it first: mkdir -p ' + logDir]));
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
		if (existing && !existing.active) {
			// Stopped: the daemon starts the saved definition again.
			const copies = this.procs.filter((p) => p.id === existing.id);
			for (const c of copies) {
				c.active = true;
				this.launch(c);
			}
			return this.batch('started', [{ ...this.outcome(existing, between(6, 14), 'was stopped; started its saved definition'), target: finalName, name: finalName }]);
		}
		if (existing) {
			return this.error(
				report(
					`process '${finalName}' already exists and is running`,
					[
						['id', String(existing.id)],
						['command', existing.exec],
						['cwd', existing.cwd]
					],
					[`restart it: pm3 restart ${finalName}`, `or run a second copy under another name: pm3 start ... --name ${finalName}-2`]
				)
			);
		}

		const made = this.spawn({
			kind: instances !== undefined ? 'cluster' : 'process',
			name: finalName,
			exec,
			args: [...(script ? [script] : []), ...programArgs],
			instances,
			port,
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
		const p = made[0];
		const out = this.batch(
			'started',
			made.map((c) => this.outcome(c, between(5, 15)))
		);
		if (this.json) return out;
		out.push(line(t(`# runs \`${[p.exec, ...p.args].join(' ')}\` in ${p.cwd}${wait ? '; pm3 watched the first second and it stayed up' : ''}`, 'dim')));
		const extras = [
			instances !== undefined && `${instances} instances, PM3_INSTANCE=k${port !== undefined ? `, PORT=${port}+k` : ''}`,
			maxMemory !== undefined && `restarts when its process tree stays above ${formatSize(maxMemory)}`,
			cron && `restarts on "${cron}"${nextRuns(cron, 1).map((r) => `, next ${r.slice(4)}`).join('')}`,
			stopExitCodes.length > 0 && `exit code ${stopExitCodes.join(' or ')} means done`
		].filter(Boolean);
		if (extras.length) out.push(line(t(`# ${extras.join('; ')}. See pm3 describe ${p.name}`, 'dim')));
		return out;
	}

	// ── pm3 ls ─────────────────────────────────────────────────────

	/** status.rs `wanted`. */
	private wanted(p: Proc, targets: string[]) {
		return (
			!targets.length ||
			targets.some((tg) =>
				tg.startsWith('@')
					? p.project === tg.slice(1)
					: tg === p.name || tg === String(p.id) || tg === this.display(p) || tg === this.idLabel(p) || (p.project !== undefined && tg === `${p.project}/${p.name}`)
			)
		);
	}

	list(targets: string[] = [], opts: Record<string, string | true> = {}): Line[] {
		for (const p of this.procs) if (p.running) p.cpu = Math.max(0, Math.round((p.cpu + (Math.random() - 0.5) * 0.6) * 10) / 10);
		const list = this.procs.filter((p) => this.wanted(p, targets));
		if (targets.length && !list.length) {
			return this.error(
				report(`nothing matches ${targets.join(' ')}`, [], [
					targets.some((tg) => tg.startsWith('@')) ? 'the projects are listed by: pm3 ls --projects' : 'see everything: pm3 ls'
				])
			);
		}
		if (this.json) return [line(JSON.stringify(opts['--flat'] ? list.map((p) => this.jsonRow(p)) : this.treeJson(list)))];
		if (opts['--flat']) return this.flat(list);
		if (opts['--projects']) return this.projectTable(list);
		if (!list.length) {
			return [
				line(t('nothing runs yet', 'dim')),
				line(t('hint:', 'cyan'), ' a project: pm3 up   ·   one program: pm3 start app.js   ·   saved ones: pm3 revive')
			];
		}
		const wide = this.tree(list, true, opts['--compact'] === true);
		const widest = Math.max(...wide.map((l) => width(l)));
		return widest <= COLUMNS ? wide : this.tree(list, false, opts['--compact'] === true);
	}

	/** Projects by name, those without one last; entities in list order. */
	private group(list: Proc[]) {
		const groups: { name?: string; file?: string; entities: Proc[][] }[] = [];
		for (const e of this.entities(list)) {
			const name = e[0].project;
			let g = groups.find((g) => g.name === name);
			if (!g) groups.push((g = { name, file: e[0].infraFile, entities: [] }));
			g.entities.push(e);
		}
		return groups.sort((a, b) => (a.name === undefined ? 1 : b.name === undefined ? -1 : a.name.localeCompare(b.name)));
	}

	/** Whether a copy counts as failed (tree.rs `failed`). */
	private failed(p: Proc) {
		return p.kind === 'job' && p.runs?.findLast((r) => r.result !== 'skipped')?.result === 'failed';
	}

	private declared(head: Proc) {
		const d = head.project ? this.manifest[head.project]?.[head.name] : undefined;
		return d !== undefined && d !== head.instances ? d : undefined;
	}

	/** tree.rs `render`: the project tree; `wide` keeps TYPE, RST, PORT and PID. */
	private tree(list: Proc[], wide: boolean, compact: boolean): Line[] {
		const groups = this.group(list);
		const now = Date.now();
		const dash: GridCell = { text: '-', tone: 'dim' };
		const cpuCell = (cpu: number | undefined): GridCell => (cpu === undefined ? dash : { text: `${cpu.toFixed(1)}%`, tone: load(cpu, 50, 85) });
		const memCell = (mem: number | undefined): GridCell => (mem === undefined ? dash : { text: bytes(mem), tone: load(mem, 512, 2048) });
		type Row = {
			id: string;
			name: string;
			note: string;
			kind: string;
			status: GridCell;
			rst?: number;
			cpu?: number;
			mem?: number;
			uptime?: string;
			port: string;
			pid?: string;
			bold: boolean;
		};
		const cells = (r: Row): GridCell[] => {
			const out: GridCell[] = [{ text: r.id, tone: 'dim' }, { text: wide || !r.note ? r.name : `${r.name}  ${r.note}`, tone: r.bold ? 'bold' : undefined }];
			if (wide) out.push({ text: r.kind, tone: 'dim' });
			out.push(r.status);
			if (wide) out.push(r.rst === undefined ? { text: '' } : { text: String(r.rst), tone: r.rst > 0 ? 'warn' : 'dim' });
			out.push(cpuCell(r.cpu), memCell(r.mem), r.uptime === undefined ? dash : { text: r.uptime });
			if (wide) out.push({ text: r.port }, { text: r.pid ?? '' });
			return out;
		};
		const copyStatus = (p: Proc): GridCell => {
			if (p.running && p.health) return { text: '● healthy', tone: 'ok' };
			if (p.running) return { text: '● running', tone: 'ok' };
			return { text: '○ stopped', tone: 'dim' };
		};
		const copyRow = (p: Proc, prefix: string, instance: boolean): Row => {
			const port = p.port !== undefined ? String(p.port + (p.instance ?? 0)) : '';
			return {
				id: this.idLabel(p),
				name: prefix + this.display(p),
				note: port ? `:${port}` : '',
				kind: instance ? '' : p.kind,
				status: copyStatus(p),
				rst: p.restarts,
				cpu: p.running ? p.cpu : undefined,
				mem: p.running ? p.mem : undefined,
				uptime: p.running ? uptime(now - p.startedAt) : undefined,
				port,
				pid: p.running ? String(p.pid) : '-',
				bold: !instance
			};
		};
		const jobRow = (p: Proc, prefix: string): Row => {
			const last = p.runs?.at(-1);
			const next = this.jobNext(p);
			const status: GridCell =
				last?.result === 'running'
					? { text: '◊ running', tone: 'brand' }
					: last?.result === 'succeeded'
						? { text: `√ ok ${localTime(last.start).slice(11)}`, tone: 'ok' }
						: last?.result === 'failed'
							? { text: `× failed ${localTime(last.start).slice(11)}`, tone: 'err' }
							: p.running
								? { text: '◊ running', tone: 'brand' }
								: { text: '○ never', tone: 'dim' };
			return {
				id: this.idLabel(p),
				name: prefix + p.name,
				note: 'job',
				kind: 'job',
				status,
				cpu: p.running ? p.cpu : undefined,
				mem: p.running ? p.mem : undefined,
				uptime: p.running ? uptime(now - p.startedAt) : next !== undefined ? `next ${uptime(next - now)}` : undefined,
				port: '',
				pid: p.running ? String(p.pid) : '-',
				bold: true
			};
		};
		const clusterRow = (e: Proc[], prefix: string): Row => {
			const head = e[0];
			const running = e.filter((p) => p.running);
			const total = Math.max(head.instances, e.length);
			const checked = head.health !== undefined;
			const good = running.length;
			const declared = this.declared(head);
			const tone: Tone = good === total ? 'ok' : good > 0 ? 'warn' : 'dim';
			const sym = good === total ? '●' : good > 0 ? '◊' : '○';
			const port = head.port === undefined ? '' : e.length > 1 ? `${head.port}-${head.port + e.length - 1}` : String(head.port);
			return {
				id: String(head.id),
				name: prefix + head.name,
				note: `cluster ×${e.length}`,
				kind: 'cluster',
				status: { text: `${sym} ${good}/${declared !== undefined ? `${declared}*` : total} ${checked ? 'healthy' : 'running'}`, tone },
				rst: e.reduce((a, p) => a + p.restarts, 0),
				cpu: running.length ? running.reduce((a, p) => a + p.cpu, 0) : undefined,
				mem: running.length ? running.reduce((a, p) => a + p.mem, 0) : undefined,
				uptime: running.length ? uptime(now - Math.min(...running.map((p) => p.startedAt))) : undefined,
				port,
				bold: true
			};
		};
		const columns: GridColumn[] = [
			{ head: 'ID' },
			{ head: 'NAME' },
			...(wide ? [{ head: 'TYPE' }] : []),
			{ head: 'STATUS' },
			...(wide ? [{ head: 'RST', right: true }] : []),
			{ head: 'CPU', right: true },
			{ head: 'MEM', right: true },
			{ head: 'UPTIME' },
			...(wide ? [{ head: 'PORT' }, { head: 'PID', right: true }] : [])
		];
		const sum = (ps: Proc[], f: (p: Proc) => number) => ps.filter((p) => p.running).reduce((a, p) => a + f(p), 0);
		const rows: GridRow[] = [];
		const notes: Seg[][] = [];
		// A process, job or cluster with its instances, after `branch`.
		const entityRows = (e: Proc[], branch: string, indent: string) => {
			const head = e[0];
			if (head.kind === 'job') rows.push(cells(jobRow(head, branch)));
			else if (head.kind === 'process') rows.push(cells(copyRow(head, branch, false)));
			else {
				rows.push(cells(clusterRow(e, branch)));
				const shown = e.filter((p) => !compact || !p.running);
				shown.forEach((p, k) => rows.push(cells(copyRow(p, indent + (k === shown.length - 1 ? '└─ ' : '├─ '), true))));
				const declared = this.declared(head);
				if (declared !== undefined) {
					notes.push([
						t(
							`* ${head.name} runs ${e.length} instances; its file says ${declared} (pm3 up goes back to ${declared}; or write instances ${e.length} in the file)`,
							'warn'
						)
					]);
				}
			}
		};
		// tree.rs: only a project of two or more entities gets a header; the
		// rest are plain rows after it, `project/name` when the names differ.
		const headed = (g: (typeof groups)[number]) => g.name !== undefined && g.entities.length > 1;
		for (const g of groups.filter(headed)) {
			const copies = g.entities.filter((e) => e[0].kind !== 'job').flat();
			const all = g.entities.flat();
			const up = copies.filter((p) => p.running).length;
			const jobs = g.entities.filter((e) => e[0].kind === 'job').length;
			const left: Seg[] = g.name
				? [t(g.name, all.some((p) => this.failed(p)) ? 'err' : undefined), ...(wide && g.file ? [t(`  ${g.file}`, 'dim')] : [])]
				: [t('no project', 'dim')];
			const right: Seg[] = [];
			if (g.name) {
				if (copies.length) right.push(t(`${up}/${copies.length} up`, up === copies.length ? 'ok' : 'warn'));
				if (jobs && wide) right.push(...(right.length ? [t(' · ', 'dim')] : []), t(`${jobs} job${jobs === 1 ? '' : 's'}`));
				if (all.some((p) => p.running)) {
					const [cpu, mem] = [sum(all, (p) => p.cpu), sum(all, (p) => p.mem)];
					right.push(
						...(wide
							? [t('   CPU ', 'dim'), t(`${cpu.toFixed(1)}%`), t('  MEM ', 'dim'), t(bytes(mem))]
							: [t(` · ${cpu.toFixed(1)}% · ${bytes(mem)}`)])
					);
				}
			}
			rows.push({ left, right });
			g.entities.forEach((e, i) => {
				const last = i === g.entities.length - 1;
				entityRows(e, last ? '└─ ' : '├─ ', last ? '   ' : '│  ');
			});
		}
		const plain = groups
			.filter((g) => !headed(g))
			.flatMap((g) => g.entities.map((e) => ({ e, label: g.name && g.name !== e[0].name ? `${g.name}/` : '' })))
			.map((x) => ({ ...x, key: x.label + x.e[0].name }))
			.sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
		if (rows.length && plain.length) rows.push(RULE);
		for (const { e, label } of plain) entityRows(e, label, '');
		const everything = groups.flatMap((g) => g.entities.flat());
		const copies = groups.flatMap((g) => g.entities.filter((e) => e[0].kind !== 'job').flat());
		const named = groups.filter((g) => g.name).length;
		const jobs = groups.reduce((a, g) => a + g.entities.filter((e) => e[0].kind === 'job').length, 0);
		const counts: Seg[] = [];
		const add = (text: string, tone?: Tone) => counts.push(...(counts.length ? [t(' · ', 'dim')] : []), t(text, tone));
		if (named) add(`${named} project${named === 1 ? '' : 's'}`);
		const running = copies.filter((p) => p.running).length;
		const stopped = copies.length - running;
		if (running) add(`${running} running`, 'ok');
		if (stopped) add(`${stopped} stopped`, 'dim');
		if (jobs) add(`${jobs} job${jobs === 1 ? '' : 's'}`);
		const right = [t('CPU ', 'dim'), t(`${sum(everything, (p) => p.cpu).toFixed(1)}%`), t('  MEM ', 'dim'), t(bytes(sum(everything, (p) => p.mem)))];
		const foot: Foot = notes.length ? { lines: [[...counts, t('   '), ...right], ...notes] } : { lines: [counts], right };
		return grid(columns, rows, foot);
	}

	/** tree.rs `render_projects`. */
	private projectTable(list: Proc[]): Line[] {
		const groups = this.group(list);
		const make = (wide: boolean) =>
			grid(
				[
					{ head: 'PROJECT' },
					...(wide ? [{ head: 'FILE' }] : []),
					{ head: 'UP', right: true },
					{ head: 'JOBS', right: true },
					{ head: 'CPU', right: true },
					{ head: 'MEM', right: true }
				],
				groups.map((g) => {
					const all = g.entities.flat();
					const copies = g.entities.filter((e) => e[0].kind !== 'job').flat();
					const up = copies.filter((p) => p.running).length;
					const live = all.filter((p) => p.running);
					const cpu = live.reduce((a, p) => a + p.cpu, 0);
					const mem = live.reduce((a, p) => a + p.mem, 0);
					return [
						g.name ? { text: g.name, tone: 'bold' as Tone } : { text: '(no project)', tone: 'dim' as Tone },
						...(wide ? [{ text: g.file ?? '', tone: 'dim' as Tone }] : []),
						{ text: `${up}/${copies.length}`, tone: (up === copies.length ? 'ok' : 'warn') as Tone },
						{ text: String(g.entities.filter((e) => e[0].kind === 'job').length) },
						up > 0 ? { text: `${cpu.toFixed(1)}%`, tone: load(cpu, 50, 85) } : { text: '-', tone: 'dim' as Tone },
						up > 0 ? { text: bytes(mem), tone: load(mem, 512, 2048) } : { text: '-', tone: 'dim' as Tone }
					];
				})
			);
		const wide = make(true);
		return Math.max(...wide.map((l) => width(l))) <= COLUMNS ? wide : make(false);
	}

	/** table.rs `render`: `pm3 ls --flat`, one row per copy. */
	private flat(list: Proc[]): Line[] {
		if (!list.length) {
			return [line(t('no processes', 'dim')), line(t('hint:', 'cyan'), ' start one: pm3 start app.js   ·   bring back saved ones: pm3 revive')];
		}
		const make = (wide: boolean) => {
			const dash: GridCell = { text: '-', tone: 'dim' };
			const rows: GridCell[][] = list.map((p) => {
				const live = p.running;
				return [
					{ text: this.idLabel(p), tone: 'dim' },
					{ text: this.display(p), tone: 'bold' },
					{ text: live ? '● running' : '○ stopped', tone: live ? 'ok' : 'dim' },
					{ text: String(p.restarts), tone: p.restarts > 0 ? 'warn' : 'dim' },
					live ? { text: `${p.cpu.toFixed(1)}%`, tone: load(p.cpu, 50, 85) } : dash,
					live ? { text: bytes(p.mem), tone: load(p.mem, 512, 2048) } : dash,
					live ? { text: uptime(Date.now() - p.startedAt) } : dash,
					...(wide ? [live ? { text: String(p.pid) } : dash, { text: this.user }] : [])
				];
			});
			const running = list.filter((p) => p.running);
			const counts: Seg[] = [];
			const add = (n: number, label: string, tone: Tone) => {
				if (!n) return;
				if (counts.length) counts.push(t(' · ', 'dim'));
				counts.push(t(`${n} ${label}`, tone));
			};
			add(running.length, 'running', 'ok');
			add(list.length - running.length, 'stopped', 'dim');
			const cpu = running.reduce((s, p) => s + p.cpu, 0);
			const mem = running.reduce((s, p) => s + p.mem, 0);
			const totals = [...counts, t('   CPU ', 'dim'), t(`${cpu.toFixed(1)}%`), t('   MEM ', 'dim'), t(bytes(mem))];
			const heads = ['ID', 'NAME', 'STATUS', 'RST', 'CPU', 'MEM', 'UPTIME', ...(wide ? ['PID', 'USER'] : [])];
			const right = new Set(['ID', 'RST', 'CPU', 'MEM', 'PID']);
			return grid(
				heads.map((h) => ({ head: h, right: right.has(h) })),
				rows,
				[totals]
			);
		};
		const wide = make(true);
		return Math.max(...wide.map((l) => width(l))) <= COLUMNS ? wide : make(false);
	}

	private jsonRow(p: Proc) {
		return {
			id: p.id,
			name: p.name,
			kind: p.kind,
			project: p.project ?? null,
			instance: p.instance ?? null,
			port: p.port !== undefined ? p.port + (p.instance ?? 0) : null,
			status: p.running ? 'running' : 'stopped',
			health: p.running && p.health ? 'healthy' : null,
			pid: p.running ? p.pid : null,
			uptime_secs: p.running ? Math.floor((Date.now() - p.startedAt) / 1000) : null,
			cpu_percent: p.running ? p.cpu : null,
			mem_bytes: p.running ? Math.round(p.mem * MIB) : null,
			user: this.user,
			exit_code: null,
			restarts: p.restarts,
			last_exit: p.lastExit !== undefined ? Number(p.lastExit) : null,
			procs: p.running ? p.tree : null
		};
	}

	/** tree.rs `json`: `projects[].entities[].instances[]`, then the entities without a project. */
	private treeJson(list: Proc[]) {
		const entity = (e: Proc[]) => {
			const head = e[0];
			const live = e.filter((p) => p.running);
			const v: Record<string, unknown> =
				head.kind === 'cluster'
					? {
							id: head.id,
							name: head.name,
							status: head.running ? 'running' : 'stopped',
							instances: e.map((p) => ({ ...this.jsonRow(p), active: p.active })),
							declared_instances: this.declared(head) ?? null,
							cpu_percent: live.reduce((a, p) => a + p.cpu, 0),
							mem_bytes: Math.round(live.reduce((a, p) => a + p.mem, 0) * MIB),
							base_port: head.port ?? null
						}
					: { ...this.jsonRow(head), active: head.active };
			v.kind = head.kind;
			if (head.kind === 'job') {
				const last = head.runs?.at(-1);
				const next = this.jobNext(head);
				v.last_run = { result: last ? (last.result === 'succeeded' ? 'ok' : last.result) : null, started_at: last ? Math.floor(last.start / 1000) : null };
				v.next_run = next !== undefined ? Math.floor(next / 1000) : null;
			}
			return v;
		};
		const named: unknown[] = [];
		let loose: unknown[] = [];
		for (const g of this.group(list)) {
			const entities = g.entities.map(entity);
			if (!g.name) {
				loose = entities;
				continue;
			}
			const copies = g.entities.filter((e) => e[0].kind !== 'job').flat();
			const live = g.entities.flat().filter((p) => p.running);
			named.push({
				name: g.name,
				file: g.file ?? null,
				up: copies.filter((p) => p.running).length,
				total: copies.length,
				jobs: g.entities.filter((e) => e[0].kind === 'job').length,
				cpu_percent: live.reduce((a, p) => a + p.cpu, 0),
				mem_bytes: Math.round(live.reduce((a, p) => a + p.mem, 0) * MIB),
				entities
			});
		}
		return { projects: named, entities: loose };
	}

	// ── describe ───────────────────────────────────────────────────

	private describe(target: string): Line[] {
		if (target.startsWith('@')) return this.list([target]);
		if (target === 'all') return this.error(report('describe takes one process id or name'));
		const copies = this.find(target);
		const p = copies[0];
		if (!p) return this.error(this.notFound(target));
		const dir = `~/.pm3/processes/${p.name}`;
		const logs = this.logFiles(p);
		const next = p.cron && p.running ? nextRun(p.cron) : undefined;
		const instances = copies.length > 1 || p.instance !== undefined ? copies : undefined;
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
						config: { kind: p.kind, project: p.project ?? null, exec_name: p.exec, exec_args: p.args, exec_dir: p.cwd },
						env_keys: Object.keys(p.env).sort(),
						health_spec: p.health ?? null,
						logs: { stdout: logs.stdout, stderr: logs.stderr }
					})
				)
			];
		}
		const delay = p.delayMs ? `, ${p.delayMs} ms before each restart` : '';
		const rows: [string, string][] = [
			['name', p.name],
			['id', String(p.id)],
			['type', p.kind]
		];
		if (p.project) rows.push(['project', p.project]);
		rows.push(
			['status', p.running ? 'running' : 'stopped'],
			['pid', p.running ? String(p.pid) : '-'],
			['started', p.running ? `${localTime(p.startedAt)} (${uptime(Date.now() - p.startedAt)} ago)` : '-'],
			['restarts', String(p.restarts)],
			['last exit', p.lastExit ?? '-']
		);
		if (p.lastRestart) rows.push(['last restart', `${p.lastRestart.reason} · ${uptime(Date.now() - p.lastRestart.at)} ago`]);
		if (p.running) {
			rows.push(
				['cpu', `${p.cpu.toFixed(1)}%${p.tree > 1 ? ` (first process ${(p.cpu * p.rootShare).toFixed(1)}%)` : ''}`],
				['memory', `${p.mem.toFixed(1)} MiB${p.tree > 1 ? ` for ${p.tree} processes (first one ${(p.mem * p.rootShare).toFixed(1)} MiB)` : ''}`]
			);
		}
		rows.push(['user', this.user]);
		if (p.port !== undefined) {
			const n = p.instances;
			rows.push(['port', p.kind === 'cluster' && n > 1 ? `${p.port}-${p.port + n - 1} (instance k: PORT = ${p.port} + k)` : String(p.port)]);
		}
		if (instances) {
			rows.push([
				'instances',
				instances
					.map((c) =>
						[
							`${p.name}:${c.instance ?? 0}`,
							c.running ? 'running' : 'stopped',
							...(c.running ? [`pid ${c.pid}`] : []),
							...(c.port !== undefined ? [`port ${c.port + (c.instance ?? 0)}`] : []),
							...(c.running && c.health ? ['healthy'] : [])
						].join('  ')
					)
					.join('\n')
			]);
		}
		if (p.health) rows.push(['health', `${p.health}${p.running ? ' · healthy' : ''}`]);
		if (p.kind === 'job') {
			const last = p.runs?.findLast((r) => r.result !== 'skipped');
			const next = this.jobNext(p);
			rows.push(['schedule', `${p.schedule} (server time)`], ['runs', `no timeout · retries 0 · concurrency forbid · keeps ${KEEP_RUNS} runs`]);
			if (last) rows.push(['last run', `${last.result === 'succeeded' ? 'ok' : last.result} · ${localTime(last.start)}`]);
			rows.push(['next run', next !== undefined ? localTime(next) : 'not scheduled (stopped)'], [
				'history',
				`pm3 job history ${p.name} · pm3 logs ${p.name} --run last`
			]);
		}
		rows.push(
			['command', [p.exec, ...p.args].map(wordQuote).join(' ')],
			['cwd', p.cwd],
			['env', Object.keys(p.env).sort().join(', ') || '- (empty environment)'],
			['env file', `${dir}/.env`]
		);
		if (p.infraFile) rows.push(['infra file', p.infraFile], ['variables from', p.envFile ?? '- (no env-file)']);
		rows.push(['autorestart', `${p.autorestart} (max ${p.maxRestarts} quick restarts, min uptime ${p.minUptimeMs} ms${delay})`]);
		if (p.stopExitCodes.length) rows.push(['stop exit codes', p.stopExitCodes.join(' ')]);
		if (p.maxMemory !== undefined) rows.push(['max memory', `${formatSize(p.maxMemory)} (restart after 3 samples in a row above it)`]);
		if (p.cron) rows.push(['cron', `${p.cron}${next !== undefined ? ` · next ${localTime(next)}` : ''}`]);
		rows.push(['kill timeout', `${p.killTimeoutMs} ms`]);
		if (p.logTimestamps) rows.push(['log timestamps', 'yes (local time at the start of each line)']);
		rows.push(['stdout log', logs.stdout], ['stderr log', logs.stderr], ['log rotation', `at ${p.maxSize} MiB, keeps 5 gzip archives`]);
		const tone = (k: string): Tone | undefined => (k === 'name' ? 'bold' : k === 'status' ? (p.running ? 'ok' : 'dim') : undefined);
		return grid(
			[{ head: '' }, { head: '' }],
			rows.map(([k, v]) => [{ text: k, tone: 'dim' }, { text: v, tone: tone(k) }]),
			undefined,
			false
		);
	}

	/** Where a copy's log files are. */
	private logFiles(p: Proc) {
		const dir = p.logDir ?? `~/.pm3/processes/${p.name}${p.instance ? `/instances/${p.instance}` : ''}`;
		return { stdout: `${dir}/stdout.log`, stderr: `${dir}/stderr.log` };
	}

	// ── Logs ───────────────────────────────────────────────────────

	private nameTone(p: Proc) {
		return NAME_TONES[(p.id - 1) % NAME_TONES.length];
	}

	private logs(args: string[], opts: Record<string, string | true>): Line[] {
		const n = Math.min(10000, Number(opts['--lines'] ?? 25) || 25);
		const only = opts['--err'] ? 'err' : opts['--out'] ? 'out' : undefined;
		if (this.procs.length === 0) {
			return this.error(
				report('there are no processes, so there are no logs', [], ['start one: pm3 start app.js', 'bring back saved ones: pm3 revive'])
			);
		}
		if (opts['--err'] && opts['--out']) return this.conflict('--err', '--out');
		const { procs, missing } = this.resolve(args);
		if (missing.length) return this.error(missing[0].error!);
		if (opts['--ignore-case'] && opts['--grep'] === undefined) {
			return [line(t('error:', 'err'), ' the following required arguments were not provided:'), line(t('  --grep <TEXT>', 'ok'))];
		}
		if (opts['--since'] !== undefined || opts['--grep'] !== undefined) return this.searchLogs(procs, opts, only);
		const width = Math.max(...procs.map((p) => this.display(p).length));
		const out: Line[] = [];
		for (const p of procs) {
			const outLines = p.logs.filter((l) => !l.err).slice(-n);
			const errLines = p.logs.filter((l) => l.err).slice(-n);
			const shown = p.logs.filter((l) => (only !== 'err' && outLines.includes(l)) || (only !== 'out' && errLines.includes(l)));
			for (const l of shown) {
				const body = t(this.inFile(p, l), l.err ? 'err' : undefined);
				if (opts['--raw']) {
					out.push([body]);
					continue;
				}
				out.push([
					...(opts['--timestamp'] ? [t('--:--:-- ', 'dim')] : []),
					t(this.display(p).padEnd(width), this.nameTone(p)),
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

	/** `pm3 logs JOB --run last|-2|N`: one run, from its header to its footer. */
	private runLogs(args: string[], spec: string, raw: boolean): Line[] {
		if (args.length !== 1) return this.error(report('--run takes one job', [], ['pm3 logs backup --run last']));
		const target = args[0];
		const p = this.find(target)[0];
		if (!p) return this.error(this.notFound(target));
		if (p.kind !== 'job') return this.error(report(`${p.name} is a ${p.kind}, not a job`));
		const runs = (p.runs ?? []).filter((r) => r.result !== 'skipped').map((r) => r.n);
		if (!runs.length) return this.error(report(`${target} has not run yet`, [], [`run it now: pm3 job run ${target}`]));
		const hint = [`the runs: pm3 job history ${target}`];
		let number: number;
		const back = spec === 'last' ? 1 : /^-\d+$/.test(spec) && Number(spec.slice(1)) > 0 ? Number(spec.slice(1)) : undefined;
		if (back !== undefined) {
			if (back > runs.length) return this.error(report(`there are only ${runs.length} runs`, [], hint));
			number = runs[runs.length - back];
		} else {
			const plain = spec.replace(/^#+/, '');
			if (!/^\d+$/.test(plain)) return this.error(report(`'${spec}' is not a run: use last, -2 or a run number`, [], hint));
			number = Number(plain);
		}
		const header = `[pm3] ── run #${number} ·`;
		const ending = `[pm3] ── run #${number} `;
		const lines: string[] = [];
		let inside = false;
		for (const l of p.logs) {
			if (!inside && l.text.startsWith(header)) inside = true;
			else if (!inside) continue;
			lines.push(this.inFile(p, l));
			if (l.text.startsWith(ending) && !l.text.startsWith(header)) break;
		}
		if (!lines.length) {
			return this.error(
				report(`run #${number} is not in the log any more`, [['log', this.logFiles(p).stdout]], [
					'older output goes when the log is rotated past its archives'
				])
			);
		}
		if (this.json) return [line(JSON.stringify({ job: target, run: number, lines }))];
		return lines.map((l) => line(t(l, !raw && l.includes('[pm3] ── run #') ? 'dim' : undefined)));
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
				return [line(t('error:', 'err'), ` invalid value '${opts['--since']}' for '--since <DURATION>': use a number with ms, s, m, h or d`)];
			}
			cutoff = Date.now() - ms;
		}
		const grep = typeof opts['--grep'] === 'string' ? opts['--grep'] : undefined;
		const ignoreCase = opts['--ignore-case'] === true;
		const has = (text: string) => grep === undefined || (ignoreCase ? text.toLowerCase().includes(grep.toLowerCase()) : text.includes(grep));
		const width = Math.max(4, ...procs.map((p) => this.display(p).length));
		const out: Line[] = [];
		const matches: { name: string; stream: string; line: string }[] = [];
		const approximate: string[] = [];
		for (const p of procs) {
			// Without times in the file, --since can only keep whole files by
			// their modification time; the demo's files were all written lately.
			if (cutoff !== undefined && !p.logTimestamps && !approximate.includes(p.name)) approximate.push(p.name);
			for (const stream of ['out', 'err'] as const) {
				if (only && only !== stream) continue;
				for (const l of p.logs) {
					if (l.err !== (stream === 'err')) continue;
					if (cutoff !== undefined && p.logTimestamps && (l.at ?? 0) < cutoff) continue;
					const text = this.inFile(p, l);
					if (!has(text)) continue;
					matches.push({ name: this.display(p), stream: stream === 'err' ? 'stderr' : 'stdout', line: text });
					const body = t(text, l.err ? 'err' : undefined);
					out.push(
						opts['--raw']
							? [body]
							: [t(this.display(p).padEnd(width), this.nameTone(p)), t(' '), l.err ? t('║', 'err') : t('│', 'dim'), t(' '), body]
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

	/**
	 * metrics.rs: `pm3 metrics <name|id> | --server [--since D] [--step D]`.
	 * The history is made up from the live figures, a daily curve and a fixed
	 * jitter per second, so the same command shows the same past.
	 */
	private metrics(target: string | undefined, opts: Record<string, string | true>): Line[] {
		const server = opts['--server'] === true;
		const hint = 'write it like 90, 15m, 1h, 30d or 1y';
		const span = parseSpan(String(opts['--since'] ?? '60'));
		if (typeof span === 'string') return this.error(report(`--since: ${span}`, [], [hint]));
		const asked = opts['--step'] === undefined ? Math.max(1, Math.ceil(span / 60)) : parseSpan(String(opts['--step']));
		if (typeof asked === 'string') return this.error(report(`--step: ${asked}`, [], [hint]));
		const p = server ? undefined : this.find(target ?? '')[0];
		if (!server && !p) return this.error(this.notFound(target ?? ''));
		const now = Math.floor(Date.now() / 1000);
		const empty = [line(t(`no samples in the last ${fmtSpan(span)} (is ${server ? 'the server' : 'it'} running?)`, 'dim'))];
		if (p && !p.running) return empty;
		const step = metricsStep(span, asked);
		const fine = step <= 1;
		const up = this.procs.filter((q) => q.running);
		// The server: 4 cores and 16 GB, the processes here and the system's own share.
		const base = p
			? { seed: p.id * 7919 + (p.instance ?? 0) + 1, cpu: p.cpu, mem: p.mem, from: Math.floor((p.historyFrom ?? p.startedAt) / 1000) }
			: { seed: 0, cpu: 6 + up.reduce((a, q) => a + q.cpu, 0) / 4, mem: 3300 + up.reduce((a, q) => a + q.mem, 0), from: now - 500 * 86400 };
		// Longer points hold higher peaks.
		const spread = Math.min(1, Math.log10(step) / 3);
		const today = busy(now, 1);
		const rows: { ts: number; cpu: number; cpuMax: number; mem: number; memMax: number; n: number }[] = [];
		const hi = Math.floor(now / step) * step;
		for (let ts = Math.max(Math.floor((now - span) / step), Math.floor(base.from / step)) * step; ts <= hi; ts += step) {
			const n = Math.min(ts + step - 1, now) - Math.max(ts, base.from) + 1;
			if (n < 1) continue;
			const j = (k: number) => jitter(base.seed + k * 1000003, ts + step * 7);
			const shape = busy(ts, step) / today;
			let cpu: number, cpuMax: number, mem: number, memMax: number;
			if (p) {
				cpu = Math.max(0, base.cpu * shape + (j(0) - 0.5) * (fine ? 1.5 : 0.6));
				cpuMax = cpu + (base.cpu + 1.5) * (0.5 + 2.5 * j(2)) * spread + (step >= 3600 && j(3) > 0.9 ? 15 + 25 * j(4) : 0);
				mem = base.mem * (0.95 + 0.05 * shape) + (j(1) - 0.5) * (fine ? 0.4 : base.mem * 0.02);
				memMax = mem * (1 + (0.02 + 0.1 * j(5)) * spread);
			} else {
				cpu = Math.min(100, Math.max(0.5, base.cpu * shape + (j(0) - 0.5) * (fine ? 4 : 1.5)));
				cpuMax = Math.min(100, cpu + (8 + 30 * j(2)) * spread + (step >= 3600 && j(3) > 0.9 ? 20 + 30 * j(4) : 0));
				mem = base.mem * (0.85 + 0.15 * shape) + (j(1) - 0.5) * (fine ? 20 : 80);
				memMax = mem + (150 + 900 * j(5)) * spread;
			}
			rows.push({ ts, cpu, cpuMax: fine ? cpu : cpuMax, mem, memMax: fine ? mem : memMax, n });
		}
		if (!rows.length) return empty;
		if (this.json) {
			const json = rows.slice(-5).map((r) => ({
				ts: r.ts,
				step,
				cpu_percent: +r.cpu.toFixed(1),
				cpu_max_percent: +r.cpuMax.toFixed(1),
				mem_bytes: Math.round(r.mem * MIB),
				mem_max_bytes: Math.round(r.memMax * MIB),
				samples: r.n
			}));
			return [line(JSON.stringify(json) + (rows.length > 5 ? ' …' : ''))];
		}
		const two = (x: number) => String(x).padStart(2, '0');
		// HH:MM:SS within a day, MM-DD HH:MM beyond.
		const at = (ts: number) => {
			const d = new Date(ts * 1000);
			const time = `${two(d.getUTCHours())}:${two(d.getUTCMinutes())}`;
			return span <= 86400 ? `${time}:${two(d.getUTCSeconds())}` : `${two(d.getUTCMonth() + 1)}-${two(d.getUTCDate())} ${time}`;
		};
		const [warn, bad] = server ? [70, 90] : [50, 85];
		const cpuCell = (v: number): GridCell => ({ text: `${v.toFixed(1)}%`, tone: load(v, warn, bad) });
		const memCell = (v: number): GridCell => ({ text: bytes(v), tone: load(v, 512, 2048) });
		const columns: GridColumn[] = [{ head: 'TIME (UTC)' }, { head: 'CPU', right: true }];
		if (!fine) columns.push({ head: 'CPU MAX', right: true });
		columns.push({ head: 'MEM', right: true });
		if (!fine) columns.push({ head: 'MEM MAX', right: true });
		const samples = Math.max(1, rows.reduce((a, r) => a + r.n, 0));
		const avg = rows.reduce((a, r) => a + r.cpu * r.n, 0) / samples;
		const peak = Math.max(...rows.map((r) => r.cpuMax));
		const memAvg = rows.reduce((a, r) => a + r.mem * r.n, 0) / samples;
		const memPeak = Math.max(...rows.map((r) => r.memMax));
		const out: Line[] = [];
		const shown = rows.slice(-10);
		if (rows.length > shown.length) out.push(line(t(`… ${rows.length - shown.length} earlier rows (the demo shows the last 10)`, 'dim')));
		out.push(
			...grid(
				columns,
				shown.map((r) => [
					{ text: at(r.ts) },
					cpuCell(r.cpu),
					...(fine ? [] : [cpuCell(r.cpuMax)]),
					memCell(r.mem),
					...(fine ? [] : [memCell(r.memMax)])
				]),
				[
					[
						t(fine ? `${rows.length} samples` : `${rows.length} points of ${shortSpan(step)}`, 'dim'),
						...(server ? [t(' · server, CPU of all cores', 'dim')] : [])
					],
					[t('CPU avg ', 'dim'), t(`${avg.toFixed(1)}%`), t(' peak ', 'dim'), t(`${peak.toFixed(1)}%`)],
					[t('MEM avg ', 'dim'), t(bytes(memAvg)), t(' peak ', 'dim'), t(bytes(memPeak))]
				]
			)
		);
		return out;
	}

	// ── Saved state ────────────────────────────────────────────────

	private snapshot(p: Proc): Saved {
		const keep: (keyof Saved)[] = [
			'kind', 'name', 'exec', 'args', 'cwd', 'active', 'instances', 'port', 'health', 'autorestart', 'maxRestarts', 'minUptimeMs',
			'delayMs', 'cron', 'schedule', 'killTimeoutMs', 'stopExitCodes', 'maxMemory', 'maxSize', 'logTimestamps', 'logDir', 'envFile',
			'project', 'infraFile', 'id', 'instance', 'env', 'runs'
		];
		const s = Object.fromEntries(keep.filter((k) => p[k] !== undefined).map((k) => [k, p[k]])) as Saved;
		return { ...s, args: [...p.args], env: { ...p.env }, stopExitCodes: [...p.stopExitCodes] };
	}

	private save(): Line[] {
		this.saved = this.procs.map((p) => this.snapshot(p));
		const n = this.entities().length;
		const text = `${n} definitions saved to ~/.pm3/configs (backup created in ~/.pm3/configs.old)`;
		if (this.json) return [line(JSON.stringify({ ok: true, message: text }))];
		return [line(t('√', 'ok'), ` ${text}`)];
	}

	private revive(): Line[] {
		if (!this.saved || this.saved.length === 0) {
			return this.error(report('no saved definitions in ~/.pm3/configs', [], ['save the current list first: pm3 save']));
		}
		const procs = this.procs;
		this.procs = [];
		const results: Outcome[] = [];
		for (const s of this.saved) {
			const old = procs.find((p) => p.id === s.id && p.instance === s.instance);
			const p = this.copy({ ...s, env: { ...s.env } }, s.id, s.instance);
			if (old?.kind === 'job') p.logs = old.logs;
			this.procs.push(p);
			this.nextId = Math.max(this.nextId, s.id + 1);
			const note = s.active ? undefined : 'saved as stopped; not started';
			results.push(this.outcome(p, s.active && s.kind !== 'job' ? between(5, 15) : 0, note));
		}
		this.sort();
		return this.batch('revived', results);
	}

	private check(files: string[]): Line[] {
		const saved = this.entities((this.saved ?? []).map((s) => s as Proc)).map((e) => e[0]);
		const wanted = files.length
			? files.map((f) => (this.inProject(f) === INFRA_FILE ? INFRA_FILE : (f.split('/').pop() ?? f)))
			: saved.map((s) => `${s.name}.kdl`).sort();
		if (wanted.length === 0) return [line(t('no saved definitions in ~/.pm3/configs', 'dim'))];
		const results: Record<string, unknown>[] = [];
		const out: Line[] = [];
		for (const file of wanted) {
			if (file === INFRA_FILE) {
				const bad = this.problems(undefined);
				const names = this.file.defs.map((d) => d.name);
				results.push(bad ? { file: this.infraPath, ok: false, error: bad } : { file: this.infraPath, ok: true, project: this.file.project, entities: names, older: false });
				if (bad) out.push(...this.error(bad));
				else out.push(line(t('√ ', 'ok'), file, t(`  project ${this.file.project} · ${names.join(', ')}`, 'dim')));
				continue;
			}
			const s = saved.find((s) => `${s.name}.kdl` === file);
			if (s) {
				results.push({ file: `${this.home}/.pm3/configs/${file}`, ok: true, name: s.name });
				out.push(line(t('√ ', 'ok'), file, t(`  ${s.exec} · ${s.active ? 'active' : 'saved as stopped'}`, 'dim')));
			} else {
				const error = 'No such file or directory (os error 2)';
				results.push({ file, ok: false, error });
				out.push(line(t('× ', 'err'), file), line('    ', t(error, 'err')));
			}
		}
		const failed = results.filter((r) => !r.ok).length;
		if (this.json) return [line(JSON.stringify({ ok: failed === 0, dir: `${this.home}/.pm3/configs`, files: results }))];
		out.push(line(t(`${wanted.length} checked, ${failed} invalid${failed ? ' · pm3 revive and pm3 up change nothing while a file is invalid' : ''}`, 'dim')));
		return out;
	}

	/** `pm3 check --effective`: the project file with every setting pm3 will use. */
	private effective(files: string[]): Line[] {
		const given = files[0] ?? INFRA_FILE;
		if (this.inProject(given) !== INFRA_FILE) return this.cannotRead(given);
		const bad = this.problems(undefined);
		if (bad) return this.error(bad);
		const confs = this.file.defs.map((d) => this.confOf(d, undefined).conf);
		if (this.json) return [line(JSON.stringify({ ok: true, files: [{ file: this.infraPath, project: this.file.project, entities: confs.map((c) => c.name) }] }))];
		return renderProject(this.file.project, confs, true).map((l) => pre([t(l, l.startsWith('//') ? 'dim' : undefined)]));
	}

	// ── The project file ───────────────────────────────────────────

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
			if (name === INFRA_FILE) return this.file.text.map((l) => pre([t(l, l.trimStart().startsWith('//') ? 'dim' : undefined)]));
			const vars = this.envFiles[name];
			if (vars) return Object.entries(vars).map(([k, v]) => line(`${k}=${v}`));
			return [line(t(`cat: ${f}: only ${INFRA_FILE} and the .env files have contents in this demo`, 'err'))];
		});
	}

	private cannotRead(given: string): Line[] {
		return this.error(
			report(
				`cannot read ${given}`,
				[['cause', 'No such file or directory (os error 2)']],
				[
					'run pm3 up where the file is, or name it: pm3 up path/to/infra.pm3.kdl',
					'write one from what runs now: pm3 export  (from PM2: pm3 import --to infra.pm3.kdl)'
				]
			)
		);
	}

	/** The env file of a definition under `--env`, by name. */
	private envFileOf(d: Def, env: string | undefined): string | undefined {
		if (d.envFile === undefined) return undefined;
		return d.envFile.replace(/^\.\//, '') + (env ? `.${env}` : '');
	}

	/** What `pm3 up` checks in the file before anything else: here, the env files. */
	private problems(env: string | undefined): Report | undefined {
		const text = this.file.text;
		const details: [string, string][] = [];
		for (const d of this.file.defs) {
			const file = this.envFileOf(d, env);
			if (file === undefined || this.envFiles[file]) continue;
			const from = text.findIndex((l) => l.startsWith(`${d.kind} "${d.name}" `));
			const at = text.findIndex((l, i) => i > from && l.trimStart().startsWith('env-file '));
			const why = env ? ` (--env ${env} of "${d.envFile}")` : '';
			details.push([`line ${at + 1}`, `${d.name}: env file ${this.cwd}/${file} does not exist${why}`]);
		}
		if (!details.length) return undefined;
		return report(`${INFRA_FILE} is not valid (${details.length} problem${details.length === 1 ? '' : 's'}); nothing was changed`, details);
	}

	/** A block of the file as the daemon will hold it: paths resolved, defaults filled in. */
	private confOf(d: Def, env: string | undefined): { conf: Conf; vars: Record<string, string>; envPath?: string } {
		const [program, ...args] = splitWords(d.run);
		const exec = program.includes('/') ? this.abs(program) : `/usr/bin/${program}`;
		const file = this.envFileOf(d, env);
		const memory = d.maxMemory === undefined ? undefined : parseSize(d.maxMemory);
		const conf: Conf = {
			...defaults(d.kind),
			kind: d.kind,
			name: d.name,
			exec,
			args,
			cwd: this.cwd,
			active: !d.inactive,
			instances: d.kind === 'cluster' ? (d.instances ?? 1) : 1,
			...(d.port !== undefined ? { port: d.port } : {}),
			...(d.health !== undefined ? { health: d.health } : {}),
			...(d.cron !== undefined ? { cron: d.cron } : {}),
			...(d.schedule !== undefined ? { schedule: d.schedule } : {}),
			...(typeof memory === 'number' ? { maxMemory: memory } : {}),
			...(file ? { envFile: `${this.cwd}/${file}` } : {}),
			project: this.file.project,
			infraFile: this.infraPath
		};
		return { conf, vars: file ? { ...this.envFiles[file] } : {}, envPath: file ? `${this.cwd}/${file}` : undefined };
	}

	/** apply.rs (daemon) `compare` and the orphans: what pm3 up would do. */
	private plan(env: string | undefined, opts: Record<string, string | true>): PlanEntry[] | Report {
		const infraFile = this.infraPath;
		const mine = (p: Proc) => p.infraFile === infraFile;
		const taken: [string, string][] = [];
		const plan: PlanEntry[] = [];
		for (const d of this.file.defs) {
			const { conf, vars, envPath } = this.confOf(d, env);
			const existing = this.entities().find((e) => e[0].name === d.name) ?? [];
			const head = existing[0];
			if (head && !mine(head) && !opts['--adopt']) {
				taken.push([
					`${head.name} (${head.id})`,
					head.infraFile ? `it belongs to project ${head.project} (${head.infraFile})` : 'it was started by hand'
				]);
				continue;
			}
			const entry: PlanEntry = {
				name: d.name,
				kind: d.kind,
				change: 'create',
				restart: conf.active && conf.kind !== 'job',
				settings: [],
				env: { added: [], changed: [], removed: [] },
				envFile: envPath,
				envKeys: Object.keys(vars).sort(),
				existing,
				conf,
				vars,
				step: 'create'
			};
			plan.push(entry);
			if (!head) continue;
			entry.id = head.id;
			const want = { ...this.baseEnv(), ...vars };
			const now = settingLines({ ...head, instances: head.instances });
			entry.settings = settingLines(conf).flatMap(([setting, to], i) => (now[i]?.[0] === setting && now[i][1] !== to ? [{ setting, from: now[i][1], to }] : []));
			if (head.kind !== conf.kind) entry.settings = [];
			entry.env = {
				added: Object.keys(want).filter((k) => !(k in head.env)),
				changed: Object.keys(want).filter((k) => k in head.env && head.env[k] !== want[k]),
				removed: Object.keys(head.env).filter((k) => !(k in want))
			};
			const envChanged = entry.env.added.length + entry.env.changed.length + entry.env.removed.length > 0;
			const differs = entry.settings.some((c) => !['infra-file', 'project', 'instances'].includes(c.setting)) || envChanged;
			const stalled = head.active && conf.kind !== 'job' && !existing.some((p) => p.running);
			if (head.kind !== conf.kind) {
				entry.note = `${head.kind} -> ${conf.kind}`;
				entry.step = 'replace';
			} else if (differs) {
				entry.step = conf.active ? 'restart' : head.active ? 'stop' : 'record';
			} else if (stalled) {
				entry.note = 'not running; will be started';
				entry.step = 'start';
			} else if (opts['--restart'] && conf.active) {
				entry.note = 'restarted because of --restart';
				entry.step = 'restart';
			} else if (entry.settings.length) {
				entry.step = 'record';
			} else {
				entry.step = undefined;
			}
			entry.change = differs || entry.settings.length ? 'update' : 'unchanged';
			entry.restart = entry.step === 'restart' || entry.step === 'start' || entry.step === 'replace';
		}
		if (taken.length) {
			return report(`${taken.length === 1 ? 'a name is' : `${taken.length} names are`} already taken; nothing was changed`, taken, [
				'if they are the same processes, let this project take them over: pm3 up --adopt (add --dry-run to see what would change)',
				'if not, use other names in the project file, or remove the old ones: pm3 delete NAME'
			]);
		}
		for (const e of this.entities()) {
			const head = e[0];
			if (!mine(head) || this.file.defs.some((d) => d.name === head.name)) continue;
			plan.push({
				name: head.name,
				id: head.id,
				kind: head.kind,
				change: opts['--prune'] ? 'remove' : 'orphan',
				restart: false,
				settings: [],
				env: { added: [], changed: [], removed: [] },
				envKeys: [],
				existing: e,
				step: opts['--prune'] ? 'remove' : undefined
			});
		}
		return plan;
	}

	/** apply.rs (CLI) `render_plan`. */
	private renderPlan(plan: PlanEntry[], env: string | undefined): Line[] {
		const signs: Record<Change, [string, Tone]> = {
			create: ['+', 'ok'],
			update: ['~', 'warn'],
			unchanged: ['=', 'dim'],
			remove: ['-', 'err'],
			orphan: ['?', 'warn']
		};
		const rows: GridCell[][] = plan.map((e) => {
			const fact =
				e.change === 'create'
					? e.restart || e.kind === 'job'
						? 'new'
						: 'new, not started (active #false)'
					: e.change === 'update'
						? e.restart
							? e.kind === 'cluster'
								? 'changed, restarts one instance at a time'
								: 'changed, restarts'
							: 'changed, no restart'
						: e.change === 'unchanged'
							? 'unchanged'
							: e.change === 'remove'
								? 'not in the file any more: deleted'
								: 'not in the file any more: kept (--prune deletes it)';
			const facts = [fact, ...(e.note ? [e.note] : [])];
			if (e.envFile) {
				const near = e.envFile.startsWith(`${this.cwd}/`) ? e.envFile.slice(this.cwd.length + 1) : e.envFile;
				facts.push(`env ${near}${e.change === 'create' && e.envKeys.length ? ` (${e.envKeys.join(', ')})` : ''}`);
			}
			const lines = [facts.join(' · ')];
			if (e.change === 'update') {
				const vars = [...e.env.added.map((n) => `+${n}`), ...e.env.changed.map((n) => `~${n}`), ...e.env.removed.map((n) => `-${n}`)];
				const w = Math.max(vars.length ? 9 : 0, ...e.settings.map((c) => c.setting.length));
				for (const c of e.settings) lines.push(`  ${c.setting.padEnd(w)}  ${c.from || '(empty)'} → ${c.to || '(empty)'}`);
				if (vars.length) lines.push(`  ${'variables'.padEnd(w)}  ${vars.join(' ')}`);
			}
			const [sign, tone] = signs[e.change];
			return [
				{ text: sign, tone },
				{ text: `${e.name}${e.id !== undefined ? ` (${e.id})` : ''}${e.kind !== 'process' ? ` ${e.kind}` : ''}`, tone: 'bold' },
				{ text: lines.join('\n'), tone: e.change === 'unchanged' ? 'dim' : undefined }
			];
		});
		const count = (c: Change) => plan.filter((e) => e.change === c).length;
		const parts = [`${count('create')} new`, `${count('update')} changed`, `${count('unchanged')} unchanged`];
		if (count('remove')) parts.push(`${count('remove')} deleted`);
		return [
			line(t(`project ${this.file.project}`, 'bold'), ' ', t(this.infraPath, 'dim'), ...(env ? [t(` · --env ${env}`, 'dim')] : [])),
			...grid([{ head: ' ' }, { head: 'NAME' }, { head: 'CHANGE' }], rows, [[t(`plan: ${parts.join(', ')}`, 'dim')]])
		];
	}

	/** One entity's step (daemon apply.rs `act`), with its note. */
	private act(e: PlanEntry): Outcome {
		const conf = e.conf;
		const id = e.id ?? this.nextId;
		const name = e.name;
		const o: Outcome = { target: name, id, name, ms: 0 };
		const plural = (n: number) => (n === 1 ? '' : 's');
		if (e.step === 'remove') {
			o.ms = e.existing.some((p) => p.running) ? between(180, 460) : 0;
			this.procs = this.procs.filter((p) => !e.existing.includes(p));
			o.note = 'deleted';
			return o;
		}
		if (!conf) return o;
		if (e.step === 'create' || e.step === 'replace') {
			if (e.step === 'replace') this.procs = this.procs.filter((p) => !e.existing.includes(p));
			this.spawn({ ...conf, env: { ...this.baseEnv(), ...e.vars } }, id);
			o.ms = conf.active && conf.kind !== 'job' ? between(5, 15) : 0;
			o.note = e.step === 'replace' ? `now a ${conf.kind}` : conf.active ? 'created and started' : 'created; not started (active #false)';
			return o;
		}
		const want = conf.kind === 'cluster' ? Math.max(1, conf.instances) : 1;
		const kept = e.existing.filter((p) => (p.instance ?? 0) < want);
		const removed = e.existing.filter((p) => (p.instance ?? 0) >= want);
		this.procs = this.procs.filter((p) => !removed.includes(p));
		const env = { ...this.baseEnv(), ...e.vars };
		for (const p of kept) Object.assign(p, conf, { env: { ...env }, instance: p.instance });
		const added: Proc[] = [];
		for (let k = 0; k < want; k++) {
			if (kept.some((p) => (p.instance ?? 0) === k)) continue;
			const p = this.copy({ ...conf, env, running: false }, id, conf.kind === 'cluster' ? k : undefined);
			this.procs.push(p);
			added.push(p);
		}
		this.sort();
		const rolling = kept.length > 1 || (kept.length === 1 && added.length > 0);
		let note: string;
		switch (e.step) {
			case 'restart':
				for (const p of kept) {
					if (p.running && p.kind !== 'job') this.recordRestart(p, 'pm3 up');
					this.launch(p);
				}
				o.ms = kept.some((p) => p.kind !== 'job') ? between(300, 650) * (rolling ? kept.length : 1) : 0;
				note = rolling ? `restarted ${kept.length} instance${plural(kept.length)} one by one` : 'restarted';
				break;
			case 'start':
				for (const p of kept) this.launch(p);
				o.ms = between(6, 14);
				note = 'was not running; started';
				break;
			case 'stop':
				for (const p of kept) {
					if (p.running) o.ms = between(180, 460);
					if (p.kind === 'job') this.cancelRun(p);
					p.running = false;
				}
				note = 'stopped (active #false)';
				break;
			default:
				note = 'updated; not restarted';
		}
		if (e.step !== 'stop' && conf.active && conf.kind !== 'job') for (const p of added) this.launch(p);
		if (added.length) note += `; ${added.length} instance${plural(added.length)} added`;
		if (removed.length) note += `; ${removed.length} instance${plural(removed.length)} removed`;
		o.note = note;
		return o;
	}

	/** `pm3 up` (also `pm3 apply`). `showPlan` is false for pm3 init, which has shown it. */
	private up(args: string[], opts: Record<string, string | true>, showPlan = true): Line[] {
		const given = args[0] ?? INFRA_FILE;
		if (args.length > 1) return this.unexpected(findCommand('up')!, args[1]);
		if (this.inProject(given) !== INFRA_FILE) return this.cannotRead(given);
		const env = typeof opts['--env'] === 'string' ? opts['--env'] : undefined;
		const bad = this.problems(env);
		if (bad) return this.error(bad);
		const plan = this.plan(env, opts);
		if (!Array.isArray(plan)) return this.error(plan);
		const json = (e: PlanEntry) => ({
			name: e.name,
			id: e.id ?? null,
			kind: e.kind,
			change: e.change,
			restart: e.restart,
			settings: e.settings,
			env: e.env,
			env_file: e.envFile ?? null,
			env_keys: e.envKeys,
			note: e.note ?? null
		});
		const head = { infra_file: this.infraPath, env: env ?? null };
		const out: Line[] = showPlan && !this.json ? this.renderPlan(plan, env) : [];
		if (opts['--dry-run']) {
			if (this.json) return [line(JSON.stringify({ ok: true, ...head, dry_run: true, plan: plan.map(json) }))];
			out.push(line(t('dry run: nothing was changed', 'dim')));
			return out;
		}
		const results = plan.filter((e) => e.step).map((e) => this.act(e));
		// Like the real one, it saves its project's entities and leaves the rest alone.
		const project = this.file.project;
		this.manifest[project] = Object.fromEntries(this.file.defs.filter((d) => d.kind === 'cluster').map((d) => [d.name, d.instances ?? 1]));
		const ids = new Set(this.procs.filter((p) => p.infraFile === this.infraPath).map((p) => p.id));
		const gone = new Set(plan.filter((e) => e.step === 'remove').map((e) => e.id));
		this.saved = [
			...(this.saved ?? []).filter((s) => !ids.has(s.id) && !gone.has(s.id)),
			...this.procs.filter((p) => ids.has(p.id)).map((p) => this.snapshot(p))
		];
		if (this.json) return [line(JSON.stringify({ ok: true, ...head, dry_run: false, plan: plan.map(json), action: 'applied', results }))];
		if (!results.length) {
			out.push(line(t('√ ', 'ok'), 'nothing to do: the processes already match the file'));
			return out;
		}
		out.push(line(''), ...this.batch('applied', results), line(t('saved to ~/.pm3/configs; they start at boot with pm3', 'dim')));
		return out;
	}

	/**
	 * `pm3 init`. The real one asks in the terminal (arrow keys, Enter); the demo
	 * plays a recording of one run with --add and then does what it would do.
	 */
	private init(file: string | undefined, add: boolean, yes: boolean): Line[] {
		const given = file ?? INFRA_FILE;
		if (this.inProject(given) !== INFRA_FILE) {
			return this.error(report(`this demo can only write ${INFRA_FILE}`, [['given', given]], ['run it without a file name: pm3 init --add']));
		}
		if (!add) {
			return this.error(
				report(`${this.infraPath} exists`, [], ['add an entity to it: pm3 init --add', 'or change it in an editor, then: pm3 up --dry-run'])
			);
		}
		const taken = this.file.defs.map((d) => d.name);
		const free = (base: string, also: string[] = []) => {
			let name = base;
			for (let n = 2; [...taken, ...also].includes(name); n++) name = `${base}-${n}`;
			return name;
		};
		// What the demo project has: package.json with a start script, server.js, app.py and backup.sh.
		const found = [
			['npm run start', 'package.json'],
			['node server.js', 'server.js'],
			['python3 app.py', 'Python'],
			['./backup.sh', 'executable script']
		];
		if (yes) {
			const entity: InitEntity = { name: free('app'), run: found[0][0], port: 8080, instances: 1, envFile: true };
			this.file = appendInit(this.file, [entity]);
			const applied = this.up([], {}, false);
			if (this.json) return applied;
			return [line(t('√ ', 'ok'), `${this.infraPath} written: ${initKind(entity)} ${entity.name} (${entity.run})`), ...applied];
		}

		const entities: InitEntity[] = [
			{ name: 'admin', run: 'python3 app.py', port: 8000, instances: 1, envFile: true },
			{ name: free('nightly', ['admin']), run: './bin/sync', instances: 1, schedule: '0 3 * * *', envFile: true }
		];
		const next = appendInit(this.file, entities);
		const bar = t('│', 'dim');
		const gap = line(bar);
		const ask = (question: string, answer: string, aside = ''): Line[] => [
			line(t('√', 'ok'), '  ', t(question, 'bold')),
			line(bar, '  ', t(answer), ...(aside ? [t(`  ${aside}`, 'dim')] : [])),
			gap
		];
		const remark = (text: string): Line[] => [line(bar, '  ', t(text, 'dim')), gap];
		const note = (title: string, body: Line[]): Line[] => [
			line(t('√', 'ok'), '  ', t(title, 'bold'), t(` ${'─'.repeat(Math.max(4, 44 - title.length))}`, 'dim')),
			gap,
			...body.map((l) => (l[0]?.frame ? framed : pre)([t('│  ', 'dim'), ...l])),
			gap,
			line(t(`├${'─'.repeat(47)}`, 'dim')),
			gap
		];
		this.file = next;
		const plan = this.plan(undefined, {});
		const planLines = Array.isArray(plan) ? this.renderPlan(plan, undefined) : [line(t(`no plan: ${plan.message}`, 'warn'))];
		const out: Line[] = [
			line(t('# A recording of one pm3 init --add. In a real terminal you pick each answer with the arrow keys and Enter.', 'dim')),
			line(t('┌', 'dim'), '  ', t('pm3 init', 'brand')),
			gap,
			...ask('Name', 'admin', `(typed; ${free('app')} was offered)`),
			...ask('What to run?', 'python3 app.py', `(found: ${found.map(([c]) => c).join(', ')}, Own command…)`),
			...ask('Is it a web application?', 'Yes', '(it listens on a port)'),
			...ask('Port', '8000', '(typed; 3000 was offered)'),
			...ask('How many instances?', 'One', '(One, One per core (4), Other…)'),
			...ask('Also a job on a schedule?', 'Every night at 03:00', '(No, Every night at 03:00, Own schedule…)'),
			...remark(`next runs: ${nextRuns('0 3 * * *', 3).join(' · ')}`),
			...ask('What does the job run?', './bin/sync', '(typed)'),
			...note(INFRA_FILE, next.text.map((l) => [t(l, l.trimStart().startsWith('//') ? 'dim' : undefined)])),
			...note('pm3 up --dry-run', planLines),
			...ask('What next?', 'Start it now (pm3 up)', `(Only write ${INFRA_FILE}, Cancel)`).slice(0, 2),
			line(t('└', 'dim'), '  ', `${INFRA_FILE} written · starting`)
		];
		out.push(...this.up([], {}, false));
		out.push(line(t(`# cat ${INFRA_FILE} shows the file; pm3 ls shows admin and nightly in project ${this.file.project}`, 'dim')));
		return out;
	}

	private export(args: string[], opts: Record<string, string | true>): Line[] {
		const given = args[0] ?? INFRA_FILE;
		const stdout = given === '-';
		const withEnv = opts['--with-env'] === true;
		if (stdout && withEnv) {
			return this.error(report('--with-env needs a file to put the env files next to', [], ['name the infra file instead of -']));
		}
		if (!this.procs.length) {
			return this.error(
				report('pm3 manages no processes; there is nothing to export', [], [
					'start some first (pm3 start ...), or take them from PM2: pm3 import --to infra.pm3.kdl'
				])
			);
		}
		let heads = this.entities().map((e) => e[0]);
		if (typeof opts['--only'] === 'string') {
			const names = opts['--only'].split(',').filter(Boolean);
			const picked: Proc[] = [];
			for (const n of names) {
				const hit = this.find(n)[0];
				if (!hit) return this.error(this.notFound(n));
				if (!picked.includes(hit)) picked.push(hit);
			}
			heads = picked;
		}

		const near = (path: string) => (path === this.cwd ? '.' : path.startsWith(`${this.cwd}/`) ? `.${path.slice(this.cwd.length)}` : path);
		const base = this.baseEnv();
		const envFiles: [string, Record<string, string>][] = [];
		const missing: [string, string[]][] = [];
		const confs = heads.map((p): Conf => {
			const own = Object.fromEntries(Object.entries(p.env).filter(([k, v]) => base[k] !== v));
			let envFile = p.envFile ? near(p.envFile) : undefined;
			if (!envFile && Object.keys(own).length) {
				const file = `.env.${p.name}`;
				envFile = `./${file}`;
				if (withEnv) envFiles.push([file, own]);
				else if (!this.envFiles[file]) missing.push([file, Object.keys(own).sort()]);
			}
			return {
				...p,
				exec: p.exec.startsWith('/usr/bin/') ? p.exec.slice('/usr/bin/'.length) : near(p.exec),
				args: p.infraFile ? p.args : p.args.map(near),
				cwd: near(p.cwd),
				logDir: p.logDir === undefined ? undefined : near(p.logDir),
				envFile
			};
		});
		const projects = [...new Set(heads.map((p) => p.project))];
		const project = projects.length === 1 && projects[0] ? projects[0] : 'app';
		const text = renderProject(project, confs, opts['--full'] === true);
		if (stdout) return text.map((l) => pre([t(l, l.startsWith('//') ? 'dim' : undefined)]));

		if (this.inProject(given) !== INFRA_FILE) {
			return this.error(report(`this demo can only write ${INFRA_FILE}`, [['given', given]], ['print it instead: pm3 export -']));
		}
		if (!opts['--force']) {
			const exist = [INFRA_FILE, ...envFiles.map(([f]) => f).filter((f) => this.envFiles[f])];
			return this.error(
				report('already exists; nothing was written', [['files', exist.map((f) => `${this.cwd}/${f}`).join('\n')]], [
					'write somewhere else, or replace them: --force'
				])
			);
		}
		for (const [file, vars] of envFiles) this.envFiles = { ...this.envFiles, [file]: vars };
		const owners = heads.every((p) => p.infraFile === this.infraPath);
		this.file = {
			project,
			text,
			defs: confs.map((c) => ({
				kind: c.kind,
				name: c.name,
				run: [c.exec, ...c.args].map(wordQuote).join(' '),
				...(c.kind === 'cluster' ? { instances: c.instances } : {}),
				...(c.port !== undefined ? { port: c.port } : {}),
				...(c.health !== undefined ? { health: c.health } : {}),
				...(c.schedule !== undefined ? { schedule: c.schedule } : {}),
				...(c.envFile !== undefined ? { envFile: c.envFile } : {}),
				...(c.maxMemory !== undefined ? { maxMemory: formatSize(c.maxMemory) } : {}),
				...(c.cron !== undefined ? { cron: c.cron } : {}),
				...(!c.active ? { inactive: true } : {})
			}))
		};
		const names = confs.map((c) => c.name);
		if (this.json) {
			return [
				line(
					JSON.stringify({
						ok: true,
						file: this.infraPath,
						processes: names,
						env_files: envFiles.map(([f]) => `${this.cwd}/${f}`),
						missing_env_files: missing.map(([f, variables]) => ({ file: `${this.cwd}/${f}`, variables }))
					})
				)
			];
		}
		const out: Line[] = [line(t('√ ', 'ok'), `${this.infraPath} written: ${names.join(', ')}`)];
		for (const [f, vars] of envFiles) {
			const n = Object.keys(vars).length;
			out.push(line(t('▲ ', 'warn'), `${this.cwd}/${f} written (${n} variable${n === 1 ? '' : 's'}) · keep it out of git`));
		}
		for (const [f, keys] of missing) out.push(line(t('▲ ', 'warn'), `${this.cwd}/${f} does not exist yet; it needs: ${keys.join(', ')}`));
		if (missing.length) out.push(line('  pm3 up needs these files; --with-env --force writes them with the current values'));
		out.push(
			owners
				? line(t('next:', 'cyan'), ' pm3 up --dry-run   shows that the processes already match the file')
				: line(t('next:', 'cyan'), ' pm3 up --adopt --dry-run   shows what changes when the file takes these processes over')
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

	/** update.rs: the demo runs the latest release, so there is nothing newer. */
	private update(args: string[], opts: Record<string, string | boolean>): Line[] {
		const tag = args[0];
		if (tag !== undefined) {
			if (!/^[A-Za-z0-9._-]+$/.test(tag)) {
				return this.error(report(`'${tag}' is not a release tag`, [], ['name one like v0.7.1; see pm3 update --check']));
			}
			const m = /^v?(\d+)\.(\d+)(?:\.(\d+))?$/.exec(tag);
			const [major, minor, patch] = m ? [+m[1], +m[2], +(m[3] ?? 0)] : [-1, -1, -1];
			if (major === 0 && minor < 7) {
				return this.error(
					report(`pm3 ${major}.${minor}.${patch} cannot read the files pm3 0.8.3 wrote`, [], [
						'go back to 0.6 only from a backup of ~/.pm3 taken before the update'
					])
				);
			}
			if (!((major === 0 && minor === 7 && patch <= 2) || (major === 0 && minor === 8 && patch <= 3))) {
				return this.error(report(`there is no release ${tag}`, [], ['the releases: https://github.com/StegailoDev/pm3/releases']));
			}
		}
		const url = 'https://github.com/StegailoDev/pm3/releases/tag/v0.8.3';
		if (this.json) {
			return [line(JSON.stringify({ current: '0.8.3', latest: '0.8.3', newer: false, tag: 'v0.8.3', url }))];
		}
		if (tag !== undefined && !opts['--check']) {
			return [
				line(t(`pm3 update installs ${tag} with its install.sh and restarts every pm3 service;`, 'dim')),
				line(t('the demo has no server to install on. See ', 'dim'), t('/docs/getting-started/updating/', 'brand'))
			];
		}
		return [line(t('√', 'ok'), ' pm3 0.8.3 is up to date (the latest release is v0.8.3)')];
	}

	private completions(args: string[]): Line[] {
		const shell = args[0];
		if (!shell || !SHELLS.includes(shell)) {
			return [
				line(t('error:', 'err'), shell ? ` invalid value '${shell}' for '<SHELL>'` : ' the following required arguments were not provided:'),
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
		if (spec.name === 'start') return 'pm3 start [OPTIONS] <PROGRAM [ARGS]>...';
		if (spec.name === 'job') return 'pm3 job [OPTIONS] <COMMAND>';
		return [
			'pm3',
			spec.name,
			'[OPTIONS]',
			...spec.args.filter((a) => a.kind !== 'args').map((a) => (a.required ? `<${a.name}>` : `[${a.name}]`))
		].join(' ');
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
		out.push(line(t('Try ', 'dim'), t('pm3 help up', 'brand'), t(' for options and examples.', 'dim')));
		return out;
	}

	private help(): Line[] {
		const row = (cmd: string, what: string) => line('  ', t(cmd, 'brand'), ' '.repeat(Math.max(1, 30 - cmd.length)), what);
		return [
			line(t('A simulated shell. The daemon runs project shop (api, a web cluster, a backup job) and worker.', 'dim')),
			line(''),
			row('pm3 ls', 'the project tree; --flat for one row per copy'),
			row(`cat ${INFRA_FILE}`, 'the project file: process, cluster, job'),
			row('pm3 up --dry-run', 'what pm3 up would change; drop --dry-run to do it'),
			row('pm3 scale web +2', 'two more instances, ports 3004 and 3005'),
			row('pm3 reload web', 'restart one instance at a time'),
			row('pm3 job run backup', 'run the job now; pm3 job history backup'),
			row('pm3 logs backup --run last', 'the output of one run'),
			row('pm3 stop web:2', 'one instance; @shop is the whole project'),
			row('pm3 describe api', 'its settings, schedule, why it last restarted'),
			row('pm3 down', 'stop the project; pm3 up brings it back'),
			row('pm3 init --add', 'add to the file by answering five questions'),
			row('pm3 help <command>', 'options and examples'),
			line('  ', t('clear', 'brand'), ', ', t('reset', 'brand'), ' '.repeat(17), 'clear the screen / reset the demo'),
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

	/** Names a target may be: entities, instances, projects, `all`. */
	private targetWords() {
		return [
			...new Set([
				...this.procs.map((p) => p.name),
				...this.procs.filter((p) => p.instance !== undefined).map((p) => this.display(p)),
				...this.projects().map((p) => `@${p}`),
				'all'
			])
		];
	}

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
		const fresh = (list: string[]) => list.filter((n) => n.startsWith(current) && !words.includes(n));
		// After `--`, words belong to the program; pm3's options still complete before it.
		if (spec.name === 'start' && after.includes('--')) return [];
		if (current.startsWith('-') && !(spec.name === 'scale' && /^-\d*$/.test(current) && after.length === 1)) {
			return [...spec.options, ...GLOBAL_OPTIONS].flatMap((o) => [o.flag, ...(o.short ? [o.short] : [])]).filter((f) => f.startsWith(current) && !words.includes(f));
		}
		const heads = this.entities().map((e) => e[0]);
		if (spec.name === 'job') {
			if (after.length === 0) return ['run', 'history', 'cancel'].filter((a) => a.startsWith(current));
			return after.length === 1 ? fresh(heads.filter((p) => p.kind === 'job').map((p) => p.name)) : [];
		}
		if (spec.name === 'scale') return after.length === 0 ? fresh(heads.filter((p) => p.kind === 'cluster').map((p) => p.name)) : ['+1', '-1'].filter((n) => n.startsWith(current));
		if (spec.name === 'down') return fresh(this.projects());
		if (spec.args.some((a) => a.kind === 'targets' || a.kind === 'target')) return fresh(this.targetWords());
		if (spec.name === 'completions') return SHELLS.filter((s) => s.startsWith(current));
		if (spec.name === 'check') return fresh([INFRA_FILE, ...[...new Set((this.saved ?? []).map((s) => `${s.name}.kdl`))]]);
		if (spec.name === 'up' || spec.name === 'export' || spec.name === 'init') return fresh([INFRA_FILE]);
		if (spec.name === 'start') return ['server.js', 'app.py', './bin/worker'].filter((n) => n.startsWith(current));
		return [];
	}

	/** What a target word names, for the explanation. */
	private targetNote(w: string, help: string) {
		if (w === 'all') return 'Every process, job and instance.';
		if (w.startsWith('@')) {
			const n = this.procs.filter((p) => p.project === w.slice(1)).length;
			return n ? `Every entity of project ${w.slice(1)}.` : `${help} No project called ${w.slice(1)} here.`;
		}
		const hits = this.find(w);
		const p = hits[0];
		if (!p) return `${help} Nothing called ${w} here yet.`;
		if (/:\d+$/.test(w)) return `Instance ${p.instance} of the cluster ${p.name}.`;
		if (p.kind === 'cluster') return `The cluster ${p.name}: all ${hits.length} instances.`;
		return `The ${p.kind} ${p.name} in this demo.`;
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
			if (opt && !(programSeen && opt.flag === '--port') && !(spec.name === 'scale' && /^-\d+$/.test(w))) {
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
					note: w.startsWith('-') ? 'Not a pm3 option (or --port after the program), so it goes to your program.' : 'Passed to your program.'
				});
				continue;
			}
			if (w.startsWith('-') && !(spec.name === 'scale' && /^-\d+$/.test(w))) {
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
				tokens.push({ text: w, role: 'target', note: this.targetNote(w, arg.help) });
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
			} else if (arg.kind === 'word' && spec.name === 'job' && positional === 1) {
				const notes: Record<string, string> = {
					run: 'Run the job now, outside its schedule.',
					history: 'Show its last runs: when, how long, the result.',
					runs: 'Alias of history.',
					cancel: 'Stop the run in progress.'
				};
				tokens.push({ text: w, role: notes[w] ? 'command' : 'error', note: notes[w] ?? 'Not a job command: run, history or cancel.' });
			} else {
				tokens.push({ text: w, role: 'argument', note: arg.help });
			}
		}
		return tokens;
	}
}
