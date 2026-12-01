import { PGlite } from "@electric-sql/pglite";
import { live } from "@electric-sql/pglite/live";

/** The database, kept in this browser's IndexedDB under the app's name. */
export const dbReady = PGlite.create("idb://{{name}}", { extensions: { live } });

export type Db = Awaited<typeof dbReady>;

/**
 * The schema as numbered steps. A step, once shipped, never changes: a change is a new step at the end.
 */
const migrations: string[] = [
  `create table item (
     id serial primary key,
     name text not null,
     created_at timestamptz not null default now()
   )`,
];

export async function migrate(db: Db): Promise<void> {
  await db.exec("create table if not exists schema_version (version integer not null)");
  const result = await db.query<{ version: number }>(
    "select coalesce(max(version), 0)::int as version from schema_version",
  );
  for (let step = result.rows[0].version; step < migrations.length; step++) {
    await db.transaction(async (tx) => {
      await tx.exec(migrations[step]);
      await tx.query("insert into schema_version (version) values ($1)", [step + 1]);
    });
  }
}
