import { migrate } from "drizzle-orm/node-postgres/migrator";
import { db, pool } from "../src/db";

// The migrations in drizzle/, in order; those already applied are skipped.
await migrate(db, { migrationsFolder: "drizzle" });
await pool.end();
console.log("Migrations applied");
