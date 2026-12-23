import { error } from '@sveltejs/kit';
import { docPages, getDoc } from '#lib/server/docs.ts';
import type { EntryGenerator, PageServerLoad } from './$types';

export const entries: EntryGenerator = () => docPages.map((p) => ({ slug: p.slug }));

export const load: PageServerLoad = ({ params }) => {
	const doc = getDoc(params.slug.replace(/\/$/, ''));
	if (!doc) error(404, 'Page not found');
	return doc;
};
