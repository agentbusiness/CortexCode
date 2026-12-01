# First plan: an API

The tasks every new API starts with. The person's request decides what goes into each.

1. Base: `logger`, `cors` and one `app.onError` in `src/index.ts`, and `GET /health` answering `{ "status": "ok" }`.
2. Data: the request's records as types and Zod schemas in `src/schemas/`, with access functions in `src/lib/` for the store it names.
3. Endpoints: one file in `src/routes/` per group of endpoints the request names, mounted in `src/index.ts`.
4. Errors: bad input answers 400 with the field's problem, a missing record 404.
5. Check: `npm run build` passes, and `curl` against each endpoint returns the expected JSON and status.
