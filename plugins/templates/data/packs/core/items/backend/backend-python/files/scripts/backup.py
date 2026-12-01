"""A copy of the database and the uploaded files in backups/<time>/: `.venv/bin/python -m scripts.backup`.
SQLite is copied safely while the app runs; Postgres is dumped with pg_dump (installed)."""

import shutil
import sqlite3
import subprocess
from datetime import UTC, datetime
from pathlib import Path

from app.settings import DATABASE_URL, STORAGE, UPLOADS_DIR


def backup() -> Path:
    folder = Path("backups") / datetime.now(UTC).strftime("%Y-%m-%dT%H-%M-%SZ")
    folder.mkdir(parents=True)
    if DATABASE_URL.startswith("sqlite:///"):
        source = sqlite3.connect(DATABASE_URL.removeprefix("sqlite:///"))
        target = sqlite3.connect(folder / "app.db")
        with target:
            source.backup(target)
        source.close()
        target.close()
    else:
        url = DATABASE_URL.replace("+psycopg", "")
        subprocess.run(["pg_dump", "--format=custom", "--no-owner", f"--dbname={url}", f"--file={folder / 'app.dump'}"], check=True)
    if STORAGE != "s3" and Path(UPLOADS_DIR).is_dir():
        shutil.copytree(UPLOADS_DIR, folder / "uploads")
    return folder


if __name__ == "__main__":
    done = backup()
    print(f"Backed up to {done}. Put it back with: .venv/bin/python -m scripts.restore {done}")
