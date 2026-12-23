import { json } from '@sveltejs/kit';
import { BENCH, BENCH_PM3_COMMIT } from '#lib/data/benchmarks.ts';

export const prerender = true;

export function GET() {
	return json({ ...BENCH, pm3Commit: BENCH_PM3_COMMIT, script: 'landing/bench/pm2-vs-pm3.sh' });
}
