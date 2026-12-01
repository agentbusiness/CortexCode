import { migrate } from "drizzle-orm/better-sqlite3/migrator";
import { db } from "../src/db";

// The migrations in drizzle/, in order; those already applied are skipped.
migrate(db, { migrationsFolder: "drizzle" });
console.log("Migrations applied");
