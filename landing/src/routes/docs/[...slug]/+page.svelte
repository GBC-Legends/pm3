<script lang="ts">
	import Breadcrumbs from '#lib/components/docs/Breadcrumbs.svelte';
	import DocsNavigation from '#lib/components/docs/DocsNavigation.svelte';
	import TableOfContents from '#lib/components/docs/TableOfContents.svelte';
	import Seo from '#lib/components/layout/Seo.svelte';
	import { copyText } from '#lib/copy.ts';

	let { data } = $props();
	const Content = $derived(data.content);

	async function onclick(event: MouseEvent) {
		const button = (event.target as HTMLElement).closest<HTMLButtonElement>('.copy-button');
		if (!button) return;
		const code = button.parentElement?.querySelector('pre')?.textContent ?? '';
		if (await copyText(code)) {
			button.textContent = 'Copied';
			button.dataset.copied = '';
			setTimeout(() => {
				button.textContent = 'Copy';
				delete button.dataset.copied;
			}, 1500);
		}
	}
</script>

<Seo
	title={data.page.slug ? `${data.page.title} · PM3 docs` : 'PM3 documentation'}
	description={data.page.description || undefined}
	path={data.page.href}
	markdown={`/docs/${data.page.slug || 'index'}.md`}
/>

<div class="flex gap-10">
	<article class="min-w-0 flex-1">
		<Breadcrumbs section={data.sectionTitle} title={data.page.title} />
		<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
		<div class="docs-prose prose prose-slate max-w-none prose-headings:font-semibold prose-h1:text-3xl prose-h1:md:text-4xl" {onclick}>
			<Content />
		</div>
		<p class="mt-10 flex flex-wrap gap-x-5 gap-y-2 font-mono text-xs text-ink-300">
			<a class="hover:text-white" href={`/docs/${data.page.slug || 'index'}.md`}>View as Markdown</a>
			<a class="hover:text-white" href="/terminal/">Try the commands in the interactive terminal →</a>
		</p>
		<DocsNavigation prev={data.prev} next={data.next} />
	</article>

	<aside class="hidden w-52 shrink-0 xl:block">
		<div class="sticky top-24">
			<TableOfContents headings={data.headings} />
		</div>
	</aside>
</div>
