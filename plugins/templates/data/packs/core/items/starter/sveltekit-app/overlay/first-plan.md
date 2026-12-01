# First plan: a SvelteKit web app

The tasks every new SvelteKit app starts with. The person's request decides what goes into each.

1. Tokens and frame: the chosen style in `src/app.css`, imported with the header and footer in `src/routes/+layout.svelte`.
2. Data: the request's records as types and access functions in `src/lib/server/`, with the store it names.
3. Pages: one route per screen the request names, each loading its data in `+page.server.ts`.
4. Actions: the forms that change data, as `actions` with `use:enhance`.
5. Check: `npm run check` and `npm run build` pass, and each page and form works in the preview.
