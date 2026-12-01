## Data, sign-in and files

The app keeps its data in Postgres 17 through Drizzle ORM 0.44 (the 0.x line; 1.0 was still a release candidate when this was set up), signs people in with Better Auth 1.3, and keeps uploads on disk in development or in any S3-compatible store live. Docker must be running for `npm run dev`: it starts the development database and the mail catcher first.

### Where things are

- `src/db/schema.ts`: every table, in one file. Sign-in's tables (`user`, `session`, `account`, `verification`, `passkey`) come first; keep their columns as they are.
- `src/app/api/<name>/route.ts` and `src/app/api/<name>/[id]/route.ts`: a table's endpoints. `notes` is the example to copy.
- `src/lib/auth.ts`: sign-in on the server. Email and password, a sign-in link by email and passkeys work from the first run; Google and GitHub turn on when their keys are set.
- `src/lib/auth-client.ts`: sign-in from the pages (`authClient`).
- `src/lib/session.ts`: `currentUser()` in route handlers, server actions and server components.
- `src/lib/storage/`: uploads. `storage.uploadUrl` and `storage.downloadUrl` give signed addresses that expire, on disk or S3 alike; `api/files` is the example.
- `scripts/seed.ts`: development data. It adds only what is missing, so it can run any number of times.
- `drizzle/`: the migrations `db:generate` writes; commit them.

### Adding a table

1. Add the table to `src/db/schema.ts`, with an `ownerId` column when its rows belong to a person.
2. Write its routes in `src/app/api/<name>/` with its access rule as a comment at the top, and filter every query by it (as `api/notes` does with `ownerId`).
3. Run `npm run db:generate`, then restart the preview: `npm run dev` applies the migration and seeds first.
4. Add rows to `scripts/seed.ts` when the pages need data to show.

### Commands

- `npm run dev`: the app at http://localhost:3000; it starts the database, applies the migrations and seeds first.
- `npm run db:generate`: a migration from the schema's changes.
- `npm run db:migrate`: apply the migrations.
- `npm run seed`: the development data. Sign in as demo@example.com with the password demo-password.
- `npm run backup`, then `npm run restore -- <the backup it names>`: a copy of the database and putting it back.
- The database by hand: `docker compose exec db psql -U app -d app`.
- Mail in development: every message, sign-in links included, is at http://localhost:8025.

### Rules

1. You work only on development data. Live data changes only through migrations, applied when the app is published; never connect to or write into a live database.
2. Every table has a server-side access rule, written as a comment above its routes, and every query of those routes keeps to it; no endpoint returns a row without checking who asks.
3. Secrets come from the environment (`.env.example` lists the names); never write a value into a file. In development the preview sets them from the Keychain.

### Where it runs

- Vercel: `vercel.json`; Netlify: `netlify.toml`. Both build with `npm run db:migrate && npm run build`, so a new version's migrations reach the live database as it is published. Both need a managed Postgres (`DATABASE_URL`) and an S3-compatible store for uploads (`STORAGE=s3` and the `S3_` names): their disk does not last.
- Render: `render.yaml` (the app and a managed Postgres). Railway: `railway.json`, with a Postgres added in its dashboard.
- Own server: `compose.yaml` (`docker compose up --build -d`) runs the app and its database with volumes.
- Live settings: `DATABASE_URL`, `BETTER_AUTH_SECRET`, `BETTER_AUTH_URL` (the site's address), `SMTP_URL` and `MAIL_FROM`, and for S3 the `S3_` names.
