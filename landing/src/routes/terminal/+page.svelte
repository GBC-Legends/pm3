<script lang="ts">
	import Seo from '#lib/components/layout/Seo.svelte';
	import Terminal from '#lib/components/terminal/Terminal.svelte';
	import CommandBuilder from '#lib/components/terminal/CommandBuilder.svelte';
	import { COMMANDS } from '#lib/data/commands.ts';

	let term: Terminal;
</script>

<Seo
	title="Interactive terminal — PM3"
	description="Try every pm3 command in a simulated terminal, build commands from a form and see what each word does."
	path="/terminal/"
/>

<section class="relative overflow-hidden border-b border-ink-600">
	<div class="bg-dot-grid mask-radial absolute inset-0" aria-hidden="true"></div>
	<div class="container-custom relative py-12 md:py-16">
		<p class="eyebrow">interactive docs</p>
		<h1 class="mt-3 max-w-3xl text-4xl font-semibold tracking-tight text-balance text-white md:text-5xl">
			Learn pm3 by typing it.
		</h1>
		<p class="mt-4 max-w-2xl text-lg text-ink-200">
			A simulated shell with a running daemon: start, stop and inspect processes without installing anything. Build a
			command from the form, or type one and read what every word does.
		</p>
	</div>
</section>

<section class="container-custom grid grid-cols-1 gap-10 py-12 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.25fr)] lg:gap-12">
	<div class="order-2 lg:order-1">
		<h2 class="mb-4 text-lg font-semibold text-white">Command builder</h2>
		<CommandBuilder onrun={(c) => term.run(c)} />
	</div>
	<div class="order-1 lg:order-2 lg:sticky lg:top-24 lg:self-start">
		<h2 class="mb-4 text-lg font-semibold text-white">Terminal</h2>
		<Terminal bind:this={term} autofocus={false} />
	</div>
</section>

<section class="border-t border-ink-600 bg-ink-800/40">
	<div class="container-custom py-12">
		<h2 class="text-2xl font-semibold text-white">Every command at a glance</h2>
		<div class="mt-6 grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
			{#each COMMANDS as c (c.name)}
				<a href={c.docs} class="card-link group">
					<p class="font-mono text-sm text-white">
						pm3 {c.name}{#if c.aliases.length}<span class="text-ink-300"> · {c.aliases.join(' · ')}</span>{/if}
						{#if c.upcoming}<span class="ml-1 text-[11px] text-amber-300">soon</span>{/if}
					</p>
					<p class="mt-1.5 text-sm text-ink-200">{c.summary}</p>
				</a>
			{/each}
		</div>
	</div>
</section>
