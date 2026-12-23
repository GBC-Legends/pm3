<script lang="ts">
	import { ArrowRight, CircleCheck, GitPullRequest, CircleDashed } from 'lucide-svelte';
	import SectionHeading from './SectionHeading.svelte';
	import { reveal } from '#lib/actions/reveal.ts';
	import { ROADMAP, ROADMAP_STATUS, type RoadmapStatus } from '#lib/data/roadmap.ts';

	const cols: { status: RoadmapStatus; icon: typeof CircleCheck; tone: string }[] = [
		{ status: 'shipped', icon: CircleCheck, tone: 'text-accent-400' },
		{ status: 'review', icon: GitPullRequest, tone: 'text-brand-300' },
		{ status: 'planned', icon: CircleDashed, tone: 'text-ink-200' }
	];
</script>

<section class="border-y border-ink-600 bg-ink-800/40 py-24">
	<div class="container-custom">
		<SectionHeading eyebrow="roadmap" title="Shipped, in review, next.">
			Automatic restarts and protocol v2 are written and in review. Here is the rest.
		</SectionHeading>
		<div class="grid grid-cols-1 gap-4 md:grid-cols-3">
			{#each cols as col, i (col.status)}
				{const items = $derived(ROADMAP.filter((r) => r.status === col.status))}
				<div {@attach reveal} data-reveal style="--reveal-delay: {i * 90}ms" class="rounded-2xl border border-ink-600 bg-ink-800/70 p-6">
					<p class="flex items-center gap-2 font-medium {col.tone}">
						<col.icon size={17} />
						{ROADMAP_STATUS[col.status].label}
						<span class="ml-auto font-mono text-xs text-ink-300">{items.length}</span>
					</p>
					<ul class="mt-5 space-y-3 text-sm">
						{#each items.slice(0, 5) as item (item.title)}
							<li class="flex gap-2.5 text-ink-100">
								<span class="mt-[7px] h-1.5 w-1.5 shrink-0 rounded-full {col.status === 'shipped'
									? 'bg-accent-400'
									: col.status === 'review'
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
