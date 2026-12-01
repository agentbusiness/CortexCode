from fastapi import APIRouter, HTTPException, Request, Response

from app.settings import MAX_UPLOAD_BYTES
from app.storage import disk

# The disk storage's signed addresses: PUT stores the bytes, GET hands them out.
router = APIRouter(prefix="/uploads", tags=["files"])


@router.put("/{token}", status_code=204)
async def put_upload(token: str, request: Request) -> None:
    opened = disk.opened(token, "PUT") if disk is not None else None
    if opened is None:
        raise HTTPException(status_code=403, detail="This upload address is wrong or has expired. Ask for a new one.")
    body = await request.body()
    if len(body) > MAX_UPLOAD_BYTES:
        raise HTTPException(status_code=413, detail="The file is too large.")
    path, _ = opened
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(body)


@router.get("/{token}")
def get_upload(token: str) -> Response:
    opened = disk.opened(token, "GET") if disk is not None else None
    if opened is None:
        raise HTTPException(status_code=403, detail="This download address is wrong or has expired. Ask for a new one.")
    path, content_type = opened
    if not path.is_file():
        raise HTTPException(status_code=404, detail="File not found")
    return Response(path.read_bytes(), media_type=content_type or "application/octet-stream", headers={"cache-control": "private, max-age=300"})
