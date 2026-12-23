<script lang="ts">
	import { onMount } from 'svelte';

	let { value, decimals = 0, suffix = '' }: { value: number; decimals?: number; suffix?: string } = $props();
	// svelte-ignore state_referenced_locally
	let shown = $state(value);
	let el: HTMLSpanElement;

	onMount(() => {
		if (matchMedia('(prefers-reduced-motion: reduce)').matches || !('IntersectionObserver' in window)) return;
		shown = 0;
		let frame = 0;
		const io = new IntersectionObserver(([entry]) => {
			if (!entry.isIntersecting) return;
			io.disconnect();
			const start = performance.now();
			const step = (now: number) => {
				const p = Math.min(1, (now - start) / 1100);
				shown = value * (1 - Math.pow(1 - p, 3));
				if (p < 1) frame = requestAnimationFrame(step);
			};
			frame = requestAnimationFrame(step);
		});
		io.observe(el);
		return () => {
			io.disconnect();
			cancelAnimationFrame(frame);
		};
	});
</script>

<span bind:this={el} class="tabular-nums">{shown.toFixed(decimals)}{suffix}</span>
