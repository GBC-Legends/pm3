import { json } from '@sveltejs/kit';
import { buildSearchIndex } from '#lib/server/docs.ts';

export const prerender = true;

export function GET() {
	return json(buildSearchIndex());
}
