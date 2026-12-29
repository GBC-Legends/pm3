import type { DocumentText } from 'mdsvex';
import type { DocHeading, DocPage, DocSection, SearchEntry } from '#lib/docs-types.ts';

/** Sidebar sections, in order. A page belongs to the section named after its folder. */
const SECTIONS: { id: string; title: string }[] = [
	{ id: 'getting-started', title: 'Getting started' },
	{ id: 'process-management', title: 'Process management' },
	{ id: 'databases', title: 'Databases' },
	{ id: 'monitoring', title: 'Logs & monitoring' },
	{ id: 'configuration', title: 'Configuration' },
	{ id: 'reference', title: 'Reference' }
];

const PREFIX = '/src/content/docs/';

const metadata = import.meta.glob<Record<string, unknown> | undefined>('/src/content/docs/**/*.md', {
	query: '?metadata',
	import: 'metadata',
	eager: true
});

const texts = import.meta.glob<DocumentText>('/src/content/docs/**/*.md', {
	query: '?text',
	import: 'default',
	eager: true
});

export function slugFromPath(path: string): string {
	return path.slice(PREFIX.length, -'.md'.length).replace(/(^|\/)index$/, '');
}

export function hrefFromSlug(slug: string): string {
	return slug ? `/docs/${slug}/` : '/docs/';
}

const pages: DocPage[] = Object.entries(metadata)
	.map(([path, meta]) => {
		const slug = slugFromPath(path);
		const title = String(meta?.title ?? texts[path]?.title ?? slug);
		return {
			slug,
			href: hrefFromSlug(slug),
			title,
			description: String(meta?.description ?? ''),
			section: slug ? slug.split('/')[0] : 'getting-started',
			order: Number(meta?.order ?? 100)
		};
	})
	.sort((a, b) => {
		const sa = SECTIONS.findIndex((s) => s.id === a.section);
		const sb = SECTIONS.findIndex((s) => s.id === b.section);
		return sa - sb || a.order - b.order || a.title.localeCompare(b.title);
	});

for (const page of pages) {
	if (!SECTIONS.some((s) => s.id === page.section)) {
		throw new Error(`docs: page ${page.slug} is in unknown section "${page.section}"`);
	}
}

const pathBySlug = new Map(Object.keys(metadata).map((path) => [slugFromPath(path), path]));

export const docPages = pages;

export const docSections: DocSection[] = SECTIONS.map((section) => ({
	...section,
	pages: pages
		.filter((p) => p.section === section.id)
		.map(({ slug, href, title }) => ({ slug, href, title }))
}));

export function getDoc(slug: string) {
	const index = pages.findIndex((p) => p.slug === slug);
	if (index === -1) return undefined;
	const page = pages[index];
	const text = texts[pathBySlug.get(slug)!];
	const headings: DocHeading[] = text.sections
		.filter((s) => s.id && (s.depth === 2 || s.depth === 3))
		.map((s) => ({ id: s.id!, text: s.heading, depth: s.depth }));
	const link = (p: DocPage | undefined) => (p ? { slug: p.slug, href: p.href, title: p.title } : null);
	return {
		page,
		sectionTitle: SECTIONS.find((s) => s.id === page.section)!.title,
		headings,
		prev: link(pages[index - 1]),
		next: link(pages[index + 1])
	};
}

const clip = (s: string, n: number) => {
	const flat = s.replace(/\s+/g, ' ').trim();
	return flat.length > n ? `${flat.slice(0, n)}…` : flat;
};

/** One entry per page and per heading, built at build time and served as /search.json. */
export function buildSearchIndex(): SearchEntry[] {
	const entries: SearchEntry[] = [];
	for (const page of pages) {
		const text = texts[pathBySlug.get(page.slug)!];
		const section = SECTIONS.find((s) => s.id === page.section)!.title;
		const intro = text.sections.filter((s) => s.depth <= 1).map((s) => s.text).join(' ');
		entries.push({
			href: page.href,
			title: page.title,
			page: page.title,
			section,
			text: clip(`${page.description} ${intro}`, 600)
		});
		for (const s of text.sections) {
			if (!s.id || s.depth < 2) continue;
			entries.push({
				href: `${page.href}#${s.id}`,
				title: s.heading,
				page: page.title,
				section,
				text: clip(s.text, 600)
			});
		}
	}
	return entries;
}

const raws = import.meta.glob<string>('/src/content/docs/**/*.md', {
	query: '?raw',
	import: 'default',
	eager: true
});

/** The page as plain Markdown, front matter replaced by a title and summary. */
export function getMarkdown(slug: string): string | undefined {
	const page = pages.find((p) => p.slug === slug);
	if (!page) return undefined;
	const raw = raws[pathBySlug.get(slug)!].replace(/^---[\s\S]*?---\s*/, '');
	const body = raw.replace(/^# .*\n+/, '');
	return `# ${page.title}\n\n> ${page.description}\n\nSource: https://pm3.stegailo.com${page.href}\n\n${body.trim()}\n`;
}

/** URL of a page's Markdown version. */
export function markdownHref(slug: string): string {
	return `/docs/${slug || 'index'}.md`;
}
