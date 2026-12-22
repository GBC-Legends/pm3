import { docSections } from '#lib/server/docs.ts';

export function load() {
	return { sections: docSections };
}
