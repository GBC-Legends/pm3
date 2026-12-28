<script lang="ts">
	import { Users, Cpu, RotateCcw, ScrollText, Activity, Power, ShieldCheck, PackageCheck, FolderTree, CalendarClock } from 'lucide-svelte';

	// Decorative CPU / memory bars for the monitor card.
	const cpu = [22, 30, 26, 41, 38, 52, 47, 35, 44, 58, 49, 40, 36, 45, 61, 54, 42, 38, 47, 51];
	const mem = [28, 29, 29, 30, 31, 31, 32, 33, 33, 34, 35, 35, 36, 37, 37, 38, 39, 40, 40, 41];

	const small = [
		{
			icon: Power,
			title: 'Graceful shutdown',
			text: 'On stop, apps get SIGTERM and their own kill timeout, 5 seconds by default, to exit. Remaining output is drained to disk first.'
		},
		{
			icon: ShieldCheck,
			title: 'Private control channel',
			text: 'The CLI talks to its daemon over loopback with encrypted, authenticated messages, keyed by a file only that user can read.'
		},
		{
			icon: PackageCheck,
			title: 'Safe upgrades',
			text: 'The installer stages and checks each release, and rolls back to the previous binaries if the service fails to come up.'
		}
	];
</script>

{#snippet heading(Icon: typeof Users, title: string)}
	<div class="mb-3 flex items-center gap-2.5">
		<span class="flex h-8 w-8 items-center justify-center rounded-md border border-brand-500/30 bg-brand-500/10 text-brand-400">
			<Icon size={17} />
		</span>
		<h3 class="text-lg font-semibold text-white">{title}</h3>
	</div>
{/snippet}

<section class="bg-ink-700 py-24" id="features">
	<div class="container-custom">
		<div class="mb-14 max-w-2xl">
			<p class="mb-3 font-mono text-sm text-brand-400">// what it does</p>
			<h2 class="text-3xl font-bold tracking-tight text-balance text-white md:text-5xl">The everyday jobs, done natively.</h2>
			<p class="mt-4 text-lg text-ink-200">
				Everything you expect from a process manager, built for servers that already run systemd.
			</p>
		</div>

		<div class="grid grid-cols-1 gap-4 md:grid-cols-2 lg:grid-cols-6">
			<!-- One daemon per user -->
			<article class="card md:col-span-2 lg:col-span-4">
				{@render heading(Users, 'One daemon per user')}
				<p class="max-w-lg text-sm leading-relaxed text-ink-200">
					The installer sets up a <code class="inline-code">pm3-USER.service</code> for each Unix account, with private state in
					<code class="inline-code">~/.pm3</code>. Accounts never see each other's processes.
				</p>
				<div class="mt-6 grid gap-2 font-mono text-[13px] sm:grid-cols-2">
					{#each [{ unit: 'pm3-deploy.service', home: '/home/deploy/.pm3' }, { unit: 'pm3-alice.service', home: '/home/alice/.pm3' }] as svc (svc.unit)}
						<div class="rounded-lg border border-ink-600 bg-ink-900/70 px-4 py-3">
							<div class="flex items-center justify-between gap-3">
								<span class="text-ink-50">{svc.unit}</span>
								<span class="inline-flex items-center gap-1.5 text-xs text-accent-400">
									<span class="h-1.5 w-1.5 rounded-full bg-accent-400"></span>active
								</span>
							</div>
							<div class="mt-1 text-xs text-ink-300">{svc.home}</div>
						</div>
					{/each}
				</div>
			</article>

			<!-- Native binaries -->
			<article class="card lg:col-span-2">
				{@render heading(Cpu, 'Native binaries')}
				<p class="text-sm leading-relaxed text-ink-200">
					The CLI and daemon are compiled Rust programs. No Node.js or other runtime just to run the process manager.
				</p>
				<div class="mt-6 flex flex-wrap gap-2 font-mono text-[13px]">
					<span class="rounded-md border border-ink-600 bg-ink-900/70 px-3 py-1.5 text-ink-50">pm3</span>
					<span class="rounded-md border border-ink-600 bg-ink-900/70 px-3 py-1.5 text-ink-50">pm3-daemon</span>
				</div>
			</article>

			<!-- Project file -->
			<article class="card md:col-span-2 lg:col-span-4">
				{@render heading(FolderTree, 'One short project file')}
				<p class="max-w-lg text-sm leading-relaxed text-ink-200">
					<code class="inline-code">infra.pm3.kdl</code> lives in your repository. Only <code class="inline-code">run</code> is
					required; <code class="inline-code">pm3 up</code> shows each change before it starts anything, in
					<code class="inline-code">depends-on</code> order, and <code class="inline-code">pm3 down</code> stops the project.
				</p>
				<pre class="mt-6 overflow-x-auto rounded-lg border border-ink-600 bg-ink-900/70 px-4 py-3 font-mono text-[13px] leading-relaxed text-ink-200"><span
						class="text-brand-300">project</span> <span class="text-accent-400">"shop"</span>

<span class="text-brand-300">process</span> <span class="text-accent-400">"api"</span> {'{'} run <span class="text-accent-400">"node server.js"</span> {'}'}

<span class="text-brand-300">cluster</span> <span class="text-accent-400">"web"</span> {'{'}
    run <span class="text-accent-400">"node web.js"</span>
    instances <span class="text-ink-50">4</span>
    port <span class="text-ink-50">3000</span>
    health <span class="text-accent-400">"http://127.0.0.1:{'{'}port{'}'}/health"</span>
{'}'}</pre>
			</article>

			<!-- Jobs -->
			<article class="card lg:col-span-2">
				{@render heading(CalendarClock, 'Jobs with a history')}
				<p class="text-sm leading-relaxed text-ink-200">
					A <code class="inline-code">job</code> runs on a cron schedule, with seconds and time zones, retries and a timeout. Every
					run is kept, with its own slice of the log.
				</p>
				<ol class="mt-6 space-y-1.5 font-mono text-[13px]">
					<li class="text-ink-50"><span class="text-brand-400">$</span> pm3 job run backup</li>
					<li class="text-accent-400">√ backup: run #42 started</li>
					<li class="text-ink-50"><span class="text-brand-400">$</span> pm3 logs backup --run last</li>
					<li class="text-ink-300">[pm3] ── run #42 succeeded · 4m 12s · exit 0 ──</li>
				</ol>
			</article>

			<!-- Survives reboots -->
			<article class="card lg:col-span-2">
				{@render heading(RotateCcw, 'Survives reboots')}
				<p class="text-sm leading-relaxed text-ink-200">
					<code class="inline-code">pm3 save</code> records your process list. The service restores it at boot, and processes you
					stopped stay stopped.
				</p>
				<ol class="mt-6 space-y-1.5 font-mono text-[13px]">
					<li class="text-ink-50"><span class="text-brand-400">$</span> pm3 save</li>
					<li class="text-ink-300">↓ reboot</li>
					<li class="text-accent-400">✓ api, worker restored</li>
				</ol>
			</article>

			<!-- Logs -->
			<article class="card lg:col-span-2">
				{@render heading(ScrollText, 'Logs that stay small')}
				<p class="text-sm leading-relaxed text-ink-200">
					stdout and stderr are kept per process, followed live with <code class="inline-code">pm3 logs</code>, searched with
					<code class="inline-code">--since 2h --grep error</code>, and rotated into gzip archives at 10 MiB or the size you set.
				</p>
				<pre class="mt-6 font-mono text-[13px] leading-relaxed text-ink-200">~/.pm3/processes/api/
├─ <span class="text-ink-50">stdout.log</span>
├─ <span class="text-ink-50">stderr.log</span>
└─ stdout.1.log.gz</pre>
			</article>

			<!-- Monitor -->
			<article class="card lg:col-span-2">
				{@render heading(Activity, 'Terminal monitor')}
				<p class="text-sm leading-relaxed text-ink-200">
					<code class="inline-code">pm3 monit</code> charts CPU and memory of each process and everything it started, tails its logs,
					and stops or restarts it from the keyboard.
				</p>
				<div class="mt-6 space-y-3" aria-hidden="true">
					{#each [{ label: 'CPU', data: cpu, color: 'bg-brand-400/80' }, { label: 'MEM', data: mem, color: 'bg-accent-400/70' }] as chart (chart.label)}
						<div class="flex items-end gap-3">
							<span class="w-8 font-mono text-[11px] text-ink-300">{chart.label}</span>
							<div class="flex h-8 flex-1 items-end gap-[3px]">
								{#each chart.data as value, i (i)}
									<span class="flex-1 rounded-sm {chart.color}" style="height: {value * 1.4}%"></span>
								{/each}
							</div>
						</div>
					{/each}
				</div>
			</article>

			{#each small as item, i (item.title)}
				<article class="card lg:col-span-2 {i === small.length - 1 ? 'md:col-span-2' : ''}">
					{@render heading(item.icon, item.title)}
					<p class="text-sm leading-relaxed text-ink-200">{item.text}</p>
				</article>
			{/each}
		</div>
	</div>
</section>

<style>
	.card {
		position: relative;
		border-radius: 0.875rem;
		border: 1px solid var(--color-ink-600);
		background: linear-gradient(180deg, rgb(30 41 59 / 0.55), rgb(15 23 42 / 0.4));
		padding: 1.5rem;
		transition: border-color 0.2s;
	}

	.card:hover {
		border-color: var(--color-ink-500);
	}

	.inline-code {
		font-family: var(--font-mono);
		font-size: 0.85em;
		color: #e2e8f0;
		background-color: var(--color-ink-800);
		border: 1px solid var(--color-ink-600);
		border-radius: 0.25rem;
		padding: 0.05rem 0.3rem;
	}
</style>
