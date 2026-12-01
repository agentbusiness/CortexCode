# First plan: a documentation site

The tasks every new documentation site starts with. The person's request decides what goes into each.

1. Site facts: the title, social links and logo in `astro.config.mjs`.
2. Tokens: put the chosen style's colours and fonts into `src/styles/custom.css` over Starlight's `--sl-*` properties, and list it in `customCss`.
3. Structure: the sections the request names as folders in `src/content/docs/`, each in the sidebar.
4. Pages: the home page in `index.mdx` and the first page of each section, with the real words.
5. Check: `npm run build` passes, and the home page, the sidebar and search look right in the preview.
