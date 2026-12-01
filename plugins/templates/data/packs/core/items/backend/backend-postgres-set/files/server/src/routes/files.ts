import { zValidator } from "@hono/zod-validator";
import { and, desc, eq } from "drizzle-orm";
import { Hono } from "hono";
import { z } from "zod";
import { db } from "../db";
import { storedFile } from "../db/schema";
import { type AppEnv, requireUser } from "../session";
import { MAX_UPLOAD_BYTES, storage } from "../storage";

// Access rule for `stored_file`: a person lists, downloads and removes only their own files.
// Every query below filters by `ownerId = user.id`. The bytes go straight between the browser and
// the storage through signed addresses that expire; the server never hands out a key alone.

/** A file's id from the address (a UUID); anything else is no file. */
function fileId(text: string): string | null {
  return /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(text) ? text : null;
}

const fileInput = z.object({
  name: z.string().trim().min(1).max(255),
  contentType: z.string().min(1).max(200),
  size: z.number().int().positive().max(MAX_UPLOAD_BYTES),
});

export const files = new Hono<AppEnv>()
  .use(requireUser)
  .get("/", async (c) => {
    const user = c.get("user")!;
    return c.json(await db.select().from(storedFile).where(eq(storedFile.ownerId, user.id)).orderBy(desc(storedFile.createdAt)));
  })
  // Step 1 of an upload: the record and a signed address; step 2: the browser PUTs the bytes there.
  .post("/", zValidator("json", fileInput), async (c) => {
    const user = c.get("user")!;
    const input = c.req.valid("json");
    const key = crypto.randomUUID();
    const [row] = await db
      .insert(storedFile)
      .values({ ...input, key, ownerId: user.id })
      .returning();
    return c.json({ file: row, uploadUrl: await storage.uploadUrl(key, input.contentType) }, 201);
  })
  .get("/:id", async (c) => {
    const user = c.get("user")!;
    const id = fileId(c.req.param("id"));
    if (id === null) return c.json({ error: "File not found" }, 404);
    const [row] = await db
      .select()
      .from(storedFile)
      .where(and(eq(storedFile.id, id), eq(storedFile.ownerId, user.id)));
    if (!row) return c.json({ error: "File not found" }, 404);
    return c.json({ file: row, downloadUrl: await storage.downloadUrl(row.key, row.contentType) });
  })
  .delete("/:id", async (c) => {
    const user = c.get("user")!;
    const id = fileId(c.req.param("id"));
    if (id === null) return c.json({ error: "File not found" }, 404);
    const [row] = await db
      .delete(storedFile)
      .where(and(eq(storedFile.id, id), eq(storedFile.ownerId, user.id)))
      .returning();
    if (!row) return c.json({ error: "File not found" }, 404);
    await storage.remove(row.key);
    return c.body(null, 204);
  });
