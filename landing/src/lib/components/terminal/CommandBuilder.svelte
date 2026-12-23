<script lang="ts">
	import { Check, Copy, Play, BookOpen } from 'lucide-svelte';
	import { COMMANDS, COMMAND_GROUPS, shellQuote, splitWords, type CommandSpec } from '#lib/data/commands.ts';

	let { onrun }: { onrun?: (command: string) => void } = $props();

	let selected = $state('start');
	let values = $state<Record<string, string>>({});
	let copied = $state(false);

	const spec: CommandSpec = $derived(COMMANDS.find((c) => c.name === selected)!);

	type Part = { text: string; tone: string; note: string };

	const parts: Part[] = $derived.by(() => {
		const out: Part[] = [
			{ text: 'pm3', tone: 'text-brand-300', note: 'the CLI' },
			{ text: spec.name, tone: 'text-cyan-300', note: spec.summary }
		];
		let programArgs: string[] = [];
		for (const arg of spec.args) {
			const raw = (values[`${spec.name}:${arg.name}`] ?? '').trim();
			if (!raw) continue;
			if (arg.kind === 'args') {
				programArgs = splitWords(raw);
				continue;
			}
			for (const w of arg.kind === 'targets' ? splitWords(raw) : [raw]) {
				out.push({ text: shellQuote(w), tone: arg.kind === 'program' ? 'text-ink-50' : 'text-accent-300', note: arg.help });
			}
		}
		for (const opt of spec.options) {
			const raw = (values[`${spec.name}:${opt.flag}`] ?? '').trim();
			if (!raw) continue;
			out.push({ text: opt.flag, tone: 'text-amber-300', note: opt.help });
			out.push({ text: shellQuote(raw), tone: 'text-accent-300', note: `value for ${opt.flag}` });
		}
		if (programArgs.length) {
			out.push({ text: '--', tone: 'text-ink-200', note: 'ends pm3 options' });
			for (const w of programArgs) out.push({ text: shellQuote(w), tone: 'text-ink-50', note: 'passed to your program' });
		}
		return out;
	});

	const command = $derived(parts.map((p) => p.text).join(' '));
	const missing = $derived(
		spec.args.filter((a) => a.required && !(values[`${spec.name}:${a.name}`] ?? '').trim()).map((a) => a.name)
	);

	function pick(name: string) {
		selected = name;
		const s = COMMANDS.find((c) => c.name === name)!;
		for (const a of s.args) if (a.required && !values[`${name}:${a.name}`]) values[`${name}:${a.name}`] = a.placeholder;
	}

	pick('start');
	values['start:--name'] = 'api';

	async function copy() {
		await navigator.clipboard.writeText(command);
		copied = true;
		setTimeout(() => (copied = false), 1500);
	}
</script>

<div class="flex min-w-0 flex-col gap-5">
	<div class="space-y-3">
		{#each COMMAND_GROUPS as group (group)}
			<div>
				<p class="mb-1.5 font-mono text-[11px] tracking-wider text-ink-300 uppercase">{group}</p>
				<div class="flex flex-wrap gap-1.5">
					{#each COMMANDS.filter((c) => c.group === group) as c (c.name)}
						<button
							type="button"
							onclick={() => pick(c.name)}
							aria-pressed={selected === c.name}
							class="rounded-md border px-2.5 py-1 font-mono text-sm transition-colors {selected === c.name
								? 'border-brand-400/70 bg-brand-500/15 text-white'
								: 'border-ink-600 bg-ink-800 text-ink-100 hover:border-ink-400'}"
						>
							{c.name}{#if c.upcoming}<span class="ml-1.5 text-[10px] text-amber-300">soon</span>{/if}
						</button>
					{/each}
				</div>
			</div>
		{/each}
	</div>

	<div class="rounded-xl border border-ink-600 bg-ink-800/60 p-4">
		<p class="text-[15px] text-white">{spec.summary}</p>
		<p class="mt-1.5 text-sm leading-relaxed text-ink-200">{spec.details}</p>
		{#if spec.aliases.length}
			<p class="mt-2 font-mono text-xs text-ink-300">aliases: {spec.aliases.join(', ')}</p>
		{/if}
		{#if spec.upcoming}
			<p class="mt-2 rounded-md bg-amber-400/10 px-2.5 py-1.5 text-xs text-amber-200">{spec.upcoming}</p>
		{/if}

		{#if spec.args.length || spec.options.length}
			<div class="mt-4 grid gap-3 sm:grid-cols-2">
				{#each spec.args as arg (arg.name)}
					<label class="block">
						<span class="flex items-baseline justify-between gap-2 font-mono text-xs text-ink-100">
							{arg.name}
							<span class="text-[10px] text-ink-300">{arg.required ? 'required' : 'optional'}</span>
						</span>
						<input
							class="field mt-1"
							placeholder={arg.placeholder}
							bind:value={values[`${spec.name}:${arg.name}`]}
							spellcheck="false"
							autocomplete="off"
						/>
						<span class="mt-1 block text-xs text-ink-300">{arg.help}</span>
					</label>
				{/each}
				{#each spec.options as opt (opt.flag)}
					<label class="block">
						<span class="flex items-baseline justify-between gap-2 font-mono text-xs text-amber-300">
							{opt.flag}{opt.short ? `, ${opt.short}` : ''}
							<span class="text-[10px] text-ink-300">{opt.value}</span>
						</span>
						<input
							class="field mt-1"
							placeholder={opt.placeholder}
							inputmode={opt.kind === 'number' ? 'numeric' : 'text'}
							bind:value={values[`${spec.name}:${opt.flag}`]}
							spellcheck="false"
							autocomplete="off"
						/>
						<span class="mt-1 block text-xs text-ink-300">{opt.help}</span>
					</label>
				{/each}
			</div>
		{/if}
	</div>

	<div class="rounded-xl border border-ink-500/80 bg-ink-900 p-4">
		<p class="font-mono text-sm leading-relaxed break-all">
			<span class="text-ink-400 select-none">{'$ '}</span>{#each parts as p, i (i)}<span class={p.tone} title={p.note}>{p.text}</span
				>{' '}{/each}
		</p>
		{#if missing.length}
			<p class="mt-2 text-xs text-amber-300">Fill in {missing.join(', ')}.</p>
		{/if}
		<div class="mt-3 flex flex-wrap gap-2">
			<button type="button" class="btn btn-primary px-3 py-1.5 text-sm" disabled={missing.length > 0} onclick={() => onrun?.(command)}>
				<Play size={14} /> Run in terminal
			</button>
			<button type="button" class="btn btn-secondary px-3 py-1.5 text-sm" onclick={copy}>
				{#if copied}<Check size={14} /> Copied{:else}<Copy size={14} /> Copy{/if}
			</button>
			<a href={spec.docs} class="btn px-3 py-1.5 text-sm text-ink-200 hover:text-white"><BookOpen size={14} /> Docs</a>
		</div>
	</div>
</div>

<style>
	.field {
		width: 100%;
		border-radius: 0.375rem;
		border: 1px solid var(--color-ink-500);
		background: var(--color-ink-900);
		padding: 0.4rem 0.6rem;
		font-family: var(--font-mono);
		font-size: 0.8125rem;
		color: var(--color-ink-50);
		outline: none;
		transition: border-color 0.15s;
	}
	.field:focus {
		border-color: var(--color-brand-400);
	}
	.field::placeholder {
		color: var(--color-ink-400);
	}
</style>
