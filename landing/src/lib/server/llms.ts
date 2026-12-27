import { COMMANDS } from '#lib/data/commands.ts';
import { ROADMAP, ROADMAP_STATUS } from '#lib/data/roadmap.ts';
import { BENCH, METRICS, ratioLabel } from '#lib/data/benchmarks.ts';
import { GITHUB_URL, INSTALL_COMMAND, SITE_URL } from '#lib/constants.ts';
import { docPages, docSections, getMarkdown, markdownHref } from './docs.ts';

const intro = `# PM3

> PM3 is an open source process manager for Linux servers, written in Rust. It starts programs, captures their logs, restores them after a reboot and shows them in a terminal monitor. Each Unix user gets one small daemon (pm3-daemon) supervised by systemd, driven by the pm3 CLI. No Node.js or other runtime is needed on the server.

Install (Linux with systemd and glibc, x86-64 or arm64):

\`\`\`sh
${INSTALL_COMMAND}
\`\`\`

Key facts:
- The CLI verbs follow PM2: start, stop, restart, delete, list, logs, flush, save, revive, monit. pm3 describe NAME shows one process in detail.
- Processes run in the directory pm3 start was run from, or --cwd DIR. Known script extensions pick an interpreter (.js node, .py python3, .sh bash); anything else runs directly.
- Each process gets only the variables in its own ~/.pm3/processes/NAME/.env (no daemon environment, nothing from pm3.env or other processes). pm3 start creates it from PATH, HOME and a few other base variables, the defaults in ~/.pm3/pm3.env, PYTHONUNBUFFERED=1 and --env KEY=VALUE values. It is read at every start and restart; there is no $VAR expansion.
- pm3 save writes one KDL file per process to ~/.pm3/configs/NAME.kdl; the pm3-USER systemd service restores them at boot. Older NAME.json (0.2) and NAME.proc (0.1) files are converted automatically.
- Logs are plain files in ~/.pm3/processes/NAME/{stdout,stderr}.log, rotated at 10 MiB (or --max-size MB) into gzip archives stdout.1.log.gz to stdout.5.log.gz.
- CPU and memory are sampled every second and kept for 24 hours in ~/.pm3/processes/NAME/metrics.pm3m, a fixed-size (864 KiB) columnar file. pm3 metrics NAME --since SECS prints them.
- A process that exits on its own is restarted with exponential back-off (100 ms doubling to 15 s). After 15 exits within a second of starting it is marked ERRORED until pm3 restart. Limits are in ~/.pm3/configs/NAME.kdl.
- Every docs page is also available as Markdown: append .md to the page path without the trailing slash, e.g. ${SITE_URL}/docs/process-management/start.md
`;

export function llmsTxt(): string {
	const sections = docSections
		.map(
			(s) =>
				`## ${s.title}\n\n` +
				s.pages
					.map((p) => {
						const page = docPages.find((d) => d.slug === p.slug)!;
						return `- [${p.title}](${SITE_URL}${markdownHref(p.slug)}): ${page.description}`;
					})
					.join('\n')
		)
		.join('\n\n');
	return `${intro}
${sections}

## More

- [Benchmarks](${SITE_URL}/benchmarks/): PM3 and PM2 measured on one machine; raw data at ${SITE_URL}/benchmarks.json
- [Roadmap](${SITE_URL}/roadmap/): shipped and planned features
- [Interactive terminal](${SITE_URL}/terminal/): simulated shell and command builder
- [Full docs in one file](${SITE_URL}/llms-full.txt)
- [Installer script](${SITE_URL}/install.sh)
- [Source code](${GITHUB_URL})
`;
}

export function llmsFullTxt(): string {
	const commands = COMMANDS.map((c) => {
		const opts = c.options.map((o) => `  - \`${o.short ? o.short + ', ' : ''}${o.flag} ${o.value}\`: ${o.help}`).join('\n');
		return `### pm3 ${c.name}${c.aliases.length ? ` (aliases: ${c.aliases.join(', ')})` : ''}\n\n${c.summary} ${c.details}${c.upcoming ? `\n\nNot in the current release: ${c.upcoming}` : ''}${opts ? `\n\nOptions:\n${opts}` : ''}\n\nExamples:\n${c.examples.map((e) => `- \`${e.command}\`: ${e.note}`).join('\n')}`;
	}).join('\n\n');

	const bench = METRICS.map((m) => `- ${m.title}: pm3 ${m.format(m.pm3)}, pm2 ${m.format(m.pm2)} (${ratioLabel(m)}). ${m.what}`).join('\n');

	const roadmap = (['shipped', 'next', 'planned'] as const)
		.map((s) => `### ${ROADMAP_STATUS[s].label}\n\n${ROADMAP.filter((r) => r.status === s).map((r) => `- ${r.title}: ${r.body}`).join('\n')}`)
		.join('\n\n');

	const docs = docPages.map((p) => getMarkdown(p.slug)!).join('\n\n---\n\n');

	return `${intro}
# Command summary

${commands}

# Benchmarks (PM3 vs PM2, ${BENCH.apps} Node.js apps, ${BENCH.date})

${bench}

# Roadmap

${roadmap}

# Documentation

${docs}
`;
}
