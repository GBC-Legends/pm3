<script lang="ts">
	import Hero from '#lib/components/landing/Hero.svelte';
	import Features from '#lib/components/landing/Features.svelte';
	import Comparison from '#lib/components/landing/Comparison.svelte';
	import Installation from '#lib/components/landing/Installation.svelte';
	import CTA from '#lib/components/landing/CTA.svelte';
	import Seo from '#lib/components/layout/Seo.svelte';
</script>

<Seo title="PM3 — a process manager for Linux, written in Rust" path="/" />

<Hero />
<Features />
<Installation />
<Comparison />
<CTA />
