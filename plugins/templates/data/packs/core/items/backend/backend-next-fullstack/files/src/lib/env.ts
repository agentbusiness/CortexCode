import type { S3Config } from "./storage/s3";

// The app's settings, from the environment; .env.example lists the names. Secrets come from the
// Keychain through the preview in development, and from the host's settings live. Nothing here
// throws while the app is built: a missing live setting fails where it is used.
const production = process.env.NODE_ENV === "production";

function databaseUrl(): string {
  if (process.env.DATABASE_URL) return process.env.DATABASE_URL;
  const password = process.env.POSTGRES_PASSWORD;
  if (!password) {
    if (!production) console.warn("POSTGRES_PASSWORD is not set. The preview sets it from the Keychain: start the app through the preview.");
    return "";
  }
  return `postgres://app:${encodeURIComponent(password)}@localhost:5432/app`;
}

function storage(): { kind: "disk"; dir: string } | S3Config {
  if ((process.env.STORAGE ?? "disk") === "disk") return { kind: "disk", dir: process.env.UPLOADS_DIR ?? "data/uploads" };
  return {
    kind: "s3",
    endpoint: process.env.S3_ENDPOINT ?? "",
    publicEndpoint: process.env.S3_PUBLIC_ENDPOINT ?? "",
    region: process.env.S3_REGION ?? "auto",
    bucket: process.env.S3_BUCKET ?? "uploads",
    accessKeyId: process.env.S3_ACCESS_KEY_ID ?? "",
    secretAccessKey: process.env.S3_SECRET_ACCESS_KEY ?? "",
  };
}

const publicUrl = process.env.BETTER_AUTH_URL ?? process.env.URL ?? (process.env.VERCEL_URL ? `https://${process.env.VERCEL_URL}` : "http://localhost:3000");

export const env = {
  production,
  /** The site's address. */
  publicUrl,
  /** Where the pages are served from: the same address. */
  webOrigins: (process.env.WEB_ORIGINS ?? publicUrl)
    .split(",")
    .map((origin) => origin.trim())
    .filter(Boolean),
  authSecret: process.env.BETTER_AUTH_SECRET ?? (production ? undefined : "development-only-secret-never-used-live-0000"),
  databaseUrl: databaseUrl(),
  smtpUrl: process.env.SMTP_URL ?? "smtp://localhost:1025",
  mailFrom: process.env.MAIL_FROM ?? "{{title}} <no-reply@localhost>",
  storage: storage(),
};
