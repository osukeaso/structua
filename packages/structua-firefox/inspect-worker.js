import init, { inspect_pdf } from './generated/structua_inspector_wasm.js';

self.onmessage = async ({ data }) => {
  try {
    await init({ module_or_path: new URL('./generated/structua_inspector_wasm_bg.wasm', import.meta.url) });
    const report = JSON.parse(inspect_pdf(new Uint8Array(data)));
    self.postMessage({ ok: true, report });
  } catch (error) {
    self.postMessage({ ok: false, error: String(error?.message || error) });
  }
};
