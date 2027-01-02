<script lang="ts">
	import { ArrowRight, CircleCheck, Hammer, CircleDashed } from 'lucide-svelte';
	import SectionHeading from './SectionHeading.svelte';
	import { reveal } from '#lib/actions/reveal.ts';
	import { ROADMAP, ROADMAP_STATUS, type RoadmapStatus } from '#lib/data/roadmap.ts';

	const all: { status: RoadmapStatus; icon: typeof CircleCheck; tone: string }[] = [
		{ status: 'shipped', icon: CircleCheck, tone: 'text-accent-400' },
		{ status: 'next', icon: Hammer, tone: 'text-brand-300' },
		{ status: 'planned', icon: CircleDashed, tone: 'text-ink-200' }
	];
	// A column with nothing in it (no merged but unreleased work, say) is left out.
	const cols = all.filter((c) => ROADMAP.some((r) => r.status === c.status));
</script>

<section class="border-y border-ink-600 bg-ink-800/40 py-24">
	<div class="container-custom">
		<SectionHeading eyebrow="roadmap" title="Shipped and planned.">
			0.8.3 counts the memory processes share once. 0.8.2 adds MongoDB next to Postgres, MySQL, MariaDB, Valkey and SQLite. 0.8.1 keeps a year of CPU and memory for every process and for the server, each point with its average and peak. 0.8.0 brought databases in the project file with their backups, free alerts to Telegram, Slack and webhooks, and metrics for Prometheus and OpenTelemetry. Next comes Windows 11.
		</SectionHeading>
		<div class="grid grid-cols-1 gap-4 {cols.length === 3 ? 'md:grid-cols-3' : cols.length === 2 ? 'md:grid-cols-2' : ''}">
			{#each cols as col, i (col.status)}
				{const items = $derived(ROADMAP.filter((r) => r.status === col.status))}
				{const limit = cols.length === 1 ? 8 : 5}
				{const shown = $derived(col.status === 'shipped' ? items.slice(-limit).reverse() : items.slice(0, limit))}
				<div {@attach reveal} data-reveal style="--reveal-delay: {i * 90}ms" class="rounded-2xl border border-ink-600 bg-ink-800/70 p-6">
					<p class="flex items-center gap-2 font-medium {col.tone}">
						<col.icon size={17} />
						{ROADMAP_STATUS[col.status].label}
						<span class="ml-auto font-mono text-xs text-ink-300">{items.length}</span>
					</p>
					<ul class="mt-5 space-y-3 text-sm {cols.length === 1 ? 'md:columns-2 md:gap-8 [&>li]:break-inside-avoid' : ''}">
						{#each shown as item (item.title)}
							<li class="flex gap-2.5 text-ink-100">
								<span class="mt-[7px] h-1.5 w-1.5 shrink-0 rounded-full {col.status === 'shipped'
									? 'bg-accent-400'
									: col.status === 'next'
										? 'bg-brand-400'
										: 'bg-ink-400'}"></span>
								<span>
									{item.title}
									{#if col.status === 'planned' && item.release}<span class="ml-1 font-mono text-xs text-ink-300">{item.release}</span>{/if}
								</span>
							</li>
						{/each}
						{#if items.length > limit}<li class="pl-4 text-ink-300">and {items.length - limit} more</li>{/if}
					</ul>
				</div>
			{/each}
		</div>
		<a href="/roadmap/" class="btn btn-secondary mt-8">Full roadmap <ArrowRight size={16} /></a>
	</div>
</section>
