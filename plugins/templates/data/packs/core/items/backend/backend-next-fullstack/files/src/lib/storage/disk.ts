import { mkdir, rm } from "node:fs/promises";
import { join } from "node:path";
import type { Storage } from "./index";
import { signedUrl, validKey } from "./sign";

/** Files under `dir`, reached through signed addresses under /api/uploads. Not on Vercel or Netlify: use S3 there. */
export function diskStorage(dir: string): Storage {
  return {
    async prepare() {
      await mkdir(dir, { recursive: true });
    },
    uploadUrl: async (key, contentType, seconds = 600) => signedUrl("/api/uploads", "PUT", key, contentType, seconds),
    downloadUrl: async (key, contentType, seconds = 600) => signedUrl("/api/uploads", "GET", key, contentType, seconds),
    async remove(key) {
      if (validKey(key)) await rm(join(dir, key), { force: true });
    },
  };
}
