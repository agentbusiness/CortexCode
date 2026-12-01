import { zValidator } from "@hono/zod-validator";
import { and, desc, eq } from "drizzle-orm";
import { Hono } from "hono";
import { z } from "zod";
import { db } from "../db";
import { note } from "../db/schema";
import { type AppEnv, requireUser } from "../session";

// Access rule for `note`: a person reads and writes only their own notes. Every query below
// filters by `ownerId = user.id`; someone else's note answers 404, as one that does not exist.

const title = z.string().trim().min(1).max(200);
const body = z.string().max(20000);
const noteCreate = z.object({ title, body: body.default("") });
const noteUpdate = z.object({ title, body }).partial();

/** A note's id from the address; anything else is no note. */
function noteId(text: string): number | null {
  const id = Number(text);
  return Number.isInteger(id) && id > 0 ? id : null;
}

export const notes = new Hono<AppEnv>()
  .use(requireUser)
  .get("/", async (c) => {
    const user = c.get("user")!;
    const rows = await db.select().from(note).where(eq(note.ownerId, user.id)).orderBy(desc(note.updatedAt));
    return c.json(rows);
  })
  .post("/", zValidator("json", noteCreate), async (c) => {
    const user = c.get("user")!;
    const [row] = await db
      .insert(note)
      .values({ ...c.req.valid("json"), ownerId: user.id })
      .returning();
    return c.json(row, 201);
  })
  .patch("/:id", zValidator("json", noteUpdate), async (c) => {
    const user = c.get("user")!;
    const id = noteId(c.req.param("id"));
    if (id === null) return c.json({ error: "Note not found" }, 404);
    const [row] = await db
      .update(note)
      .set({ ...c.req.valid("json"), updatedAt: new Date() })
      .where(and(eq(note.id, id), eq(note.ownerId, user.id)))
      .returning();
    return row ? c.json(row) : c.json({ error: "Note not found" }, 404);
  })
  .delete("/:id", async (c) => {
    const user = c.get("user")!;
    const id = noteId(c.req.param("id"));
    if (id === null) return c.json({ error: "Note not found" }, 404);
    const [row] = await db
      .delete(note)
      .where(and(eq(note.id, id), eq(note.ownerId, user.id)))
      .returning({ id: note.id });
    return row ? c.body(null, 204) : c.json({ error: "Note not found" }, 404);
  });
