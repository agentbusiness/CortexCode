import { drizzle } from "drizzle-orm/node-postgres";
import { Pool } from "pg";
import { env } from "../env";
import * as schema from "./schema";

export const pool = new Pool({ connectionString: env.databaseUrl });
export const db = drizzle({ client: pool, schema });
export { schema };
