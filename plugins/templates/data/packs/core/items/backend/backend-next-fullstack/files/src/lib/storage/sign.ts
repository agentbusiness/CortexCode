import { createHmac, timingSafeEqual } from "node:crypto";
import { env } from "@/lib/env";

/** Keys are made by the server (a UUID); nothing else is accepted on disk. */
export function validKey(key: string): boolean {
  return /^[A-Za-z0-9-]{8,64}$/.test(key);
}

function signature(method: string, key: string, expires: number, type: string): string {
  return createHmac("sha256", env.authSecret ?? "").update(`${method}\n${key}\n${expires}\n${type}`).digest("base64url");
}

/** A signed address of `key` for one method, valid for `seconds`. */
export function signedUrl(path: string, method: "GET" | "PUT", key: string, type: string, seconds: number): string {
  const expires = Date.now() + seconds * 1000;
  const query = new URLSearchParams({ expires: String(expires), type, sig: signature(method, key, expires, type) });
  return `${env.publicUrl}${path}/${key}?${query}`;
}

/** Whether a request's signature is right and not expired. */
export function signedOk(method: string, key: string, expires: string | null, type: string | null, sig: string | null): boolean {
  if (!validKey(key) || !expires || type === null || !sig || Number(expires) < Date.now()) return false;
  const expected = Buffer.from(signature(method, key, Number(expires), type));
  const given = Buffer.from(sig);
  return expected.length === given.length && timingSafeEqual(expected, given);
}
