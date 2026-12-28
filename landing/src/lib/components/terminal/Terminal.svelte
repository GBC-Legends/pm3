<script lang="ts" module>
	export const TONE_CLASS: Record<string, string> = {
		ok: 'text-accent-400',
		err: 'text-red-400',
		warn: 'text-amber-300',
		dim: 'text-ink-300',
		brand: 'text-brand-300',
		head: 'text-white font-semibold',
		cyan: 'text-cyan-300',
		bold: 'text-white font-semibold'
	};

	export const ROLE_CLASS: Record<string, string> = {
		binary: 'text-brand-300',
		command: 'text-cyan-300',
		option: 'text-amber-300',
		value: 'text-accent-300',
		separator: 'text-ink-200',
		argument: 'text-ink-50',
		target: 'text-accent-300',
		error: 'text-red-400 underline decoration-wavy decoration-red-400/60 underline-offset-4'
	};
</script>

<script lang="ts">
	import { tick } from 'svelte';
	import { Pm3Sim, type Line, type Token } from '#lib/terminal/engine.ts';

	let {
		suggestions = ['pm3 ls', 'pm3 up --dry-run', 'pm3 scale web +2', 'pm3 job run backup', 'pm3 init --add', 'pm3 help up'],
		height = 'h-[26rem]',
		showExplain = true,
		autofocus = false
	}: { suggestions?: string[]; height?: string; showExplain?: boolean; autofocus?: boolean } = $props();

	const sim = new Pm3Sim();
	const prompt = 'deploy@prod:~/app$';

	type Entry = { cmd: string; out: Line[] };
	let entries = $state<Entry[]>([
		{
			cmd: '',
			out: [
				[
					{ text: 'pm3 interactive docs. ', tone: 'bold' },
					{ text: 'A simulated daemon is running project ', tone: 'dim' },
					{ text: 'shop', tone: 'ok' },
					{ text: ' (api, a web cluster, a backup job) and ', tone: 'dim' },
					{ text: 'worker', tone: 'ok' },
					{ text: '. Type ', tone: 'dim' },
					{ text: 'help', tone: 'brand' },
					{ text: ' or pick a command below.', tone: 'dim' }
				]
			]
		}
	]);
	let input = $state('');
	let history: string[] = [];
	let cursor = -1;
	let scroller: HTMLDivElement;
	let field: HTMLInputElement;

	const tokens: Token[] = $derived(input.trim() ? sim.explain(input) : []);
	const ghost = $derived.by(() => {
		if (!input || /\s$/.test(input)) return '';
		const c = sim.complete(input);
		if (c.length !== 1) return '';
		const last = input.split(/\s+/).pop() ?? '';
		return c[0].slice(last.length);
	});

	export async function run(cmd: string) {
		const trimmed = cmd.trim();
		input = '';
		cursor = -1;
		if (trimmed) history = [trimmed, ...history.filter((h) => h !== trimmed)].slice(0, 50);
		const out = sim.run(trimmed);
		if (out === 'clear') entries = [];
		else entries = [...entries, { cmd: trimmed, out }].slice(-60);
		await tick();
		scroller.scrollTop = scroller.scrollHeight;
	}

	export function type(cmd: string) {
		input = cmd;
		field?.focus();
	}

	function onkeydown(e: KeyboardEvent) {
		if (e.key === 'Enter') {
			e.preventDefault();
			run(input);
		} else if (e.key === 'Tab') {
			e.preventDefault();
			const c = sim.complete(input);
			if (c.length === 1) {
				input = input.replace(/\S*$/, c[0]) + ' ';
			} else if (c.length > 1) {
				const prefix = c.reduce((a, b) => {
					let i = 0;
					while (i < a.length && a[i] === b[i]) i++;
					return a.slice(0, i);
				});
				const last = input.split(/\s+/).pop() ?? '';
				if (prefix.length > last.length) input = input.replace(/\S*$/, prefix);
				else entries = [...entries, { cmd: input, out: [[{ text: c.join('   '), tone: 'brand' }]] }];
				tick().then(() => (scroller.scrollTop = scroller.scrollHeight));
			}
		} else if (e.key === 'ArrowRight' && ghost && field.selectionStart === input.length) {
			input += ghost;
		} else if (e.key === 'ArrowUp') {
			e.preventDefault();
			if (cursor < history.length - 1) input = history[++cursor];
		} else if (e.key === 'ArrowDown') {
			e.preventDefault();
			cursor = Math.max(-1, cursor - 1);
			input = cursor === -1 ? '' : history[cursor];
		} else if (e.key === 'l' && e.ctrlKey) {
			e.preventDefault();
			entries = [];
		} else if (e.key === 'c' && e.ctrlKey && !field.selectionEnd) {
			entries = [...entries, { cmd: input + '^C', out: [] }];
			input = '';
		}
	}

	$effect(() => {
		if (autofocus) field.focus({ preventScroll: true });
	});
