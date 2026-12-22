<script lang="ts">
	import { SITE_DESCRIPTION, SITE_URL } from '#lib/constants.ts';

	let { title, description = SITE_DESCRIPTION, path }: { title: string; description?: string; path: string } =
		$props();
</script>

<svelte:head>
	<title>{title}</title>
	<meta name="description" content={description} />
	<link rel="canonical" href={SITE_URL + path} />
	<meta property="og:type" content="website" />
	<meta property="og:title" content={title} />
	<meta property="og:description" content={description} />
	<meta property="og:url" content={SITE_URL + path} />
	<meta property="og:site_name" content="PM3" />
</svelte:head>
