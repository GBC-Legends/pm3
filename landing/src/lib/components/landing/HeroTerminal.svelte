<script lang="ts">
	import { onMount } from 'svelte';

	// A short session replayed in the hero. Commands are real pm3 commands; the
	// tree is drawn like the CLI's own `pm3 ls` at 80 columns: a frame, a line
	// per project, its process, cluster and job, and the totals in the last row.
	const steps: { cmd: string; list?: boolean }[] = [
		{ cmd: 'cd ~/shop' },
		{ cmd: 'pm3 up' },
		{ cmd: 'pm3 ls', list: true }
	];

	type Seg = { text: string; cls?: string };

	const DIM = 'text-ink-300';
	const OK = 'text-accent-400';
	const W = 'text-white';
	// Column widths of ID, NAME, STATUS, CPU, MEM, UPTIME.
	const widths = [3, 18, 13, 5, 8, 11];
	const right = [false, false, false, true, true, false];
	const inner = widths.reduce((a, w) => a + w, 0) + 3 * widths.length - 3;
	const rule = (l: string, m: string, r: string): Seg[] => [{ text: l + widths.map((w) => '─'.repeat(w + 2)).join(m) + r, cls: DIM }];
	const len = (segs: Seg[]) => segs.reduce((a, s) => a + s.text.length, 0);
	const row = (cells: Seg[][]): Seg[] => [
		{ text: '│', cls: DIM },
		...cells.flatMap((c, i) => {
			const pad = { text: ' '.repeat(widths[i] - len(c)) };
			return [{ text: ' ' }, ...(right[i] ? [pad, ...c] : [...c, pad]), { text: ' ' }, { text: '│', cls: DIM }];
		})
	];
	const wide = (l: Seg[], r: Seg[]): Seg[] => [{ text: '│ ', cls: DIM }, ...l, { text: ' '.repeat(inner - len(l) - len(r)) }, ...r, { text: ' │', cls: DIM }];
	const branch = (b: string, name: string, note = ''): Seg[] => [
		{ text: b, cls: DIM },
		{ text: name, cls: W },
		...(note ? [{ text: note, cls: DIM }] : [])
	];
	const copy = (k: number, last: boolean): Seg[] =>
		row([
			[{ text: `2:${k}`, cls: DIM }],
			branch(last ? '│  └─ ' : '│  ├─ ', `web:${k}`, `  :${3000 + k}`),
			[{ text: '● healthy', cls: OK }],
			[{ text: ['3.8%', '3.6%', '3.9%', '3.6%'][k], cls: OK }],
			[{ text: ['77.9 MB', '76.1 MB', '78.4 MB', '78.1 MB'][k], cls: OK }],
			[{ text: k === 1 ? '41m 12s' : '2d 4h' }]
		]);
	const lines: Seg[][] = [
		rule('┌', '┬', '┐'),
		row(['ID', 'NAME', 'STATUS', 'CPU', 'MEM', 'UPTIME'].map((h) => [{ text: h, cls: 'text-cyan-300' }])),
		rule('├', '┴', '┤'),
		wide([{ text: 'shop', cls: W }], [{ text: '5/5 up', cls: OK }, { text: ' · 18.0% · 398.7 MB' }]),
		rule('├', '┬', '┤'),
		row([[{ text: '1', cls: DIM }], branch('├─ ', 'api'), [{ text: '● running', cls: OK }], [{ text: '3.1%', cls: OK }], [{ text: '88.2 MB', cls: OK }], [{ text: '2d 4h' }]]),
		row([
			[{ text: '2', cls: DIM }],
			branch('├─ ', 'web', '  cluster ×4'),
			[{ text: '● 4/4 healthy', cls: OK }],
			[{ text: '14.9%', cls: OK }],
			[{ text: '310.5 MB', cls: OK }],
			[{ text: '2d 4h' }]
		]),
		...[0, 1, 2, 3].map((k) => copy(k, k === 3)),
		row([[{ text: '3', cls: DIM }], branch('└─ ', 'backup', '  job'), [{ text: '√ ok 03:00', cls: OK }], [{ text: '-', cls: DIM }], [{ text: '-', cls: DIM }], [{ text: 'next 4h 12m' }]]),
		rule('├', '┴', '┤'),
		wide(
			[{ text: '1 project' }, { text: ' · ', cls: DIM }, { text: '5 running', cls: OK }, { text: ' · ', cls: DIM }, { text: '1 job' }],
			[{ text: 'CPU ', cls: DIM }, { text: '18.0%' }, { text: '  MEM ', cls: DIM }, { text: '398.7 MB' }]
		),
		[{ text: `└${'─'.repeat(inner + 2)}┘`, cls: DIM }]
	];
	const tables = [{ lines, cls: '' }];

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
