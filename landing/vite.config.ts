import { sveltekit } from '@sveltejs/kit/vite';
import adapter from '@sveltejs/adapter-static';
import tailwindcss from '@tailwindcss/vite';
import { mdsvex } from 'mdsvex';
import { createHighlighter } from 'shiki';
import { defineConfig } from 'vite';

const theme = 'github-dark-default';
const langs = ['sh', 'bash', 'shell', 'ini', 'toml', 'json', 'kdl', 'yaml', 'text', 'js', 'python'];
const shiki = await createHighlighter({ themes: [theme], langs });
const loaded = new Set(shiki.getLoadedLanguages());

export default defineConfig({
	plugins: [
		tailwindcss(),
		mdsvex({
			extensions: ['.md'],
			heading_ids: true,
			// Shiki renders every fence at build time; the copy button is wired up by the docs page.
			highlight: (code, { lang, inline }) => {
				if (inline) return null;
				const language = loaded.has(lang) ? lang : 'text';
				const html = shiki.codeToHtml(code.replace(/\n$/, ''), { lang: language, theme });
				return `<div class="code-block" data-lang="${language}"><button type="button" class="copy-button" aria-label="Copy code">Copy</button>${html}</div>`;
			}
		}),
		sveltekit({
			adapter: adapter({ fallback: '404.html' }),
			prerender: { handleHttpError: 'fail', handleMissingId: 'fail' }
		})
	]
});
