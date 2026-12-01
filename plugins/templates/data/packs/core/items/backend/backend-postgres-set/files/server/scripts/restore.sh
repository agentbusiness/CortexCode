#!/bin/sh
# Put a backup back (the newest when none is named): it replaces every table's rows.
set -eu
cd "$(dirname "$0")/.."
file="${1:-$(ls -1 backups/*.dump 2>/dev/null | tail -n 1)}"
if [ -z "$file" ] || [ ! -f "$file" ]; then
  echo "No backup found. Name one: npm --prefix server run restore -- backups/<time>.dump" >&2
  exit 1
fi
if [ -n "${DATABASE_URL:-}" ]; then
  pg_restore --clean --if-exists --no-owner --dbname="$DATABASE_URL" "$file"
else
  docker compose -f ../compose.yaml exec -T db pg_restore --clean --if-exists --no-owner -U app -d app < "$file"
fi
echo "Restored $file"
