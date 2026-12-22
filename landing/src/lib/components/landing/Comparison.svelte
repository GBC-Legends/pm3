<script lang="ts">
	import { Check, Minus, Clock } from 'lucide-svelte';

	type Value = { kind: 'yes' | 'no' | 'soon' | 'text'; text: string };
	const yes = (text = 'Yes'): Value => ({ kind: 'yes', text });
	const no = (text = 'No'): Value => ({ kind: 'no', text });
	const soon = (text = 'Coming soon'): Value => ({ kind: 'soon', text });
	const text = (text: string): Value => ({ kind: 'text', text });

	const rows: { feature: string; pm3: Value; pm2: Value }[] = [
		{ feature: 'Written in', pm3: text('Rust'), pm2: text('JavaScript') },
		{ feature: 'Runtime needed on the server', pm3: text('None'), pm2: text('Node.js') },
		{ feature: 'Familiar verbs: start, stop, restart, logs, save, monit', pm3: yes(), pm2: yes() },
		{ feature: 'systemd service per Unix user, set up by the installer', pm3: yes(), pm2: text('pm2 startup') },
		{ feature: 'Restore saved processes at boot', pm3: yes(), pm2: yes() },
		{ feature: 'Terminal monitor', pm3: yes('pm3 monit'), pm2: yes('pm2 monit') },
		{ feature: 'Log rotation', pm3: yes('--max-size'), pm2: text('Module') },
		{ feature: 'Restart policies (on crash, backoff)', pm3: soon(), pm2: yes() },
		{ feature: 'Ecosystem / config file', pm3: soon('Coming soon (pm3.toml)'), pm2: yes() },
		{ feature: 'Cluster mode for Node.js', pm3: no(), pm2: yes() }
	];
</script>

{#snippet cell(value: Value, highlight: boolean)}
	{#if value.kind === 'yes'}
		<span class="inline-flex items-center gap-1.5 text-sm font-medium {highlight ? 'text-accent-400' : 'text-slate-300'}">
			<Check size={16} />{value.text === 'Yes' ? '' : value.text}<span class="sr-only">{value.text === 'Yes' ? 'Yes' : ''}</span>
		</span>
	{:else if value.kind === 'no'}
		<span class="inline-flex items-center gap-1.5 text-sm text-slate-500"><Minus size={16} /><span class="sr-only">No</span></span>
	{:else if value.kind === 'soon'}
		<span class="inline-flex items-center gap-1.5 text-sm text-amber-300"><Clock size={15} />{value.text}</span>
	{:else}
		<span class="text-sm {highlight ? 'font-medium text-white' : 'text-slate-300'}">{value.text}</span>
	{/if}
{/snippet}

<section class="bg-navy-700 py-24" id="comparison">
	<div class="container-custom">
		<div class="mx-auto mb-14 max-w-3xl text-center">
			<p class="mb-3 font-mono text-sm text-rust-400">// coming from pm2?</p>
			<h2 class="text-3xl font-bold tracking-tight text-balance text-white md:text-5xl">Familiar verbs, different engine.</h2>
			<p class="mt-4 text-lg text-slate-400">
				The core commands will feel familiar. Here is an honest look at where the two differ today.
			</p>
		</div>
		<div class="relative mx-auto max-w-4xl overflow-x-auto rounded-xl border border-navy-600 bg-navy-800/50">
			<table class="w-full min-w-[36rem] text-left">
				<thead>
					<tr class="border-b border-navy-600">
						<th scope="col" class="px-6 py-4 font-mono text-xs font-normal tracking-wide text-slate-500 uppercase">Feature</th>
						<th scope="col" class="w-44 border-x border-rust-500/25 bg-rust-500/[0.06] px-6 py-4 text-center font-mono text-sm font-semibold text-rust-300">pm3</th>
						<th scope="col" class="w-44 px-6 py-4 text-center font-mono text-sm font-normal text-slate-400">pm2</th>
					</tr>
				</thead>
				<tbody>
					{#each rows as row (row.feature)}
						<tr class="border-b border-navy-600 last:border-0">
							<th scope="row" class="px-6 py-4 text-sm font-normal text-slate-200">{row.feature}</th>
							<td class="border-x border-rust-500/25 bg-rust-500/[0.06] px-6 py-4 text-center">{@render cell(row.pm3, true)}</td>
							<td class="px-6 py-4 text-center">{@render cell(row.pm2, false)}</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
		<p class="mt-6 text-center text-sm text-slate-500">
			PM3 is not a drop-in replacement for PM2: there is no cluster mode, and options differ. See the
			<a href="/docs/reference/cli/" class="underline underline-offset-4 hover:text-slate-300">CLI reference</a>.
		</p>
	</div>
</section>
