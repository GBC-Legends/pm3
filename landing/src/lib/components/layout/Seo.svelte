<script lang="ts">
	import { SITE_DESCRIPTION, SITE_URL } from '#lib/constants.ts';

	let {
		title,
		description = SITE_DESCRIPTION,
		path,
		markdown,
		jsonLd
	}: { title: string; description?: string; path: string; markdown?: string; jsonLd?: object } = $props();

	const ld = $derived(jsonLd ? `<script type="application/ld+json">${JSON.stringify(jsonLd).replace(/</g, '\\u003c')}</` + 'script>' : '');
</script>

<svelte:head>
	<title>{title}</title>
	<meta name="description" content={description} />
	<link rel="canonical" href={SITE_URL + path} />
	{#if markdown}<link rel="alternate" type="text/markdown" href={markdown} />{/if}
	<meta property="og:type" content="website" />
	<meta property="og:title" content={title} />
	<meta property="og:description" content={description} />
	<meta property="og:url" content={SITE_URL + path} />
	<meta property="og:site_name" content="PM3" />
	<meta property="og:image" content="{SITE_URL}/og.png" />
	<meta property="og:image:width" content="1200" />
	<meta property="og:image:height" content="630" />
	<meta property="og:image:alt" content="PM3 — keep your services running" />
	<meta name="twitter:card" content="summary_large_image" />
	<meta name="twitter:title" content={title} />
	<meta name="twitter:description" content={description} />
	<meta name="twitter:image" content="{SITE_URL}/og.png" />
	<!-- eslint-disable-next-line svelte/no-at-html-tags -->
	{@html ld}
</svelte:head>
