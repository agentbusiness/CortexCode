# First plan: a website

The tasks every new website starts with. The person's request decides what goes into each.

1. Tokens: put the chosen style's colours, fonts and spaces into `src/styles/global.css` as custom properties, and load it in the layout.
2. Layout: one layout in `src/layouts/` with the header, the footer and the page's `<title>` and description.
3. Home page: the sections the request names, in `src/pages/index.astro`, with the real words.
4. Other pages: one file per page the request names, each linked from the header.
5. Check: `npm run build` passes, and each page looks right in the preview.
