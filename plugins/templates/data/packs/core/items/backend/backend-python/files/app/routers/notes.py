from fastapi import APIRouter, HTTPException
from sqlmodel import select

from app.auth import CurrentUser, SessionDep
from app.models import Note, NoteCreate, NoteUpdate, now

# Access rule for `note`: a person reads and writes only their own notes. Every query below keeps
# to `owner_id == user.id`; someone else's note answers 404, as one that does not exist.

router = APIRouter(prefix="/notes", tags=["notes"])


def _own(session: SessionDep, user: CurrentUser, note_id: int) -> Note:
    note = session.get(Note, note_id)
    if note is None or note.owner_id != user.id:
        raise HTTPException(status_code=404, detail="Note not found")
    return note


@router.get("")
def list_notes(user: CurrentUser, session: SessionDep) -> list[Note]:
    return list(session.exec(select(Note).where(Note.owner_id == user.id).order_by(Note.updated_at.desc())).all())  # type: ignore[attr-defined]


@router.post("", status_code=201)
def create_note(data: NoteCreate, user: CurrentUser, session: SessionDep) -> Note:
    note = Note.model_validate(data, update={"owner_id": user.id})
    session.add(note)
    session.commit()
    session.refresh(note)
    return note


@router.patch("/{note_id}")
def update_note(note_id: int, data: NoteUpdate, user: CurrentUser, session: SessionDep) -> Note:
    note = _own(session, user, note_id)
    note.sqlmodel_update(data.model_dump(exclude_unset=True))
    note.updated_at = now()
    session.add(note)
    session.commit()
    session.refresh(note)
    return note


@router.delete("/{note_id}", status_code=204)
def delete_note(note_id: int, user: CurrentUser, session: SessionDep) -> None:
    session.delete(_own(session, user, note_id))
    session.commit()
