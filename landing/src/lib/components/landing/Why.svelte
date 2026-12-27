<script lang="ts">
	import { X, Check } from 'lucide-svelte';
	import SectionHeading from './SectionHeading.svelte';
	import { reveal } from '#lib/actions/reveal.ts';
	import { BENCH, METRICS } from '#lib/data/benchmarks.ts';

	const loaded = METRICS[1];
	const pairs = [
		{
			pain: 'A language runtime on every server',
			painText: 'The manager is a Node.js program, so every box needs Node installed, patched and kept at a version it supports.',
			fix: 'Two static binaries',
			fixText: 'pm3 and pm3-daemon are compiled Rust. Python, Go or Bash services never pull in Node.'
		},
		{
			pain: 'A heavy daemon per account',
			painText: `The PM2 daemon sat at ${loaded.format(loaded.pm2)} with ${BENCH.apps} apps in our test, and wraps every Node app in its own loader.`,
			fix: `${loaded.format(loaded.pm3)} with the same apps`,
			fixText: 'PM3 runs your program as is, with no wrapper, and keeps its own footprint small.'
		},
		{
			pain: 'Boot setup by hand',
			painText: 'Survive a reboot by generating an init script per user and remembering to re-run it after upgrades.',
			fix: 'systemd from the installer',
			fixText: 'One pm3-USER service per account, created by the installer and restoring the saved list at boot.'
		},
		{
			pain: 'Log rotation as an add-on',
			painText: 'Logs grow until you install and configure a separate rotation module for the manager.',
			fix: 'Rotation built in',
			fixText: 'stdout.log and stderr.log roll over into gzip archives at 10 MiB, or at the --max-size you set. Plain files, so grep and tail still work.'
		}
	];
</script>

<section class="py-24">
	<div class="container-custom">
		<SectionHeading eyebrow="why pm3" title="A process manager should not need babysitting.">
			PM2 made process management on servers pleasant. PM3 keeps the verbs and drops the runtime.
		</SectionHeading>

		<div class="grid grid-cols-1 gap-4 lg:grid-cols-2">
			<div {@attach reveal} data-reveal class="rounded-2xl border border-ink-600 bg-ink-800/40 p-6 md:p-8">
				<p class="mb-6 font-mono text-sm text-ink-300">a Node.js-based manager</p>
				<ul class="space-y-6">
					{#each pairs as p (p.pain)}
						<li class="flex gap-3">
							<X size={18} class="mt-0.5 shrink-0 text-ink-400" />
							<div>
								<p class="font-medium text-ink-50">{p.pain}</p>
								<p class="mt-1 text-sm leading-relaxed text-ink-300">{p.painText}</p>
							</div>
						</li>
					{/each}
				</ul>
			</div>
			<div
				{@attach reveal}
				data-reveal
				style="--reveal-delay: 120ms"
				class="relative overflow-hidden rounded-2xl border border-brand-500/30 bg-gradient-to-b from-brand-500/[0.08] to-ink-800/40 p-6 md:p-8"
			>
				<p class="mb-6 font-mono text-sm text-brand-300">pm3</p>
				<ul class="space-y-6">
					{#each pairs as p (p.fix)}
						<li class="flex gap-3">
							<Check size={18} class="mt-0.5 shrink-0 text-accent-400" />
							<div>
								<p class="font-medium text-white">{p.fix}</p>
								<p class="mt-1 text-sm leading-relaxed text-ink-200">{p.fixText}</p>
							</div>
						</li>
					{/each}
				</ul>
			</div>
		</div>
	</div>
</section>
