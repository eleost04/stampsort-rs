"""Install the pinned CPU runtime from the official ONNX Runtime wheel."""
import hashlib
import io
import json
from pathlib import Path
import sys
import urllib.request
import zipfile

HASHES = {
    "x86_64": "02ea12a28c069ea8510093d95a7f6ff8126bfd9fc5c0d3381c03b80fb2b424ba",
    "aarch64": "54d02baff2df38777b4c3cc7af326406fe8b8a48f54720f4c446d2d327920a79",
    "win_amd64": "c7f9aa98036ba2a47aa041a4a8c6d0a1f7bfe1bde44c131dcd15ce334f2f148d",
}
target, folder = sys.argv[1:]
dest = Path(folder)
dest.mkdir(exist_ok=True, parents=True)
with urllib.request.urlopen("https://pypi.org/pypi/onnxruntime/1.32.0/json", timeout=30) as resp:
    files = json.load(resp)["urls"]
item = next(f for f in files if f["digests"]["sha256"] == HASHES[target])
with urllib.request.urlopen(item["url"], timeout=90) as resp:
    data = resp.read()
if hashlib.sha256(data).hexdigest() != HASHES[target]:
    raise ValueError("ONNX Runtime checksum mismatch")
names = {"LICENSE": "ORT-LICENSE.txt", "ThirdPartyNotices.txt": "ORT-NOTICES.txt"}
if target == "win_amd64":
    names["capi/onnxruntime.dll"] = "onnxruntime.dll"
else:
    names["capi/libonnxruntime.so.1.32.0"] = "libonnxruntime.so"
with zipfile.ZipFile(io.BytesIO(data)) as archive:
    for source, name in names.items():
        (dest / name).write_bytes(archive.read("onnxruntime/" + source))
