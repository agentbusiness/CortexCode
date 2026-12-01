# First plan: a blog

The tasks every new blog starts with. The person's request decides what goes into each.

1. Site facts: the blog's title and description in `src/consts.ts`, its address as `site` in `astro.config.mjs`.
2. Tokens: put the chosen style's colours, fonts and spaces into `src/styles/global.css` as custom properties.
3. Frame: header and footer in `src/components/`, the post frame in `src/layouts/BlogPost.astro`.
4. Posts: replace the sample posts in `src/content/blog/` with the request's first posts, or one welcome post.
5. Check: `npm run build` passes, and the post list and one post look right in the preview.
