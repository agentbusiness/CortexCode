import { CreateBucketCommand, DeleteObjectCommand, GetObjectCommand, HeadBucketCommand, PutObjectCommand, S3Client } from "@aws-sdk/client-s3";
import { getSignedUrl } from "@aws-sdk/s3-request-presigner";
import type { Storage } from "./index";

export type S3Config = {
  kind: "s3";
  /** Empty for AWS itself; the store's address otherwise (RustFS, Garage, R2, Tigris). */
  endpoint: string;
  /** The address browsers reach the store at, when it differs from `endpoint` (in Compose). */
  publicEndpoint: string;
  region: string;
  bucket: string;
  accessKeyId: string;
  secretAccessKey: string;
};

function client(config: S3Config, endpoint: string): S3Client {
  return new S3Client({
    endpoint: endpoint || undefined,
    region: config.region,
    forcePathStyle: Boolean(endpoint),
    credentials: { accessKeyId: config.accessKeyId, secretAccessKey: config.secretAccessKey },
  });
}

export function s3Storage(config: S3Config): Storage {
  const inside = client(config, config.endpoint);
  // Signed addresses are made for the address the browser uses.
  const signer = client(config, config.publicEndpoint || config.endpoint);
  const Bucket = config.bucket;
  return {
    async prepare() {
      try {
        await inside.send(new HeadBucketCommand({ Bucket }));
      } catch {
        await inside.send(new CreateBucketCommand({ Bucket }));
      }
    },
    uploadUrl: (key, contentType, seconds = 600) =>
      getSignedUrl(signer, new PutObjectCommand({ Bucket, Key: key, ContentType: contentType }), { expiresIn: seconds }),
    downloadUrl: (key, contentType, seconds = 600) =>
      getSignedUrl(signer, new GetObjectCommand({ Bucket, Key: key, ResponseContentType: contentType }), { expiresIn: seconds }),
    async remove(key) {
      await inside.send(new DeleteObjectCommand({ Bucket, Key: key }));
    },
  };
}
