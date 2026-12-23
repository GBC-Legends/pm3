<script lang="ts">
	import { page } from '$app/state';
	import { Menu, Search, X } from 'lucide-svelte';
	import Github from '#lib/components/common/GithubIcon.svelte';
	import Logo from '#lib/components/common/Logo.svelte';
	import { GITHUB_URL } from '#lib/constants.ts';
	import { search } from '#lib/search.svelte.ts';

	let menuOpen = $state(false);
	let isMac = $state(false);

	const links = [
		{ href: '/docs/', label: 'Docs' },
		{ href: '/terminal/', label: 'Terminal' },
		{ href: '/benchmarks/', label: 'Benchmarks' },
		{ href: '/roadmap/', label: 'Roadmap' }
	];

	const isActive = (href: string) =>
		href === '/docs/' ? page.url.pathname.startsWith('/docs/') : page.url.pathname === href;

	$effect(() => {
		isMac = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
	});

	$effect(() => {
		void page.url.pathname;
		menuOpen = false;
	});
</script>

<header class="sticky top-0 z-40 border-b border-ink-600 bg-ink-700/80 backdrop-blur-md backdrop-saturate-150">
	<div class="container-custom flex h-16 items-center gap-6">
		<a href="/" class="shrink-0" aria-label="PM3 home">
			<Logo />
		</a>

		<nav aria-label="Main" class="hidden items-center gap-0.5 md:flex">
			{#each links as link (link.href)}
				<a
					href={link.href}
					class="rounded-md px-3 py-2 text-sm transition-colors {isActive(link.href)
						? 'text-white'
						: 'text-ink-200 hover:text-white'}"
					aria-current={isActive(link.href) ? 'page' : undefined}>{link.label}</a
				>
			{/each}
		</nav>

		<div class="ml-auto flex items-center gap-2">
			<button
				type="button"
				onclick={() => (search.open = true)}
				class="flex items-center gap-2 rounded-lg border border-ink-500 bg-ink-600/60 px-3 py-1.5 text-sm text-ink-200 transition-colors hover:border-ink-400 hover:text-ink-50"
				aria-label="Search documentation"
			>
				<Search size={16} />
				<span class="hidden sm:inline">Search docs</span>
				<kbd class="ml-2 hidden rounded border border-ink-500 px-1.5 font-mono text-[11px] sm:inline">{isMac ? '⌘' : 'Ctrl'} K</kbd>
			</button>
			<a
				href={GITHUB_URL}
				class="hidden rounded-md p-2 text-ink-200 transition-colors hover:text-white md:inline-flex"
				aria-label="PM3 on GitHub"
				rel="noopener"
			>
				<Github size={20} />
			</a>
			<button
				type="button"
				class="rounded-md p-2 text-ink-100 hover:bg-ink-600 md:hidden"
				aria-label={menuOpen ? 'Close menu' : 'Open menu'}
				aria-expanded={menuOpen}
				aria-controls="mobile-menu"
				onclick={() => (menuOpen = !menuOpen)}
			>
				{#if menuOpen}<X size={22} />{:else}<Menu size={22} />{/if}
			</button>
		</div>
	</div>

	{#if menuOpen}
		<nav id="mobile-menu" aria-label="Mobile" class="border-t border-ink-600 bg-ink-700 md:hidden">
			<ul class="container-custom flex flex-col py-3">
				{#each links as link (link.href)}
					<li>
						<a href={link.href} class="block rounded-md px-3 py-2.5 text-ink-50 hover:bg-ink-600">{link.label}</a>
					</li>
				{/each}
				<li>
					<a href={GITHUB_URL} rel="noopener" class="flex items-center gap-2 rounded-md px-3 py-2.5 text-ink-50 hover:bg-ink-600">
						<Github size={18} /> GitHub
					</a>
				</li>
			</ul>
		</nav>
	{/if}
</header>
