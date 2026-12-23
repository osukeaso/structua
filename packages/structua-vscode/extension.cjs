const path = require('node:path');
const { Worker } = require('node:worker_threads');
const vscode = require('vscode');

function inspectFile(filePath) {
  return new Promise((resolve, reject) => {
    const worker = new Worker(path.join(__dirname, 'inspect-worker.mjs'), { workerData: { filePath } });
    let answered = false;
    worker.once('message', message => {
      answered = true;
      if (message.ok) resolve(message.report);
      else reject(new Error(message.error));
    });
    worker.once('error', reject);
    worker.once('exit', code => {
      if (!answered || code !== 0) reject(new Error(`Inspector worker exited (${code}).`));
    });
  });
}

function activate(context) {
  const command = vscode.commands.registerCommand('structua.inspectPdf', async () => {
    const selected = await vscode.window.showOpenDialog({
      canSelectFiles: true,
      canSelectFolders: false,
      canSelectMany: false,
      filters: { PDF: ['pdf'] },
      openLabel: 'Inspect PDF',
    });
    if (!selected?.length) return;
    const file = selected[0];
    if (file.scheme !== 'file' || file.authority || path.extname(file.fsPath).toLowerCase() !== '.pdf') {
      vscode.window.showErrorMessage('Choose a local PDF file.');
      return;
    }
    try {
      const report = await vscode.window.withProgress({
        location: vscode.ProgressLocation.Notification,
        title: 'Inspecting PDF structure locally',
      }, () => inspectFile(file.fsPath));
      const result = await vscode.workspace.openTextDocument({
        language: 'json',
        content: JSON.stringify(report, null, 2) + '\n',
      });
      await vscode.window.showTextDocument(result, { preview: false });
    } catch (error) {
      vscode.window.showErrorMessage(`PDF inspection failed: ${error.message}`);
    }
  });
  context.subscriptions.push(command);
}

module.exports = { activate, deactivate() {}, inspectFile };
