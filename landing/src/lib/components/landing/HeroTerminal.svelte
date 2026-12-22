<script lang="ts">
	import { onMount } from 'svelte';

	// A short session replayed in the hero. Commands are real pm3 commands; the
	// table follows the CLI's own `pm3 list` columns.
	const steps: { cmd: string; list?: boolean }[] = [
		{ cmd: 'pm3 start ./server.js --name api' },
		{ cmd: 'pm3 start ./bin/worker --name worker' },
		{ cmd: 'pm3 start ./bin/sync --name cron-sync' },
		{ cmd: 'pm3 stop cron-sync' },
		{ cmd: 'pm3 list', list: true },
		{ cmd: 'pm3 save' }
	];

	const rows = [
		{ id: 1, name: 'api', pid: '41822', status: 'RUNNING', cpu: '0.70', mem: '38.4 MB', user: 'deploy', uptime: '3 days' },
		{ id: 2, name: 'worker', pid: '41830', status: 'RUNNING', cpu: '2.15', mem: '61.2 MB', user: 'deploy', uptime: '3 days' },
		{ id: 3, name: 'cron-sync', pid: '-', status: 'STOPPED', cpu: '-', mem: '-', user: '-', uptime: '-' }
	];

	// Server-rendered and no-JS state: the whole session, already played.
	let step = $state(steps.length);
	let chars = $state(0);
	let started = $state(false);
	let body: HTMLDivElement;
	let root: HTMLDivElement;

	const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

	onMount(() => {
		if (matchMedia('(prefers-reduced-motion: reduce)').matches) {
			started = true;
			return;
		}

		// Reserve the final height so the page below doesn't move while lines appear.
		body.style.minHeight = `${body.offsetHeight}px`;
		step = 0;
		chars = 0;
		started = true;

		let cancelled = false;
		let observer: IntersectionObserver | undefined;

		async function play() {
			await sleep(400);
			for (let i = 0; i < steps.length && !cancelled; i++) {
				step = i;
				for (chars = 0; chars < steps[i].cmd.length && !cancelled; chars++) {
					await sleep(28 + Math.random() * 40);
				}
				await sleep(steps[i].list ? 260 : 180);
				step = i + 1;
				await sleep(steps[i].list ? 900 : 320);
			}
		}

		observer = new IntersectionObserver(
			(entries) => {
				if (entries.some((entry) => entry.isIntersecting)) {
					observer?.disconnect();
					play();
				}
			},
			{ threshold: 0.3 }
		);
		observer.observe(root);

		return () => {
			cancelled = true;
			observer?.disconnect();
		};
	});
</script>

<div
	bind:this={root}
	class="term-play overflow-hidden rounded-xl border border-navy-500/80 bg-navy-900/90 shadow-[0_30px_80px_-20px_rgb(0_0_0/0.7)] ring-1 ring-white/5 backdrop-blur"
	data-started={started || undefined}
	aria-label="Example pm3 terminal session"
	role="img"
>
	<div class="flex items-center gap-2 border-b border-navy-600 bg-navy-800/80 px-4 py-2.5">
		<span class="h-3 w-3 rounded-full bg-navy-500"></span>
		<span class="h-3 w-3 rounded-full bg-navy-500"></span>
		<span class="h-3 w-3 rounded-full bg-navy-500"></span>
		<span class="ml-3 font-mono text-xs text-slate-500">deploy@server: ~</span>
	</div>
	<div bind:this={body} class="overflow-x-auto p-5 font-mono text-[12.5px] leading-relaxed sm:text-[13px]" aria-hidden="true">
		{#each steps as s, i (s.cmd)}
			{#if i <= step && i < steps.length}
				<p class="whitespace-pre text-slate-200">
					<span class="text-rust-400 select-none">{'$ '}</span>{i < step ? s.cmd : s.cmd.slice(0, chars)}{#if i === step}<span
							class="caret text-slate-300"
						></span>{/if}
				</p>
				{#if s.list && i < step}
					<table class="my-2 border border-navy-600 text-left whitespace-nowrap text-slate-300">
						<thead>
							<tr class="border-b border-navy-600 text-slate-500">
								{#each ['ID', 'NAME', 'PID', 'STATUS', 'CPU%', 'MEM', 'USER', 'UPTIME'] as column (column)}
									<th class="px-2 py-1 font-normal">{column}</th>
								{/each}
							</tr>
						</thead>
						<tbody>
							{#each rows as row (row.id)}
								<tr class="border-b border-navy-700 last:border-0">
									<td class="px-2 py-1 text-right">{row.id}</td>
									<td class="px-2 py-1 text-white">{row.name}</td>
									<td class="px-2 py-1 text-right">{row.pid}</td>
									<td class="px-2 py-1 {row.status === 'RUNNING' ? 'text-accent-400' : 'text-amber-300'}">{row.status}</td>
									<td class="px-2 py-1">{row.cpu}</td>
									<td class="px-2 py-1">{row.mem}</td>
									<td class="px-2 py-1">{row.user}</td>
									<td class="px-2 py-1">{row.uptime}</td>
								</tr>
							{/each}
						</tbody>
					</table>
				{/if}
			{/if}
		{/each}
		{#if step >= steps.length}
			<p class="text-slate-200"><span class="text-rust-400 select-none">{'$ '}</span><span class="caret text-slate-300"></span></p>
		{/if}
	</div>
</div>
