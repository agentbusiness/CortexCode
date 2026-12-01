# First plan: an internal tool

The tasks every new internal tool starts with. The person's request decides what goes into each.

1. Schema: the request's records as tables in `migrations` in `server/db.ts`, replacing the sample `item` table.
2. API: one route group per record type in `server/index.ts` (list, create, update, delete) with Zod checks.
3. Frame and parts: the chosen style in `src/index.css`, `npx shadcn@3.3.1 add table form input select dialog`, and navigation in `src/App.tsx`.
4. Screens: one page per record type in `src/pages/` with its table and its create and edit form.
5. Check: `npm run build` passes, and creating, editing and deleting a record works in the preview.
