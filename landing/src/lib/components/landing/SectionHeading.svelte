<script lang="ts">
	import type { Snippet } from 'svelte';
	let {
		eyebrow,
		title,
		children,
		center = false
	}: { eyebrow: string; title: string; children?: Snippet; center?: boolean } = $props();
</script>

<div class="mb-12 max-w-3xl {center ? 'mx-auto text-center' : ''}">
	<p class="eyebrow">{eyebrow}</p>
	<h2 class="mt-3 text-3xl font-semibold tracking-[-0.03em] text-balance text-white md:text-[2.75rem] md:leading-[1.1]">
		{title}
	</h2>
	{#if children}
		<p class="mt-4 text-lg text-pretty text-ink-200">{@render children()}</p>
	{/if}
</div>
