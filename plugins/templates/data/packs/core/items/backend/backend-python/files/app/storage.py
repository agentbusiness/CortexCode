"""Where uploaded files live: one interface, two places (the disk, or anything S3-compatible).
The browser moves the bytes itself, through signed addresses that expire."""

import re
import time
from pathlib import Path
from typing import Protocol

from itsdangerous import BadSignature, URLSafeSerializer

from app import settings

KEY = re.compile(r"^[a-f0-9]{32}$")


class Storage(Protocol):
    def upload_url(self, key: str, content_type: str, seconds: int = 600) -> str: ...
    def download_url(self, key: str, content_type: str, seconds: int = 600) -> str: ...
    def remove(self, key: str) -> None: ...


class DiskStorage:
    """Files under a folder, reached through signed addresses under /uploads."""

    def __init__(self, folder: Path) -> None:
        self.folder = folder
        self._signer = URLSafeSerializer(settings.SESSION_SECRET, salt="file-address")

    def _url(self, method: str, key: str, content_type: str, seconds: int) -> str:
        token = self._signer.dumps({"k": key, "m": method, "t": content_type, "e": int(time.time()) + seconds})
        return f"{settings.PUBLIC_URL}/uploads/{token}"

    def upload_url(self, key: str, content_type: str, seconds: int = 600) -> str:
        return self._url("PUT", key, content_type, seconds)

    def download_url(self, key: str, content_type: str, seconds: int = 600) -> str:
        return self._url("GET", key, content_type, seconds)

    def remove(self, key: str) -> None:
        if KEY.match(key):
            (self.folder / key).unlink(missing_ok=True)

    def opened(self, token: str, method: str) -> tuple[Path, str] | None:
        """The file a signed address names and its type, while the address is valid."""
        try:
            data = self._signer.loads(token)
        except BadSignature:
            return None
        if data.get("m") != method or int(data.get("e", 0)) < time.time() or not KEY.match(str(data.get("k", ""))):
            return None
        return self.folder / data["k"], str(data.get("t", ""))


class S3Storage:
    def __init__(self) -> None:
        import boto3

        self.bucket = settings.S3_BUCKET
        self.client = boto3.client(
            "s3",
            endpoint_url=settings.S3_ENDPOINT or None,
            region_name=settings.S3_REGION,
            aws_access_key_id=settings.S3_ACCESS_KEY_ID,
            aws_secret_access_key=settings.S3_SECRET_ACCESS_KEY,
        )

    def upload_url(self, key: str, content_type: str, seconds: int = 600) -> str:
        params = {"Bucket": self.bucket, "Key": key, "ContentType": content_type}
        return self.client.generate_presigned_url("put_object", Params=params, ExpiresIn=seconds)

    def download_url(self, key: str, content_type: str, seconds: int = 600) -> str:
        params = {"Bucket": self.bucket, "Key": key, "ResponseContentType": content_type}
        return self.client.generate_presigned_url("get_object", Params=params, ExpiresIn=seconds)

    def remove(self, key: str) -> None:
        self.client.delete_object(Bucket=self.bucket, Key=key)


disk = DiskStorage(Path(settings.UPLOADS_DIR)) if settings.STORAGE != "s3" else None
storage: Storage = disk if disk is not None else S3Storage()
