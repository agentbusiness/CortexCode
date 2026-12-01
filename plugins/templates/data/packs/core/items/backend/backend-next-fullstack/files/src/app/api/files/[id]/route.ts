import { and, eq } from "drizzle-orm";
import { db } from "@/db";
import { storedFile } from "@/db/schema";
import { currentUser, signInFirst } from "@/lib/session";
import { storage } from "@/lib/storage";

// Access rule for `stored_file`: as in ../route.ts, only the owner's own files.
type Params = { params: Promise<{ id: string }> };

async function fileId(params: Params["params"]): Promise<string | null> {
  const { id } = await params;
  return /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(id) ? id : null;
}

export async function GET(_request: Request, { params }: Params) {
  const user = await currentUser();
  if (!user) return signInFirst();
  const id = await fileId(params);
  const [row] = id === null ? [] : await db.select().from(storedFile).where(and(eq(storedFile.id, id), eq(storedFile.ownerId, user.id)));
  if (!row) return Response.json({ error: "File not found" }, { status: 404 });
  return Response.json({ file: row, downloadUrl: await storage.downloadUrl(row.key, row.contentType) });
}

export async function DELETE(_request: Request, { params }: Params) {
  const user = await currentUser();
  if (!user) return signInFirst();
  const id = await fileId(params);
  const [row] = id === null ? [] : await db.delete(storedFile).where(and(eq(storedFile.id, id), eq(storedFile.ownerId, user.id))).returning();
  if (!row) return Response.json({ error: "File not found" }, { status: 404 });
  await storage.remove(row.key);
  return new Response(null, { status: 204 });
}
