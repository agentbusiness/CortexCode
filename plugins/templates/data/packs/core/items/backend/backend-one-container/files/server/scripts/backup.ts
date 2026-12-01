// A copy of the database and the uploaded files in backups/<time>/. Safe while the API runs.
import { cpSync, existsSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { sqlite } from "../src/db";
import { env } from "../src/env";

const folder = join("backups", new Date().toISOString().replace(/[:.]/g, "-"));
mkdirSync(folder, { recursive: true });
await sqlite.backup(join(folder, "app.db"));
const config = env.storage;
if (config.kind === "disk" && existsSync(config.dir)) cpSync(config.dir, join(folder, "uploads"), { recursive: true });
console.log(`Backed up to server/${folder}. Put it back with: npm --prefix server run restore -- ${folder}`);
