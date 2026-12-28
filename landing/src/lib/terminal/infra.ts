// The demo's project file, infra.pm3.kdl: what the simulated `pm3 up`,
// `pm3 down`, `pm3 export` and `pm3 init` read and write. The real format is
// in pm3-common/src/format.rs; init's blocks in pm3/src/tcp_connector/init.rs.

export const INFRA_FILE = 'infra.pm3.kdl';

export type Kind = 'process' | 'cluster' | 'job';

/** One entity of the project file, with only what the file says. */
export type Def = {
	kind: Kind;
	name: string;
	/** The command line, split like a shell would. */
	run: string;
	instances?: number;
	port?: number;
	health?: string;
	schedule?: string;
	/** As written, relative to the file. */
	envFile?: string;
	/** As written: `500M`. */
	maxMemory?: string;
	cron?: string;
	/** `active #false`. */
	inactive?: boolean;
};

/** The file: its project, its entities and its text, one string per line. */
export type ProjectFile = { project: string; defs: Def[]; text: string[] };

export const quote = (s: string) => `"${s.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`;

const DEMO_DEFS: Def[] = [
	{ kind: 'process', name: 'api', run: 'node server.js', envFile: '.env', maxMemory: '500M', cron: '0 3 * * *' },
	{ kind: 'cluster', name: 'web', run: 'node web.js', instances: 4, port: 3000, health: 'http://127.0.0.1:{port}/health' },
	{ kind: 'job', name: 'backup', run: './backup.sh', schedule: '0 3 * * *' }
];

/** The demo's file as a person wrote it (the layout of format.rs's example). */
export const DEMO_PROJECT: ProjectFile = {
	project: 'shop',
	defs: DEMO_DEFS,
	text: [
		'project "shop"',
		'',
		'process "api" {',
		'    run "node server.js"',
		'    env-file ".env"',
		'    max-memory "500M"',
		'    cron "0 3 * * *"',
		'}',
		'',
		'cluster "web" {',
		'    run "node web.js"',
		'    instances 4',
		'    port 3000',
		'    health "http://127.0.0.1:{port}/health"',
		'}',
		'',
		'job "backup" {',
		'    run "./backup.sh"',
		'    schedule "0 3 * * *"',
		'}'
	]
};

/** Env files in the project directory: name to variables. */
export const DEMO_ENV_FILES: Readonly<Record<string, Record<string, string>>> = {
	'.env': { DATABASE_URL: 'postgres://localhost/shop', LOG_LEVEL: 'debug' },
	'.env.production': { DATABASE_URL: 'postgres://db/shop', LOG_LEVEL: 'info' }
};

/** What `pm3 init` writes for one entity (init.rs `Entity::render`). */
export type InitEntity = { name: string; run: string; port?: number; instances: number; schedule?: string; envFile: boolean };

export function initKind(e: InitEntity): Kind {
	return e.schedule ? 'job' : e.instances > 1 ? 'cluster' : 'process';
}

export function initBlock(e: InitEntity): string[] {
	const out = [`${initKind(e)} ${quote(e.name)} {`, `    run ${quote(e.run)}`];
	if (e.schedule) out.push(`    schedule ${quote(e.schedule)}`);
	if (e.instances > 1) out.push(`    instances ${e.instances}`);
	if (e.port !== undefined) {
		out.push(`    port ${e.port}`, '    health "tcp:{port}"', '    // when it answers /health: health "http://127.0.0.1:{port}/health"');
	}
	out.push(e.envFile ? '    env-file ".env"' : '    // env-file ".env"');
	if (e.schedule) out.push('    // timeout "1h"', '    // retries 2');
	else out.push('    // max-memory "512M"', '    // depends-on "db"');
	out.push('}');
	return out;
}

export function initDef(e: InitEntity): Def {
	return {
		kind: initKind(e),
		name: e.name,
		run: e.run,
		...(e.schedule ? { schedule: e.schedule } : {}),
		...(e.instances > 1 ? { instances: e.instances } : {}),
		...(e.port !== undefined ? { port: e.port, health: 'tcp:{port}' } : {}),
		...(e.envFile ? { envFile: '.env' } : {})
	};
}

/** A new file from `pm3 init` (init.rs `compose`). */
export function composeInit(project: string, entities: InitEntity[]): ProjectFile {
	const text = ['// pm3 up starts this project, pm3 down stops it; pm3 check shows every setting.', `project ${quote(project)}`];
	for (const e of entities) text.push('', ...initBlock(e));
	text.push('', '// Another one:', '// process "worker" {', '//     run "python3 worker.py"', '// }');
	return { project, defs: entities.map(initDef), text };
}

/** `existing` with blocks added at its end (init.rs `append`). */
export function appendInit(existing: ProjectFile, entities: InitEntity[]): ProjectFile {
	const text = [...existing.text];
	for (const e of entities) text.push('', ...initBlock(e));
	return { project: existing.project, defs: [...existing.defs, ...entities.map(initDef)], text };
}
