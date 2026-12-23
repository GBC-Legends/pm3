export interface DocHeading {
	id: string;
	text: string;
	depth: number;
}

export interface DocLink {
	slug: string;
	href: string;
	title: string;
}

export interface DocPage extends DocLink {
	description: string;
	section: string;
	order: number;
}

export interface DocSection {
	id: string;
	title: string;
	pages: DocLink[];
}

export interface SearchEntry {
	href: string;
	title: string;
	page: string;
	section: string;
	text: string;
}
