"""Verify packaged cpr-siwc archive digest, manifest integrity, resources, and ELF architecture."""
import hashlib
import json
from pathlib import Path
import sys
import tarfile
import tempfile

ELF_MACHINE = {"x86_64-unknown-linux-gnu": 62, "aarch64-unknown-linux-gnu": 183}

def validate_elf(header: bytes, target: str) -> None:
    if len(header) < 20 or header[:6] != b"\x7fELF\x02\x01":
        raise ValueError("Expected a 64-bit little-endian ELF file")
    if int.from_bytes(header[18:20], "little") != ELF_MACHINE[target]:
        raise ValueError(f"ELF architecture does not match {target}")

package = Path(sys.argv[1]).resolve()
source_manifest = json.loads((Path(__file__).resolve().parents[1] / "plugin.json").read_text())
target = sys.argv[2] if len(sys.argv) > 2 else "x86_64-unknown-linux-gnu"
if target not in ELF_MACHINE:
    raise SystemExit(f"Unsupported target: {target}")

digest = hashlib.sha256(package.read_bytes()).hexdigest()
assert package.with_name(package.name + ".sha256").read_text().split()[0] == digest
assert package.stat().st_size <= 24 * 1024 * 1024, "package unexpectedly large"

with tempfile.TemporaryDirectory(prefix="cpr-siwc-package-check-") as directory:
    root = Path(directory)
    with tarfile.open(package) as archive:
        for entry in archive:
            assert not Path(entry.name).is_absolute() and ".." not in Path(entry.name).parts
            assert entry.isfile() or entry.isdir()
        archive.extractall(root, filter="data")
    manifest = json.loads((root / "plugin.json").read_text())
    for field in ("publisher", "name", "version", "engines", "main", "runtime", "state"):
        assert manifest[field] == source_manifest[field], f"Manifest field differs: {field}"
    adapter = manifest["contributes"]["upstream_adapter"]
    assert adapter["version"] == 5 and adapter["stages"] == ["upstream"]
    binary = root / manifest["main"]
    assert binary.is_file()
    validate_elf(binary.read_bytes()[:64], target)
    for res in ("web/index.html", "web/app.js", "web/app.css", "legal/NOTICE.md", "legal/THIRD_PARTY.txt"):
        assert (root / res).is_file(), f"Missing packaged resource: {res}"

print(f"Verified {package.name} ({digest[:12]}...)")
