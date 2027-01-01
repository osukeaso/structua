# StructUA MCP inspector

> **Note (`v1.1.0` inspector limitation):** `structua-mcp 1.1.0` bundles the legacy `structua-inspector` subset, which false-flags valid `BDC` marked-content operators in pre-tagged PDFs. For accurate PDF/UA-1 (`ISO 14289-1`) diagnostics, irregular `RowSpan`/`ColSpan` table editing, and screen-reader transcript preview (`0` PDF bytes uploaded), use the live WebAssembly workbench at **<https://structua.pages.dev>** (free full-document local inspection; `$29` one-time 14-Day Sprint Pass, `$15/mo` Solo, or `$49/mo` Agency + CLI for export).

Local read-only PDF page-stream and marked-content diagnostics. This server runs the Rust inspection subset in WebAssembly through stdio. It does not upload PDFs or perform remediation.

Run the packaged server with Node.js 20 or later:

```sh
node index.mjs --root /path/to/allowed/pdf/folder
```

Set the same command and arguments in the local MCP client's server configuration. The sole `inspect_pdf` tool takes a `path` argument within the configured root. If no root is supplied, the process working directory is used. The result is a diagnostic JSON report; it is not an ISO 14289-1 or WCAG conformance determination.

For visual remediation, see <https://structua.pages.dev>. No file is forwarded automatically.
