import { desc, eq } from "drizzle-orm";
import { z } from "zod";
import { db } from "@/db";
import { note } from "@/db/schema";
import { currentUser, signInFirst } from "@/lib/session";

// Access rule for `note`: a person reads and writes only their own notes. Every query here and in
// [id]/route.ts filters by `ownerId = user.id`; someone else's note answers 404.

export const noteCreate = z.object({ title: z.string().trim().min(1).max(200), body: z.string().max(20000).default("") });

export async function GET() {
  const user = await currentUser();
  if (!user) return signInFirst();
  return Response.json(await db.select().from(note).where(eq(note.ownerId, user.id)).orderBy(desc(note.updatedAt)));
}

export async function POST(request: Request) {
  const user = await currentUser();
  if (!user) return signInFirst();
  const input = noteCreate.safeParse(await request.json().catch(() => null));
  if (!input.success) return Response.json({ error: z.prettifyError(input.error) }, { status: 400 });
  const [row] = await db
    .insert(note)
    .values({ ...input.data, ownerId: user.id })
    .returning();
  return Response.json(row, { status: 201 });
}
