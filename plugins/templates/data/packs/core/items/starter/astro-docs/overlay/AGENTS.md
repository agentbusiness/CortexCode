# {{title}}

A documentation site built with Astro Starlight. Each page is a Markdown file; Starlight adds the
sidebar, search, dark mode and page navigation, and the site builds to plain HTML in `dist/`.

## Where things go

- `src/content/docs/`: one `.md` or `.mdx` file per page; its path is the page's address (`guides/setup.md` is `/guides/setup/`).
- `src/content/docs/index.mdx`: the home page.
- `astro.config.mjs`: the site title, the sidebar (`sidebar: [...]`), social links and `customCss`.
- `src/styles/custom.css`: the design tokens, overriding Starlight's `--sl-color-*` and `--sl-font` properties; add it to `customCss`.
- `src/assets/`: pictures used in pages; `public/`: files served as they are.

## Commands

- `npm run dev`: the site at http://localhost:4321, reloaded on every save.
- `npm run build`: the finished site and its search index in `dist/`; broken front matter fails here with its file name.
- `npm run preview`: the built site, as a host would serve it.

## Rules

1. Every page has `title` and `description` in its front matter.
2. A new page gets a place in the sidebar in `astro.config.mjs`, unless the sidebar lists its folder with `autogenerate`.
3. Use Starlight's own parts (`<Aside>`, `<Tabs>`, `<Steps>`, `<Card>`) in `.mdx` before writing new ones.
4. Check a change by running `npm run build`, then looking at the page and the sidebar.
