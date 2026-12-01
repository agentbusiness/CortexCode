# {{title}}

A web app in React and TypeScript, built with Vite, that needs no server: its data lives in PGlite,
a full Postgres database running inside the browser and saved in the browser's storage. The app
builds to static files in `dist/`; each person's data stays on their own computer.

## Where things go

- `src/db.ts`: opens the database and holds the schema as numbered `migrations`.
- `src/main.tsx`: runs the migrations, then mounts the app inside `<PGliteProvider>`.
- `src/App.tsx`: the main screen; `src/components/`: the app's parts.
- `src/queries/`: one file per record type with its SQL reads and writes, called from components.
- `src/index.css`: the design tokens as custom properties.

## Commands

- `npm run dev`: the app at http://localhost:5173, updated on every save.
- `npm run build`: type check and the finished app in `dist/`.
- `npm run lint`: ESLint over the project.
- `npm run preview`: the built app at http://localhost:4173.

## Rules

1. A schema change is a new string at the end of `migrations`; never edit a shipped one.
2. SQL takes values as parameters (`$1`, `$2`), never by joining strings.
3. Lists on screen read with `useLiveQuery` from `@electric-sql/pglite-react`, so they update after each write.
4. Offer export and import of the data (a JSON or SQL file), since clearing the browser's storage deletes it.
5. Check a change by running `npm run build`, then adding, changing and reloading data in the preview.
