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
- The CLI verbs follow PM2: start, stop, restart, delete, list, logs, flush, save, revive, monit.
- Processes run in the directory pm3 start was run from. Known script extensions pick an interpreter (.js node, .py python3, .sh bash); anything else runs directly.
- pm3 save writes the list to ~/.pm3/configs; the pm3-USER systemd service restores it at boot.
- Logs are plain files in ~/.pm3/processes/NAME/{stdout,stderr}.log, rotated with --max-size MB.
- Automatic restarts on crash (exponential back-off, ERRORED after max_restarts) are merged into master and ship with the next release; in the current release an exited process stays EXITED until pm3 restart.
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
- [Roadmap](${SITE_URL}/roadmap/): shipped, next-release and planned features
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
