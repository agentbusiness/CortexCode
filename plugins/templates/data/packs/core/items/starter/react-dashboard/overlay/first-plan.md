# First plan: a dashboard

The tasks every new dashboard starts with. The person's request decides what goes into each.

1. Tokens and parts: the chosen style in `src/index.css`, then `npx shadcn@3.3.1 add sidebar table card chart`.
2. Frame: the sidebar with one entry per page the request names, and the routes in `src/main.tsx`.
3. Data: typed loaders in `src/lib/data.ts` for the request's data source, or sample rows when it names none.
4. Pages: the overview with its stat cards and charts, then each list page with the shared data table.
5. Check: `npm run build` passes, and each page shows its data, empty and error states in the preview.
