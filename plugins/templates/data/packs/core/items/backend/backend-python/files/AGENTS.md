## Data, sign-in and files

Tables are SQLModel classes, the database is SQLite in `data/app.db` (or Postgres through `DATABASE_URL`), migrations are Alembic's, and sign-in is email and password or a sign-in link by email, kept in a signed session cookie. Uploads go to disk or any S3-compatible store through signed addresses. Passkeys and Google or GitHub sign-in are not part of this backend.

### Where things are

- `app/models.py`: every table, in one file, with the body classes for create and update.
- `app/routers/<name>.py`: one router per table, added in `app/main.py` with `app.include_router(...)`. `notes.py` is the example to copy.
- `app/auth.py`: `CurrentUser`, the signed-in person, for any endpoint that needs one; `app/routers/auth.py`: `/auth/sign-up`, `/auth/sign-in`, `/auth/link`, `/auth/sign-out`, `/auth/me`.
- `app/storage.py`: uploads. `storage.upload_url` and `storage.download_url` give signed addresses that expire, on disk or S3 alike; `routers/files.py` is the example.
- `scripts/seed.py`: development data. It adds only what is missing, so it can run any number of times.
- `migrations/versions/`: the migrations; commit them.

### Adding a table

1. Add the table class to `app/models.py`, with an `owner_id` field when its rows belong to a person.
2. Write its router in `app/routers/<name>.py` with its access rule as a comment at the top, and keep every query to it (as `notes.py` does with `owner_id`).
3. Run `.venv/bin/alembic revision --autogenerate -m "<what changed>"`, read the new file in `migrations/versions/`, then restart the preview: the dev server applies it and seeds on start.
4. Add rows to `scripts/seed.py` when the pages need data to show.

### Commands

- `.venv/bin/fastapi dev app/main.py`: the API at http://localhost:8000; it applies the migrations and seeds first.
- `.venv/bin/alembic revision --autogenerate -m "<what changed>"`: a migration from the models' changes.
- `.venv/bin/alembic upgrade head`: apply the migrations.
- `.venv/bin/python -m scripts.seed`: the development data. Sign in as demo@example.com with the password demo-password.
- `.venv/bin/python -m scripts.backup`, then `.venv/bin/python -m scripts.restore <the backup it names>`: a copy of the data and putting it back.
- Mail in development: `docker compose --profile dev up -d mail` shows every message, sign-in links included, at http://localhost:8025; without it they are printed in the server's log.

### Rules

1. You work only on development data. Live data changes only through migrations, applied when the app is published; never connect to or write into a live database.
2. Every table has a server-side access rule, written as a comment above its routes, and every query of those routes keeps to it; no endpoint returns a row without checking who asks.
3. Secrets come from the environment (`.env.example` lists the names); never write a value into a file. In development the preview sets them from the Keychain.

### Where it runs

- Anywhere Docker runs: `Dockerfile` (the SQLite file and uploads on a volume at `/data`).
- Fly.io: `fly.toml` (a volume named `data`). Render: `render.yaml` (a disk; paid instances). Railway: `railway.json` (add a volume at `/data` in its dashboard).
- Own server: `compose.yaml` (`docker compose up --build -d`).
- Live settings: `SESSION_SECRET`, `PUBLIC_URL` (the site's address), `ENVIRONMENT=production`, and for mail the `SMTP_` names and `MAIL_FROM`.
