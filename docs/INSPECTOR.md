# Public inspection tools

StructUA's public inspection subset checks decoded page streams, supported painting operators, marked-content coverage, and Form XObject invocations. The native CLI and WebAssembly exports share the same read-only Rust code. The separate licensed remediation/writing implementation is not part of this source release.

```sh
cargo build --locked --release -p structua-inspector
cargo test --locked --workspace
structua-inspect inspect-json document.pdf
```

`inspect` returns the original line-oriented diagnostic format. `inspect-json` emits a structured report with findings and unmeasured checks. Neither result establishes PDF/UA or WCAG conformance. An independent machine validator and human review are still needed.

## GitHub Actions

Configure a runner with Docker and a full Git history. The action checks changed PDFs using the published veraPDF 1.30.4 container, pinned to its manifest digest, with a read-only document mount and no container networking. The action fails if the official machine result fails or cannot be verified.

```yaml
steps:
  - uses: actions/checkout@v4
    with:
      fetch-depth: 0
  - uses: osukeaso/structua@main
    with:
      base: ${{ github.event.pull_request.base.sha }}
      head: ${{ github.event.pull_request.head.sha }}
```

Use only from a pull-request-triggered workflow with the relevant commits checked out. The public inspector source is separate from the licensed v1.0.0 CLI release. Building an inspector binary from source does not require the licensed remediation implementation.

## Local MCP package

Build the WebAssembly target with the same version of the wasm-bindgen CLI as the Cargo dependency (0.2.130):

```sh
cargo build --locked --release --target wasm32-unknown-unknown -p structua-inspector-wasm
wasm-bindgen --target web --typescript --out-dir packages/structua-mcp/wasm target/wasm32-unknown-unknown/release/structua_inspector_wasm.wasm
mv packages/structua-mcp/wasm/structua_inspector_wasm.js packages/structua-mcp/wasm/structua_inspector_wasm.mjs
python3 scripts/pack-mcp.py
```

The local server reads a selected PDF within configured `--root` directories and reports diagnostics over MCP stdio. No PDF upload or document writing is performed.

## License scope

The MIT license accompanies the public inspector source, Action and local integration packages. Previously published binary releases, sample PDFs and other assets retain their respective provenance and terms.
