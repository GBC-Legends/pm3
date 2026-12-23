<script lang="ts">
	import { ArrowRight } from 'lucide-svelte';
	import SectionHeading from './SectionHeading.svelte';
	import BenchBars from '#lib/components/bench/BenchBars.svelte';
	import { BENCH, METRICS } from '#lib/data/benchmarks.ts';

	const picks = ['loaded-memory', 'apps-memory', 'cold-start', 'ping'].map((id) => METRICS.find((m) => m.id === id)!);
</script>

<section class="border-y border-ink-600 bg-ink-800/40 py-24" id="performance">
	<div class="container-custom">
		<SectionHeading eyebrow="performance" title="Less overhead, measured.">
			PM3 and PM2 supervising the same {BENCH.apps} Node.js apps on one machine. Shorter bars are better.
		</SectionHeading>
		<BenchBars metrics={picks} />
		<div class="mt-8 flex flex-wrap items-center justify-between gap-4">
			<p class="max-w-2xl text-sm text-ink-300">
				{BENCH.machine.cpu}, {BENCH.machine.os} on WSL2, median of {BENCH.runs} runs. PM2 still wins on idle CPU and has
				features PM3 does not yet; the full page says where.
			</p>
			<a href="/benchmarks/" class="btn btn-secondary">All results and the script <ArrowRight size={16} /></a>
		</div>
	</div>
</section>
