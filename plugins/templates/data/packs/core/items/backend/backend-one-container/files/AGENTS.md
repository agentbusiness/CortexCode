## Data, sign-in and files

The API is a Hono server in `server/` (its own package, Node 22) with one SQLite database file, Drizzle ORM 0.44 (the 0.x line; 1.0 was still a release candidate when this was set up), Better Auth 1.3 for sign-in, and uploads on disk (or any S3-compatible store with `STORAGE=s3`). One process, one database file, one schema file.

### Where things are

- `server/src/db/schema.ts`: every table, in one file. Sign-in's tables (`user`, `session`, `account`, `verification`, `passkey`) come first; keep their columns as they are.
- `server/src/routes/<name>.ts`: one file per table's endpoints, mounted in `server/src/index.ts` as `app.route("/api/<name>", <name>)`. `notes.ts` is the example to copy.
- `server/src/auth.ts`: sign-in. Email and password, a sign-in link by email and passkeys work from the first run; Google and GitHub turn on when their keys are set.
- `server/src/storage/`: uploads. `storage.uploadUrl` and `storage.downloadUrl` give signed addresses that expire, on disk or S3 alike; `routes/files.ts` is the example.
- `server/scripts/seed.ts`: development data. It adds only what is missing, so it can run any number of times.
- `server/drizzle/`: the migrations `db:generate` writes; commit them.
- `server/data/`: the development database file and uploads (not committed).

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
- Mail in development: `docker compose --profile dev up -d mail` shows every message, sign-in links included, at http://localhost:8025; without it they are printed in the API's log.

### How the pages reach it

The pages call the API under `/api` with their cookies: ``fetch(`${API}/api/notes`, { credentials: "include" })``, where `API` is `http://localhost:3001` in development and empty live (the API hands out the built pages from the same address). Sign-in is under `/api/auth` (Better Auth: `POST /api/auth/sign-up/email`, `POST /api/auth/sign-in/email`, `POST /api/auth/sign-in/magic-link`, `POST /api/auth/sign-out`); `GET /api/me` says who is signed in.

### Rules

1. You work only on development data. Live data changes only through migrations, applied when the app is published; never connect to or write into a live database.
2. Every table has a server-side access rule, written as a comment above its routes, and every query of those routes keeps to it; no endpoint returns a row without checking who asks.
3. Secrets come from the environment (`.env.example` lists the names); never write a value into a file. In development the preview sets them from the Keychain.

### Where it runs

- Anywhere Docker runs: `Dockerfile` builds the pages and the API into one image; the database file and uploads live on a volume at `/data`.
- Fly.io: `fly.toml` (a volume named `data`). Render: `render.yaml` (a disk; paid instances). Railway: `railway.json` (add a volume at `/data` in its dashboard).
- Own server: `compose.yaml` (`docker compose up --build -d`).
- Live settings: `BETTER_AUTH_SECRET` and `BETTER_AUTH_URL` (the site's address), and for mail `SMTP_URL` and `MAIL_FROM`.
