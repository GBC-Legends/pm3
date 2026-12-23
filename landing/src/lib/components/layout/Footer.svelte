<script lang="ts">
	import { GITHUB_URL, ISSUES_URL, RELEASES_URL } from '#lib/constants.ts';
	import Logo from '#lib/components/common/Logo.svelte';

	const groups = [
		{
			title: 'Documentation',
			links: [
				{ href: '/docs/getting-started/installation/', label: 'Installation' },
				{ href: '/docs/process-management/start/', label: 'Starting processes' },
				{ href: '/docs/monitoring/monit/', label: 'Terminal monitor' },
				{ href: '/docs/reference/cli/', label: 'CLI reference' }
			]
		},
		{
			title: 'Explore',
			links: [
				{ href: '/terminal/', label: 'Interactive terminal' },
				{ href: '/benchmarks/', label: 'Benchmarks' },
				{ href: '/roadmap/', label: 'Roadmap' },
				{ href: '/llms.txt', label: 'llms.txt' }
			]
		},
		{
			title: 'Project',
			links: [
				{ href: GITHUB_URL, label: 'Source code' },
				{ href: RELEASES_URL, label: 'Releases' },
				{ href: ISSUES_URL, label: 'Issues' },
				{ href: '/about/', label: 'About' }
			]
		}
	];
</script>

<footer class="border-t border-ink-600 bg-ink-800">
	<div class="container-custom grid gap-10 py-12 grid-cols-2 md:grid-cols-[2fr_1fr_1fr_1fr]">
		<div class="col-span-2 md:col-span-1">
			<a href="/" aria-label="PM3 home"><Logo /></a>
			<p class="mt-4 max-w-sm text-sm text-ink-200">
				A process manager for Linux servers, written in Rust. Open source on GitHub.
			</p>
		</div>
		{#each groups as group (group.title)}
			<div>
				<h2 class="text-sm font-semibold text-white">{group.title}</h2>
				<ul class="mt-4 space-y-2 text-sm">
					{#each group.links as link (link.href)}
						<li><a href={link.href} class="text-ink-200 transition-colors hover:text-white">{link.label}</a></li>
					{/each}
				</ul>
			</div>
		{/each}
	</div>
	<div class="border-t border-ink-600">
		<p class="container-custom py-6 text-xs text-ink-300">© {new Date().getFullYear()} PM3 contributors.</p>
	</div>
</footer>
