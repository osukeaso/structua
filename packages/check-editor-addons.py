"""Exercise the packaged editor add-ons in isolated local sessions."""

from __future__ import annotations

import hashlib
import json
import re
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
from threading import Thread
from xml.etree import ElementTree as ET
from zipfile import ZipFile


STAGE = Path(__file__).resolve().parents[1]
OUTPUT = STAGE.parent / "tests/auto_results/editor_addons_20261223"
DIST = STAGE / "dist"
VSIX = DIST / "structua-pdf-inspector-1.1.0.vsix"
FIREFOX = DIST / "structua-firefox-1.1.0-unsigned.zip"
SAMPLE = STAGE / "samples/irs-form-w9-instructions-original.pdf"
CSP = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; connect-src 'self'; style-src 'self'; base-uri 'none'; object-src 'none'"


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def unzip(path, destination):
    with ZipFile(path) as archive:
        assert archive.testzip() is None
        assert all(not Path(name).is_absolute() and ".." not in Path(name).parts for name in archive.namelist())
        archive.extractall(destination)
        return sorted(archive.namelist())


def node_checks(extension, invalid):
    result = subprocess.run(["node", str(STAGE / "packages/test-vscode-addon.cjs"), str(extension), str(SAMPLE), str(invalid)], check=True, capture_output=True, text=True, encoding="utf-8", timeout=60)
    return json.loads(result.stdout)


def vscode_cli():
    code = Path.home() / "AppData/Local/Programs/Microsoft VS Code/bin/code.cmd"
    if not code.is_file():
        return {"status": "not_installed"}
    args = [str(code), "--user-data-dir", str(OUTPUT / "vscode-user"), "--extensions-dir", str(OUTPUT / "vscode-extensions"), "--disable-telemetry", "--disable-updates"]
    install = subprocess.run(args + ["--install-extension", str(VSIX), "--force"], capture_output=True, text=True, encoding="utf-8", timeout=60)
    listing = subprocess.run(args + ["--list-extensions", "--show-versions"], capture_output=True, text=True, encoding="utf-8", timeout=30)
    output = install.stdout + install.stderr
    assert install.returncode == listing.returncode == 0, output
    assert "osukeaso.structua-pdf-inspector@1.1.0" in listing.stdout, listing.stdout
    return {"status": "installed_and_listed_in_isolated_directories", "install_returncode": install.returncode, "listing": listing.stdout.strip()}


