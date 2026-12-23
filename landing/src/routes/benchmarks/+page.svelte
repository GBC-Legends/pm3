<script lang="ts">
	import Seo from '#lib/components/layout/Seo.svelte';
	import BenchBars from '#lib/components/bench/BenchBars.svelte';
	import CodeBlock from '#lib/components/common/CodeBlock.svelte';
	import { BENCH, BENCH_PM3_COMMIT, METRICS, ratio } from '#lib/data/benchmarks.ts';
	import { GITHUB_URL } from '#lib/constants.ts';

	const headline = [
		{ value: `${ratio(METRICS[1]).toFixed(1)}×`, label: 'less daemon memory with 20 apps' },
		{ value: `${Math.round(ratio(METRICS[4]))}×`, label: 'faster CLI round trip' },
		{ value: `${Math.round(ratio(METRICS[3]))}×`, label: 'faster daemon cold start' },
		{ value: `${Math.round(METRICS[2].pm2 - METRICS[2].pm3)} MiB`, label: 'saved across 20 Node apps' }
	];

	const setup = [
		['Machine', `${BENCH.machine.cpu}, ${BENCH.machine.cores} threads, ${Math.round(BENCH.machine.memMiB / 1024)} GiB`],
		['System', `${BENCH.machine.os} on WSL2, kernel ${BENCH.machine.kernel.split('-')[0]}`],
		['pm3', `built from master at ${BENCH_PM3_COMMIT}, release profile`],
		['pm2', `${BENCH.versions.pm2} on Node.js ${BENCH.versions.node}`],
		['Workload', `${BENCH.apps} copies of a minimal Node.js HTTP server`],
		['Runs', `${BENCH.runs} full runs, median shown; CLI timings are the median of 30 hyperfine runs each`],
		['Date', BENCH.date]
	];
</script>

<Seo
	title="Benchmarks: PM3 vs PM2"
	description="Memory, start-up and CLI latency of PM3 and PM2 measured side by side on the same machine, with the script to reproduce them."
	path="/benchmarks/"
/>

<section class="relative overflow-hidden border-b border-ink-600">
	<div class="bg-dot-grid mask-radial absolute inset-0" aria-hidden="true"></div>
	<div class="container-custom relative py-12 md:py-16">
		<p class="eyebrow">benchmarks</p>
		<h1 class="mt-3 max-w-3xl text-4xl font-semibold tracking-tight text-balance text-white md:text-5xl">
			PM3 and PM2, measured on one machine.
		</h1>
		<p class="mt-4 max-w-2xl text-lg text-ink-200">
			Both managers supervise the same {BENCH.apps} Node.js apps. We measure what the manager itself costs: memory,
			start-up time and how fast the CLI answers. The numbers below come from a script in the repository, so you can
			run it on your own hardware.
		</p>
		<dl class="mt-10 grid grid-cols-2 gap-px overflow-hidden rounded-xl border border-ink-600 bg-ink-600 lg:grid-cols-4">
			{#each headline as h (h.label)}
				<div class="bg-ink-800 px-5 py-5">
					<dt class="sr-only">{h.label}</dt>
					<dd>
						<span class="block font-mono text-3xl font-semibold text-white md:text-4xl">{h.value}</span>
						<span class="mt-1 block text-sm text-ink-200">{h.label}</span>
					</dd>
				</div>
			{/each}
		</dl>
	</div>
</section>

<div class="container-custom grid grid-cols-1 gap-12 py-12 lg:grid-cols-[minmax(0,1fr)_20rem]">
	<div>
		<h2 class="mb-5 text-2xl font-semibold text-white">Results</h2>
		<p class="mb-6 text-sm text-ink-300">Shorter is better for every chart.</p>
		<BenchBars metrics={METRICS} detailed />

		<h2 class="mt-14 mb-4 text-2xl font-semibold text-white">Where it is close, or PM2 wins</h2>
		<ul class="space-y-3 text-ink-100">
			<li class="note">
				<strong class="text-white">Idle CPU.</strong> The PM3 daemon used {BENCH.daemonCpuPercent.pm3.toFixed(2)}% of one core
				while supervising {BENCH.apps} apps, PM2 used {BENCH.daemonCpuPercent.pm2.toFixed(2)}%. PM3 samples CPU and memory
				of every process once a second to keep 24 hours of history; PM2 only measures when you ask.
			</li>
			<li class="note">
				<strong class="text-white">pm3 list</strong> is only {Math.round((1 - METRICS[5].pm3 / METRICS[5].pm2) * 100)}%
				faster. Its own work takes under a millisecond, but it waits for a fresh CPU sample before printing.
			</li>
			<li class="note">
				<strong class="text-white">Starting apps</strong> is not like for like: <code>pm2 start</code> waits for the app to
				report online, <code>pm3 start</code> returns as soon as the daemon has spawned it.
			</li>
			<li class="note">
				<strong class="text-white">Features.</strong> PM2 has cluster mode and automatic restarts today. Restarts are
				<a href="/roadmap/" class="link">merged for the next PM3 release</a>.
			</li>
			<li class="note">
				<strong class="text-white">Environment.</strong> WSL2 is a virtual machine. Absolute numbers on a bare-metal server
				will differ; the ratios held across all {BENCH.runs} runs.
			</li>
		</ul>

		<h2 class="mt-14 mb-4 text-2xl font-semibold text-white">Run it yourself</h2>
		<p class="mb-4 text-ink-200">
			You need <code>node</code>, <code>pm2</code>, <code>hyperfine</code> and the two pm3 binaries. The script kills
			running PM2 and PM3 daemons of the current user, so use a test machine.
		</p>
		<CodeBlock code="PM3_BIN_DIR=/usr/local/bin sh landing/bench/pm2-vs-pm3.sh > results.json" label="Benchmark command" />
		<p class="mt-4 text-sm text-ink-300">
			Script: <a class="link" href="{GITHUB_URL}/blob/master/landing/bench/pm2-vs-pm3.sh">landing/bench/pm2-vs-pm3.sh</a> ·
			raw numbers: <a class="link" href="/benchmarks.json">benchmarks.json</a>
		</p>
	</div>

	<aside class="lg:sticky lg:top-24 lg:self-start">
		<div class="rounded-xl border border-ink-600 bg-ink-800/60 p-5">
			<h2 class="font-mono text-xs tracking-wider text-ink-300 uppercase">Setup</h2>
			<dl class="mt-4 space-y-3 text-sm">
				{#each setup as [k, v] (k)}
					<div>
						<dt class="text-ink-300">{k}</dt>
						<dd class="text-ink-50">{v}</dd>
					</div>
				{/each}
			</dl>
		</div>
	</aside>
</div>

<style>
	.note {
		border-left: 2px solid var(--color-ink-500);
		padding-left: 1rem;
		line-height: 1.65;
	}
	code {
		font-family: var(--font-mono);
		font-size: 0.85em;
		color: var(--color-ink-50);
	}
</style>
