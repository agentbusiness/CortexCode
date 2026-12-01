# {{title}}

A full-stack web app built with Next.js (App Router) and TypeScript. Pages render on the server by
default; API routes and server actions run beside them in the same project. Styling is Tailwind CSS.

## Where things go

- `src/app/`: one folder per address; `page.tsx` is the page, `layout.tsx` the frame shared below it.
- `src/app/api/<name>/route.ts`: an API route; export `GET`, `POST` and the other methods it answers.
- `src/app/<route>/actions.ts`: server actions (`"use server"`) for that route's forms.
- `src/components/`: shared parts; `src/lib/`: data access and helpers.
- `src/app/globals.css`: Tailwind and the design tokens as custom properties.
- `public/`: files served as they are; `.env.local`: secrets for the dev server, never committed.

## Commands

- `npm run dev`: the app at http://localhost:3000, updated on every save.
- `npm run build`: type check and the production build; a failing page names its file.
- `npm run start`: the built app at http://localhost:3000.
- `npm run lint`: ESLint over the project.

## Rules

1. Components are server components; add `"use client"` only to a file that needs state, effects or event handlers.
2. Secrets are read from `process.env` in server code only; only `NEXT_PUBLIC_` values reach the browser.
3. Use `next/link` for links and `next/image` for pictures.
4. Check a change by running `npm run build`, then using the page in the preview.
