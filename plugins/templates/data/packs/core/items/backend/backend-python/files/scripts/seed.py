"""Development data. It runs on every start of the dev server, so it adds only what is missing:
run it twice and the second run changes nothing. Never on live data."""

from sqlmodel import Session, select

from app.auth import password_hash
from app.db import engine
from app.models import Note, User
from app.settings import PRODUCTION

EMAIL = "demo@example.com"
PASSWORD = "demo-password"


def seed() -> None:
    if PRODUCTION:
        print("No seeding live: live data changes only through migrations.")
        return
    with Session(engine) as session:
        demo = session.exec(select(User).where(User.email == EMAIL)).first()
        if demo is None:
            demo = User(email=EMAIL, name="Demo", password_hash=password_hash.hash(PASSWORD))
            session.add(demo)
            session.commit()
            session.refresh(demo)
        assert demo.id is not None
        if session.exec(select(Note).where(Note.owner_id == demo.id)).first() is None:
            session.add(Note(owner_id=demo.id, title="Welcome", body="This note belongs to the demo person; nobody else sees it."))
            session.add(Note(owner_id=demo.id, title="A second note", body="Seed data lives in scripts/seed.py and runs on every start."))
            session.commit()
    print(f"Development data ready: sign in as {EMAIL} with the password {PASSWORD}.")


if __name__ == "__main__":
    seed()
