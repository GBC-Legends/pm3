<script lang="ts">
	import { ArrowRight } from 'lucide-svelte';
	import Github from '#lib/components/common/GithubIcon.svelte';
	import CodeBlock from '#lib/components/common/CodeBlock.svelte';
	import HeroTerminal from './HeroTerminal.svelte';
	import { GITHUB_URL, INSTALL_COMMAND } from '#lib/constants.ts';

	const facts = [
		{ key: 'runtime', value: 'none needed' },
		{ key: 'daemon', value: 'one per Unix user' },
		{ key: 'supervisor', value: 'systemd' },
		{ key: 'arch', value: 'x86-64 · arm64' }
	];
</script>

<section class="relative overflow-hidden border-b border-navy-600 bg-navy-800">
	<div class="bg-dot-grid mask-radial absolute inset-0" aria-hidden="true"></div>
	<div
		class="absolute inset-x-0 top-0 h-px bg-gradient-to-r from-transparent via-rust-500/70 to-transparent"
		aria-hidden="true"
	></div>
	<div
		class="absolute -top-48 left-1/2 h-[28rem] w-[60rem] -translate-x-1/2 rounded-full bg-rust-500/[0.07] blur-3xl"
		aria-hidden="true"
	></div>

	<div class="container-custom relative pt-16 pb-16 md:pt-24 md:pb-20">
		<div class="grid grid-cols-1 items-center gap-12 xl:grid-cols-[1.15fr_1fr] xl:gap-14">
			<div>
				<p class="mb-6 inline-flex items-center gap-2 font-mono text-xs tracking-wide text-slate-400 uppercase">
					<span class="relative flex h-2 w-2">
						<span class="absolute inline-flex h-full w-full animate-ping rounded-full bg-accent-400 opacity-60 motion-reduce:hidden"
						></span>
						<span class="relative inline-flex h-2 w-2 rounded-full bg-accent-400"></span>
					</span>
					Open source process manager · Rust
				</p>

				<h1 class="text-[2.6rem] leading-[1.05] font-bold tracking-tight text-white sm:text-6xl xl:text-[4rem]">
					Keep your services running.
				</h1>
				<p class="mt-4 font-mono text-xl text-rust-400 sm:text-2xl">
					no runtime to babysit<span class="caret text-rust-400"></span>
				</p>

				<p class="mt-7 max-w-xl text-lg leading-relaxed text-slate-300">
					PM3 starts your apps, captures their logs and brings them back after a reboot. Each Unix user gets one small
					daemon under systemd, driven from a familiar CLI.
				</p>

				<div class="mt-9 max-w-xl">
					<CodeBlock code={INSTALL_COMMAND} label="Install command" />
					<p class="mt-2 font-mono text-xs text-slate-500">Linux with systemd and glibc</p>
				</div>

				<div class="mt-8 flex flex-col gap-3 sm:flex-row">
					<a href="/docs/getting-started/quick-start/" class="btn btn-primary">
						Quick start <ArrowRight size={18} />
					</a>
					<a href={GITHUB_URL} class="btn btn-secondary" rel="noopener">
						<Github size={18} /> Source on GitHub
					</a>
				</div>
			</div>

			<div class="min-w-0 max-w-3xl xl:max-w-none">
				<HeroTerminal />
			</div>
		</div>

		<dl
			class="mt-16 grid grid-cols-2 overflow-hidden rounded-xl border border-navy-600 bg-navy-900/60 font-mono text-sm md:grid-cols-4"
		>
			{#each facts as fact, i (fact.key)}
				<div
					class="border-navy-600 px-5 py-4 {i % 2 === 0 ? 'border-r' : ''} {i < 2 ? 'border-b md:border-b-0' : ''} {i ===
					1
						? 'md:border-r'
						: ''}"
				>
					<dt class="text-xs text-slate-500">{fact.key}</dt>
					<dd class="mt-1 text-slate-100">{fact.value}</dd>
				</div>
			{/each}
		</dl>
	</div>
</section>
