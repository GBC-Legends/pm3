<script lang="ts">
	import { BookOpen } from 'lucide-svelte';
	import Github from '#lib/components/common/GithubIcon.svelte';
	import Seo from '#lib/components/layout/Seo.svelte';
	import { GITHUB_URL, ISSUES_URL } from '#lib/constants.ts';

	const principles = [
		{
			title: 'Small and native',
			text: 'A process manager should not need its own language runtime on every server. PM3 ships as compiled Rust binaries.'
		},
		{
			title: 'Built on systemd',
			text: 'Instead of reinventing boot integration, each user’s daemon is an ordinary systemd service you can inspect with systemctl and journalctl.'
		},
		{
			title: 'Isolated by default',
			text: 'Every account has its own daemon, its own state directory and its own credentials. Nothing is shared that does not have to be.'
		},
		{
			title: 'Honest about scope',
			text: 'PM3 borrows PM2’s familiar verbs but is not a clone. Features land when they work, and the docs say what is still to come.'
		}
	];
</script>

<Seo title="About PM3" description="Why PM3 exists and what it aims to be." path="/about/" />

<div class="container-custom py-20">
	<div class="mx-auto mb-16 max-w-3xl text-center">
		<h1 class="mb-6 text-4xl font-bold text-white md:text-5xl">About PM3</h1>
		<p class="text-lg text-slate-300">
			PM3 started as a capstone project at George Brown College and is developed in the open on GitHub. Its goal is a
			dependable, lightweight way to keep long-running services alive on Linux servers.
		</p>
	</div>

	<div class="mx-auto mb-20 max-w-3xl space-y-4 text-slate-300">
		<h2 class="mb-6 text-2xl font-bold text-white">Why another process manager?</h2>
		<p>
			Tools such as PM2 made it easy to start an app, watch its logs and bring it back after a reboot. They also bring a
			Node.js runtime and a sizeable dependency tree to every machine they manage, even when the apps themselves are
			written in Go, Python or Rust.
		</p>
		<p>
			PM3 keeps the workflow people already know — <code class="rounded bg-navy-600 px-1.5 py-0.5 text-sm">start</code>,
			<code class="rounded bg-navy-600 px-1.5 py-0.5 text-sm">logs</code>,
			<code class="rounded bg-navy-600 px-1.5 py-0.5 text-sm">save</code>,
			<code class="rounded bg-navy-600 px-1.5 py-0.5 text-sm">monit</code> — and implements it as a native CLI and daemon
			that integrate with systemd, one service per user account.
		</p>
	</div>

	<div class="mx-auto mb-20 max-w-5xl">
		<h2 class="mb-8 text-center text-2xl font-bold text-white">Principles</h2>
		<div class="grid gap-6 sm:grid-cols-2">
			{#each principles as principle (principle.title)}
				<div class="rounded-xl border border-navy-600 bg-navy-600/30 p-6">
					<h3 class="mb-2 text-lg font-semibold text-white">{principle.title}</h3>
					<p class="text-sm leading-relaxed text-slate-400">{principle.text}</p>
				</div>
			{/each}
		</div>
	</div>

	<div class="mx-auto max-w-3xl text-center">
		<h2 class="mb-6 text-2xl font-bold text-white">Get involved</h2>
		<p class="mb-8 text-slate-300">
			Bug reports, ideas and pull requests are welcome. If something in the docs does not match what you see,
			<a href={ISSUES_URL} class="text-rust-300 underline underline-offset-4 hover:text-rust-200">open an issue</a>.
		</p>
		<div class="flex flex-col justify-center gap-4 sm:flex-row">
			<a href={GITHUB_URL} class="btn btn-primary" rel="noopener"><Github size={18} /> GitHub repository</a>
			<a href="/docs/" class="btn btn-secondary"><BookOpen size={18} /> Documentation</a>
		</div>
	</div>
</div>
