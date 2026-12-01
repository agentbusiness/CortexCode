import { defineConfig } from "drizzle-kit";

// `db:generate` reads the schema and writes a migration into drizzle/.
export default defineConfig({
  dialect: "sqlite",
  schema: "./src/db/schema.ts",
  out: "./drizzle",
  dbCredentials: { url: process.env.DATABASE_FILE ?? "data/app.db" },
});
