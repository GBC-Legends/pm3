<script lang="ts">
	import { CircleCheck, Hammer, CircleDashed } from 'lucide-svelte';
	import Seo from '#lib/components/layout/Seo.svelte';
	import { reveal } from '#lib/actions/reveal.ts';
	import { RELEASES, ROADMAP, ROADMAP_STATUS, type RoadmapItem } from '#lib/data/roadmap.ts';
	import { GITHUB_URL, ISSUES_URL } from '#lib/constants.ts';

	const ahead = RELEASES.map((r) => ({
		...r,
		items: ROADMAP.filter((i) => i.status !== 'shipped' && i.release === r.version)
	})).filter((r) => r.items.length > 0);

	// Shipped work grouped by the release tag it carries, newest first.
	const shippedIn = (i: RoadmapItem) => i.tags.find((t) => /^\d+\.\d+\.\d+$/.test(t)) ?? '0.2.0 and earlier';
	const shipped = ROADMAP.filter((i) => i.status === 'shipped');
	const shippedGroups = [...new Set(shipped.map(shippedIn))]
		.sort((a, b) => b.localeCompare(a, 'en', { numeric: true }))
		.map((version) => ({ version, items: shipped.filter((i) => shippedIn(i) === version) }));

	const count = (s: RoadmapItem['status']) => ROADMAP.filter((r) => r.status === s).length;
	const total = ROADMAP.length;
	const versionTag = (t: string) => /^\d+\.\d+\.\d+$/.test(t);
</script>

<Seo
	title="Roadmap — PM3"
	description="What comes to PM3 next: zero-downtime reloads, free alerts and metrics, and more platforms."
	path="/roadmap/"
/>

<section class="relative overflow-hidden border-b border-ink-600">
	<div class="bg-dot-grid mask-radial absolute inset-0" aria-hidden="true"></div>
	<div class="container-custom relative py-12 md:py-16">
		<p class="eyebrow">roadmap</p>
		<h1 class="mt-3 max-w-3xl text-4xl font-semibold tracking-tight text-balance text-white md:text-5xl">
			Where PM3 is, and where it is going.
		</h1>
		<p class="mt-4 max-w-2xl text-lg text-ink-200">
			No dates, just order. 0.6.1 is out, with a bordered <code class="font-mono text-base text-white">pm3 list</code> that reads in every terminal. 0.6.0 brought memory limits, cron restarts, the whole process tree in metrics, log search and <code class="font-mono text-base text-white">pm3 init</code>. Next is 0.7.0.
		</p>
		<div class="mt-8 max-w-2xl">
			<div class="flex h-2 overflow-hidden rounded-full bg-ink-700">
				<span class="bg-accent-400" style="width: {(count('shipped') / total) * 100}%"></span>
				<span class="bg-brand-400" style="width: {(count('next') / total) * 100}%"></span>
			</div>
			<div class="mt-3 flex flex-wrap gap-x-6 gap-y-1 font-mono text-xs text-ink-200">
				<span>{count('shipped')} shipped</span>
				{#if count('next')}<span>{count('next')} in progress</span>{/if}
				<span>{count('planned')} planned</span>
			</div>
		</div>
	</div>
</section>

<div class="container-custom space-y-14 py-12">
	{#each ahead as rel, r (rel.version)}
		{const current = $derived(rel.items.some((i) => i.status === 'next'))}
		<section aria-labelledby="rel-{r}">
			<header class="mb-5 flex flex-wrap items-center gap-x-3 gap-y-2">
				<span
					class="inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-xs font-medium {current
						? 'border-brand-400/30 bg-brand-400/10 text-brand-300'
						: 'border-ink-500 bg-ink-700 text-ink-200'}"
				>
					{#if current}<Hammer size={14} />{:else}<CircleDashed size={14} />{/if}
					{current ? 'In progress' : 'Planned'}
				</span>
				<h2 id="rel-{r}" class="text-xl font-semibold text-white">
					<span class="font-mono">{rel.version}</span>
					<span class="mx-1.5 text-ink-400">·</span>
					{rel.theme}
				</h2>
			</header>
			<ol class="grid grid-cols-1 gap-3 md:grid-cols-2 lg:grid-cols-3">
				{#each rel.items as item, i (item.title)}
					<li {@attach reveal} data-reveal style="--reveal-delay: {i * 50}ms">
						<article
							class="h-full rounded-xl border bg-ink-800/60 p-4 {current ? 'border-brand-400/40' : 'border-ink-600'}"
						>
							<h3 class="font-medium text-white">{item.title}</h3>
							<p class="mt-1.5 text-sm leading-relaxed text-ink-200">{item.body}</p>
							<p class="mt-3 flex flex-wrap gap-1.5">
								{#each item.tags as tag (tag)}
									<span class="rounded bg-ink-700 px-1.5 py-0.5 font-mono text-[11px] text-ink-200">{tag}</span>
								{/each}
							</p>
						</article>
					</li>
				{/each}
			</ol>
		</section>
	{/each}

	<section aria-labelledby="shipped" class="border-t border-ink-600 pt-12">
		<header class="mb-6 flex items-center gap-2.5">
			<span class="inline-flex items-center gap-1.5 rounded-full border border-accent-400/30 bg-accent-400/10 px-2.5 py-1 text-xs font-medium text-accent-400">
				<CircleCheck size={14} />
				<span id="shipped">{ROADMAP_STATUS.shipped.label}</span>
			</span>
			<span class="text-xs text-ink-300">{shipped.length} items, newest release first.</span>
		</header>
		<div class="space-y-8">
			{#each shippedGroups as group (group.version)}
				<div>
					<h3 class="mb-3 font-mono text-sm text-ink-200">{group.version}</h3>
					<ul class="grid grid-cols-1 gap-x-8 gap-y-3 md:grid-cols-2">
						{#each group.items as item (item.title)}
							<li class="flex gap-2.5">
								<span class="mt-[7px] h-1.5 w-1.5 shrink-0 rounded-full bg-accent-400"></span>
								<span>
									<span class="font-medium text-white">{item.title}.</span>
									<span class="text-sm text-ink-200">{item.body}</span>
									{#each item.tags.filter((t) => !versionTag(t)) as tag (tag)}
										<span class="ml-1 rounded bg-ink-700 px-1.5 py-0.5 font-mono text-[11px] text-ink-300">{tag}</span>
									{/each}
								</span>
							</li>
						{/each}
					</ul>
				</div>
			{/each}
		</div>
	</section>
</div>

<section class="container-custom pb-16">
	<div class="rounded-xl border border-ink-600 bg-ink-800/60 p-6 md:flex md:items-center md:justify-between md:gap-6">
		<div>
			<h2 class="text-lg font-semibold text-white">Missing something?</h2>
			<p class="mt-1 text-ink-200">Open an issue with what you need and how you run your services today.</p>
		</div>
		<div class="mt-4 flex gap-3 md:mt-0">
			<a href={ISSUES_URL} class="btn btn-primary" rel="noopener">Open an issue</a>
			<a href="{GITHUB_URL}/pulls" class="btn btn-secondary" rel="noopener">Pull requests</a>
		</div>
	</div>
</section>
