# PM3 website

The landing page and documentation served at <https://pm3.stegailo.com>.

Built with SvelteKit (Svelte 5), `@sveltejs/adapter-static`, Tailwind CSS v4, mdsvex and Shiki. Every page is prerendered to static HTML and deployed to Cloudflare Pages by `.github/workflows/landing.yml`.

## Develop

```sh
cd landing
npm ci
npm run dev       # http://localhost:5173
npm run check     # svelte-check
npm run build     # writes build/
npm run preview   # serves build/
```

`npm run dev` and `npm run build` copy the repository's `install.sh` into `static/` so the site serves it at `/install.sh`. The copy is not committed.

## Writing docs

Docs are Markdown files in `src/content/docs/`. The folder decides the sidebar section, and the front matter sets the title, description and order:

```md
---
title: Logs
description: Stream, clear and rotate process logs.
order: 1
---

# Logs
```

Sections are listed in `src/lib/server/docs.ts`. Headings get ids automatically; `##` and `###` headings appear in the table of contents and in search. The search index is generated at build time as `/search.json`.

Only document behaviour that exists in the released CLI. Planned features belong on `reference/roadmap.md`.
