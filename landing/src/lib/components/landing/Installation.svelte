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

<section class="border-y border-navy-600 bg-navy-800 py-20" id="install">
	<div class="container-custom">
		<div class="mb-14 text-center">
			<h2 class="mb-4 text-3xl font-bold text-white md:text-4xl">Up and running in three commands</h2>
			<p class="mx-auto max-w-2xl text-lg text-slate-300">
				Works on Linux hosts with systemd and glibc, on x86-64 and ARM64.
			</p>
		</div>
		<ol class="mx-auto max-w-3xl space-y-8">
			{#each steps as step, i (step.title)}
				<li class="flex gap-5">
					<span
						class="flex h-9 w-9 shrink-0 items-center justify-center rounded-full border border-rust-500/50 bg-rust-500/10 font-semibold text-rust-300"
						>{i + 1}</span
					>
					<div class="min-w-0 flex-1">
						<h3 class="text-lg font-semibold text-white">{step.title}</h3>
						<p class="mt-1 mb-3 text-slate-400">{step.text}</p>
						<CodeBlock code={step.code} />
					</div>
				</li>
			{/each}
		</ol>
		<p class="mt-10 text-center text-sm text-slate-400">
			Need a specific version or another account? See the <a
				href="/docs/getting-started/installation/"
				class="text-rust-300 underline underline-offset-4 hover:text-rust-200">installation guide</a
			>.
		</p>
	</div>
</section>
