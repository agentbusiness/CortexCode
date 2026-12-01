# {{title}}

A JSON API in Python built with FastAPI. Tables and request bodies are SQLModel classes; the
database is SQLite in `app.db` unless `DATABASE_URL` names another. FastAPI serves its own
documentation pages, where every endpoint can be tried.

## Where things go

- `app/main.py`: the app and its endpoints; when it grows, one `APIRouter` per group in `app/routers/<name>.py`, added with `app.include_router(...)`.
- `app/models.py`: table classes (`table=True`) and the body classes for create and update.
- `app/db.py`: the engine, `create_tables()` and `get_session()`, used through `SessionDep`.
- `requirements.txt`: every package with its exact version; `.venv/`: the project's own Python.

## Commands

- `.venv/bin/fastapi dev app/main.py`: the API at http://localhost:8000, reloaded on every save; docs at http://localhost:8000/docs.
- `.venv/bin/fastapi run app/main.py`: the API as it runs in production.
- `.venv/bin/python -m compileall -q app`: a quick syntax check of every file.
- `.venv/bin/python -m pip install <package>==<version>`: add a package, then add the same line to `requirements.txt`.

## Rules

1. Always run Python and tools from `.venv/bin/`, never the system's `python3` or `pip`.
2. Every endpoint has typed parameters and a return type; FastAPI checks input and builds the docs from them.
3. A missing record raises `HTTPException(status_code=404)`; bad input is left to FastAPI's 422.
4. Check a change by running the dev server, then calling each changed endpoint at `/docs` or with `curl`.
