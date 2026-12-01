# {{title}}

A blog built with Astro. Posts are Markdown files in a content collection; the site builds to
plain HTML in `dist/` with an RSS feed and a sitemap, and can live on any static host.

## Where things go

- `src/content/blog/`: one `.md` or `.mdx` file per post; its file name is the post's address.
- `src/content.config.ts`: the post schema (title, description, pubDate, updatedDate, heroImage); every post's front matter must match it.
- `src/pages/blog/index.astro`: the list of posts; `src/pages/blog/[...slug].astro`: one post.
- `src/layouts/BlogPost.astro`: the frame of a post; `src/components/`: header, footer and other parts.
- `src/consts.ts`: the site's title and description; `astro.config.mjs`: the `site` address the feed and sitemap use.
- `src/styles/global.css`: the design tokens as custom properties; `public/`: files served as they are.

## Commands

- `npm run dev`: the blog at http://localhost:4321, reloaded on every save.
- `npm run build`: the finished site in `dist/`; a post whose front matter breaks the schema fails here with its file name.
- `npm run preview`: the built site, as a host would serve it.

## Rules

1. A new post is a new file in `src/content/blog/` with the schema's front matter; no other file changes.
2. Dates in front matter are `YYYY-MM-DD`; pictures have an `alt` text.
3. Colours, sizes and fonts come from the tokens in `global.css`.
4. Check a change by running `npm run build`, then looking at the list and one post.
