<script lang="ts">
	import { onMount } from 'svelte';

	// A short session replayed in the hero. Commands are real pm3 commands; the
	// table follows the CLI's own `pm3 list` columns.
	const steps: { cmd: string; list?: boolean }[] = [
		{ cmd: 'pm3 start --name api ./server.js' },
		{ cmd: 'pm3 start --name worker ./bin/worker' },
		{ cmd: 'pm3 start --name cron-sync ./bin/sync' },
		{ cmd: 'pm3 stop cron-sync' },
		{ cmd: 'pm3 list', list: true },
		{ cmd: 'pm3 save' }
	];

	const rows = [
		{ id: 1, name: 'api', status: '● running', running: true, restarts: 0, cpu: '▁  0.7%', mem: '▅  38.4 MB', uptime: '3d 2h', pid: '41822', user: 'deploy' },
		{ id: 2, name: 'worker', status: '● running', running: true, restarts: 0, cpu: '▂  2.2%', mem: '█  61.2 MB', uptime: '3d 2h', pid: '41830', user: 'deploy' },
		{ id: 3, name: 'cron-sync', status: '○ stopped', running: false, restarts: 0, cpu: '-', mem: '-', uptime: '-', pid: '-', user: '-' }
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
	class="term-play overflow-hidden rounded-xl border border-ink-500/80 bg-ink-900/90 shadow-[0_30px_80px_-20px_rgb(0_0_0/0.7)] ring-1 ring-white/5 backdrop-blur"
	data-started={started || undefined}
	aria-label="Example pm3 terminal session"
	role="img"
>
	<div class="flex items-center gap-2 border-b border-ink-600 bg-ink-800/80 px-4 py-2.5">
		<span class="h-3 w-3 rounded-full bg-ink-500"></span>
		<span class="h-3 w-3 rounded-full bg-ink-500"></span>
		<span class="h-3 w-3 rounded-full bg-ink-500"></span>
		<span class="ml-3 font-mono text-xs text-ink-300">deploy@server: ~</span>
	</div>
	<div bind:this={body} class="overflow-x-auto p-5 font-mono text-[12.5px] leading-relaxed sm:text-[13px]" aria-hidden="true">
		{#each steps as s, i (s.cmd)}
			{#if i <= step && i < steps.length}
				<p class="whitespace-pre text-ink-50">
					<span class="text-brand-400 select-none">{'$ '}</span>{i < step ? s.cmd : s.cmd.slice(0, chars)}{#if i === step}<span
							class="caret text-ink-100"
						></span>{/if}
				</p>
				{#if s.list && i < step}
					<table class="my-2 text-left whitespace-nowrap text-ink-100">
						<thead>
							<tr class="text-cyan-300">
								{#each ['ID', 'NAME', 'STATUS', '↺', 'CPU', 'MEM', 'UPTIME', 'PID', 'USER'] as column (column)}
									<th class="py-0.5 pr-4 font-normal">{column}</th>
								{/each}
							</tr>
						</thead>
						<tbody>
							{#each rows as row (row.id)}
								<tr>
									<td class="py-0.5 pr-4 text-right">{row.id}</td>
									<td class="py-0.5 pr-4 text-white">{row.name}</td>
									<td class="py-0.5 pr-4 {row.running ? 'text-accent-400' : 'text-ink-300'}">{row.status}</td>
									<td class="py-0.5 pr-4 text-right">{row.restarts}</td>
									<td class="py-0.5 pr-4">{row.cpu}</td>
									<td class="py-0.5 pr-4">{row.mem}</td>
									<td class="py-0.5 pr-4">{row.uptime}</td>
									<td class="py-0.5 pr-4 text-right">{row.pid}</td>
									<td class="py-0.5 pr-4">{row.user}</td>
								</tr>
							{/each}
						</tbody>
					</table>
					<p class="mb-2 text-ink-300">2 running · 1 stopped&nbsp;&nbsp;&nbsp;CPU 2.9%&nbsp;&nbsp;&nbsp;MEM 99.6 MB</p>
				{/if}
			{/if}
		{/each}
		{#if step >= steps.length}
			<p class="text-ink-50"><span class="text-brand-400 select-none">{'$ '}</span><span class="caret text-ink-100"></span></p>
		{/if}
	</div>
</div>
