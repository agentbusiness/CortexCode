# First plan: a Python API

The tasks every new Python API starts with. The person's request decides what goes into each.

1. Models: the request's records as SQLModel classes in `app/models.py`, a table class and its create and update bodies.
2. Endpoints: one `APIRouter` in `app/routers/` per group of endpoints the request names, included in `app/main.py`; the sample `items` endpoints go.
3. Database: `DATABASE_URL` for the store the request names, SQLite when it names none.
4. Errors: 404 for a missing record, and checks on fields the request constrains.
5. Check: the dev server starts, and each endpoint answers as expected at http://localhost:8000/docs.
