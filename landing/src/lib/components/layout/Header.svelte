<script lang="ts">
	import { page } from '$app/state';
	import { Menu, Search, X } from 'lucide-svelte';
	import Github from '#lib/components/common/GithubIcon.svelte';
	import { GITHUB_URL } from '#lib/constants.ts';
	import { search } from '#lib/search.svelte.ts';

	let menuOpen = $state(false);
	let isMac = $state(false);

	const links = [
		{ href: '/docs/', label: 'Docs' },
		{ href: '/about/', label: 'About' }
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

<header class="sticky top-0 z-40 border-b border-navy-600 bg-navy-700/85 backdrop-blur-md">
	<div class="container-custom flex h-16 items-center gap-6">
		<a href="/" class="flex items-center gap-2.5 font-semibold text-white" aria-label="PM3 home">
			<img src="/pm3-logo.svg" alt="" width="32" height="32" class="h-8 w-8" />
			<span class="text-lg">PM3</span>
		</a>

		<nav aria-label="Main" class="hidden items-center gap-1 md:flex">
			{#each links as link (link.href)}
				<a
					href={link.href}
					class="rounded-md px-3 py-2 text-sm transition-colors {isActive(link.href)
						? 'text-white'
						: 'text-slate-400 hover:text-white'}"
					aria-current={isActive(link.href) ? 'page' : undefined}>{link.label}</a
				>
			{/each}
		</nav>

		<div class="ml-auto flex items-center gap-2">
			<button
				type="button"
				onclick={() => (search.open = true)}
				class="flex items-center gap-2 rounded-lg border border-navy-500 bg-navy-600/60 px-3 py-1.5 text-sm text-slate-400 transition-colors hover:border-navy-400 hover:text-slate-200"
				aria-label="Search documentation"
			>
				<Search size={16} />
				<span class="hidden sm:inline">Search docs</span>
				<kbd class="ml-2 hidden rounded border border-navy-500 px-1.5 font-mono text-[11px] sm:inline">{isMac ? '⌘' : 'Ctrl'} K</kbd>
			</button>
			<a
				href={GITHUB_URL}
				class="hidden rounded-md p-2 text-slate-400 transition-colors hover:text-white md:inline-flex"
				aria-label="PM3 on GitHub"
				rel="noopener"
			>
				<Github size={20} />
			</a>
			<button
				type="button"
				class="rounded-md p-2 text-slate-300 hover:bg-navy-600 md:hidden"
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
		<nav id="mobile-menu" aria-label="Mobile" class="border-t border-navy-600 bg-navy-700 md:hidden">
			<ul class="container-custom flex flex-col py-3">
				{#each links as link (link.href)}
					<li>
						<a href={link.href} class="block rounded-md px-3 py-2.5 text-slate-200 hover:bg-navy-600">{link.label}</a>
					</li>
				{/each}
				<li>
					<a href={GITHUB_URL} rel="noopener" class="flex items-center gap-2 rounded-md px-3 py-2.5 text-slate-200 hover:bg-navy-600">
						<Github size={18} /> GitHub
					</a>
				</li>
			</ul>
		</nav>
	{/if}
</header>
