# {{title}}

A dashboard in React and TypeScript, built with Vite: a sidebar, pages of tables and charts, and
shadcn components on Tailwind CSS. It builds to static files in `dist/`; its data comes from an
API or files the person names.

## Where things go

- `src/main.tsx`: mounts the app and the router (`react-router`); `src/App.tsx`: the frame with the sidebar.
- `src/pages/`: one file per page (`Overview.tsx`, `Orders.tsx`), each a route in `src/main.tsx`.
- `src/components/`: shared parts: data tables (TanStack Table), charts (Recharts), stat cards.
- `src/components/ui/`: shadcn parts, added by command (`sidebar`, `table`, `card`, `chart`).
- `src/lib/data.ts`: every fetch of the dashboard's data, typed; pages never call `fetch` themselves.
- `src/index.css`: the design tokens, `--chart-1` to `--chart-5` for series colours.

## Commands

- `npm run dev`: the dashboard at http://localhost:5173, updated on every save.
- `npm run build`: type check and the finished app in `dist/`.
- `npm run lint`: ESLint over the project.
- `npx shadcn@3.3.1 add sidebar table card chart`: adds those parts to `src/components/ui/`.

## Rules

1. Import from `src` with the `@/` alias.
2. One table component built on TanStack Table (sorting, filtering, paging) serves every list.
3. Charts take series colours from `var(--chart-N)`; numbers and dates are formatted with `Intl`.
4. Every page shows a loading state, an empty state and an error state.
5. Check a change by running `npm run build`, then opening each changed page in the preview.
