<script lang="ts">
	import { ArrowLeft, ArrowRight } from 'lucide-svelte';
	import type { DocLink } from '#lib/docs-types.ts';

	let { prev, next }: { prev: DocLink | null; next: DocLink | null } = $props();
</script>

<nav aria-label="Previous and next pages" class="mt-14 grid gap-4 border-t border-navy-600 pt-8 sm:grid-cols-2">
	{#if prev}
		<a
			href={prev.href}
			class="group rounded-lg border border-navy-600 p-4 transition-colors hover:border-rust-500/60 hover:bg-navy-600/40"
		>
			<span class="flex items-center gap-1 text-xs text-slate-400"><ArrowLeft size={14} /> Previous</span>
			<span class="mt-1 block font-medium text-white group-hover:text-rust-300">{prev.title}</span>
		</a>
	{:else}
		<span></span>
	{/if}
	{#if next}
		<a
			href={next.href}
			class="group rounded-lg border border-navy-600 p-4 text-right transition-colors hover:border-rust-500/60 hover:bg-navy-600/40"
		>
			<span class="flex items-center justify-end gap-1 text-xs text-slate-400">Next <ArrowRight size={14} /></span>
			<span class="mt-1 block font-medium text-white group-hover:text-rust-300">{next.title}</span>
		</a>
	{/if}
</nav>
