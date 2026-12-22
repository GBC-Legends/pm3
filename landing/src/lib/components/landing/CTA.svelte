<script lang="ts">
	import { BookOpen } from 'lucide-svelte';
	import Github from '#lib/components/common/GithubIcon.svelte';
	import { GITHUB_URL } from '#lib/constants.ts';
</script>

<section class="bg-navy-700 pb-24">
	<div class="container-custom">
		<div
			class="relative mx-auto max-w-4xl overflow-hidden rounded-2xl border border-rust-500/30 bg-gradient-to-br from-rust-500/15 via-navy-600 to-navy-700 px-6 py-14 text-center md:px-12"
		>
			<h2 class="mb-4 text-3xl font-bold text-white md:text-4xl">Give your services a steady home</h2>
			<p class="mx-auto mb-8 max-w-xl text-lg text-slate-300">
				Read the docs to install PM3 and move your first app under it, or browse the source and open an issue.
			</p>
			<div class="flex flex-col justify-center gap-4 sm:flex-row">
				<a href="/docs/" class="btn btn-primary"><BookOpen size={18} /> Read the docs</a>
				<a href={GITHUB_URL} class="btn btn-secondary" rel="noopener"><Github size={18} /> Star on GitHub</a>
			</div>
		</div>
	</div>
</section>
