#!/usr/bin/env python3
"""Package generated wasm-bindgen web bindings into a standard npm tarball."""
import gzip
import hashlib
from pathlib import Path
import tarfile

root = Path(__file__).resolve().parents[1]
package = root / "packages" / "structua-mcp"
dist = root / "dist"
dist.mkdir(exist_ok=True)
files = [package / "package.json", package / "README.md", package / "index.mjs", root / "LICENSE"]
files += [package / "wasm" / name for name in ("structua_inspector_wasm.mjs", "structua_inspector_wasm_bg.wasm", "structua_inspector_wasm.d.ts", "structua_inspector_wasm_bg.wasm.d.ts")]
output = dist / "structua-mcp-1.1.0.tgz"
with output.open("wb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0) as zipped, tarfile.open(fileobj=zipped, mode="w") as archive:
    for file in files:
        name = file.relative_to(package) if file.is_relative_to(package) else Path("LICENSE")
        info = archive.gettarinfo(str(file), arcname="package/" + name.as_posix())
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        info.mtime = 0
        info.mode = 0o755 if file.name == "index.mjs" else 0o644
        with file.open("rb") as stream:
            archive.addfile(info, stream)
print(hashlib.sha256(output.read_bytes()).hexdigest(), output.name)
