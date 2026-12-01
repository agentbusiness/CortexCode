import { and, eq } from "drizzle-orm";
import { z } from "zod";
import { db } from "@/db";
import { note } from "@/db/schema";
import { currentUser, signInFirst } from "@/lib/session";

// Access rule for `note`: as in ../route.ts, only the owner's own notes.
type Params = { params: Promise<{ id: string }> };

const noteUpdate = z.object({ title: z.string().trim().min(1).max(200), body: z.string().max(20000) }).partial();

async function noteId(params: Params["params"]): Promise<number | null> {
  const id = Number((await params).id);
  return Number.isInteger(id) && id > 0 ? id : null;
}

export async function PATCH(request: Request, { params }: Params) {
  const user = await currentUser();
  if (!user) return signInFirst();
  const id = await noteId(params);
  const input = noteUpdate.safeParse(await request.json().catch(() => null));
  if (!input.success) return Response.json({ error: z.prettifyError(input.error) }, { status: 400 });
  const [row] =
    id === null
      ? []
      : await db
          .update(note)
          .set({ ...input.data, updatedAt: new Date() })
          .where(and(eq(note.id, id), eq(note.ownerId, user.id)))
          .returning();
  return row ? Response.json(row) : Response.json({ error: "Note not found" }, { status: 404 });
}

export async function DELETE(_request: Request, { params }: Params) {
  const user = await currentUser();
  if (!user) return signInFirst();
  const id = await noteId(params);
  const [row] =
    id === null
      ? []
      : await db
          .delete(note)
          .where(and(eq(note.id, id), eq(note.ownerId, user.id)))
          .returning({ id: note.id });
  return row ? new Response(null, { status: 204 }) : Response.json({ error: "Note not found" }, { status: 404 });
}
