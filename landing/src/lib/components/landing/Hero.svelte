<script lang="ts">
	import { ArrowRight } from 'lucide-svelte';
	import Github from '#lib/components/common/GithubIcon.svelte';
	import CodeBlock from '#lib/components/common/CodeBlock.svelte';
	import Counter from '#lib/components/common/Counter.svelte';
	import HeroTerminal from './HeroTerminal.svelte';
	import { GITHUB_URL, INSTALL_COMMAND, RELEASES_URL } from '#lib/constants.ts';
	import { BENCH, METRICS } from '#lib/data/benchmarks.ts';

	const [, loaded, , cold, ping] = METRICS;
	const stats = [
		{ value: loaded.pm3, decimals: loaded.pm3 < 10 ? 1 : 0, suffix: ' MiB', label: `daemon memory with ${BENCH.apps} apps`, vs: loaded.format(loaded.pm2) },
		{ value: ping.pm3, decimals: 1, suffix: ' ms', label: 'CLI round trip', vs: ping.format(ping.pm2) },
		{ value: cold.pm3, decimals: 0, suffix: ' ms', label: 'daemon cold start', vs: cold.format(cold.pm2) },
		{ value: 0, decimals: 0, suffix: '', label: 'runtimes to install', vs: 'Node.js' }
	];
</script>

<section class="relative overflow-hidden border-b border-ink-600">
	<div class="bg-dot-grid mask-radial absolute inset-0" aria-hidden="true"></div>
	<div class="hero-glow pointer-events-none absolute -top-40 left-1/2 h-[34rem] w-[64rem] -translate-x-1/2" aria-hidden="true"></div>

	<div class="container-custom relative pt-14 pb-14 md:pt-20 md:pb-16">
		<div class="grid grid-cols-1 items-center gap-12 xl:grid-cols-[1.1fr_1fr] xl:gap-14">
			<div>
				<a
					href={RELEASES_URL}
					rel="noopener"
					class="mb-7 inline-flex items-center gap-2 rounded-full border border-ink-500 bg-ink-800/80 py-1 pr-3 pl-1 text-xs text-ink-100 transition-colors hover:border-brand-400/60"
				>
					<span class="rounded-full bg-brand-500/20 px-2 py-0.5 font-mono text-[11px] text-brand-200">v0.8.1</span>
					Open source · written in Rust
					<ArrowRight size={13} class="text-ink-300" />
				</a>

				<h1 class="text-[2.7rem] leading-[1.02] font-semibold tracking-[-0.035em] text-white sm:text-6xl xl:text-[4.25rem]">
					Keep your services <span class="text-gradient">running.</span>
				</h1>
				<p class="mt-4 font-mono text-lg text-ink-200 sm:text-xl">
					<span class="text-brand-300">$</span> no runtime to babysit<span class="caret text-brand-300"></span>
				</p>

				<p class="mt-6 max-w-xl text-lg leading-relaxed text-ink-100">
					PM3 starts your apps, scheduled jobs and clusters from one short project file, captures their logs and brings them
					back after a reboot. Each Unix user gets one small
					daemon under systemd, driven from the CLI verbs you already know from PM2.
				</p>

				<div class="mt-8 max-w-xl">
					<CodeBlock code={INSTALL_COMMAND} label="Install command" />
					<p class="mt-2 font-mono text-xs text-ink-300">Linux with systemd and glibc · x86-64 and arm64</p>
				</div>

				<div class="mt-7 flex flex-col gap-3 sm:flex-row">
					<a href="/docs/getting-started/quick-start/" class="btn btn-primary">
						Quick start <ArrowRight size={18} />
					</a>
					<a href="/terminal/" class="btn btn-secondary">Try it in the browser</a>
					<a href={GITHUB_URL} class="btn text-ink-100 hover:text-white" rel="noopener">
						<Github size={18} /> GitHub
					</a>
				</div>
			</div>

			<div class="min-w-0 max-w-3xl xl:max-w-none">
				<HeroTerminal />
			</div>
		</div>

		<a
			href="/benchmarks/"
			class="group mt-14 grid grid-cols-2 gap-px overflow-hidden rounded-xl border border-ink-600 bg-ink-600 lg:grid-cols-4"
		>
			{#each stats as s (s.label)}
				<div class="bg-ink-800/95 px-5 py-4 transition-colors group-hover:bg-ink-800">
					<p class="font-mono text-2xl font-semibold text-white sm:text-[1.7rem]">
						<Counter value={s.value} decimals={s.decimals} suffix={s.suffix} />
					</p>
					<p class="mt-1 text-sm text-ink-200">{s.label}</p>
					<p class="mt-0.5 font-mono text-xs text-ink-300">pm2: {s.vs}</p>
				</div>
			{/each}
		</a>
		<p class="mt-3 text-right font-mono text-xs text-ink-300">
			Measured side by side, {BENCH.apps} Node.js apps · <a href="/benchmarks/" class="link">methodology</a>
		</p>
	</div>
</section>

<style>
	.hero-glow {
		background: radial-gradient(closest-side, rgb(127 107 246 / 0.16), transparent 70%);
	}
</style>