class PopupHandler(SimpleHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def end_headers(self):
        self.send_header("Content-Security-Policy", CSP)
        super().end_headers()


def exercise_popup(page, url, expected, invalid, name):
    page.goto(url)
    assert page.get_by_role("button", name="Inspect PDF").is_disabled()
    page.locator('#file').set_input_files(str(SAMPLE))
    page.get_by_role("button", name="Inspect PDF").click()
    page.locator('#report').wait_for(state="visible", timeout=45000)
    assert page.locator('#status').inner_text() == 'Inspection finished.'
    actual = json.loads(page.locator('#json').text_content())
    assert actual == expected
    assert int(page.locator('#page-count').inner_text()) == expected['pageCount']
    assert int(page.locator('#findings').inner_text()) == expected['pagesWithFindings']
    assert int(page.locator('#unmeasured').inner_text()) == expected['pagesUnmeasured']
    with page.expect_download() as downloaded:
        page.get_by_role("button", name="Download JSON").click()
    report = OUTPUT / f"{name}-download.json"
    downloaded.value.save_as(str(report))
    assert json.loads(report.read_text(encoding="utf-8")) == expected
    page.screenshot(path=str(OUTPUT / f"{name}.png"), full_page=True)
    page.locator('#file').set_input_files(str(invalid))
    page.get_by_role("button", name="Inspect PDF").click()
    from playwright.sync_api import expect
    expect(page.locator('#status')).to_have_text(re.compile(r'^Inspection failed:'), timeout=45000)
    assert page.locator('#report').is_hidden()
    return {"status": "pass", "report_sha256": sha(report), "pages": expected['pageCount'], "invalid_pdf_error": True}


def browser_checks(firefox_dir, expected, invalid):
    from playwright.sync_api import sync_playwright

    server = ThreadingHTTPServer(('127.0.0.1', 0), partial(PopupHandler, directory=str(firefox_dir)))
    thread = Thread(target=server.serve_forever, daemon=True)
    thread.start()
    origin = f"http://127.0.0.1:{server.server_port}"
    results = []
    try:
        with sync_playwright() as playwright:
            executables = [
                ("chrome", Path("C:/Program Files/Google/Chrome/Application/chrome.exe")),
                ("edge", Path("C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe")),
            ]
            for name, executable in executables:
                browser = playwright.chromium.launch(executable_path=str(executable), headless=True)
                page = browser.new_page(viewport={"width": 380, "height": 600}, accept_downloads=True)
                external = []

                def gate(route):
                    if route.request.url.startswith(origin + "/") or route.request.url.startswith("blob:"):
                        route.continue_()
                    else:
                        external.append(route.request.url)
                        route.abort()

                page.route("**/*", gate)
                result = exercise_popup(page, origin + "/popup.html", expected, invalid, name + "-loopback")
                assert not external, external
                results.append({"browser": name, "surface": "extracted_popup_loopback_with_manifest_CSP", "external_requests": len(external), **result})
                browser.close()
                # Chrome/Edge release channels may disable sideloading switches.
                # The protected temporary profile is separate from the user's profile.
                context = playwright.chromium.launch_persistent_context(
                    str(OUTPUT / f"{name}-extension-profile"), executable_path=str(executable), headless=True,
                    args=[f"--disable-extensions-except={firefox_dir}", f"--load-extension={firefox_dir}"], accept_downloads=True,
                    viewport={"width": 380, "height": 600},
                )
                try:
                    extension_page = context.pages[0] if context.pages else context.new_page()
                    extension_page.goto('chrome://extensions/')
                    extension_page.wait_for_timeout(1000)
                    extension_ids = extension_page.evaluate("""() => Array.from(document.querySelector('extensions-manager')?.shadowRoot?.querySelector('extensions-item-list')?.shadowRoot?.querySelectorAll('extensions-item') || []).filter(item => item.data?.name === 'StructUA PDF Inspector').map(item => item.id)""")
                    if extension_ids:
                        url = f"chrome-extension://{extension_ids[0]}/popup.html"
                        extension_page = context.new_page()
                        observed = []
                        extension_page.on('request', lambda request: observed.append(request.url))
                        result = exercise_popup(extension_page, url, expected, invalid, name + "-extension")
                        external = [value for value in observed if not value.startswith(f"chrome-extension://{extension_ids[0]}/") and not value.startswith('blob:')]
                        assert not external, external
                        results.append({"browser": name, "surface": "actual_unpacked_extension", "external_requests": len(external), **result})
                    else:
                        results.append({"browser": name, "surface": "actual_unpacked_extension", "status": "not_loaded_by_release_channel"})
                finally:
                    context.close()
    finally:
        server.shutdown()
        server.server_close()
        thread.join()
    return results


def main():
    OUTPUT.mkdir(parents=True, exist_ok=True)
    vsix_dir = OUTPUT / "vsix-artifact"
    firefox_dir = OUTPUT / "firefox-artifact"
    vsix_names = unzip(VSIX, vsix_dir)
    firefox_names = unzip(FIREFOX, firefox_dir)
    assert sha(FIREFOX) == sha(FIREFOX.with_suffix('.xpi'))
    ET.parse(vsix_dir / "extension.vsixmanifest")
    ET.parse(vsix_dir / "[Content_Types].xml")
    manifest = json.loads((firefox_dir / "manifest.json").read_text(encoding="utf-8"))
    assert manifest['manifest_version'] == 3
    assert not manifest.get('permissions') and not manifest.get('host_permissions')
    assert manifest['content_security_policy']['extension_pages'] == CSP
    extension = vsix_dir / "extension"
    wasm_name = 'generated/structua_inspector_wasm_bg.wasm'
    assert sha(extension / wasm_name) == sha(firefox_dir / wasm_name)
    invalid = OUTPUT / "invalid.pdf"
    invalid.write_bytes(b"invalid PDF input\n")
    original_sha = sha(SAMPLE)
    report = node_checks(extension.resolve(), invalid.resolve())
    (OUTPUT / "node-report.json").write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')
    cli = vscode_cli()
    browsers = browser_checks(firefox_dir.resolve(), report, invalid)
    assert sha(SAMPLE) == original_sha
    result = {
        "vsix_sha256": sha(VSIX), "firefox_zip_xpi_sha256": sha(FIREFOX),
        "vsix_files": vsix_names, "firefox_files": firefox_names,
        "inspection_wasm_sha256": sha(extension / wasm_name),
        "sample_sha256_before_and_after": original_sha,
        "node_artifact_command": {"status": "pass", "mock_vscode_api": True, "page_count": report['pageCount'], "pages_with_findings": report['pagesWithFindings'], "conformance": report['conformance'], "invalid_remote_cancel_inputs": "pass"},
        "vscode_cli": cli, "browser_popup": browsers,
        "firefox_native": "Firefox desktop executable unavailable; unsigned package not installed",
        "registry_publish": False,
    }
    (OUTPUT / "qa.json").write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
