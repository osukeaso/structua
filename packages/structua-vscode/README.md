# StructUA PDF Inspector for VS Code

Run **StructUA: Inspect local PDF** from the Command Palette and explicitly select a PDF. The extension opens an untitled JSON document containing page-stream diagnostics. The source file remains unchanged. Save the report yourself if you need it on disk.

Inspection runs in a local worker using the bundled read-only Rust/WebAssembly inspector. The extension sends no document bytes to a remote service. The report covers page-stream syntax, paint operations, marked-content scope and form graph diagnostics. Its `conformance` value is `not_determined`. Independent PDF/UA machine checks and human accessibility review remain necessary.

Build the inspection-only WASM target first, using `cargo build --locked --release -p structua-inspector-wasm --target wasm32-unknown-unknown`. With wasm-bindgen CLI 0.2.130 installed, run `python packages/build-editor-addons.py`. The resulting VSIX is under `dist/`. Install it manually from VS Code's **Install from VSIX** menu when desired.
