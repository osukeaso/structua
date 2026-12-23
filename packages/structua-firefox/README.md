# StructUA PDF Inspector for Firefox

Open the extension's popup, choose a local PDF, then press **Inspect PDF**. Download the JSON report or inspect it in the popup. The report contains page-stream diagnostics and does not determine PDF/UA conformance. Independent machine and human checks remain necessary.

The read-only Rust/WebAssembly inspector runs in a local worker. The manifest requests no site permissions, and the selected file is read locally. The only fetched runtime resource is the WebAssembly binary packaged in the extension itself.

Build the inspection-only WASM target using `cargo build --locked --release -p structua-inspector-wasm --target wasm32-unknown-unknown`. With wasm-bindgen CLI 0.2.130 installed, run `python packages/build-editor-addons.py` from the release stage. The output is an unsigned submission package. To try it in a separate Firefox development session, use Firefox's temporary add-on loader on the extracted `manifest.json`. Normal Firefox installation requires Mozilla signing. No AMO listing or signed XPI is provided by this package.
