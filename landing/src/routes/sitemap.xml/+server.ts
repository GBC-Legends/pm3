import { SITE_URL } from '#lib/constants.ts';
import { docPages } from '#lib/server/docs.ts';

export const prerender = true;

const STATIC = ['/', '/benchmarks/', '/roadmap/', '/terminal/', '/about/'];

export function GET() {
	const urls = [...STATIC, ...docPages.map((p) => p.href)];
	const body = `<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
${urls.map((u) => `  <url><loc>${SITE_URL}${u}</loc></url>`).join('\n')}
</urlset>
`;
	return new Response(body, { headers: { 'content-type': 'application/xml; charset=utf-8' } });
}
