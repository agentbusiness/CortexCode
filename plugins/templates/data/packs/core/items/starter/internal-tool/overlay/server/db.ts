import Database from "better-sqlite3";

/** The SQLite database file; DATABASE_PATH moves it. */
export const db = new Database(process.env.DATABASE_PATH ?? "data.db");
db.pragma("journal_mode = WAL");
db.pragma("foreign_keys = ON");

/**
 * The schema as numbered steps. A step, once shipped, never changes: a change is a new step at the end.
 * SQLite's user_version remembers how many have run.
 */
const migrations: string[] = [
  `create table item (
     id integer primary key,
     name text not null,
     status text not null default 'open',
     created_at text not null default (datetime('now'))
   )`,
];

const applied = db.pragma("user_version", { simple: true }) as number;
for (let step = applied; step < migrations.length; step++) {
  db.transaction(() => {
    db.exec(migrations[step]);
    db.pragma(`user_version = ${step + 1}`);
  })();
}
