import { drizzle } from "drizzle-orm/node-postgres";
import { Pool } from "pg";
import { env } from "@/lib/env";
import * as schema from "./schema";

// One pool per server process: the dev server reloads modules, the pool stays.
const kept = globalThis as unknown as { pool?: Pool };
export const pool = kept.pool ?? new Pool({ connectionString: env.databaseUrl || undefined });
if (!env.production) kept.pool = pool;
export const db = drizzle({ client: pool, schema });
export { schema };
