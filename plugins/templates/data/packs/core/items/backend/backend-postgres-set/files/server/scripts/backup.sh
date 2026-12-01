#!/bin/sh
# A copy of the database in backups/<time>.dump: the live one when DATABASE_URL is set (pg_dump
# must be installed), else the development one in Docker. Files in S3 stay in the store, which
# keeps its own copies.
set -eu
cd "$(dirname "$0")/.."
mkdir -p backups
file="backups/$(date -u +%Y-%m-%dT%H-%M-%SZ).dump"
if [ -n "${DATABASE_URL:-}" ]; then
  pg_dump --format=custom --no-owner --dbname="$DATABASE_URL" --file="$file"
else
  docker compose -f ../compose.yaml exec -T db pg_dump --format=custom --no-owner -U app -d app > "$file"
fi
echo "Backed up to $file. Put it back with: npm --prefix server run restore -- $file"
