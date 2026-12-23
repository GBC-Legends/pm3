import results from './benchmark-results.json';

export const BENCH = results;

/** The commit the pm3 binaries were built from. */
export const BENCH_PM3_COMMIT = '3c4a513';

export type Metric = {
	id: string;
	title: string;
	unit: string;
	pm3: number;
	pm2: number;
	/** How to read the bars. */
	better: 'lower' | 'higher';
	what: string;
	format: (n: number) => string;
};

const mib = (kib: number) => kib / 1024;
const fmtMiB = (n: number) => `${n < 10 ? n.toFixed(1) : Math.round(n)} MiB`;
const fmtMs = (n: number) => (n < 10 ? `${n.toFixed(1)} ms` : `${Math.round(n).toLocaleString('en-US')} ms`);
const fmtMB = (n: number) => `${n.toFixed(1)} MB`;

export const METRICS: Metric[] = [
	{
		id: 'idle-memory',
		title: 'Daemon memory, idle',
		unit: 'MiB',
		pm3: mib(BENCH.idleDaemonKiB.pm3),
		pm2: mib(BENCH.idleDaemonKiB.pm2),
		better: 'lower',
		what: 'Resident memory (VmRSS) of pm3-daemon and the PM2 God Daemon with no apps.',
		format: fmtMiB
	},
	{
		id: 'loaded-memory',
		title: `Daemon memory, ${BENCH.apps} apps`,
		unit: 'MiB',
		pm3: mib(BENCH.loadedDaemonKiB.pm3),
		pm2: mib(BENCH.loadedDaemonKiB.pm2),
		better: 'lower',
		what: `The same daemons while supervising ${BENCH.apps} Node.js HTTP servers.`,
		format: fmtMiB
	},
	{
		id: 'apps-memory',
		title: `Memory of the ${BENCH.apps} apps`,
		unit: 'MiB',
		pm3: mib(BENCH.appsKiB.pm3),
		pm2: mib(BENCH.appsKiB.pm2),
		better: 'lower',
		what: 'Total VmRSS of the supervised app processes. PM2 runs Node apps inside its own wrapper script; PM3 runs plain node.',
		format: fmtMiB
	},
	{
		id: 'cold-start',
		title: 'Daemon cold start',
		unit: 'ms',
		pm3: BENCH.coldStartMs.pm3,
		pm2: BENCH.coldStartMs.pm2,
		better: 'lower',
		what: 'From launching a fresh daemon until a CLI ping gets an answer. Median of 5.',
		format: fmtMs
	},
	{
		id: 'ping',
		title: 'CLI round trip (ping)',
		unit: 'ms',
		pm3: BENCH.pingMs.pm3,
		pm2: BENCH.pingMs.pm2,
		better: 'lower',
		what: 'Wall time of pm3 ping and pm2 ping against a running daemon, median of 30 runs with hyperfine.',
		format: fmtMs
	},
	{
		id: 'list',
		title: `CLI list with ${BENCH.apps} apps`,
		unit: 'ms',
		pm3: BENCH.listMs.pm3,
		pm2: BENCH.listMs.pm2,
		better: 'lower',
		what: 'Wall time of pm3 list and pm2 list, median of 30 runs. pm3 list waits about 55 ms for a fresh CPU sample.',
		format: fmtMs
	},
	{
		id: 'start',
		title: `Start ${BENCH.apps} apps`,
		unit: 'ms',
		pm3: BENCH.startAppsMs.pm3,
		pm2: BENCH.startAppsMs.pm2,
		better: 'lower',
		what: `Running ${BENCH.apps} start commands one after another. pm3 start returns once the daemon has spawned the process; pm2 start also waits for it to report online.`,
		format: fmtMs
	},
	{
		id: 'install',
		title: 'Install size',
		unit: 'MB',
		pm3: BENCH.installBytes.pm3 / 1e6,
		pm2: (BENCH.installBytes.pm2 + BENCH.installBytes.node) / 1e6,
		better: 'lower',
		what: 'pm3 + pm3-daemon binaries, against the pm2 package plus the node binary it needs.',
		format: fmtMB
	}
];

export function ratio(m: Metric) {
	return m.pm2 / m.pm3;
}

export function ratioLabel(m: Metric) {
	const r = ratio(m);
	const word = m.unit === 'ms' ? 'faster' : m.unit === 'MB' ? 'smaller' : 'less memory';
	if (r >= 1.95) return `${r >= 10 ? Math.round(r) : r.toFixed(1)}× ${word}`;
	return `${Math.round((1 - m.pm3 / m.pm2) * 100)}% ${word}`;
}
