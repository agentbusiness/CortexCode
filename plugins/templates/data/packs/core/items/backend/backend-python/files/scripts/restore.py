"""Put a backup back: `.venv/bin/python -m scripts.restore backups/<time>` (the newest when none is
named). Stop the app first: this replaces the database and the uploaded files."""

import shutil
import subprocess
import sys
from pathlib import Path

from app.settings import DATABASE_URL, STORAGE, UPLOADS_DIR


def restore(folder: Path) -> None:
    if DATABASE_URL.startswith("sqlite:///"):
        database = Path(DATABASE_URL.removeprefix("sqlite:///"))
        shutil.copyfile(folder / "app.db", database)
        for extra in ("-wal", "-shm"):
            Path(f"{database}{extra}").unlink(missing_ok=True)
    else:
        url = DATABASE_URL.replace("+psycopg", "")
        subprocess.run(["pg_restore", "--clean", "--if-exists", "--no-owner", f"--dbname={url}", str(folder / "app.dump")], check=True)
    if STORAGE != "s3" and (folder / "uploads").is_dir():
        shutil.rmtree(UPLOADS_DIR, ignore_errors=True)
        shutil.copytree(folder / "uploads", UPLOADS_DIR)


if __name__ == "__main__":
    backups = sorted(Path("backups").glob("*")) if Path("backups").is_dir() else []
    chosen = Path(sys.argv[1]) if len(sys.argv) > 1 else (backups[-1] if backups else None)
    if chosen is None or not chosen.is_dir():
        sys.exit("No backup found there. Name one: .venv/bin/python -m scripts.restore backups/<time>")
    restore(chosen)
    print(f"Restored {chosen}. Start the app again.")