</script>

<div class="flex min-w-0 flex-col gap-3">
	<div class="term-window overflow-hidden rounded-xl border border-ink-500/80 bg-ink-900 shadow-[0_30px_80px_-30px_rgb(0_0_0/0.8)]">
		<div class="flex items-center gap-2 border-b border-ink-600 bg-ink-800 px-4 py-2.5">
			<span class="h-3 w-3 rounded-full bg-ink-500"></span>
			<span class="h-3 w-3 rounded-full bg-ink-500"></span>
			<span class="h-3 w-3 rounded-full bg-ink-500"></span>
			<span class="ml-3 truncate font-mono text-xs text-ink-300">deploy@prod — simulated pm3</span>
			<span class="ml-auto hidden font-mono text-[11px] text-ink-300 sm:inline">Tab · ↑↓ · Ctrl+L</span>
		</div>
		<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
		<div
			bind:this={scroller}
			class="{height} overflow-auto px-4 py-3 font-mono text-[12.5px] leading-relaxed sm:text-[13px]"
			onclick={() => window.getSelection()?.isCollapsed && field.focus({ preventScroll: true })}
			role="log"
			aria-live="polite"
		>
			{#each entries as entry, i (i)}
				{#if entry.cmd}
					<p class="break-all whitespace-pre-wrap">
						<span class="text-accent-400">{prompt}</span>{' '}<span class="text-ink-50">{entry.cmd}</span>
					</p>
				{/if}
				{#each entry.out as l, j (j)}
					<p class={l[0]?.frame ? 'leading-[1.3] whitespace-pre' : l[0]?.pre ? 'whitespace-pre' : 'break-words whitespace-pre-wrap'}>{#each l as seg, k (k)}<span class={seg.tone ? TONE_CLASS[seg.tone] : 'text-ink-100'}
								>{seg.text}</span
							>{/each}{#if l.length === 0}&nbsp;{/if}</p>
				{/each}
			{/each}
			<label class="flex items-center gap-2">
				<span class="shrink-0 text-accent-400">{prompt}</span>
				<span class="relative min-w-0 flex-1">
					<span class="pointer-events-none absolute inset-0 overflow-hidden whitespace-pre text-transparent" aria-hidden="true"
						>{input}<span class="text-ink-400">{ghost}</span></span
					>
					<input
						bind:this={field}
						bind:value={input}
						{onkeydown}
						class="relative w-full bg-transparent text-ink-50 caret-brand-300 outline-none"
						spellcheck="false"
						autocomplete="off"
						autocapitalize="off"
						aria-label="Type a pm3 command"
						enterkeyhint="send"
					/>
				</span>
			</label>
		</div>
	</div>

	<div class="flex flex-wrap gap-2" aria-label="Example commands">
		{#each suggestions as s (s)}
			<button
				type="button"
				class="rounded-md border border-ink-600 bg-ink-800 px-2.5 py-1 font-mono text-xs text-ink-100 transition-colors hover:border-brand-500/60 hover:text-white"
				onclick={() => run(s)}>{s}</button
			>
		{/each}
	</div>

	{#if showExplain}
		<div class="rounded-xl border border-ink-600 bg-ink-800/60 p-4" aria-live="polite">
			<p class="mb-3 font-mono text-[11px] tracking-wider text-ink-300 uppercase">explain</p>
			{#if tokens.length}
				<p class="mb-3 font-mono text-sm break-all">
					{#each tokens as tok, i (i)}<span class={ROLE_CLASS[tok.role]}>{tok.text}</span>{' '}{/each}
				</p>
				<dl class="grid gap-2 text-sm">
					{#each tokens as tok, i (i)}
						<div class="grid grid-cols-[minmax(0,9rem)_1fr] gap-3">
							<dt class="truncate font-mono {ROLE_CLASS[tok.role]}">{tok.text}</dt>
							<dd class="text-ink-200">{tok.note}</dd>
						</div>
					{/each}
				</dl>
			{:else}
				<p class="text-sm text-ink-300">Start typing and every word of the command is explained here.</p>
			{/if}
		</div>
	{/if}
</div>
