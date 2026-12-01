# {{title}}

A static website built with Astro. Pages are `.astro` files; the site builds to plain HTML in
`dist/` and can live on any static host.

## Where things go

- `src/pages/`: one file per page; the file's path is the page's address (`about.astro` is `/about`).
- `src/layouts/`: the page frame shared by every page (head, header, footer).
- `src/components/`: parts used on several pages.
- `src/styles/global.css`: the design tokens as custom properties (`--accent`, `--space-4`); every colour, size and font comes from them.
- `public/`: files served as they are (pictures, icons, `robots.txt`).

## Commands

- `npm run dev`: the site at http://localhost:4321, reloaded on every save.
- `npm run build`: the finished site in `dist/`; a failing build names the file and line.
- `npm run preview`: the built site, as a host would serve it.

## Rules

1. Plain HTML and CSS first; a script only where a page needs one.
2. Every picture has an `alt` text; every page has its own `<title>` and description.
3. Check a change by running `npm run build`, then looking at the page.
