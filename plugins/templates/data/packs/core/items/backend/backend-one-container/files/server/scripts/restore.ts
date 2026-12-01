// Put a backup back: `npm --prefix server run restore -- backups/<time>` (the newest when none is
// named). Stop the API first: this replaces the database file and the uploaded files.
import { copyFileSync, cpSync, existsSync, readdirSync, rmSync } from "node:fs";
import { join } from "node:path";
import { env } from "../src/env";

const newest = existsSync("backups") ? readdirSync("backups").sort().at(-1) : undefined;
const folder = process.argv[2] ?? (newest ? join("backups", newest) : "");
if (!folder || !existsSync(join(folder, "app.db"))) {
  console.error("No backup found there. Name one: npm --prefix server run restore -- backups/<time>");
  process.exit(1);
}
copyFileSync(join(folder, "app.db"), env.databaseFile);
rmSync(`${env.databaseFile}-wal`, { force: true });
rmSync(`${env.databaseFile}-shm`, { force: true });
const config = env.storage;
if (config.kind === "disk" && existsSync(join(folder, "uploads"))) {
  rmSync(config.dir, { recursive: true, force: true });
  cpSync(join(folder, "uploads"), config.dir, { recursive: true });
}
console.log(`Restored ${folder}. Start the API again.`);
