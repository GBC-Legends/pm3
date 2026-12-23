# PM3 website

The landing page and documentation served at <https://pm3.stegailo.com>.

Built with SvelteKit (Svelte 5), `@sveltejs/adapter-static`, Tailwind CSS v4, mdsvex and Shiki. Every page is prerendered to static HTML. Cloudflare Pages builds and deploys the site from this repository through its Git integration. There is no GitHub Actions workflow for the site: run `npm run check` and `npm run build` locally before pushing.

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

## Deploy (Cloudflare Pages, Git integration)

Cloudflare clones the repository and builds the site itself. No Cloudflare secrets are needed in GitHub. One-time setup:

1. In the Cloudflare dashboard: **Workers & Pages → Create → Pages → Connect to Git**, and pick `GBC-Legends/pm3`.
   The project must be created this way: a Direct Upload project cannot be switched to Git later.
2. Project name `pm3`, production branch `master`, and these build settings:

   | Setting | Value |
   | --- | --- |
   | Framework preset | None (the SvelteKit preset works too if you keep the values below) |
   | Root directory | `landing` |
   | Build command | `npm run build` |
   | Build output directory | `build` |

   Node.js is pinned by `landing/.nvmrc` (22). The full repository is cloned, so the build can copy `../install.sh`.
3. **Settings → Build → Build watch paths**: include `landing/*` and `install.sh`, so changes that only touch the Rust code do not trigger a build.
4. **Custom domains → Set up a custom domain → `pm3.stegailo.com`**.

Pushes to `master` deploy production. Every other branch, including pull request branches, gets its own preview URL.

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

Every docs page is also built as plain Markdown at `/docs/<slug>.md`, and `/llms.txt` and `/llms-full.txt` are generated from the same sources, plus `/sitemap.xml`.

## Data shared across pages

| File | Used by |
| --- | --- |
| `src/lib/data/commands.ts` | the command builder, the interactive terminal at `/terminal/` and `llms-full.txt`. Keep it in step with `reference/cli.md`. |
| `src/lib/data/roadmap.ts` | `/roadmap/`, the landing page and `llms-full.txt`. |
| `src/lib/data/benchmark-results.json` | `/benchmarks/`, the landing page and `/benchmarks.json`. |

## Benchmarks

`bench/pm2-vs-pm3.sh` measures PM3 and PM2 supervising the same Node.js apps and prints JSON. Run it on a test machine (it kills both managers' daemons for the current user), take the median of a few runs and replace `src/lib/data/benchmark-results.json`. Update `BENCH_PM3_COMMIT` in `src/lib/data/benchmarks.ts` to the commit the binaries were built from.

```sh
PM3_BIN_DIR=/path/to/release sh bench/pm2-vs-pm3.sh > results.json
```

## Images

`static/og.png`, `apple-touch-icon.png` and `icon-*.png` are rendered from `static/logo.svg` with the Geist fonts; they are committed, not built.
