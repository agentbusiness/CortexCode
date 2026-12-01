# First plan: a Nuxt web app

The tasks every new Nuxt app starts with. The person's request decides what goes into each.

1. Tokens and frame: the chosen style in `app/assets/css/main.css` (listed in `nuxt.config.ts`), the header and footer in `app/layouts/default.vue`, and `app/app.vue` rendering the pages.
2. Data: the request's records as server routes in `server/api/`, with the store it names.
3. Pages: one file in `app/pages/` per screen the request names, loading data with `useFetch`.
4. Actions: the forms that change data, posting to their server routes and refreshing the page's data.
5. Check: `npm run build` passes, and each page and form works in the preview.
