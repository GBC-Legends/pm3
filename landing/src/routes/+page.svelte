<script lang="ts">
	import Hero from '#lib/components/landing/Hero.svelte';
	import Why from '#lib/components/landing/Why.svelte';
	import BenchTeaser from '#lib/components/landing/BenchTeaser.svelte';
	import Features from '#lib/components/landing/Features.svelte';
	import TryIt from '#lib/components/landing/TryIt.svelte';
	import Comparison from '#lib/components/landing/Comparison.svelte';
	import RoadmapTeaser from '#lib/components/landing/RoadmapTeaser.svelte';
	import Installation from '#lib/components/landing/Installation.svelte';
	import Faq from '#lib/components/landing/Faq.svelte';
	import CTA from '#lib/components/landing/CTA.svelte';
	import Seo from '#lib/components/layout/Seo.svelte';
	import { GITHUB_URL, SITE_DESCRIPTION, SITE_URL } from '#lib/constants.ts';

	const jsonLd = {
		'@context': 'https://schema.org',
		'@type': 'SoftwareApplication',
		name: 'PM3',
		description: SITE_DESCRIPTION,
		url: SITE_URL,
		applicationCategory: 'DeveloperApplication',
		operatingSystem: 'Linux',
		softwareVersion: '0.1.5',
		codeRepository: GITHUB_URL,
		offers: { '@type': 'Offer', price: '0', priceCurrency: 'USD' }
	};
</script>

<Seo title="PM3 — a process manager for Linux, written in Rust" path="/" {jsonLd} />

<Hero />
<Why />
<BenchTeaser />
<Features />
<TryIt />
<Comparison />
<RoadmapTeaser />
<Installation />
<Faq />
<CTA />
