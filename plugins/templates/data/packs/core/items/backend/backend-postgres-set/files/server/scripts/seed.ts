// Development data. It runs on every start of the dev server, so it adds only what is missing:
// run it twice and the second run changes nothing. Never on live data.
import { hashPassword } from "better-auth/crypto";
import { eq } from "drizzle-orm";
import { db, pool } from "../src/db";
import { account, note, user } from "../src/db/schema";
import { env } from "../src/env";

if (env.production) {
  console.log("No seeding live: live data changes only through migrations.");
  process.exit(0);
}

const email = "demo@example.com";
const password = "demo-password";

let [demo] = await db.select().from(user).where(eq(user.email, email));
if (!demo) {
  const now = new Date();
  const id = crypto.randomUUID();
  // A person who signs in with email and password: the user and their "credential" account.
  await db.insert(user).values({ id, name: "Demo", email, emailVerified: true, createdAt: now, updatedAt: now });
  await db.insert(account).values({
    id: crypto.randomUUID(),
    accountId: id,
    providerId: "credential",
    userId: id,
    password: await hashPassword(password),
    createdAt: now,
    updatedAt: now,
  });
  [demo] = await db.select().from(user).where(eq(user.email, email));
}
if (!demo) throw new Error("the demo person could not be made");

const [first] = await db.select({ id: note.id }).from(note).where(eq(note.ownerId, demo.id)).limit(1);
if (!first) {
  await db.insert(note).values([
    { ownerId: demo.id, title: "Welcome", body: "This note belongs to the demo person; nobody else sees it." },
    { ownerId: demo.id, title: "A second note", body: "Seed data lives in the seed script and runs on every start." },
  ]);
}

console.log(`Development data ready: sign in as ${email} with the password ${password}.`);
await pool.end();
