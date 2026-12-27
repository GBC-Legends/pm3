<script lang="ts">
	import { ArrowRight, CircleCheck, GitMerge, CircleDashed } from 'lucide-svelte';
	import SectionHeading from './SectionHeading.svelte';
	import { reveal } from '#lib/actions/reveal.ts';
	import { ROADMAP, ROADMAP_STATUS, type RoadmapStatus } from '#lib/data/roadmap.ts';

	const all: { status: RoadmapStatus; icon: typeof CircleCheck; tone: string }[] = [
		{ status: 'shipped', icon: CircleCheck, tone: 'text-accent-400' },
		{ status: 'next', icon: GitMerge, tone: 'text-brand-300' },
		{ status: 'planned', icon: CircleDashed, tone: 'text-ink-200' }
	];
	// A column with nothing in it (no merged but unreleased work, say) is left out.
	const cols = all.filter((c) => ROADMAP.some((r) => r.status === c.status));
</script>

<section class="border-y border-ink-600 bg-ink-800/40 py-24">
	<div class="container-custom">
		<SectionHeading eyebrow="roadmap" title="Shipped and planned.">
			0.3.0 brought an isolated .env per process, pm3 describe, editable KDL process files and fixed-size metrics files. Here is what comes next.
		</SectionHeading>
		<div class="grid grid-cols-1 gap-4 {cols.length === 3 ? 'md:grid-cols-3' : 'md:grid-cols-2'}">
			{#each cols as col, i (col.status)}
				{const items = $derived(ROADMAP.filter((r) => r.status === col.status))}
				{const shown = $derived(col.status === 'shipped' ? items.slice(-5).reverse() : items.slice(0, 5))}
				<div {@attach reveal} data-reveal style="--reveal-delay: {i * 90}ms" class="rounded-2xl border border-ink-600 bg-ink-800/70 p-6">
					<p class="flex items-center gap-2 font-medium {col.tone}">
						<col.icon size={17} />
						{ROADMAP_STATUS[col.status].label}
						<span class="ml-auto font-mono text-xs text-ink-300">{items.length}</span>
					</p>
					<ul class="mt-5 space-y-3 text-sm">
						{#each shown as item (item.title)}
							<li class="flex gap-2.5 text-ink-100">
								<span class="mt-[7px] h-1.5 w-1.5 shrink-0 rounded-full {col.status === 'shipped'
									? 'bg-accent-400'
									: col.status === 'next'
										? 'bg-brand-400'
										: 'bg-ink-400'}"></span>
								{item.title}
							</li>
						{/each}
						{#if items.length > 5}<li class="pl-4 text-ink-300">and {items.length - 5} more</li>{/if}
					</ul>
				</div>
			{/each}
		</div>
		<a href="/roadmap/" class="btn btn-secondary mt-8">Full roadmap <ArrowRight size={16} /></a>
	</div>
</section>
