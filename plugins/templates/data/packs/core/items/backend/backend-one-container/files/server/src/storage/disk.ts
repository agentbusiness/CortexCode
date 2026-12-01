import { mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { Hono } from "hono";
import type { Storage } from "./index";
import { MAX_UPLOAD_BYTES } from "./index";
import { signedOk, signedUrl, validKey } from "./sign";

/** Files under `dir` (on the volume live), reached through signed addresses under /files. */
export function diskStorage(dir: string): Storage {
  return {
    async prepare() {
      await mkdir(dir, { recursive: true });
    },
    uploadUrl: async (key, contentType, seconds = 600) => signedUrl("/files", "PUT", key, contentType, seconds),
    downloadUrl: async (key, contentType, seconds = 600) => signedUrl("/files", "GET", key, contentType, seconds),
    async remove(key) {
      if (validKey(key)) await rm(join(dir, key), { force: true });
    },
  };
}

/** The signed addresses' routes: PUT stores the bytes, GET hands them out. */
export function diskRoutes(dir: string) {
  return new Hono()
    .put("/:key", async (c) => {
      const key = c.req.param("key");
      if (!signedOk("PUT", key, c.req.query("expires") ?? null, c.req.query("type") ?? null, c.req.query("sig") ?? null)) {
        return c.json({ error: "This upload address is wrong or has expired. Ask for a new one." }, 403);
      }
      const body = new Uint8Array(await c.req.arrayBuffer());
      if (body.byteLength > MAX_UPLOAD_BYTES) return c.json({ error: "The file is too large." }, 413);
      await mkdir(dir, { recursive: true });
      await writeFile(join(dir, key), body);
      return c.body(null, 204);
    })
    .get("/:key", async (c) => {
      const key = c.req.param("key");
      const type = c.req.query("type") ?? null;
      if (!signedOk("GET", key, c.req.query("expires") ?? null, type, c.req.query("sig") ?? null)) {
        return c.json({ error: "This download address is wrong or has expired. Ask for a new one." }, 403);
      }
      try {
        const bytes = new Uint8Array(await readFile(join(dir, key)));
        return new Response(bytes, { headers: { "content-type": type || "application/octet-stream", "cache-control": "private, max-age=300" } });
      } catch {
        return c.json({ error: "File not found" }, 404);
      }
    });
}
