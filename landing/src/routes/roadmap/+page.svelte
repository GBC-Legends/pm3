<script lang="ts">
	import { CircleCheck, GitPullRequest, CircleDashed } from 'lucide-svelte';
	import Seo from '#lib/components/layout/Seo.svelte';
	import { reveal } from '#lib/actions/reveal.ts';
	import { ROADMAP, ROADMAP_STATUS, type RoadmapStatus } from '#lib/data/roadmap.ts';
	import { GITHUB_URL, ISSUES_URL } from '#lib/constants.ts';

	const order: RoadmapStatus[] = ['shipped', 'review', 'planned'];
	const icons = { shipped: CircleCheck, review: GitPullRequest, planned: CircleDashed };
	const tone = {
		shipped: 'text-accent-400 border-accent-400/30 bg-accent-400/10',
		review: 'text-brand-300 border-brand-400/30 bg-brand-400/10',
		planned: 'text-ink-200 border-ink-500 bg-ink-700'
	};
	const total = ROADMAP.length;
	const count = (s: RoadmapStatus) => ROADMAP.filter((r) => r.status === s).length;
</script>

<Seo
	title="Roadmap — PM3"
	description="What PM3 does today, what is in review and what is planned next: automatic restarts, protocol v2, pm3.toml, JSON output."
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
			No dates, just state. Shipped is in the current release, in review is written and open as a pull request, planned
			is agreed on.
		</p>
		<div class="mt-8 max-w-2xl">
			<div class="flex h-2 overflow-hidden rounded-full bg-ink-700">
				<span class="bg-accent-400" style="width: {(count('shipped') / total) * 100}%"></span>
				<span class="bg-brand-400" style="width: {(count('review') / total) * 100}%"></span>
			</div>
			<div class="mt-3 flex flex-wrap gap-x-6 gap-y-1 font-mono text-xs text-ink-200">
				{#each order as s (s)}
					<span>{count(s)} {ROADMAP_STATUS[s].label.toLowerCase()}</span>
				{/each}
			</div>
		</div>
	</div>
</section>

<div class="container-custom grid grid-cols-1 gap-10 py-12 lg:grid-cols-3">
	{#each order as status (status)}
		{const Icon = $derived(icons[status])}
		<section aria-labelledby="col-{status}">
			<header class="mb-5 flex items-center gap-2.5">
				<span class="inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-xs font-medium {tone[status]}">
					<Icon size={14} />
					<span id="col-{status}">{ROADMAP_STATUS[status].label}</span>
				</span>
				<span class="text-xs text-ink-300">{ROADMAP_STATUS[status].note}</span>
			</header>
			<ol class="relative space-y-3 before:absolute before:top-2 before:bottom-2 before:left-[7px] before:w-px before:bg-ink-600">
				{#each ROADMAP.filter((r) => r.status === status) as item, i (item.title)}
					<li {@attach reveal} data-reveal style="--reveal-delay: {i * 60}ms" class="relative pl-7">
						<span
							class="absolute top-5 left-0 h-[15px] w-[15px] rounded-full border-2 border-ink-800 {status === 'shipped'
								? 'bg-accent-400'
								: status === 'review'
									? 'bg-brand-400'
									: 'bg-ink-500'}"
						></span>
						<article class="rounded-xl border border-ink-600 bg-ink-800/60 p-4">
							<h2 class="font-medium text-white">{item.title}</h2>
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
