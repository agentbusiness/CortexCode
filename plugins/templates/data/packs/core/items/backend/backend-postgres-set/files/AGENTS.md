## Data, sign-in and files

The API is a Hono server in `server/` (its own package, Node 22) with Postgres 17, Drizzle ORM 0.44 (the 0.x line; 1.0 was still a release candidate when this was set up), Better Auth 1.3 for sign-in, and files in an S3-compatible store (RustFS in development). `compose.yaml` runs the API, Postgres, RustFS and, in development, Mailpit. Docker must be running for the dev server.

### Where things are

- `server/src/db/schema.ts`: every table, in one file. Sign-in's tables (`user`, `session`, `account`, `verification`, `passkey`) come first; keep their columns as they are.
- `server/src/routes/<name>.ts`: one file per table's endpoints, mounted in `server/src/index.ts` as `app.route("/api/<name>", <name>)`. `notes.ts` is the example to copy.
- `server/src/auth.ts`: sign-in. Email and password, a sign-in link by email and passkeys work from the first run; Google and GitHub turn on when their keys are set.
- `server/src/storage/`: uploads. `storage.uploadUrl` and `storage.downloadUrl` give signed addresses that expire, on disk or S3 alike; `routes/files.ts` is the example.
- `server/scripts/seed.ts`: development data. It adds only what is missing, so it can run any number of times.
- `server/drizzle/`: the migrations `db:generate` writes; commit them.
- `compose.yaml`: the database (`db`), the file store (`storage`), the mail catcher (`mail`) and the app; their data lives in Docker volumes.

### Adding a table

1. Add the table to `server/src/db/schema.ts`, with an `ownerId` column when its rows belong to a person.
2. Write its routes in `server/src/routes/<name>.ts` with its access rule as a comment above them, and filter every query by it (as `notes.ts` does with `ownerId`).
3. Run `npm --prefix server run db:generate`, then restart the preview: the API applies the migration and seeds on start.
4. Add rows to `server/scripts/seed.ts` when the pages need data to show.

### Commands

- `npm --prefix server run dev`: the API at http://localhost:3001; it applies the migrations and seeds first.
- `npm --prefix server run db:generate`: a migration from the schema's changes.
- `npm --prefix server run db:migrate`: apply the migrations.
- `npm --prefix server run seed`: the development data. Sign in as demo@example.com with the password demo-password.
- `npm --prefix server run backup`, then `npm --prefix server run restore -- <the backup it names>`: a copy of the data and putting it back.
- `npm --prefix server run typecheck`: the server's type check.
- The database by hand: `docker compose exec db psql -U app -d app`.
- Mail in development: every message, sign-in links included, is at http://localhost:8025 (Mailpit, started with the API).

### How the pages reach it

The pages call the API under `/api` with their cookies: ``fetch(`${API}/api/notes`, { credentials: "include" })``, where `API` is `http://localhost:3001` in development and empty live (the API hands out the built pages from the same address). Sign-in is under `/api/auth` (Better Auth: `POST /api/auth/sign-up/email`, `POST /api/auth/sign-in/email`, `POST /api/auth/sign-in/magic-link`, `POST /api/auth/sign-out`); `GET /api/me` says who is signed in.

### Rules

1. You work only on development data. Live data changes only through migrations, applied when the app is published; never connect to or write into a live database.
2. Every table has a server-side access rule, written as a comment above its routes, and every query of those routes keeps to it; no endpoint returns a row without checking who asks.
3. Secrets come from the environment (`.env.example` lists the names); never write a value into a file. In development the preview sets them from the Keychain.

### Where it runs

- Own server: `compose.yaml` (`docker compose up --build -d`) runs everything with volumes.
- Render: `render.yaml` (the API and a managed Postgres). Railway: `railway.json`, with a Postgres added in its dashboard (`DATABASE_URL`).
- Files live: any S3-compatible store (R2, Tigris, RustFS or Garage on your own server): `STORAGE=s3` and the `S3_` names.
- Live settings: `DATABASE_URL`, `BETTER_AUTH_SECRET`, `BETTER_AUTH_URL` (the site's address), the `S3_` names, `SMTP_URL` and `MAIL_FROM`.
