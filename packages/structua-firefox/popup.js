const fileInput = document.querySelector('#file');
const inspect = document.querySelector('#inspect');
const status = document.querySelector('#status');
const reportSection = document.querySelector('#report');
const json = document.querySelector('#json');
const download = document.querySelector('#download');
let currentReport = null;
let activeWorker = null;

function reset() {
  activeWorker?.terminate();
  activeWorker = null;
  currentReport = null;
  reportSection.hidden = true;
  json.textContent = '';
}

fileInput.addEventListener('change', () => {
  reset();
  const file = fileInput.files[0];
  inspect.disabled = !file;
  status.textContent = file ? `Selected: ${file.name}` : 'No PDF selected.';
});

inspect.addEventListener('click', async () => {
  const file = fileInput.files[0];
  if (!file) return;
  reset();
  inspect.disabled = true;
  status.textContent = 'Inspecting PDF…';
  let worker;
  try {
    const bytes = await file.arrayBuffer();
    if (file !== fileInput.files[0]) return;
    worker = new Worker('inspect-worker.js', { type: 'module' });
    activeWorker = worker;
    const finish = (message) => {
      worker.terminate();
      if (activeWorker !== worker) return;
      activeWorker = null;
      inspect.disabled = false;
      if (!message.ok) {
        status.textContent = `Inspection failed: ${message.error}`;
        return;
      }
      currentReport = message.report;
      document.querySelector('#page-count').textContent = currentReport.pageCount;
      document.querySelector('#findings').textContent = currentReport.pagesWithFindings;
      document.querySelector('#unmeasured').textContent = currentReport.pagesUnmeasured;
      json.textContent = JSON.stringify(currentReport, null, 2) + '\n';
      reportSection.hidden = false;
      status.textContent = 'Inspection finished.';
    };
    worker.onmessage = event => finish(event.data);
    worker.onerror = event => finish({ ok: false, error: event.message || 'Worker failed.' });
    worker.postMessage(bytes, [bytes]);
  } catch (error) {
    worker?.terminate();
    if (file === fileInput.files[0]) {
      inspect.disabled = false;
      status.textContent = `Inspection failed: ${error.message}`;
    }
  }
});

download.addEventListener('click', () => {
  if (!currentReport) return;
  const url = URL.createObjectURL(new Blob([json.textContent], { type: 'application/json' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = 'structua-inspection.json';
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
});
