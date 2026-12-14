"""Sign the Windows release manifest from the repository root (Python 3.11+)."""
import base64
import hashlib
import json
import tomllib
from datetime import datetime, timezone
from pathlib import Path

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey


def asset(path):
    data = path.read_bytes()
    if not 0 < len(data) <= 256 << 20:
        raise ValueError(f"Invalid asset size for {path.name}")
    return dict(name=path.name, size=len(data), sha256=hashlib.sha256(data).hexdigest())


def canonical(data):
    # Match the field order and escaping in src/update.rs.
    text = json.dumps(data, ensure_ascii=False, separators=(",", ":"))
    for char in "&<>\u2028\u2029":
        text = text.replace(char, f"\\u{ord(char):04x}")
    return text.encode()


def main():
    keyfile = Path.home() / ".config/stampsort-rs-release/ed25519.pem"
    key = serialization.load_pem_private_key(keyfile.read_bytes(), password=None)
    if not isinstance(key, Ed25519PrivateKey):
        raise ValueError("Expected an Ed25519 signing key")
    public = key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    if public != base64.b64decode(Path("src/update-public-key.txt").read_bytes()):
        raise ValueError("Signing key does not match the application public key")
    version = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    notes = Path("CHANGELOG.md").read_text(encoding="utf-8").split(f"\n## {version}\n", 1)[1]
    prefix = f"dist/stampsort-rs-v{version}"
    manifest = dict(
        version=version,
        published=datetime.now(timezone.utc).isoformat(timespec="seconds"),
        notes=notes.split("\n## ", 1)[0].strip(),
        installer=asset(Path(prefix + "-setup.exe")),
        portable=asset(Path(prefix + "-windows-x64.zip")),
    )
    manifest["sig"] = base64.b64encode(key.sign(canonical(manifest))).decode()
    Path("dist/latest.json").write_bytes(canonical(manifest) + b"\n")


if __name__ == "__main__":
    main()
