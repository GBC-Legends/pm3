// The demo's infra.pm3.kdl: what the simulated `pm3 apply`, `pm3 export` and
// `pm3 init` read and write. The real rules live in pm3-common/src/infra.rs.

export const INFRA_FILE = 'infra.pm3.kdl';

/** One process of the infra file, with paths as the file writes them. */
export type Def = {
	name: string;
	exec: string;
	args: string[];
	cwd: string;
	active: boolean;
	autorestart: boolean;
	maxRestarts: number;
	delayMs: number;
	stopExitCodes: number[];
	killTimeoutMs: number;
	/** As written: `500M`, or null for none. */
	maxMemory: string | null;
	cron: string | null;
	maxSize: number;
	logTimestamps: boolean;
	logDir: string | null;
	envFile: string | null;
};

/** What a new definition has when nothing else is said. */
export const DEFAULTS = {
	cwd: '.',
	active: true,
	autorestart: true,
	maxRestarts: 15,
	delayMs: 0,
	stopExitCodes: [] as number[],
	killTimeoutMs: 5000,
	maxMemory: null,
	cron: null,
	maxSize: 10,
	logTimestamps: false,
	logDir: null
} satisfies Partial<Def>;

export const DEMO_INFRA: readonly Def[] = [
	{ ...DEFAULTS, name: 'web', exec: 'node', args: ['server.js', '--port', '8080'], envFile: '.env' },
	{ ...DEFAULTS, name: 'jobs', exec: 'python3', args: ['app.py'], envFile: null }
];

/** Env files in the project directory: name to variables. */
export const DEMO_ENV_FILES: Readonly<Record<string, Record<string, string>>> = {
	'.env': { LOG_LEVEL: 'debug', PORT: '8080' },
	'.env.production': { DATABASE_URL: 'postgres://db/app', LOG_LEVEL: 'info', PORT: '8080' }
};

const quote = (s: string) => `"${s.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`;
const orNull = (s: string | null) => (s === null ? '#null' : quote(s));

/** The settings in file order, with values as KDL writes them. */
export function settingsOf(d: Def): [string, string][] {
	return [
		['exec', quote(d.exec)],
		['args', d.args.map(quote).join(' ')],
		['cwd', quote(d.cwd)],
		['active', `#${d.active}`],
		['restart', `autorestart=#${d.autorestart} max-restarts=${d.maxRestarts} min-uptime-ms=1000 delay-ms=${d.delayMs}`],
		['stop-exit-codes', d.stopExitCodes.length ? d.stopExitCodes.join(' ') : '#null'],
		['kill-timeout-ms', String(d.killTimeoutMs)],
		['max-memory', orNull(d.maxMemory)],
		['cron', orNull(d.cron)],
		['max-log-size-mb', String(d.maxSize)],
		['log-timestamps', `#${d.logTimestamps}`],
		['log-dir', orNull(d.logDir)],
		['env-file', orNull(d.envFile)]
	];
}

/** The file as `pm3 export` and `pm3 init` write it, one string per line. */
export function renderInfra(defs: readonly Def[]): string[] {
	const out = [
		'// The processes of this project. Start or update them with: pm3 apply',
		'// Every setting is required. Paths are relative to this file.'
	];
	for (const d of defs) {
		out.push('', `process ${quote(d.name)} format=4 {`);
		for (const [key, value] of settingsOf(d)) out.push(`    ${key} ${value}`.trimEnd());
		out.push('}');
	}
	return out;
}
