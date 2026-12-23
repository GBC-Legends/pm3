<script lang="ts">
	let { size = 28, wordmark = true }: { size?: number; wordmark?: boolean } = $props();
	const uid = $props.id();
	const id = `logo-${uid}`;
</script>

<span class="inline-flex items-center gap-2.5">
	<svg width={size} height={size} viewBox="0 0 32 32" fill="none" aria-hidden="true" class="shrink-0">
		<defs>
			<linearGradient {id} x1="0" y1="0" x2="32" y2="32" gradientUnits="userSpaceOnUse">
				<stop stop-color="#9784ff" />
				<stop offset="1" stop-color="#5140b3" />
			</linearGradient>
		</defs>
		<rect width="32" height="32" rx="8" fill="url(#{id})" />
		<path d="M7.5 10.5 13 16l-5.5 5.5" stroke="#fff" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" />
		<rect x="16" y="9.2" width="9" height="2.8" rx="1.4" fill="#fff" />
		<rect x="16" y="14.6" width="6" height="2.8" rx="1.4" fill="#fff" fill-opacity=".75" />
		<rect x="16" y="20" width="7.5" height="2.8" rx="1.4" fill="#fff" fill-opacity=".5" />
	</svg>
	{#if wordmark}<span class="font-mono text-lg font-semibold tracking-tight text-white">pm3</span>{/if}
</span>
