from uuid import UUID, uuid4

from fastapi import APIRouter, HTTPException
from sqlmodel import select

from app.auth import CurrentUser, SessionDep
from app.models import FileCreate, StoredFile
from app.storage import storage

# Access rule for `stored_file`: a person lists, downloads and removes only their own files. Every
# query below keeps to `owner_id == user.id`. The bytes go straight between the browser and the
# storage through signed addresses that expire.

router = APIRouter(prefix="/files", tags=["files"])


def _own(session: SessionDep, user: CurrentUser, file_id: UUID) -> StoredFile:
    stored = session.get(StoredFile, file_id)
    if stored is None or stored.owner_id != user.id:
        raise HTTPException(status_code=404, detail="File not found")
    return stored


@router.get("")
def list_files(user: CurrentUser, session: SessionDep) -> list[StoredFile]:
    return list(session.exec(select(StoredFile).where(StoredFile.owner_id == user.id).order_by(StoredFile.created_at.desc())).all())  # type: ignore[attr-defined]


@router.post("", status_code=201)
def create_file(data: FileCreate, user: CurrentUser, session: SessionDep) -> dict[str, object]:
    """Step 1 of an upload: the record and a signed address; step 2: the browser PUTs the bytes there."""
    stored = StoredFile.model_validate(data, update={"owner_id": user.id, "key": uuid4().hex})
    session.add(stored)
    session.commit()
    session.refresh(stored)
    return {"file": stored, "upload_url": storage.upload_url(stored.key, stored.content_type)}


@router.get("/{file_id}")
def get_file(file_id: UUID, user: CurrentUser, session: SessionDep) -> dict[str, object]:
    stored = _own(session, user, file_id)
    return {"file": stored, "download_url": storage.download_url(stored.key, stored.content_type)}


@router.delete("/{file_id}", status_code=204)
def delete_file(file_id: UUID, user: CurrentUser, session: SessionDep) -> None:
    stored = _own(session, user, file_id)
    storage.remove(stored.key)
    session.delete(stored)
    session.commit()
