"""The app's settings, from the environment; .env.example lists the names. Secrets come from the
Keychain through the preview in development, and from the host's settings live."""

import os

PRODUCTION = os.environ.get("ENVIRONMENT") == "production"


def required(name: str, development_value: str) -> str:
    """A setting live must have; development gets `development_value`."""
    value = os.environ.get(name, "")
    if value:
        return value
    if PRODUCTION:
        raise RuntimeError(f"{name} is not set. Set it in the host's settings (see .env.example).")
    return development_value


def _origins(default: str) -> list[str]:
    return [origin.strip() for origin in os.environ.get("WEB_ORIGINS", default).split(",") if origin.strip()]


# SQLite in a file by default; a Postgres URL (postgresql+psycopg://...) live when the data grows.
DATABASE_URL = os.environ.get("DATABASE_URL", "sqlite:///data/app.db")
SESSION_SECRET = required("SESSION_SECRET", "development-only-secret-never-used-live")
# The address the API is reached at, and where the pages are served from.
PUBLIC_URL = os.environ.get("PUBLIC_URL", "http://localhost:8000")
WEB_ORIGINS = _origins(PUBLIC_URL if PRODUCTION else "http://localhost:5173,http://localhost:3000,http://localhost:8000")
WEB_URL = WEB_ORIGINS[0] if WEB_ORIGINS else PUBLIC_URL

SMTP_HOST = os.environ.get("SMTP_HOST", "localhost")
SMTP_PORT = int(os.environ.get("SMTP_PORT", "1025"))
SMTP_USER = os.environ.get("SMTP_USER", "")
SMTP_PASSWORD = os.environ.get("SMTP_PASSWORD", "")
MAIL_FROM = os.environ.get("MAIL_FROM", "{{title}} <no-reply@localhost>")

# Uploads: "disk" (UPLOADS_DIR) or "s3" (any S3-compatible store).
STORAGE = os.environ.get("STORAGE", "disk")
UPLOADS_DIR = os.environ.get("UPLOADS_DIR", "data/uploads")
S3_ENDPOINT = os.environ.get("S3_ENDPOINT", "")
S3_REGION = os.environ.get("S3_REGION", "auto")
S3_BUCKET = os.environ.get("S3_BUCKET", "uploads")
S3_ACCESS_KEY_ID = os.environ.get("S3_ACCESS_KEY_ID", "")
S3_SECRET_ACCESS_KEY = os.environ.get("S3_SECRET_ACCESS_KEY", "")
MAX_UPLOAD_BYTES = 25 * 1024 * 1024
