from contextlib import asynccontextmanager

from alembic import command
from alembic.config import Config
from fastapi import FastAPI
from fastapi.middleware.cors import CORSMiddleware
from starlette.middleware.sessions import SessionMiddleware

from app.routers import auth, files, notes, uploads
from app.settings import PRODUCTION, SESSION_SECRET, WEB_ORIGINS
from app.storage import disk


@asynccontextmanager
async def lifespan(_: FastAPI):
    if not PRODUCTION:
        # Development: the migrations not applied yet, then the development data. Live data changes
        # only through migrations, applied when a new version is published.
        from scripts.seed import seed

        command.upgrade(Config("alembic.ini"), "head")
        seed()
    yield


app = FastAPI(title="{{title}}", lifespan=lifespan)
# The pages' dev server is another address in development: it may call with its cookies.
app.add_middleware(CORSMiddleware, allow_origins=WEB_ORIGINS, allow_credentials=True, allow_methods=["*"], allow_headers=["*"])
app.add_middleware(SessionMiddleware, secret_key=SESSION_SECRET, same_site="lax", https_only=PRODUCTION, max_age=30 * 24 * 3600)


@app.get("/health")
def health() -> dict[str, str]:
    return {"status": "ok"}


# One line per table's routes; each router holds the table's access rule.
app.include_router(auth.router)
app.include_router(notes.router)
app.include_router(files.router)
if disk is not None:
    app.include_router(uploads.router)
