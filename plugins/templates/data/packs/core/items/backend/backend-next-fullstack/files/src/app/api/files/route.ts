import { desc, eq } from "drizzle-orm";
import { z } from "zod";
import { db } from "@/db";
import { storedFile } from "@/db/schema";
import { currentUser, signInFirst } from "@/lib/session";
import { MAX_UPLOAD_BYTES, storage } from "@/lib/storage";

// Access rule for `stored_file`: a person lists, downloads and removes only their own files.
// Every query here and in [id]/route.ts filters by `ownerId = user.id`. The bytes go straight
// between the browser and the storage through signed addresses that expire.

const fileInput = z.object({
  name: z.string().trim().min(1).max(255),
  contentType: z.string().min(1).max(200),
  size: z.number().int().positive().max(MAX_UPLOAD_BYTES),
});

export async function GET() {
  const user = await currentUser();
  if (!user) return signInFirst();
  return Response.json(await db.select().from(storedFile).where(eq(storedFile.ownerId, user.id)).orderBy(desc(storedFile.createdAt)));
}

/** Step 1 of an upload: the record and a signed address; step 2: the browser PUTs the bytes there. */
export async function POST(request: Request) {
  const user = await currentUser();
  if (!user) return signInFirst();
  const input = fileInput.safeParse(await request.json().catch(() => null));
  if (!input.success) return Response.json({ error: z.prettifyError(input.error) }, { status: 400 });
  await storage.prepare();
  const key = crypto.randomUUID();
  const [row] = await db
    .insert(storedFile)
    .values({ ...input.data, key, ownerId: user.id })
    .returning();
  return Response.json({ file: row, uploadUrl: await storage.uploadUrl(key, input.data.contentType) }, { status: 201 });
}
