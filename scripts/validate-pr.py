#!/usr/bin/env python3
"""Read-only validation of changed PDFs; the validator runs without network access."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

IMAGE = "verapdf/cli:v1.30.4@sha256:63368707c56282f201d51c04b6697e0f25ba80fae48a855955cecb31512f2d88"
WORKBENCH = "https://structua.pages.dev"


def parse_report(output):
    report = json.loads(output)["report"]
    jobs = report["jobs"]
    if len(jobs) != 1:
        raise ValueError("validator did not return exactly one job")
    results = jobs[0]["validationResult"]
    if len(results) != 1 or "PDF/UA-1" not in results[0]["profileName"]:
        raise ValueError("missing PDF/UA-1 result")
    result = results[0]
    failed = result["details"]["failedChecks"]
    if not isinstance(failed, int) or failed < 0 or type(result["compliant"]) is not bool:
        raise ValueError("invalid check count or result")
    return result["compliant"] and failed == 0, failed


def changed_pdfs(root, base, head):
    def commit(ref):
        return subprocess.check_output(["git", "rev-parse", "--verify", "--end-of-options", ref + "^{commit}"], cwd=root, text=True).strip()
    ancestor, tip = commit(base), commit(head)
    raw = subprocess.check_output(["git", "diff", "--name-only", "--diff-filter=ACMR", "-z", f"{ancestor}...{tip}", "--"], cwd=root)
    import os
    for name in raw.split(b"\0"):
        if not name:
            continue
        rel = Path(os.fsdecode(name))
        if rel.suffix.lower() != ".pdf":
            continue
        # Read the exact head-commit blob, rather than a mutable working-tree
        # path or a symlink. A literal pathspec also handles unusual names.
        tree = subprocess.check_output(["git", "--literal-pathspecs", "ls-tree", "-z", tip, "--", rel.as_posix()], cwd=root)
        entries = [entry for entry in tree.split(b"\0") if entry]
        if len(entries) != 1:
            raise ValueError("PDF path is not uniquely present in the head commit")
        metadata, _ = entries[0].split(b"\t", 1)
        mode, object_type, oid = metadata.decode("ascii").split()
        if mode not in ("100644", "100755") or object_type != "blob":
            raise ValueError("PDF path is not a regular file in the head commit")
        yield rel, oid


def validate(root, oid):
    # Copy into a controlled filename. The PR filename must never become a
    # Docker mount-spec option, even if it contains commas or newlines.
    size = int(subprocess.check_output(["git", "cat-file", "-s", oid], cwd=root, text=True))
    if size > 256 * 1024 * 1024:
        raise ValueError("PDF exceeds 256 MiB input limit")
    with tempfile.TemporaryDirectory(prefix="structua-verify-") as directory:
        staged = Path(directory) / "input.pdf"
        with staged.open("wb") as dest:
            subprocess.run(["git", "cat-file", "blob", oid], cwd=root, stdout=dest, check=True)
        if staged.stat().st_size != size:
            raise ValueError("incomplete PDF blob")
        process = subprocess.run(["docker", "run", "--rm", "--network", "none", "--mount", f"type=bind,source={staged},target=/data/input.pdf,readonly", IMAGE, "--flavour", "ua1", "--format", "json", "/data/input.pdf"], capture_output=True, timeout=180)
    if process.returncode != 0:
        # veraPDF may return a non-zero status for a failed validation; still require a valid report.
        if not process.stdout:
            raise RuntimeError("validator failed without a report")
    return parse_report(process.stdout)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--base", required=True)
    p.add_argument("--head", default="HEAD")
    args = p.parse_args()
    root = Path(subprocess.check_output(["git", "rev-parse", "--show-toplevel"], text=True).strip()).resolve()
    files = list(changed_pdfs(root, args.base, args.head))
    if not files:
        print("No changed PDF files.")
        return 0
    failed = 0
    for rel, oid in files:
        try:
            passed, count = validate(root, oid)
            # json.dumps prevents workflow-command injection from filenames.
            print(f"{json.dumps(str(rel))}: failedChecks={count}, machine profile={passed}")
            failed += int(not passed)
        except (ValueError, KeyError, TypeError, OSError, RuntimeError, subprocess.SubprocessError) as error:
            print(f"{json.dumps(str(rel))}: validation unavailable ({type(error).__name__})")
            failed += 1
    print("Human accessibility review remains necessary.")
    if failed:
        print(f"{failed} PDF file(s) failed or could not be checked. Local review: {WORKBENCH}")
    return int(failed != 0)


if __name__ == "__main__":
    sys.exit(main())
