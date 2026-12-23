// Attachment ({@attach reveal}) that marks an element with data-visible once it scrolls into view. Pair it with a
// data-reveal attribute (see app.css) or with CSS that keys off data-visible.
let observer: IntersectionObserver | undefined;

function getObserver() {
	observer ??= new IntersectionObserver(
		(entries) => {
			for (const entry of entries) {
				if (entry.isIntersecting) {
					entry.target.setAttribute('data-visible', '');
					observer!.unobserve(entry.target);
				}
			}
		},
		{ rootMargin: '0px 0px -8% 0px', threshold: 0.12 }
	);
	return observer;
}

export function reveal(node: HTMLElement) {
	if (!('IntersectionObserver' in window) || matchMedia('(prefers-reduced-motion: reduce)').matches) {
		node.setAttribute('data-visible', '');
		return;
	}
	getObserver().observe(node);
	return () => observer?.unobserve(node);
}
