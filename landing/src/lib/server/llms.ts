import { COMMANDS, GLOBAL_OPTIONS, optionLabel } from '#lib/data/commands.ts';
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
- The CLI verbs follow PM2: start, stop, restart, delete, list, logs, flush, save, revive, monit. pm3 describe NAME shows one process in detail; pm3 check validates the saved files; pm3 import moves apps from PM2 one at a time, with rollback; pm3 completions SHELL prints a completion script.
- pm3 start reads its own options anywhere before --, before or after the program, like PM2; flags it does not know and everything after -- go to the program: pm3 start server.js --name api --port 3000 gives --port 3000 to server.js, and pm3 start app.js --name api -- --name x gives it --name x. It watches the first second and reports a program that exits at once (status, exit code, last stderr lines); --no-wait skips that.
- Processes run in the directory pm3 start was run from, or --cwd DIR. Known script extensions pick an interpreter (.js node, .py python3, .sh bash); anything else runs directly.
- Each process gets only the variables in its own ~/.pm3/processes/NAME/.env (no daemon environment, nothing from pm3.kdl or other processes). pm3 start creates it from PATH, HOME and a few other base variables, the env block of ~/.pm3/pm3.kdl, PYTHONUNBUFFERED=1, --env-file FILE and --env KEY=VALUE values. It is read at every start and restart; there is no $VAR expansion.
- pm3 save writes one strict KDL file per process to ~/.pm3/configs/NAME.kdl; the pm3-USER systemd service restores them at boot. Every setting (exec, args, cwd, active, restart, kill-timeout-ms, max-log-size-mb) is required exactly once, and the file name must match the process name, so a file that lost a line is an error with its line number, never a different process. pm3 revive is all-or-nothing: if any file is invalid, nothing changes. Older NAME.json (0.2) and NAME.proc (0.1) files are converted automatically.
- --json prints machine-readable output for list, describe, metrics, check, import --dry-run and the batch commands; errors become {"ok":false,"error":{"message","details","hints"}}. --timeout sets how long to wait for the daemon, --no-color turns colours off.
- Batch commands (start, stop, restart, delete, flush, revive) print one line per process and exit with status 1 if any target failed. Errors name what happened, show details and end with hint: lines.
- Logs are plain files in ~/.pm3/processes/NAME/{stdout,stderr}.log, rotated at 10 MiB (or --max-size MB) into gzip archives stdout.1.log.gz to stdout.5.log.gz.
- CPU and memory are sampled every second and kept in tiers in ~/.pm3/processes/NAME/metrics.pm3m: seconds for 24 hours, minutes for 30 days, 15 minutes for 400 days, each point with its average and peak, in a fixed-size file of 2.3 MB. The tiers are settings (metrics { tier "1s" keep="24h" } in ~/.pm3/pm3.kdl or an entity). The server's own CPU, memory and disks are kept the same way. pm3 metrics NAME --since 30d [--step 1h] and pm3 metrics --server print them.
- A process that exits on its own is restarted with exponential back-off (100 ms doubling to 15 s). After 15 exits within a second of starting it is marked errored until pm3 restart NAME. Limits are in ~/.pm3/configs/NAME.kdl.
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
		const opts = c.options.map((o) => `  - \`${optionLabel(o)}\`: ${o.help}`).join('\n');
		return `### pm3 ${c.name}${c.aliases.length ? ` (aliases: ${c.aliases.join(', ')})` : ''}\n\n${c.summary} ${c.details}${c.upcoming ? `\n\nNot in the current release: ${c.upcoming}` : ''}${opts ? `\n\nOptions:\n${opts}` : ''}\n\nExamples:\n${c.examples.map((e) => `- \`${e.command}\`: ${e.note}`).join('\n')}`;
	}).join('\n\n');
	const globals = GLOBAL_OPTIONS.map((o) => `- \`${optionLabel(o)}\`: ${o.help}`).join('\n');

	const bench = METRICS.map((m) => `- ${m.title}: pm3 ${m.format(m.pm3)}, pm2 ${m.format(m.pm2)} (${ratioLabel(m)}). ${m.what}`).join('\n');

	const roadmap = (['shipped', 'next', 'planned'] as const)
		.filter((s) => ROADMAP.some((r) => r.status === s))
		.map((s) => `### ${ROADMAP_STATUS[s].label}\n\n${ROADMAP.filter((r) => r.status === s).map((r) => `- ${r.title}${r.release && r.status !== 'shipped' ? ` (${r.release})` : ''}: ${r.body}`).join('\n')}`)
		.join('\n\n');

	const docs = docPages.map((p) => getMarkdown(p.slug)!).join('\n\n---\n\n');

	return `${intro}
# Command summary

Global options, accepted by every command:

${globals}

${commands}

# Benchmarks (PM3 vs PM2, ${BENCH.apps} Node.js apps, ${BENCH.date})

${bench}

# Roadmap

${roadmap}

# Documentation

${docs}
`;
}
