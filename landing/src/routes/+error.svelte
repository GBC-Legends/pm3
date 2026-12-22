<script lang="ts">
	import { page } from '$app/state';
	import { ArrowLeft, Search } from 'lucide-svelte';
	import { search } from '#lib/search.svelte.ts';

	const notFound = $derived(page.status === 404);
</script>

<svelte:head>
	<title>{notFound ? 'Page not found' : 'Error'} · PM3</title>
	<meta name="robots" content="noindex" />
</svelte:head>

<div class="container-custom flex flex-col items-center py-28 text-center">
	<p class="font-mono text-6xl font-bold text-rust-400">{page.status}</p>
	<h1 class="mt-4 text-3xl font-bold text-white">{notFound ? 'Page not found' : 'Something went wrong'}</h1>
	<p class="mt-4 max-w-md text-slate-400">
		{notFound
			? 'The page you are looking for does not exist or has moved.'
			: (page.error?.message ?? 'An unexpected error occurred.')}
	</p>
	<div class="mt-10 flex flex-col gap-4 sm:flex-row">
		<a href="/" class="btn btn-primary"><ArrowLeft size={18} /> Back home</a>
		<button type="button" class="btn btn-secondary" onclick={() => (search.open = true)}>
			<Search size={18} /> Search the docs
		</button>
	</div>
</div>
