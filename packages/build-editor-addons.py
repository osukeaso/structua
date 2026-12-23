"""Build the local VSIX and unsigned Firefox add-on archives.

Prerequisites: the release wasm32 inspector and wasm-bindgen CLI 0.2.130.
The local project also provides an equivalent generator via --generator.
"""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
from xml.sax.saxutils import escape
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo


ROOT = Path(__file__).resolve().parents[1]
PACKAGES = ROOT / "packages"
DIST = ROOT / "dist"
FIREFOX = PACKAGES / "structua-firefox"
VSCODE = PACKAGES / "structua-vscode"
WASM = ROOT / "target/wasm32-unknown-unknown/release/structua_inspector_wasm.wasm"
GENERATED = ("generated/structua_inspector_wasm_bg.wasm", "generated/structua_inspector_wasm.js")


def bindings(wasm: Path, generator: Path | None):
    if not wasm.is_file():
        raise FileNotFoundError(f"Build the local inspection-only WASM first: {wasm}")
    destination = FIREFOX / "generated"
    destination.mkdir(parents=True, exist_ok=True)
    if generator:
        subprocess.run([str(generator), str(wasm), str(destination)], check=True)
    else:
        version = subprocess.check_output(["wasm-bindgen", "--version"], text=True).strip()
        if version != "wasm-bindgen 0.2.130":
            raise ValueError(f"Expected wasm-bindgen 0.2.130, got {version}")
        subprocess.run(["wasm-bindgen", str(wasm), "--target", "web", "--out-dir", str(destination)], check=True)
    (VSCODE / "generated").mkdir(parents=True, exist_ok=True)
    for relative in GENERATED:
        shutil.copyfile(FIREFOX / relative, VSCODE / relative)


def zip_files(path: Path, files: dict[str, bytes]):
    with ZipFile(path, "w", compression=ZIP_DEFLATED, compresslevel=9) as archive:
        for name, payload in sorted(files.items()):
            info = ZipInfo(name, date_time=(2026, 12, 23, 0, 0, 0))
            info.compress_type = ZIP_DEFLATED
            info.external_attr = 0o100644 << 16
            archive.writestr(info, payload, compress_type=ZIP_DEFLATED, compresslevel=9)


def make_vsix():
    meta = json.loads((VSCODE / "package.json").read_text(encoding="utf-8"))
    manifest = f'''<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011" xmlns:d="http://schemas.microsoft.com/developer/vsx-schema-design/2011">
  <Metadata>
    <Identity Id="{escape(meta['name'])}" Version="{escape(meta['version'])}" Language="en-US" Publisher="{escape(meta['publisher'])}" />
    <DisplayName>{escape(meta['displayName'])}</DisplayName>
    <Description xml:space="preserve">{escape(meta['description'])}</Description>
    <Categories>Other</Categories>
    <Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="{escape(meta['engines']['vscode'])}" />
      <Property Id="Microsoft.VisualStudio.Code.ExtensionKind" Value="ui" />
    </Properties>
  </Metadata>
  <Installation><InstallationTarget Id="Microsoft.VisualStudio.Code" /></Installation>
  <Dependencies />
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true" />
    <Asset Type="Microsoft.VisualStudio.Services.Content.Details" Path="extension/README.md" Addressable="true" />
    <Asset Type="Microsoft.VisualStudio.Services.Content.License" Path="extension/LICENSE" Addressable="true" />
  </Assets>
</PackageManifest>
'''
    content_types = '''<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="vsixmanifest" ContentType="text/xml" />
  <Default Extension="json" ContentType="application/json" />
  <Default Extension="cjs" ContentType="application/javascript" />
  <Default Extension="mjs" ContentType="application/javascript" />
  <Default Extension="js" ContentType="application/javascript" />
  <Default Extension="wasm" ContentType="application/wasm" />
  <Default Extension="md" ContentType="text/plain" />
  <Override PartName="/extension/LICENSE" ContentType="text/plain" />
</Types>
'''
    source_files = ("package.json", "extension.cjs", "inspect-worker.mjs", "README.md", *GENERATED)
    files = {f"extension/{name}": (VSCODE / name).read_bytes() for name in source_files}
    files["extension/LICENSE"] = (ROOT / "LICENSE").read_bytes()
    files["extension.vsixmanifest"] = manifest.encode("utf-8")
    files["[Content_Types].xml"] = content_types.encode("utf-8")
    output = DIST / f"{meta['name']}-{meta['version']}.vsix"
    zip_files(output, files)
    return output


def make_firefox():
    meta = json.loads((FIREFOX / "manifest.json").read_text(encoding="utf-8"))
    source_files = ("manifest.json", "popup.html", "popup.css", "popup.js", "inspect-worker.js", "README.md", *GENERATED)
    files = {name: (FIREFOX / name).read_bytes() for name in source_files}
    files["LICENSE"] = (ROOT / "LICENSE").read_bytes()
    output = DIST / f"structua-firefox-{meta['version']}-unsigned.zip"
    zip_files(output, files)
    xpi = output.with_suffix(".xpi")
    shutil.copyfile(output, xpi)
    return output, xpi


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wasm", type=Path, default=WASM)
    parser.add_argument("--generator", type=Path)
    args = parser.parse_args()
    DIST.mkdir(exist_ok=True)
    bindings(args.wasm.resolve(), args.generator.resolve() if args.generator else None)
    paths = [make_vsix(), *make_firefox()]
    results = {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in paths}
    (DIST / "editor-addons-SHA256SUMS.txt").write_text(''.join(f"{digest}  {name}\n" for name, digest in results.items()), encoding="utf-8", newline="\n")
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
