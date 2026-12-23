import { readFile } from 'node:fs/promises';
import { parentPort, workerData } from 'node:worker_threads';
import { initSync, inspect_pdf } from './generated/structua_inspector_wasm.js';

try {
  const wasm = await readFile(new URL('./generated/structua_inspector_wasm_bg.wasm', import.meta.url));
  initSync({ module: wasm });
  const source = await readFile(workerData.filePath);
  const report = JSON.parse(inspect_pdf(source));
  parentPort.postMessage({ ok: true, report });
} catch (error) {
  parentPort.postMessage({ ok: false, error: String(error?.message || error) });
}
