# {{title}}

A single-page web app in React and TypeScript, built with Vite. Styling is Tailwind CSS with
shadcn components; the app builds to static files in `dist/` and can live on any static host.

## Where things go

- `src/App.tsx`: the app's top component; `src/main.tsx` mounts it and loads `src/index.css`.
- `src/components/`: the app's own parts, one component per file.
- `src/components/ui/`: shadcn parts, added by command and then edited like any other file.
- `src/lib/utils.ts`: `cn()` for joining class names; other helpers go in `src/lib/`.
- `src/index.css`: the design tokens (`--primary`, `--radius`) for light and `.dark`; Tailwind classes read them (`bg-primary`).
- `index.html`: the page title; `public/`: files served as they are.

## Commands

- `npm run dev`: the app at http://localhost:5173, updated on every save.
- `npm run build`: type check and the finished app in `dist/`; a type error names the file and line.
- `npm run lint`: ESLint over the project.
- `npm run preview`: the built app at http://localhost:4173.
- `npx shadcn@3.3.1 add button card dialog`: adds those parts to `src/components/ui/`.

## Rules

1. Import from `src` with the `@/` alias (`@/components/ui/button`).
2. Add a shadcn part before writing a button, dialog, form field or table by hand.
3. Colours, radii and fonts come from the tokens through Tailwind classes; no hex values in components.
4. Check a change by running `npm run build`, then using the screen in the preview.
