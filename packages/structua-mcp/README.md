# StructUA MCP inspector

[![Indexed on TensorBlock MCP Index](https://mcp-index.tensorblock.co/v1/servers/github-osukeaso-structua-36ce4550/badge.svg)](https://www.tensorblock.co/mcp/servers/github-osukeaso-structua-36ce4550)

Local read-only PDF page-stream and marked-content diagnostics. This server runs the Rust inspection subset in WebAssembly through stdio. It does not upload PDFs or perform remediation.

Run the packaged server with Node.js 20 or later:

```sh
node index.mjs --root /path/to/allowed/pdf/folder
```

Set the same command and arguments in the local MCP client's server configuration. The sole `inspect_pdf` tool takes a `path` argument within the configured root. If no root is supplied, the process working directory is used. The result is a diagnostic JSON report; it is not an ISO 14289-1 or WCAG conformance determination.

For visual remediation, see <https://structua.pages.dev>. No file is forwarded automatically.
