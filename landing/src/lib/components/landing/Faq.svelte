<script lang="ts">
	import { Plus } from 'lucide-svelte';
	import SectionHeading from './SectionHeading.svelte';

	const faqs = [
		{
			q: 'Is PM3 a drop-in replacement for PM2?',
			a: 'The everyday verbs are the same — start, stop, restart, delete, list, logs, save, monit — so muscle memory carries over. It is not a clone: there is no watch mode, a cluster gives each instance its own port instead of sharing one, and instead of a JavaScript ecosystem file a project has infra.pm3.kdl, a short KDL file that pm3 up starts and pm3 down stops; pm3 init writes it after at most five questions, and pm3 import --to writes it from your PM2 apps. pm3 start reads its own options before or after the program, like pm2 start, and passes other flags to the program. Check the comparison table above before you migrate.'
		},
		{
			q: 'Can I switch from PM2?',
			a: 'Yes, with pm3 import. It reads your PM2 apps (pm2 jlist, or ~/.pm2/dump.pm2), shows a plan, then moves them one at a time: stop in PM2, start under PM3 with the same command, directory and environment, and check that it stays up. An app that does not is started in PM2 again. pm3 import --dry-run changes nothing. See the migration guide in the docs.'
		},
		{
			q: 'Does it only run Node.js apps?',
			a: 'No. PM3 runs any executable. Known script extensions get an interpreter (.js node, .py python3, .sh bash, .rb ruby and more), and --interpreter picks another one, such as a virtualenv Python or bun.'
		},
		{
			q: 'What happens when my server reboots?',
			a: 'The installer creates a pm3-USER systemd service for every account. When it starts, the daemon restores the list you saved with pm3 save — including which processes were stopped.'
		},
		{
			q: 'Where do logs go?',
			a: 'Plain files in ~/.pm3/processes/NAME/stdout.log and stderr.log, or in a --log-dir you choose, so grep and tail work. pm3 logs follows them, and pm3 logs --since 2h --grep error searches them and their archives. At 10 MiB, or the size set with --max-size, they are rotated into up to five gzip archives.'
		},
		{
			q: 'Can it restart an app that leaks memory, or every night?',
			a: 'Yes. pm3 start --max-memory 500M restarts the app when it and everything it started stay above 500 MiB for three seconds, and --cron "0 3 * * *" restarts it every night at 3:00, server time. pm3 describe shows the reason of the last restart.'
		},
		{
			q: 'Can it run scheduled jobs?',
			a: 'Yes. A job block in infra.pm3.kdl runs a command on a schedule: cron with an optional seconds field, @every 10m, or a time zone of its own. retries, timeout and concurrency (forbid, replace, allow) say what happens when it fails, hangs or is still running at the next time. Every run is kept: pm3 job history lists them, pm3 job run starts one now, and pm3 logs backup --run last prints the output of the last one.'
		},
		{
			q: 'How do several instances of one app share the traffic?',
			a: 'A cluster block with instances 4 and port 3000 runs four copies; instance k gets PORT=3000+k, so each listens on its own port. Put a proxy such as nginx, Caddy or Ferron in front. Health checks (HTTP, TCP, a command or sd_notify) tell pm3 when a copy is ready, pm3 reload restarts the copies one after another, and pm3 scale web +1 adds one.'
		},
		{
			q: 'How do I set environment variables?',
			a: 'Each process has its own ~/.pm3/processes/NAME/.env and gets only the variables in it — nothing from the daemon or other processes. Pass --env KEY=VALUE to pm3 start, or edit the file and run pm3 restart NAME.'
		},
		{
			q: 'Can several people share one server?',
			a: 'Yes, that is the default. Each Unix user gets their own daemon, process list, logs and encryption key; nobody can stop another account’s processes through PM3.'
		},
		{
			q: 'Which systems are supported?',
			a: 'Linux with systemd and glibc on x86-64 and arm64. The installer downloads the release for your architecture.'
		},
		{
			q: 'Is there a web dashboard?',
			a: 'PM3 is terminal-first: pm3 monit gives you a live view over SSH. The daemon compiles the HTTP API out by default, so it opens no extra port.'
		}
	];
</script>

<section class="py-24" id="faq">
	<div class="container-custom grid grid-cols-1 gap-10 lg:grid-cols-[minmax(0,0.8fr)_minmax(0,1.2fr)]">
		<SectionHeading eyebrow="faq" title="Questions people ask first." />
		<div class="divide-y divide-ink-600 border-y border-ink-600">
			{#each faqs as f (f.q)}
				<details class="group py-1">
					<summary class="flex cursor-pointer list-none items-center gap-4 py-4 text-left text-[17px] text-white">
						<span class="flex-1">{f.q}</span>
						<Plus size={18} class="shrink-0 text-ink-300 transition-transform duration-300 group-open:rotate-45" />
					</summary>
					<p class="faq-a pb-5 leading-relaxed text-ink-200">{f.a}</p>
				</details>
			{/each}
		</div>
	</div>
</section>

<style>
	summary::-webkit-details-marker {
		display: none;
	}
	details[open] .faq-a {
		animation: faq-in 0.35s ease-out;
	}
	@keyframes faq-in {
		from {
			opacity: 0;
			transform: translateY(-4px);
		}
	}
	@media (prefers-reduced-motion: reduce) {
		details[open] .faq-a {
			animation: none;
		}
	}
</style>
