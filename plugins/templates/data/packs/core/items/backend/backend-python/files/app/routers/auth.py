from fastapi import APIRouter, HTTPException, Request
from fastapi.responses import RedirectResponse
from sqlmodel import select

from app.auth import CurrentUser, SessionDep, email_of_link, link_token, password_hash
from app.mail import send_mail
from app.models import LinkRequest, SignIn, SignUp, User, UserPublic
from app.settings import PUBLIC_URL, WEB_URL

router = APIRouter(prefix="/auth", tags=["sign-in"])


def _by_email(session: SessionDep, email: str) -> User | None:
    return session.exec(select(User).where(User.email == email.lower())).first()


@router.post("/sign-up", status_code=201, response_model=UserPublic)
def sign_up(data: SignUp, request: Request, session: SessionDep) -> User:
    if _by_email(session, data.email) is not None:
        raise HTTPException(status_code=409, detail="There is already an account with this email; sign in instead.")
    user = User(email=data.email.lower(), name=data.name, password_hash=password_hash.hash(data.password))
    session.add(user)
    session.commit()
    session.refresh(user)
    request.session["user_id"] = user.id
    return user


@router.post("/sign-in", response_model=UserPublic)
def sign_in(data: SignIn, request: Request, session: SessionDep) -> User:
    user = _by_email(session, data.email)
    if user is None or not user.password_hash or not password_hash.verify(data.password, user.password_hash):
        raise HTTPException(status_code=401, detail="The email or the password is wrong.")
    request.session["user_id"] = user.id
    return user


@router.post("/link", status_code=202)
def send_link(data: LinkRequest) -> dict[str, str]:
    """A sign-in link by email; following it signs in, and makes the account when there is none."""
    url = f"{PUBLIC_URL}/auth/link?token={link_token(data.email.lower())}"
    send_mail(data.email, "Your sign-in link", f"Sign in to {{title}}:\n\n{url}\n\nThe link works for fifteen minutes.")
    return {"status": "sent"}


@router.get("/link")
def follow_link(token: str, request: Request, session: SessionDep) -> RedirectResponse:
    email = email_of_link(token)
    if email is None:
        return RedirectResponse(f"{WEB_URL}/?sign_in=expired", status_code=303)
    user = _by_email(session, email)
    if user is None:
        user = User(email=email)
        session.add(user)
        session.commit()
        session.refresh(user)
    request.session["user_id"] = user.id
    return RedirectResponse(WEB_URL, status_code=303)


@router.post("/sign-out", status_code=204)
def sign_out(request: Request) -> None:
    request.session.clear()


@router.get("/me", response_model=UserPublic)
def me(user: CurrentUser) -> User:
    return user
