# First plan: a full-stack web app

The tasks every new full-stack app starts with. The person's request decides what goes into each.

1. Tokens and frame: the chosen style in `src/app/globals.css`, the header and footer in `src/app/layout.tsx` with the app's title.
2. Data: the request's records as types and access functions in `src/lib/`, with the store it names.
3. Pages: one folder in `src/app/` per screen the request names, reading data on the server.
4. Actions: the forms and API routes that change data, as server actions or `route.ts` files.
5. Check: `npm run build` passes, and each page and form works in the preview.
