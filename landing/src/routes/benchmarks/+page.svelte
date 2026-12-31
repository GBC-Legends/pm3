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

	const storeRealtime = [
		['Disk writes', '4.3 KB/s', '106.5 KB/s'],
		['Written per day', '360 MB', '8 983 MB'],
		['Written per sample', '218 B', '5 451 B'],
		['CPU', '0.15 ms/s', '0.38 ms/s']
	];

	const storeReplay = [
		['Batch latency p99 (20 samples)', '25 µs', '3 978 µs'],
		['Read the last hour, p50', '36 µs', '328 µs'],
		['Size on disk, 24 h', '17.2 MB', '36.6 MB'],
		['Retention cost, 48 h', '0 (slots are overwritten)', '875 ms of DELETE']
	];

	const setup = [
		['Machine', `${BENCH.machine.cpu}, ${BENCH.machine.cores} threads, ${Math.round(BENCH.machine.memMiB / 1024)} GiB`],
		['System', `${BENCH.machine.os} on WSL2, kernel ${BENCH.machine.kernel.split('-')[0]}`],
		['pm3', `${BENCH.versions.pm3} built from ${BENCH_PM3_COMMIT}, static musl binaries, release profile`],
		['pm2', `${BENCH.versions.pm2} on Node.js ${BENCH.versions.node}`],
		['Workload', `${BENCH.apps} copies of a minimal Node.js HTTP server`],
		['Runs', `${BENCH.runs} full runs, median shown; CLI timings are the median of 30 hyperfine runs each`],
		['Date', BENCH.date]
	];
</script>

{#snippet storeTable(rows: string[][])}
	<div class="overflow-x-auto rounded-xl border border-ink-600 bg-ink-800/60">
		<table class="w-full min-w-[30rem] text-left text-sm">
			<thead>
				<tr class="border-b border-ink-600">
					<th scope="col" class="px-4 py-3 font-mono text-xs font-normal tracking-wide text-ink-300 uppercase">20 processes</th>
					<th scope="col" class="px-4 py-3 text-right font-mono font-semibold text-brand-300">pm3 file</th>
					<th scope="col" class="px-4 py-3 text-right font-mono font-normal text-ink-200">SQLite</th>
				</tr>
			</thead>
			<tbody>
				{#each rows as [label, ring, sqlite] (label)}
					<tr class="border-b border-ink-600 last:border-0">
						<th scope="row" class="px-4 py-3 font-normal text-ink-50">{label}</th>
						<td class="px-4 py-3 text-right font-mono text-white">{ring}</td>
						<td class="px-4 py-3 text-right font-mono text-ink-200">{sqlite}</td>
					</tr>
				{/each}
			</tbody>
		</table>
	</div>
{/snippet}

<Seo
	title="Benchmarks: PM3 vs PM2"
	description="Memory, start-up and CLI latency of PM3 and PM2 measured side by side on the same machine, and PM3's metrics file against SQLite, with the scripts to reproduce them."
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
				of every process once a second to keep a year of history; PM2 only measures when you ask.
			</li>
			<li class="note">
				<strong class="text-white">Starting apps</strong> is not like for like: <code>pm2 start</code> waits for the app to
				report online, while the measured <code>pm3 start</code> returned as soon as the daemon had spawned it. Since 0.4.0,
				<code>pm3 start</code> also watches the first second for a crash unless you pass <code>--no-wait</code>.
			</li>
			<li class="note">
				<strong class="text-white">Features.</strong> PM2 has cluster mode and watch mode; PM3 has neither. Instead of
				an ecosystem file it has <code>infra.pm3.kdl</code> and <code>pm3 apply</code>. See the
				<a href="/roadmap/" class="link">roadmap</a>.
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

		<h2 id="metrics-store" class="mt-14 mb-4 scroll-mt-24 text-2xl font-semibold text-white">Metrics store: tiered file vs SQLite</h2>
		<p class="mb-4 text-ink-200">
			PM3 samples the CPU and memory of each process once a second. Up to 0.2 the samples went to SQLite; since 0.8.1
			each process has a fixed-size file of 2.3 MB with seconds for 24 hours, minutes for 30 days and 15 minutes for 400
			days. A separate benchmark runs the daemon's own code with those tiers and the SQLite store of 0.2 (WAL, <code>synchronous=NORMAL</code>, one transaction per batch, retention by
			<code>DELETE</code> every 30 minutes) on the same workload, each in its own process, and reads CPU, memory and bytes
			written from <code>/proc/self</code>. It ran on WSL2 (Debian, ext4) with 20 processes, while other builds ran, so the
			replay timings are noisy.
		</p>

		<h3 class="mt-8 mb-3 text-lg font-medium text-white">Paced like the daemon: one batch a second for 600 s</h3>
		<p class="mb-4 text-sm text-ink-300">
			This is the figure that matters for disks and SSD wear. The file rewrites the same pages again and again;
			SQLite writes WAL frames, checkpoints and index pages.
		</p>
		{@render storeTable(storeRealtime)}
		<p class="mt-3 text-ink-100"><strong class="text-white">25× less</strong> written to disk, with a year of history instead of a day.</p>

		<h3 class="mt-8 mb-3 text-lg font-medium text-white">Replay: a day of samples as fast as possible</h3>
		{@render storeTable(storeReplay)}

		<ul class="mt-6 space-y-3 text-ink-100">
			<li class="note">
				<strong class="text-white">Why the file wins.</strong> A point's slot in its tier follows from its timestamp, so a
				write or read is one <code>pwrite</code>/<code>pread</code> at a known offset: no index, no journal, no
				retention. Minutes and quarters are summed in memory and written once when they end. A torn write loses at most
				one point, detected by its timestamp.
			</li>
			<li class="note">
				<strong class="text-white">What it gives up.</strong> No ad-hoc queries, and tiers fixed for a file: a change of
				tiers rewrites it. The file is sparse, so it takes disk space as it fills.
			</li>
			<li class="note">
				<strong class="text-white">Replay flatters the file.</strong> Replayed that fast, each page is dirtied once before
				writeback, so the replay's bytes written are not a fair disk figure; the paced run is.
			</li>
		</ul>
		<p class="mt-4 text-sm text-ink-300">
			Method, all results (including 100 processes) and the code:
			<a class="link" href="https://github.com/StegailoDev/pm3/tree/master/benches/metrics-store">benches/metrics-store</a>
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
