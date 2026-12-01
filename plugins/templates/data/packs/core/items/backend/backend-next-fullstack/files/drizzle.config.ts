import { defineConfig } from "drizzle-kit";

// `npm run db:generate` reads the schema and writes a migration into drizzle/ (no database needed).
export default defineConfig({
  dialect: "postgresql",
  schema: "./src/db/schema.ts",
  out: "./drizzle",
  dbCredentials: { url: process.env.DATABASE_URL ?? `postgres://app:${process.env.POSTGRES_PASSWORD ?? ""}@localhost:5432/app` },
});
