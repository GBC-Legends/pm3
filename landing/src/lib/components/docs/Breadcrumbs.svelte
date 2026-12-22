<script lang="ts">
	import { ChevronRight } from 'lucide-svelte';

	let { section, title }: { section: string; title: string } = $props();
</script>

<nav aria-label="Breadcrumb" class="mb-6">
	<ol class="flex flex-wrap items-center gap-1.5 text-sm text-slate-400">
		<li><a href="/docs/" class="hover:text-white">Docs</a></li>
		<li aria-hidden="true"><ChevronRight size={14} /></li>
		<li>{section}</li>
		<li aria-hidden="true"><ChevronRight size={14} /></li>
		<li class="text-slate-200" aria-current="page">{title}</li>
	</ol>
</nav>
