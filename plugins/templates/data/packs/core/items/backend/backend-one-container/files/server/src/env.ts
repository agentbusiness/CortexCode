import type { S3Config } from "./storage/s3";

// The server's settings, from the environment; .env.example lists the names. Secrets come from
// the Keychain through the preview in development, and from the host's settings live.
const production = process.env.NODE_ENV === "production";
const port = Number(process.env.PORT ?? 3001);

/** A setting live must have; development gets `developmentValue`. */
function required(name: string, developmentValue: string): string {
  const value = process.env[name];
  if (value) return value;
  if (production) throw new Error(`${name} is not set. Set it in the host's settings (see .env.example).`);
  return developmentValue;
}

function storage(): { kind: "disk"; dir: string } | S3Config {
  if ((process.env.STORAGE ?? "disk") === "disk") return { kind: "disk", dir: process.env.UPLOADS_DIR ?? "data/uploads" };
  return {
    kind: "s3",
    endpoint: process.env.S3_ENDPOINT ?? "",
    publicEndpoint: process.env.S3_PUBLIC_ENDPOINT ?? "",
    region: process.env.S3_REGION ?? "auto",
    bucket: required("S3_BUCKET", "uploads"),
    accessKeyId: required("S3_ACCESS_KEY_ID", ""),
    secretAccessKey: required("S3_SECRET_ACCESS_KEY", ""),
  };
}

const publicUrl = process.env.BETTER_AUTH_URL ?? `http://localhost:${port}`;

export const env = {
  production,
  port,
  /** The address the API is reached at (live: the site's own address). */
  publicUrl,
  /** Where the pages are served from: the dev servers in development, the same address live. */
  webOrigins: (process.env.WEB_ORIGINS ?? (production ? publicUrl : "http://localhost:5173,http://localhost:4321,http://localhost:3000"))
    .split(",")
    .map((origin) => origin.trim())
    .filter(Boolean),
  authSecret: required("BETTER_AUTH_SECRET", "development-only-secret-never-used-live-0000"),
  /** The SQLite database file (on the volume live). */
  databaseFile: process.env.DATABASE_FILE ?? "data/app.db",
  smtpUrl: process.env.SMTP_URL ?? "smtp://localhost:1025",
  mailFrom: process.env.MAIL_FROM ?? "{{title}} <no-reply@localhost>",
  /** The built pages the server hands out live. */
  staticDir: process.env.STATIC_DIR ?? "../dist",
  storage: storage(),
};
