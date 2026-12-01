# {{title}}

A web app built with SvelteKit and Svelte 5 in TypeScript. Pages, their data loading, form actions
and API endpoints live together under `src/routes/`; the server part runs on Node or a functions host.

## Where things go

- `src/routes/`: one folder per address; `+page.svelte` is the page, `+layout.svelte` the frame below it.
- `src/routes/<route>/+page.server.ts`: `load` for the page's data and `actions` for its forms (server only).
- `src/routes/api/<name>/+server.ts`: an endpoint exporting `GET`, `POST` and the others.
- `src/lib/`: shared components and helpers, imported as `$lib/...`; `src/lib/server/`: code that must never reach the browser.
- `src/app.html`: the page shell; `src/app.css` (import it in the root `+layout.svelte`): the design tokens; `static/`: files served as they are.

## Commands

- `npm run dev`: the app at http://localhost:5173, updated on every save.
- `npm run check`: svelte-check, the type and template check; errors name the file and line.
- `npm run build`: the production build; `npm run preview`: the built app at http://localhost:4173.

## Rules

1. Svelte 5 runes: `$state`, `$derived`, `$effect`, `$props()`; never `export let` or `$:`.
2. Data a page needs is loaded in `+page.server.ts` or `+page.ts`, not fetched in an effect.
3. Forms post to `actions` with `use:enhance`; secrets and the database stay in `src/lib/server/`.
4. Check a change by running `npm run check` and `npm run build`, then using the page in the preview.
