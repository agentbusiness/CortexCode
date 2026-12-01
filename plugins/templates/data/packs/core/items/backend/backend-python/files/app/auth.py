"""Sign-in: email and password, and a sign-in link by email; who is signed in is kept in a signed
session cookie (SESSION_SECRET). Passkeys and Google or GitHub are not part of this backend."""

from typing import Annotated

from fastapi import Depends, HTTPException, Request
from itsdangerous import BadSignature, URLSafeTimedSerializer
from pwdlib import PasswordHash
from sqlmodel import Session

from app.db import get_session
from app.models import User
from app.settings import SESSION_SECRET

password_hash = PasswordHash.recommended()
_links = URLSafeTimedSerializer(SESSION_SECRET, salt="sign-in-link")
LINK_SECONDS = 15 * 60

SessionDep = Annotated[Session, Depends(get_session)]


def current_user(request: Request, session: SessionDep) -> User:
    """The signed-in person; 401 for someone who is not."""
    user_id = request.session.get("user_id")
    user = session.get(User, user_id) if user_id is not None else None
    if user is None:
        raise HTTPException(status_code=401, detail="Sign in first.")
    return user


CurrentUser = Annotated[User, Depends(current_user)]


def link_token(email: str) -> str:
    return _links.dumps(email)


def email_of_link(token: str) -> str | None:
    """The email a sign-in link was sent to, while it is valid."""
    try:
        return str(_links.loads(token, max_age=LINK_SECONDS))
    except BadSignature:
        return None
