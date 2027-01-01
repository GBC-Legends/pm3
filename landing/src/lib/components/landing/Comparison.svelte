<script lang="ts">
	import { Check, Minus, Clock } from 'lucide-svelte';
	import { BENCH, METRICS } from '#lib/data/benchmarks.ts';

	const [, loaded, , cold, ping] = METRICS;

	type Value = { kind: 'yes' | 'no' | 'soon' | 'text'; text: string };
	const yes = (text = 'Yes'): Value => ({ kind: 'yes', text });
	const no = (text = 'No'): Value => ({ kind: 'no', text });
	const soon = (text: string): Value => ({ kind: 'soon', text });
	const text = (text: string): Value => ({ kind: 'text', text });

	const rows: { feature: string; pm3: Value; pm2: Value }[] = [
		{ feature: 'Written in', pm3: text('Rust'), pm2: text('JavaScript') },
		{ feature: 'Runtime needed on the server', pm3: text('None'), pm2: text('Node.js') },
		{ feature: 'Familiar verbs: start, stop, restart, logs, save, monit', pm3: yes(), pm2: yes() },
		{ feature: 'systemd service per Unix user, set up by the installer', pm3: yes(), pm2: text('pm2 startup') },
		{ feature: 'Restore saved processes at boot', pm3: yes(), pm2: yes() },
		{ feature: 'Terminal monitor', pm3: yes('pm3 monit'), pm2: yes('pm2 monit') },
		{ feature: 'Log rotation', pm3: yes('Built in, gzip'), pm2: text('Module') },
		{ feature: 'Per-process environment variables', pm3: yes('Isolated .env'), pm2: yes() },
		{ feature: `Daemon memory with ${BENCH.apps} apps`, pm3: text(loaded.format(loaded.pm3)), pm2: text(loaded.format(loaded.pm2)) },
		{ feature: 'CLI round trip (ping)', pm3: text(ping.format(ping.pm3)), pm2: text(ping.format(ping.pm2)) },
		{ feature: 'Daemon cold start', pm3: text(cold.format(cold.pm3)), pm2: text(cold.format(cold.pm2)) },
		{ feature: 'Automatic restarts on crash, with back-off', pm3: yes('Back-off, errored after 15'), pm2: yes() },
		{ feature: 'Project file in the repository', pm3: yes('infra.pm3.kdl, applied with a plan'), pm2: yes('ecosystem.config.js') },
		{ feature: 'JSON output for scripts', pm3: yes('--json'), pm2: yes('pm2 jlist') },
		{ feature: 'Memory limit and cron restarts', pm3: yes('Whole process tree'), pm2: yes() },
		{ feature: 'Watch mode', pm3: no(), pm2: yes() },
		{ feature: 'Several instances, reloaded one by one', pm3: yes('cluster: a port per instance'), pm2: yes('Node.js cluster: one shared port') },
		{ feature: 'Scheduled jobs with history', pm3: yes('Retries, timeout, per-run logs'), pm2: text('cron_restart only') },
		{ feature: 'Health checks', pm3: yes('HTTP, TCP, command, sd_notify'), pm2: text('wait_ready, Node.js only') },
		{ feature: 'Crash alerts', pm3: yes('Telegram, Slack, webhook, free'), pm2: text('Paid (PM2 Plus)') },
		{ feature: 'Prometheus and OpenTelemetry', pm3: yes('Endpoint or push, free'), pm2: text('Paid (PM2 Plus)') },
		{ feature: 'Databases with backups', pm3: yes('Postgres, MySQL, MariaDB, Valkey, MongoDB, SQLite'), pm2: no() },
		{ feature: 'A year of metrics history', pm3: yes('Average and peak, free'), pm2: text('Paid (PM2 Plus)') }
	];
</script>

{#snippet cell(value: Value, highlight: boolean)}
	{#if value.kind === 'yes'}
		<span class="inline-flex items-center gap-1.5 text-sm font-medium {highlight ? 'text-accent-400' : 'text-ink-100'}">
			<Check size={16} />{value.text === 'Yes' ? '' : value.text}<span class="sr-only">{value.text === 'Yes' ? 'Yes' : ''}</span>
		</span>
	{:else if value.kind === 'no'}
		<span class="inline-flex items-center gap-1.5 text-sm text-ink-300"><Minus size={16} /><span class="sr-only">No</span></span>
	{:else if value.kind === 'soon'}
		<span class="inline-flex items-center gap-1.5 text-sm text-amber-300"><Clock size={15} />{value.text}</span>
	{:else}
		<span class="text-sm {highlight ? 'font-medium text-white' : 'text-ink-100'}">{value.text}</span>
	{/if}
{/snippet}

<section class="bg-ink-700 py-24" id="comparison">
	<div class="container-custom">
		<div class="mx-auto mb-14 max-w-3xl text-center">
			<p class="mb-3 font-mono text-sm text-brand-400">// coming from pm2?</p>
			<h2 class="text-3xl font-bold tracking-tight text-balance text-white md:text-5xl">Familiar verbs, different engine.</h2>
			<p class="mt-4 text-lg text-ink-200">
				The core commands will feel familiar. Here is an honest look at where the two differ today.
			</p>
		</div>
		<div class="relative mx-auto max-w-4xl overflow-x-auto rounded-xl border border-ink-600 bg-ink-800/50">
			<table class="w-full min-w-[21rem] sm:min-w-[36rem] text-left">
				<thead>
					<tr class="border-b border-ink-600">
						<th scope="col" class="px-4 py-4 font-mono sm:px-6 text-xs font-normal tracking-wide text-ink-300 uppercase">Feature</th>
						<th scope="col" class="w-24 border-x border-brand-500/25 bg-brand-500/[0.06] px-3 py-4 sm:w-44 sm:px-6 text-center font-mono text-sm font-semibold text-brand-300">pm3</th>
						<th scope="col" class="w-24 px-3 py-4 text-center sm:w-44 sm:px-6 font-mono text-sm font-normal text-ink-200">pm2</th>
					</tr>
				</thead>
				<tbody>
					{#each rows as row (row.feature)}
						<tr class="border-b border-ink-600 last:border-0">
							<th scope="row" class="px-4 py-4 text-sm sm:px-6 font-normal text-ink-50">{row.feature}</th>
							<td class="border-x border-brand-500/25 bg-brand-500/[0.06] px-3 py-4 text-center sm:px-6">{@render cell(row.pm3, true)}</td>
							<td class="px-3 py-4 text-center sm:px-6">{@render cell(row.pm2, false)}</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
		<p class="mt-6 text-center text-sm text-ink-300">
			PM3 is not a drop-in replacement for PM2: there is no watch mode, a cluster gives each instance its own port instead of sharing one, and options differ.
			<a href="/docs/getting-started/migrating-from-pm2/" class="underline underline-offset-4 hover:text-ink-100">pm3 import</a>
			moves your PM2 apps over one at a time. See the
			<a href="/docs/reference/cli/" class="underline underline-offset-4 hover:text-ink-100">CLI reference</a>, and
			<a href="/benchmarks/" class="underline underline-offset-4 hover:text-ink-100">how the numbers were measured</a>.
		</p>
	</div>
</section>
