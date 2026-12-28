<script lang="ts">
	import { onMount } from 'svelte';

	// A short session replayed in the hero. Commands are real pm3 commands; the
	// table is drawn like the CLI's own `pm3 list`: a frame, the same columns
	// and the totals in its last row.
	const steps: { cmd: string; list?: boolean }[] = [
		{ cmd: 'pm3 start --name api ./server.js' },
		{ cmd: 'pm3 start --name worker ./bin/worker' },
		{ cmd: 'pm3 start --name cron-sync ./bin/sync' },
		{ cmd: 'pm3 stop cron-sync' },
		{ cmd: 'pm3 list', list: true },
		{ cmd: 'pm3 save' }
	];

	type Seg = { text: string; cls?: string };

	const DIM = 'text-ink-300';
	const OK = 'text-accent-400';
	const columns: { head: string; right?: boolean }[] = [
		{ head: 'ID', right: true },
		{ head: 'NAME' },
		{ head: 'STATUS' },
		{ head: 'RST', right: true },
		{ head: 'CPU', right: true },
		{ head: 'MEM', right: true },
		{ head: 'UPTIME' },
		{ head: 'PID', right: true },
		{ head: 'USER' }
	];
	const dash: Seg = { text: '-', cls: DIM };
	const rows: Seg[][] = [
		[
			{ text: '1', cls: DIM },
			{ text: 'api', cls: 'text-white' },
			{ text: '● running', cls: OK },
			{ text: '0', cls: DIM },
			{ text: '0.7%', cls: OK },
			{ text: '38.4 MB', cls: OK },
			{ text: '3d 2h' },
			{ text: '41822' },
			{ text: 'deploy' }
		],
		[
			{ text: '2', cls: DIM },
			{ text: 'worker', cls: 'text-white' },
			{ text: '● running', cls: OK },
			{ text: '0', cls: DIM },
			{ text: '2.2%', cls: OK },
			{ text: '61.2 MB', cls: OK },
			{ text: '3d 2h' },
			{ text: '41830' },
			{ text: 'deploy' }
		],
		[{ text: '3', cls: DIM }, { text: 'cron-sync', cls: 'text-white' }, { text: '○ stopped', cls: DIM }, { text: '0', cls: DIM }, dash, dash, dash, dash, dash]
	];
	const totals: Seg[] = [
		{ text: '2 running', cls: OK },
		{ text: ' · ', cls: DIM },
		{ text: '1 stopped', cls: DIM },
		{ text: '   CPU ', cls: DIM },
		{ text: '2.9%' },
		{ text: '   MEM ', cls: DIM },
		{ text: '99.6 MB' }
	];

	// The table as lines of coloured pieces, frame included. Like pm3 on a
	// narrow terminal, the narrow one leaves out PID and USER.
	function table(count: number): Seg[][] {
		const cols = columns.slice(0, count);
		const cells = rows.map((r) => r.slice(0, count));
		const widths = cols.map((c, i) => Math.max(c.head.length, ...cells.map((r) => r[i].text.length)));
		const inner = widths.reduce((a, w) => a + w, 0) + 3 * widths.length - 3;
		const rule = (l: string, m: string, r: string): Seg[] => [{ text: l + widths.map((w) => '─'.repeat(w + 2)).join(m) + r, cls: DIM }];
		const row = (line: Seg[]): Seg[] => [
			{ text: '│', cls: DIM },
			...line.flatMap((c, i) => {
				const pad = { text: ' '.repeat(widths[i] - c.text.length) };
				return [{ text: ' ' }, ...(cols[i].right ? [pad, c] : [c, pad]), { text: ' ' }, { text: '│', cls: DIM }];
			})
		];
		const used = totals.reduce((a, s) => a + s.text.length, 0);
		return [
			rule('┌', '┬', '┐'),
			row(cols.map((c) => ({ text: c.head, cls: 'text-cyan-300' }))),
			rule('├', '┼', '┤'),
			...cells.map(row),
			rule('├', '┴', '┤'),
			[{ text: '│ ', cls: DIM }, ...totals, { text: ' '.repeat(inner - used) }, { text: ' │', cls: DIM }],
			[{ text: `└${'─'.repeat(inner + 2)}┘`, cls: DIM }]
		];
	}
	// The full table where the terminal is wide (sm to xl), the narrow one elsewhere.
	const tables = [
		{ lines: table(columns.length), cls: 'hidden sm:block xl:hidden' },
		{ lines: table(columns.length - 2), cls: 'sm:hidden xl:block' }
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
					{#each tables as variant, v (v)}
						<div class="my-2 leading-[1.3] text-ink-100 {variant.cls}">
							{#each variant.lines as segs, n (n)}
								<p class="whitespace-pre">{#each segs as seg, k (k)}<span class={seg.cls}>{seg.text}</span>{/each}</p>
							{/each}
						</div>
					{/each}
				{/if}
			{/if}
		{/each}
		{#if step >= steps.length}
			<p class="text-ink-50"><span class="text-brand-400 select-none">{'$ '}</span><span class="caret text-ink-100"></span></p>
		{/if}
	</div>
</div>
