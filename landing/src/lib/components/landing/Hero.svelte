<script lang="ts">
	import { ArrowRight } from 'lucide-svelte';
	import Github from '#lib/components/common/GithubIcon.svelte';
	import CodeBlock from '#lib/components/common/CodeBlock.svelte';
	import { GITHUB_URL, INSTALL_COMMAND } from '#lib/constants.ts';

	// A representative `pm3 list` table, in the CLI's own column layout.
	const rows = [
		{ id: 1, name: 'api', pid: '41822', status: 'RUNNING', cpu: '0.70', mem: '38.4 MB', user: 'deploy', uptime: '3 days' },
		{ id: 2, name: 'worker', pid: '41830', status: 'RUNNING', cpu: '2.15', mem: '61.2 MB', user: 'deploy', uptime: '3 days' },
		{ id: 3, name: 'cron-sync', pid: '-', status: 'STOPPED', cpu: '-', mem: '-', user: '-', uptime: '-' }
	];
</script>

<section class="relative overflow-hidden">
	<div class="absolute inset-0 bg-gradient-to-b from-navy-600 to-navy-700"></div>
	<div
		class="absolute -top-40 left-1/2 h-96 w-[48rem] -translate-x-1/2 rounded-full bg-rust-500/10 blur-3xl"
		aria-hidden="true"
	></div>

	<div class="container-custom relative py-20 md:py-28">
		<div class="mx-auto max-w-4xl text-center">
			<div
				class="mb-8 inline-flex items-center gap-2 rounded-full border border-navy-500 bg-navy-600 px-4 py-2 text-sm text-slate-300"
			>
				<span class="h-2 w-2 rounded-full bg-accent-500"></span>
				Open source · Written in Rust
			</div>

			<h1 class="mb-6 text-4xl leading-tight font-bold text-white md:text-6xl">
				Keep your services running,<br class="hidden sm:block" />
				<span class="text-rust-400">without a runtime to babysit</span>
			</h1>

			<p class="mx-auto mb-10 max-w-2xl text-lg text-slate-300 md:text-xl">
				PM3 is a process manager for Linux servers. It starts your apps, captures their logs, restores them after a reboot,
				and runs one daemon per user under systemd — with no language runtime to install.
			</p>

			<div class="mb-12 flex flex-col justify-center gap-4 sm:flex-row">
				<a href="/docs/getting-started/installation/" class="btn btn-primary">
					Get started <ArrowRight size={18} />
				</a>
				<a href={GITHUB_URL} class="btn btn-secondary" rel="noopener">
					<Github size={18} /> View on GitHub
				</a>
			</div>

			<div class="mx-auto max-w-2xl">
				<p class="mb-3 text-sm text-slate-400">Install on a systemd Linux host:</p>
				<CodeBlock code={INSTALL_COMMAND} label="Install command" />
			</div>
		</div>

		<div class="mx-auto mt-16 max-w-4xl overflow-hidden rounded-xl border border-navy-500 bg-navy-800 shadow-2xl shadow-black/40">
			<div class="flex items-center gap-2 border-b border-navy-600 px-4 py-3">
				<span class="h-3 w-3 rounded-full bg-rust-500/80"></span>
				<span class="h-3 w-3 rounded-full bg-amber-400/70"></span>
				<span class="h-3 w-3 rounded-full bg-accent-500/80"></span>
				<span class="ml-3 font-mono text-xs text-slate-500">deploy@server: ~</span>
			</div>
			<div class="overflow-x-auto p-5 font-mono text-[13px] leading-relaxed">
				<p class="text-slate-300"><span class="text-rust-400">$</span> pm3 start ./server.js --name api</p>
				<p class="text-slate-300"><span class="text-rust-400">$</span> pm3 list</p>
				<table class="relative mt-2 w-full min-w-[40rem] border border-navy-500 text-left text-slate-300">
					<thead>
						<tr class="border-b border-navy-500 text-slate-400">
							{#each ['ID', 'NAME', 'PID', 'STATUS', 'CPU%', 'MEM', 'USER', 'UPTIME'] as column (column)}
								<th class="px-3 py-1 font-normal">{column}</th>
							{/each}
						</tr>
					</thead>
					<tbody>
						{#each rows as row (row.id)}
							<tr class="border-b border-navy-600 last:border-0">
								<td class="px-3 py-1 text-right">{row.id}</td>
								<td class="px-3 py-1 text-white">{row.name}</td>
								<td class="px-3 py-1 text-right">{row.pid}</td>
								<td class="px-3 py-1 {row.status === 'RUNNING' ? 'text-accent-400' : 'text-amber-300'}">{row.status}</td>
								<td class="px-3 py-1">{row.cpu}</td>
								<td class="px-3 py-1">{row.mem}</td>
								<td class="px-3 py-1">{row.user}</td>
								<td class="px-3 py-1">{row.uptime}</td>
							</tr>
						{/each}
					</tbody>
				</table>
				<p class="mt-3 text-slate-300"><span class="text-rust-400">$</span> pm3 save</p>
			</div>
		</div>
	</div>
</section>
