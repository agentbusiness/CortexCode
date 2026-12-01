import { env } from "@/lib/env";
import { diskStorage } from "./disk";
import { s3Storage } from "./s3";

/** Where uploaded files live: one interface, two places (the disk, or anything S3-compatible). */
export interface Storage {
  /** Ready the place (a folder, a bucket). */
  prepare(): Promise<void>;
  /** A signed address the browser uploads the bytes to with PUT, valid for `seconds`. */
  uploadUrl(key: string, contentType: string, seconds?: number): Promise<string>;
  /** A signed address the browser downloads the file from, valid for `seconds`. */
  downloadUrl(key: string, contentType: string, seconds?: number): Promise<string>;
  remove(key: string): Promise<void>;
}

/** Uploads at most this large. */
export const MAX_UPLOAD_BYTES = 25 * 1024 * 1024;

const config = env.storage;
export const storage: Storage = config.kind === "s3" ? s3Storage(config) : diskStorage(config.dir);
