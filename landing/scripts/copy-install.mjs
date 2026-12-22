// Copies the repository's installer so the site serves it at /install.sh.
import { copyFileSync, existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const source = fileURLToPath(new URL('../../install.sh', import.meta.url));
const target = fileURLToPath(new URL('../static/install.sh', import.meta.url));

if (!existsSync(source)) {
	console.error(`copy-install: ${source} not found`);
	process.exit(1);
}
copyFileSync(source, target);
console.log('copy-install: static/install.sh updated from repository root');
