import { error } from '@sveltejs/kit';
import type { Component } from 'svelte';
import type { PageLoad } from './$types';

const documents = import.meta.glob<{ default: Component }>('/src/content/docs/**/*.md');

function pathFor(slug: string) {
	return slug ? [`/src/content/docs/${slug}.md`, `/src/content/docs/${slug}/index.md`] : ['/src/content/docs/index.md'];
}

export const load: PageLoad = async ({ data, params }) => {
	const path = pathFor(params.slug.replace(/\/$/, '')).find((p) => p in documents);
	if (!path) error(404, 'Page not found');
	const module = await documents[path]();
	return { ...data, content: module.default };
};
