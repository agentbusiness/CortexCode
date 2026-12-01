import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { env } from "@/lib/env";
import { MAX_UPLOAD_BYTES } from "@/lib/storage";
import { signedOk } from "@/lib/storage/sign";

// The disk storage's signed addresses: PUT stores the bytes, GET hands them out.
type Params = { params: Promise<{ key: string }> };

function folder(): string | null {
  const config = env.storage;
  return config.kind === "disk" ? config.dir : null;
}

function checked(request: Request, method: string, key: string): { dir: string; type: string } | null {
  const dir = folder();
  const query = new URL(request.url).searchParams;
  const type = query.get("type");
  if (!dir || !signedOk(method, key, query.get("expires"), type, query.get("sig"))) return null;
  return { dir, type: type ?? "" };
}

export async function PUT(request: Request, { params }: Params) {
  const { key } = await params;
  const ok = checked(request, "PUT", key);
  if (!ok) return Response.json({ error: "This upload address is wrong or has expired. Ask for a new one." }, { status: 403 });
  const body = new Uint8Array(await request.arrayBuffer());
  if (body.byteLength > MAX_UPLOAD_BYTES) return Response.json({ error: "The file is too large." }, { status: 413 });
  await mkdir(ok.dir, { recursive: true });
  await writeFile(join(ok.dir, key), body);
  return new Response(null, { status: 204 });
}

export async function GET(request: Request, { params }: Params) {
  const { key } = await params;
  const ok = checked(request, "GET", key);
  if (!ok) return Response.json({ error: "This download address is wrong or has expired. Ask for a new one." }, { status: 403 });
  try {
    const bytes = new Uint8Array(await readFile(join(ok.dir, key)));
    return new Response(bytes, { headers: { "content-type": ok.type || "application/octet-stream", "cache-control": "private, max-age=300" } });
  } catch {
    return Response.json({ error: "File not found" }, { status: 404 });
  }
}
