<script lang="ts">
	import { BookOpen } from 'lucide-svelte';
	import Github from '#lib/components/common/GithubIcon.svelte';
	import { GITHUB_URL } from '#lib/constants.ts';
</script>

<section class="bg-navy-700 pb-24">
	<div class="container-custom">
		<div class="relative overflow-hidden rounded-2xl border border-navy-600 bg-navy-900 px-6 py-16 md:px-16 md:py-20">
			<div class="bg-dot-grid mask-fade-b absolute inset-0" aria-hidden="true"></div>
			<div
				class="absolute -right-32 -bottom-40 h-96 w-96 rounded-full bg-rust-500/15 blur-3xl"
				aria-hidden="true"
			></div>
			<div class="relative grid grid-cols-1 items-end gap-10 md:grid-cols-[1.4fr_1fr]">
				<div>
					<p class="font-mono text-lg text-slate-400 md:text-xl">
						<span class="text-rust-400">$</span> pm3 start your-next-service<span class="caret text-slate-400"></span>
					</p>
					<h2 class="mt-5 text-3xl font-bold tracking-tight text-balance text-white md:text-5xl">Give your services a steady home.</h2>
					<p class="mt-4 max-w-xl text-lg text-slate-400">
						Install PM3 and move your first app under it in a few minutes, or browse the source and open an issue.
					</p>
				</div>
				<div class="flex flex-col gap-3 sm:flex-row md:flex-col md:items-stretch lg:flex-row lg:justify-end">
					<a href="/docs/" class="btn btn-primary"><BookOpen size={18} /> Read the docs</a>
					<a href={GITHUB_URL} class="btn btn-secondary" rel="noopener"><Github size={18} /> Star on GitHub</a>
				</div>
			</div>
		</div>
	</div>
</section>
