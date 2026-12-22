<script lang="ts">
	import type { DocHeading } from '#lib/docs-types.ts';

	let { headings }: { headings: DocHeading[] } = $props();
	let active = $state('');

	// Scroll-spy: the active heading is the last one that has scrolled past the top band.
	$effect(() => {
		const elements = headings
			.map((h) => document.getElementById(h.id))
			.filter((el): el is HTMLElement => el !== null);
		if (elements.length === 0) return;

		const update = () => {
			const offset = 120;
			let current = elements[0].id;
			for (const el of elements) {
				if (el.getBoundingClientRect().top - offset <= 0) current = el.id;
				else break;
			}
			const atBottom = window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 4;
			active = atBottom ? elements[elements.length - 1].id : current;
		};

		update();
		window.addEventListener('scroll', update, { passive: true });
		window.addEventListener('resize', update);
		return () => {
			window.removeEventListener('scroll', update);
			window.removeEventListener('resize', update);
		};
	});
</script>

{#if headings.length > 0}
	<nav aria-label="On this page" class="text-sm">
		<p class="mb-3 text-xs font-semibold tracking-wider text-slate-400 uppercase">On this page</p>
		<ul class="space-y-1 border-l border-navy-600">
			{#each headings as heading (heading.id)}
				<li>
					<a
						href="#{heading.id}"
						class="-ml-px block border-l py-1 transition-colors {heading.depth === 3 ? 'pl-7' : 'pl-4'} {active ===
						heading.id
							? 'border-rust-400 text-rust-300'
							: 'border-transparent text-slate-400 hover:text-slate-200'}"
						aria-current={active === heading.id ? 'location' : undefined}
					>
						{heading.text}
					</a>
				</li>
			{/each}
		</ul>
	</nav>
{/if}
