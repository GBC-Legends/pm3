<script lang="ts">
	import { ArrowRight } from 'lucide-svelte';
	import SectionHeading from './SectionHeading.svelte';
	import Terminal from '#lib/components/terminal/Terminal.svelte';
</script>

<section class="py-24" id="try">
	<div class="container-custom grid grid-cols-1 items-start gap-12 lg:grid-cols-[minmax(0,0.8fr)_minmax(0,1.2fr)]">
		<div class="lg:sticky lg:top-24">
			<SectionHeading eyebrow="try it" title="Docs you can type into.">
				A simulated shell with a daemon that already runs two apps. Start, stop and break things; every word you type is
				explained as you type it.
			</SectionHeading>
			<ul class="-mt-4 space-y-2 text-sm text-ink-200">
				<li><kbd class="kbd">Tab</kbd> completes commands, flags and process names</li>
				<li><kbd class="kbd">↑</kbd> <kbd class="kbd">↓</kbd> walk the history</li>
				<li><code class="font-mono text-brand-300">pm3 help start</code> prints options and examples</li>
			</ul>
			<a href="/terminal/" class="btn btn-secondary mt-8">Open the command builder <ArrowRight size={16} /></a>
		</div>
		<Terminal height="h-[22rem]" />
	</div>
</section>

<style>
	.kbd {
		display: inline-block;
		min-width: 1.6rem;
		border-radius: 0.3rem;
		border: 1px solid var(--color-ink-500);
		border-bottom-width: 2px;
		background: var(--color-ink-800);
		padding: 0 0.35rem;
		text-align: center;
		font-family: var(--font-mono);
		font-size: 0.75rem;
		color: var(--color-ink-50);
	}
</style>
