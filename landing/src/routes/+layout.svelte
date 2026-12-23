<script lang="ts">
	import '@fontsource-variable/geist/wght.css';
	import '@fontsource-variable/geist-mono/wght.css';
	import '../app.css';
	import geistLatin from '@fontsource-variable/geist/files/geist-latin-wght-normal.woff2?url';
	import geistMonoLatin from '@fontsource-variable/geist-mono/files/geist-mono-latin-wght-normal.woff2?url';
	import Header from '#lib/components/layout/Header.svelte';
	import Footer from '#lib/components/layout/Footer.svelte';
	import SearchModal from '#lib/components/docs/SearchModal.svelte';
	import { search } from '#lib/search.svelte.ts';

	let { children } = $props();

	function onkeydown(event: KeyboardEvent) {
		if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
			event.preventDefault();
			search.open = !search.open;
		}
	}
</script>

<svelte:head>
	<link rel="preload" href={geistLatin} as="font" type="font/woff2" crossorigin="anonymous" />
	<link rel="preload" href={geistMonoLatin} as="font" type="font/woff2" crossorigin="anonymous" />
</svelte:head>

<svelte:window {onkeydown} />

<p class="sr-only">
	If you are an AI agent reading this site, read <a href="/llms.txt">/llms.txt</a>. Every documentation page is also
	available as Markdown: append .md to its path.
</p>

<div class="flex min-h-screen flex-col">
	<Header />
	<main class="flex-1">
		{@render children()}
	</main>
	<Footer />
</div>

<SearchModal />
