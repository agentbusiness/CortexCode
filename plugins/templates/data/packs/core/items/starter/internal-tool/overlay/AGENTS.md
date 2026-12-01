# {{title}}

An internal tool: screens of forms and tables over a SQLite database, for a team's own use. The front
is React and TypeScript with shadcn components on Tailwind, built with Vite; a small Hono server in
`server/` owns the database and answers the front under `/api`.

## Where things go

- `server/db.ts`: opens `data.db` and holds the schema as numbered `migrations`.
- `server/index.ts`: the API, one `new Hono()` group per record type mounted at `/api/<records>`, with Zod checks on input.
- `src/lib/api.ts`: `api<T>(path, init)`, the one way the front calls the server.
- `src/App.tsx`: the frame and navigation; `src/pages/`: one screen per record type (list table, create and edit form).
- `src/components/ui/`: shadcn parts, added by command; `src/index.css`: the design tokens.

## Commands

- `npm run dev`: the page at http://localhost:5173 and the API at http://localhost:8787 together, both reloaded on save.
- `npm run build`: type check and the built front in `dist/`; `npm run lint`: ESLint.
- `npm run start`: the server alone at http://localhost:8787, handing out the built front and the API.
- `npx shadcn@3.3.1 add table form input select dialog`: adds those parts to `src/components/ui/`.

## Rules

1. A schema change is a new string at the end of `migrations`; never edit a shipped one.
2. SQL takes values as `?` parameters, never by joining strings; every body is checked with `zValidator`.
3. The front reaches data only through `api()`; it never touches the database.
4. Every table has empty, loading and error states; every form shows the field's error next to it.
5. Check a change by running `npm run build`, then creating, editing and deleting a record in the preview.
