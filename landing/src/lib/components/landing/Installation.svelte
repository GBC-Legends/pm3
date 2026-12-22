<script lang="ts">
	import CodeBlock from '#lib/components/common/CodeBlock.svelte';
	import { INSTALL_COMMAND } from '#lib/constants.ts';

	const steps = [
		{
			title: 'Install',
			text: 'Run the installer with sudo. It sets up PM3 for the account that called sudo and starts pm3-USER.service.',
			code: INSTALL_COMMAND
		},
		{
			title: 'Start your app',
			text: 'Start any executable or script. PM3 picks an interpreter for common script types and names the process after the file.',
			code: 'pm3 start /srv/api/server.js --name api'
		},
		{
			title: 'Save it',
			text: 'Record the current process list so the service brings it back after a restart or reboot.',
			code: 'pm3 save'
		}
	];
</script>

<section class="border-y border-navy-600 bg-navy-800 py-24" id="install">
	<div class="container-custom grid grid-cols-1 gap-12 lg:grid-cols-[1fr_1.6fr] lg:gap-20">
		<div class="lg:sticky lg:top-28 lg:self-start">
			<p class="mb-3 font-mono text-sm text-rust-400">// get started</p>
			<h2 class="text-3xl font-bold tracking-tight text-balance text-white md:text-5xl">Three commands to a supervised app.</h2>
			<p class="mt-4 text-lg text-slate-400">Works on Linux hosts with systemd and glibc, on x86-64 and ARM64.</p>
			<p class="mt-6 text-sm text-slate-400">
				Need a specific version or another account? See the
				<a href="/docs/getting-started/installation/" class="text-rust-300 underline underline-offset-4 hover:text-rust-200"
					>installation guide</a
				>.
			</p>
		</div>

		<ol class="relative space-y-12 before:absolute before:top-2 before:bottom-2 before:left-[1.2rem] before:w-px before:bg-navy-600">
			{#each steps as step, i (step.title)}
				<li class="relative flex gap-6">
					<span
						class="relative z-10 flex h-10 w-10 shrink-0 items-center justify-center rounded-lg border border-rust-500/40 bg-navy-900 font-mono text-sm text-rust-300"
						>{String(i + 1).padStart(2, '0')}</span
					>
					<div class="min-w-0 flex-1 pt-1.5">
						<h3 class="text-xl font-semibold text-white">{step.title}</h3>
						<p class="mt-1.5 mb-4 text-slate-400">{step.text}</p>
						<CodeBlock code={step.code} />
					</div>
				</li>
			{/each}
		</ol>
	</div>
</section>
