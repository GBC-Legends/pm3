<script lang="ts">
	import { Cpu, Users, RotateCcw, ScrollText, Activity, ShieldCheck, Power, PackageCheck } from 'lucide-svelte';

	const features = [
		{
			icon: Cpu,
			title: 'Native binaries',
			description: 'The CLI and daemon are compiled Rust programs. Your servers do not need Node.js or any other runtime just to run the process manager.'
		},
		{
			icon: Users,
			title: 'One daemon per user',
			description: 'Each Unix account gets its own pm3-USER.service under systemd, with private state in ~/.pm3. Accounts never see each other’s processes.'
		},
		{
			icon: RotateCcw,
			title: 'Survives reboots',
			description: 'pm3 save records your process list. The systemd service restores it at boot, and processes you stopped stay stopped.'
		},
		{
			icon: ScrollText,
			title: 'Logs that stay manageable',
			description: 'stdout and stderr are written per process, streamed live with pm3 logs, and rotated when they pass the size you set with --max-size.'
		},
		{
			icon: Activity,
			title: 'Terminal monitor',
			description: 'pm3 monit shows every process with CPU and memory charts and live logs, and lets you stop or restart one without leaving the terminal.'
		},
		{
			icon: Power,
			title: 'Graceful shutdown',
			description: 'On stop, apps receive SIGTERM and get up to 10 seconds to exit. PM3 drains their remaining output to disk before it exits itself.'
		},
		{
			icon: ShieldCheck,
			title: 'Private control channel',
			description: 'The CLI talks to its daemon over loopback with encrypted, authenticated messages. The key lives in a file only that user can read.'
		},
		{
			icon: PackageCheck,
			title: 'Safe upgrades',
			description: 'The installer stages and checks each release before switching, and rolls back to the previous binaries if the service fails to come up.'
		}
	];
</script>

<section class="bg-navy-700 py-20" id="features">
	<div class="container-custom">
		<div class="mb-14 text-center">
			<h2 class="mb-4 text-3xl font-bold text-white md:text-4xl">What PM3 does</h2>
			<p class="mx-auto max-w-2xl text-lg text-slate-300">
				The everyday jobs of a process manager, built for servers that run systemd.
			</p>
		</div>
		<div class="grid grid-cols-1 gap-6 md:grid-cols-2 lg:grid-cols-4">
			{#each features as feature (feature.title)}
				<div class="group rounded-xl border border-navy-600 bg-navy-600/30 p-6 transition-colors hover:border-navy-500">
					<div
						class="mb-4 flex h-11 w-11 items-center justify-center rounded-lg bg-rust-500/10 text-rust-400 transition-colors group-hover:bg-rust-500/20"
					>
						<feature.icon size={22} />
					</div>
					<h3 class="mb-2 text-lg font-semibold text-white">{feature.title}</h3>
					<p class="text-sm leading-relaxed text-slate-400">{feature.description}</p>
				</div>
			{/each}
		</div>
	</div>
</section>
