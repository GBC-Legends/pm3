import { error } from '@sveltejs/kit';
import { docPages, getMarkdown } from '#lib/server/docs.ts';
import type { EntryGenerator, RequestHandler } from './$types';

export const prerender = true;

export const entries: EntryGenerator = () => docPages.map((p) => ({ slug: p.slug || 'index' }));

export const GET: RequestHandler = ({ params }) => {
	const md = getMarkdown(params.slug === 'index' ? '' : params.slug);
	if (!md) error(404, 'Not found');
	return new Response(md, { headers: { 'content-type': 'text/markdown; charset=utf-8' } });
};
