<script lang="ts">
	import { page } from '$app/state';
	import { PanelLeft, X } from 'lucide-svelte';
	import DocsSidebar from '#lib/components/docs/DocsSidebar.svelte';

	let { data, children } = $props();
	let drawerOpen = $state(false);

	$effect(() => {
		// Close the mobile drawer after navigating.
		void page.url.pathname;
		drawerOpen = false;
	});
</script>

<div class="container-custom flex gap-8 py-8 lg:py-10">
	<aside class="hidden w-60 shrink-0 lg:block">
		<div class="sticky top-24 max-h-[calc(100vh-7rem)] overflow-y-auto pr-2">
			<DocsSidebar sections={data.sections} />
		</div>
	</aside>

	<div class="min-w-0 flex-1">
		<button
			type="button"
			class="mb-6 inline-flex items-center gap-2 rounded-lg border border-navy-500 bg-navy-600 px-3 py-2 text-sm text-slate-300 hover:bg-navy-500 lg:hidden"
			onclick={() => (drawerOpen = true)}
			aria-expanded={drawerOpen}
			aria-controls="docs-drawer"
		>
			<PanelLeft size={16} /> Docs menu
		</button>
		{@render children()}
	</div>
</div>

{#if drawerOpen}
	<div class="fixed inset-0 z-50 lg:hidden" role="dialog" aria-modal="true" aria-label="Documentation menu" id="docs-drawer">
		<button
			type="button"
			class="absolute inset-0 bg-navy-900/70 backdrop-blur-sm"
			aria-label="Close menu"
			onclick={() => (drawerOpen = false)}
		></button>
		<div class="absolute inset-y-0 left-0 w-72 max-w-[85vw] overflow-y-auto border-r border-navy-600 bg-navy-700 p-5">
			<div class="mb-4 flex items-center justify-between">
				<span class="font-semibold text-white">Documentation</span>
				<button
					type="button"
					class="rounded-md p-1 text-slate-400 hover:bg-navy-600 hover:text-white"
					aria-label="Close menu"
					onclick={() => (drawerOpen = false)}
				>
					<X size={18} />
				</button>
			</div>
			<DocsSidebar sections={data.sections} />
		</div>
	</div>
{/if}

<svelte:window onkeydown={(e) => e.key === 'Escape' && (drawerOpen = false)} />
