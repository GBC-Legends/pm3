<script lang="ts">
	import { reveal } from '#lib/actions/reveal.ts';
	import { ratioLabel, type Metric } from '#lib/data/benchmarks.ts';

	let { metrics, detailed = false }: { metrics: Metric[]; detailed?: boolean } = $props();
</script>

<div class="grid grid-cols-1 gap-4 {detailed ? '' : 'md:grid-cols-2'}">
	{#each metrics as m, i (m.id)}
		<figure
			{@attach reveal}
			data-reveal
			style="--reveal-delay: {(i % 2) * 80}ms"
			class="bench rounded-xl border border-ink-600 bg-ink-800/60 p-5"
			id={detailed ? m.id : undefined}
		>
			<figcaption class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
				<span class="text-[15px] font-medium text-white">{m.title}</span>
				<span class="font-mono text-xs text-accent-300">{ratioLabel(m)}</span>
			</figcaption>
			<div class="mt-4 space-y-2.5 font-mono text-xs">
				{#each [{ who: 'pm3', v: m.pm3 }, { who: 'pm2', v: m.pm2 }] as row (row.who)}
					{const max = $derived(Math.max(m.pm3, m.pm2))}
					<div class="grid grid-cols-[2.5rem_minmax(0,1fr)_5.5rem] items-center gap-3">
						<span class={row.who === 'pm3' ? 'text-brand-300' : 'text-ink-200'}>{row.who}</span>
						<span class="h-2.5 overflow-hidden rounded-full bg-ink-700">
							<span
								class="bar block h-full rounded-full {row.who === 'pm3'
									? 'bg-gradient-to-r from-brand-600 to-brand-400'
									: 'bg-ink-400'}"
								style="--w: {Math.max(1.2, (row.v / max) * 100)}%"
							></span>
						</span>
						<span class="text-right {row.who === 'pm3' ? 'text-white' : 'text-ink-200'}">{m.format(row.v)}</span>
					</div>
				{/each}
			</div>
			{#if detailed}
				<p class="mt-4 text-sm leading-relaxed text-ink-200">{m.what}</p>
			{/if}
		</figure>
	{/each}
</div>

<style>
	.bar {
		width: var(--w);
		transform-origin: left;
	}
	:global(.js) .bench .bar {
		transform: scaleX(0);
		transition: transform 1s cubic-bezier(0.2, 0.7, 0.2, 1) 0.15s;
	}
	:global(.js) .bench:global([data-visible]) .bar {
		transform: scaleX(1);
	}
	@media (prefers-reduced-motion: reduce) {
		:global(.js) .bench .bar {
			transform: none;
			transition: none;
		}
	}
</style>
