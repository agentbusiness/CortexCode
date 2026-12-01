# The app as one container; the SQLite file and uploads live on a volume at /data.
FROM python:3.13-slim
ENV ENVIRONMENT=production PYTHONUNBUFFERED=1 DATABASE_URL=sqlite:////data/app.db UPLOADS_DIR=/data/uploads
WORKDIR /app
COPY requirements.txt .
RUN python -m venv .venv && .venv/bin/python -m pip install --no-cache-dir -r requirements.txt
COPY . .
EXPOSE 8000
# Live data changes only through migrations, applied as the new version starts.
CMD ["sh", "-c", ".venv/bin/alembic upgrade head && .venv/bin/fastapi run app/main.py --port ${PORT:-8000}"]
