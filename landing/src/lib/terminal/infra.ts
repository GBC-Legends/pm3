// The demo's infra.pm3.kdl: what the simulated `pm3 apply` and `pm3 export`
// read and write. The real rules live in pm3-common/src/infra.rs.

export const INFRA_FILE = 'infra.pm3.kdl';

/** One process of the infra file, with paths as the file writes them. */
export type Def = {
	name: string;
	exec: string;
	args: string[];
	cwd: string;
	active: boolean;
	autorestart: boolean;
	killTimeoutMs: number;
	maxSize: number;
	envFile: string | null;
};

const base = { cwd: '.', active: true, autorestart: true, killTimeoutMs: 5000, maxSize: 10 };

export const DEMO_INFRA: readonly Def[] = [
	{ ...base, name: 'web', exec: 'node', args: ['server.js', '--port', '8080'], envFile: '.env' },
	{ ...base, name: 'jobs', exec: 'python3', args: ['app.py'], envFile: null }
];

/** Env files in the project directory: name to variables. */
export const DEMO_ENV_FILES: Readonly<Record<string, Record<string, string>>> = {
	'.env': { LOG_LEVEL: 'debug', PORT: '8080' },
	'.env.production': { DATABASE_URL: 'postgres://db/app', LOG_LEVEL: 'info', PORT: '8080' }
};

const quote = (s: string) => `"${s.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`;

/** The settings in file order, with values as KDL writes them. */
export function settingsOf(d: Def): [string, string][] {
	return [
		['exec', quote(d.exec)],
		['args', d.args.map(quote).join(' ')],
		['cwd', quote(d.cwd)],
		['active', `#${d.active}`],
		['restart', `autorestart=#${d.autorestart} max-restarts=15 min-uptime-ms=1000`],
		['kill-timeout-ms', String(d.killTimeoutMs)],
		['max-log-size-mb', String(d.maxSize)],
		['env-file', d.envFile === null ? '#null' : quote(d.envFile)]
	];
}

/** The file as `pm3 export` writes it, one string per line. */
export function renderInfra(defs: readonly Def[]): string[] {
	const out = [
		'// The processes of this project. Start or update them with: pm3 apply',
		'// Every setting is required. Paths are relative to this file.'
	];
	for (const d of defs) {
		out.push('', `process ${quote(d.name)} format=3 {`);
		for (const [key, value] of settingsOf(d)) out.push(`    ${key} ${value}`.trimEnd());
		out.push('}');
	}
	return out;
}
