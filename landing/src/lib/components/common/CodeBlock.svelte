<script lang="ts">
	import { Check, Copy } from 'lucide-svelte';
	import { copyText } from '#lib/copy.ts';

	let { code, prompt = true, label }: { code: string; prompt?: boolean; label?: string } = $props();
	let copied = $state(false);

	async function copy() {
		if (await copyText(code)) {
			copied = true;
			setTimeout(() => (copied = false), 1500);
		}
	}
</script>

<div class="group relative flex items-center gap-3 rounded-lg border border-navy-500 bg-navy-800 py-3 pr-3 pl-4 text-left">
	{#if label}<span class="sr-only">{label}</span>{/if}
	<pre class="code-scroll min-w-0 flex-1 overflow-x-auto font-mono text-sm text-slate-200"><code
			>{#if prompt}<span class="text-rust-400 select-none">$ </span>{/if}{code}</code
		></pre>
	<button
		type="button"
		onclick={copy}
		class="shrink-0 rounded-md p-2 text-slate-400 transition-colors hover:bg-navy-600 hover:text-white"
		aria-label={copied ? 'Copied' : 'Copy command'}
	>
		{#if copied}<Check size={16} class="text-accent-400" />{:else}<Copy size={16} />{/if}
	</button>
</div>

<style>
	/* Long commands scroll sideways without a scrollbar; the fade shows there is more. */
	.code-scroll {
		scrollbar-width: none;
		mask-image: linear-gradient(to right, black calc(100% - 2rem), transparent);
	}

	.code-scroll::-webkit-scrollbar {
		display: none;
	}
</style>
