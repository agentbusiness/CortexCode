# {{title}}

A JSON API built with Hono on Node.js, in TypeScript. Each group of endpoints is its own small Hono
app mounted on the main one; input is checked with Zod before a handler runs.

## Where things go

- `src/index.ts`: the main app, its middleware (`logger`, `cors`), `app.route(...)` for each group, `app.onError` and `serve(...)`.
- `src/routes/<name>.ts`: one group of endpoints (`export const items = new Hono()`), mounted as `app.route("/items", items)`.
- `src/schemas/`: the Zod schemas for request bodies and queries.
- `src/lib/`: data access and helpers; secrets come from `process.env`.

## Commands

- `npm run dev`: the API at http://localhost:3000, restarted on every save.
- `npm run build`: the TypeScript build into `dist/`; a type error names the file and line.
- `npm run start`: the built API.
- `curl -s http://localhost:3000/<path>`: try an endpoint while the dev server runs.

## Rules

1. Every body, query and parameter goes through `zValidator(...)`; handlers read `c.req.valid(...)`.
2. Answers are `c.json(data, status)` with the right status (201 created, 404 not found, 400 bad input).
3. Errors go through one `app.onError` that returns `{ "error": message }`; no stack traces reach callers.
4. Check a change by running `npm run build`, then calling each changed endpoint with `curl`.
