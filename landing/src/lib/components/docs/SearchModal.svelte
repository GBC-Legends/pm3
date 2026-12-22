<script lang="ts">
	import { goto } from '$app/navigation';
	import { tick } from 'svelte';
	import { FileText, Hash, Search, CornerDownLeft } from 'lucide-svelte';
	import { search } from '#lib/search.svelte.ts';
	import type { SearchEntry } from '#lib/docs-types.ts';

	let index = $state<SearchEntry[] | null>(null);
	let loadError = $state(false);
	let query = $state('');
	let selected = $state(0);
	let input = $state<HTMLInputElement>();
	let list = $state<HTMLUListElement>();

	function score(entry: SearchEntry, terms: string[]): number {
		const title = entry.title.toLowerCase();
		const page = entry.page.toLowerCase();
		const text = entry.text.toLowerCase();
		let total = 0;
		for (const term of terms) {
			if (title.startsWith(term)) total += 12;
			else if (title.includes(term)) total += 8;
			else if (page.includes(term)) total += 4;
			else if (text.includes(term)) total += 1;
			else return 0;
		}
		return total;
	}

	const results = $derived.by(() => {
		if (!index) return [];
		const terms = query.toLowerCase().split(/\s+/).filter(Boolean);
		if (terms.length === 0) return index.filter((e) => !e.href.includes('#')).slice(0, 8);
		return index
			.map((entry) => ({ entry, score: score(entry, terms) }))
			.filter((r) => r.score > 0)
			.sort((a, b) => b.score - a.score)
			.slice(0, 12)
			.map((r) => r.entry);
	});

	function snippet(entry: SearchEntry): string {
		const term = query.toLowerCase().split(/\s+/).find(Boolean);
		if (!term) return entry.text.slice(0, 110);
		const at = entry.text.toLowerCase().indexOf(term);
		if (at < 0) return entry.text.slice(0, 110);
		const start = Math.max(0, at - 40);
		return (start > 0 ? '…' : '') + entry.text.slice(start, start + 120);
	}

	$effect(() => {
		if (!search.open) return;
		query = '';
		selected = 0;
		document.body.style.overflow = 'hidden';
		tick().then(() => input?.focus());
		if (!index) {
			fetch('/search.json')
				.then((r) => (r.ok ? r.json() : Promise.reject(r.status)))
				.then((data: SearchEntry[]) => (index = data))
				.catch(() => (loadError = true));
		}
		return () => {
			document.body.style.overflow = '';
		};
	});

	$effect(() => {
		void query;
		selected = 0;
	});

	function close() {
		search.open = false;
	}

	async function open(entry: SearchEntry | undefined) {
		if (!entry) return;
		close();
		await goto(entry.href);
	}

	function onkeydown(event: KeyboardEvent) {
		if (event.key === 'ArrowDown') {
			event.preventDefault();
			selected = results.length ? (selected + 1) % results.length : 0;
		} else if (event.key === 'ArrowUp') {
			event.preventDefault();
			selected = results.length ? (selected - 1 + results.length) % results.length : 0;
		} else if (event.key === 'Enter') {
			event.preventDefault();
			open(results[selected]);
		} else if (event.key === 'Escape') {
			event.preventDefault();
			close();
		} else {
			return;
		}
		tick().then(() => list?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' }));
	}
</script>

{#if search.open}
	<div class="fixed inset-0 z-[60] flex items-start justify-center px-4 pt-[12vh]">
		<button
			type="button"
			class="absolute inset-0 bg-navy-900/75 backdrop-blur-sm"
			aria-label="Close search"
			onclick={close}
		></button>
		<div
			class="relative w-full max-w-xl overflow-hidden rounded-xl border border-navy-500 bg-navy-700 shadow-2xl shadow-black/50"
			role="dialog"
			aria-modal="true"
			aria-label="Search documentation"
		>
			<div class="flex items-center gap-3 border-b border-navy-600 px-4">
				<Search size={18} class="shrink-0 text-slate-400" />
				<input
					bind:this={input}
					bind:value={query}
					{onkeydown}
					type="search"
					placeholder="Search the docs…"
					class="h-14 w-full bg-transparent text-white placeholder:text-slate-500 focus:outline-none"
					role="combobox"
					aria-expanded="true"
					aria-controls="search-results"
					aria-activedescendant={results.length ? `search-result-${selected}` : undefined}
					autocomplete="off"
					spellcheck="false"
				/>
				<kbd class="rounded border border-navy-500 px-1.5 py-0.5 font-mono text-[10px] text-slate-400">Esc</kbd>
			</div>

			<div class="max-h-[55vh] overflow-y-auto p-2">
				{#if loadError}
					<p class="p-6 text-center text-sm text-slate-400">The search index could not be loaded.</p>
				{:else if !index}
					<p class="p-6 text-center text-sm text-slate-400">Loading…</p>
				{:else if results.length === 0}
					<p class="p-6 text-center text-sm text-slate-400">No results for “{query}”.</p>
				{:else}
					<ul bind:this={list} id="search-results" role="listbox" aria-label="Results">
						{#each results as entry, i (entry.href)}
							{const isHeading = $derived(entry.href.includes('#'))}
							<li
								id="search-result-{i}"
								role="option"
								aria-selected={i === selected}
								class="flex cursor-pointer gap-3 rounded-lg px-3 py-2.5 {i === selected
									? 'bg-rust-500/15 text-white'
									: 'text-slate-300'}"
								onmousemove={() => (selected = i)}
								onclick={() => open(entry)}
								onkeydown={() => {}}
							>
								<span class="mt-0.5 shrink-0 {i === selected ? 'text-rust-300' : 'text-slate-500'}">
									{#if isHeading}<Hash size={16} />{:else}<FileText size={16} />{/if}
								</span>
								<span class="min-w-0 flex-1">
									<span class="block truncate font-medium">{entry.title}</span>
									<span class="block truncate text-xs text-slate-400">
										{entry.section}{isHeading ? ` › ${entry.page}` : ''}{entry.text ? ` — ${snippet(entry)}` : ''}
									</span>
								</span>
								{#if i === selected}
									<CornerDownLeft size={14} class="mt-1 shrink-0 text-slate-400" />
								{/if}
							</li>
						{/each}
					</ul>
				{/if}
			</div>

			<div class="flex gap-4 border-t border-navy-600 px-4 py-2 text-[11px] text-slate-500">
				<span><kbd class="font-mono">↑</kbd> <kbd class="font-mono">↓</kbd> to navigate</span>
				<span><kbd class="font-mono">Enter</kbd> to open</span>
				<span><kbd class="font-mono">Esc</kbd> to close</span>
			</div>
		</div>
	</div>
{/if}
