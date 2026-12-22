<script lang="ts">
	import { page } from '$app/state';
	import { ChevronRight } from 'lucide-svelte';
	import type { DocSection } from '#lib/docs-types.ts';

	let { sections }: { sections: DocSection[] } = $props();

	// Sections start expanded; the reader can fold any of them.
	let collapsed = $state<Record<string, boolean>>({});

	const isActive = (href: string) => page.url.pathname === href;
</script>

<nav aria-label="Documentation" class="space-y-5 text-sm">
	{#each sections as section (section.id)}
		{const open = $derived(!collapsed[section.id])}
		<div>
			<button
				type="button"
				class="flex w-full items-center justify-between rounded-md py-1 text-left text-xs font-semibold tracking-wider text-slate-400 uppercase hover:text-white"
				aria-expanded={open}
				onclick={() => (collapsed[section.id] = open)}
			>
				{section.title}
				<ChevronRight size={14} class="transition-transform {open ? 'rotate-90' : ''}" />
			</button>
			{#if open}
				<ul class="mt-2 space-y-0.5 border-l border-navy-600">
					{#each section.pages as link (link.href)}
						<li>
							<a
								href={link.href}
								class="-ml-px block border-l py-1.5 pl-4 transition-colors {isActive(link.href)
									? 'border-rust-400 font-medium text-rust-300'
									: 'border-transparent text-slate-400 hover:border-navy-400 hover:text-slate-200'}"
								aria-current={isActive(link.href) ? 'page' : undefined}
							>
								{link.title}
							</a>
						</li>
					{/each}
				</ul>
			{/if}
		</div>
	{/each}
</nav>
