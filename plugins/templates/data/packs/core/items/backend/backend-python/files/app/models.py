"""Every table of the app, in this one file. After a change,
`.venv/bin/alembic revision --autogenerate -m "<what changed>"` writes a migration into
migrations/versions/; the dev server applies it on its next start."""

from datetime import UTC, datetime
from uuid import UUID, uuid4

from pydantic import EmailStr
from sqlmodel import Field, SQLModel

from app.settings import MAX_UPLOAD_BYTES


def now() -> datetime:
    return datetime.now(UTC)


# ---- sign-in ----


class User(SQLModel, table=True):
    id: int | None = Field(default=None, primary_key=True)
    email: str = Field(index=True, unique=True, max_length=320)
    name: str = Field(default="", max_length=200)
    # Empty for someone who only signs in with a link.
    password_hash: str | None = None
    created_at: datetime = Field(default_factory=now)


class UserPublic(SQLModel):
    id: int
    email: str
    name: str


class SignUp(SQLModel):
    email: EmailStr
    password: str = Field(min_length=10, max_length=200)
    name: str = Field(default="", max_length=200)


class SignIn(SQLModel):
    email: EmailStr
    password: str


class LinkRequest(SQLModel):
    email: EmailStr


# ---- the app's own tables: each has an owner and an access rule next to its routes ----


class NoteBase(SQLModel):
    title: str = Field(min_length=1, max_length=200)
    body: str = Field(default="", max_length=20000)


class Note(NoteBase, table=True):
    """A person's note. Access rule: in app/routers/notes.py."""

    id: int | None = Field(default=None, primary_key=True)
    owner_id: int = Field(foreign_key="user.id", index=True, ondelete="CASCADE")
    created_at: datetime = Field(default_factory=now)
    updated_at: datetime = Field(default_factory=now)


class NoteCreate(NoteBase):
    pass


class NoteUpdate(SQLModel):
    title: str | None = Field(default=None, min_length=1, max_length=200)
    body: str | None = Field(default=None, max_length=20000)


class StoredFile(SQLModel, table=True):
    """An uploaded file: its bytes are in the storage (disk or S3) under `key`. Access rule: in app/routers/files.py."""

    __tablename__ = "stored_file"

    id: UUID = Field(default_factory=uuid4, primary_key=True)
    owner_id: int = Field(foreign_key="user.id", index=True, ondelete="CASCADE")
    key: str = Field(unique=True, max_length=64)
    name: str = Field(max_length=255)
    content_type: str = Field(max_length=200)
    size: int
    created_at: datetime = Field(default_factory=now)


class FileCreate(SQLModel):
    name: str = Field(min_length=1, max_length=255)
    content_type: str = Field(min_length=1, max_length=200)
    size: int = Field(gt=0, le=MAX_UPLOAD_BYTES)
