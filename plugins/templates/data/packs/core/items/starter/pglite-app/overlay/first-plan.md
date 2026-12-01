# First plan: an app without a server

The tasks every new browser-database app starts with. The person's request decides what goes into each.

1. Schema: the request's records as tables in `migrations` in `src/db.ts`, replacing the sample `item` table.
2. Queries: one file in `src/queries/` per record type with its reads and writes.
3. Screens: the main screen in `src/App.tsx` with live lists (`useLiveQuery`) and forms for adding and editing.
4. Safety: export and import of all data as a file.
5. Check: `npm run build` passes, and data added in the preview is still there after a reload.
