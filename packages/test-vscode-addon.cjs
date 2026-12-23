// Execute the command path from the extracted VSIX with a minimal VS Code API stand-in.
const assert = require('node:assert/strict');
const Module = require('node:module');
const { readFile } = require('node:fs/promises');
const path = require('node:path');

async function main() {
  const [extension, sample, invalid] = process.argv.slice(2);
  let selected = [{ scheme: 'file', authority: '', fsPath: sample }];
  let callback;
  let document;
  const errors = [];
  const mock = {
    commands: { registerCommand(name, fn) {
      assert.equal(name, 'structua.inspectPdf'); callback = fn;
      return { dispose() {} };
    } },
    ProgressLocation: { Notification: 15 },
    window: {
      async showOpenDialog(options) {
        assert.equal(options.canSelectMany, false);
        assert.deepEqual(options.filters, {PDF: ['pdf']});
        return selected;
      },
      async withProgress(_options, fn) { return fn(); },
      async showTextDocument(result) { document = result; },
      showErrorMessage(message) { errors.push(message); },
    },
    workspace: { async openTextDocument(result) { return result; } },
  };
  const originalLoad = Module._load;
  Module._load = function(specifier, ...args) {
    return specifier === 'vscode' ? mock : originalLoad.call(this, specifier, ...args);
  };
  const addon = require(path.join(extension, 'extension.cjs'));
  Module._load = originalLoad;
  const context = { subscriptions: [] };
  addon.activate(context);
  assert.equal(context.subscriptions.length, 1);
  const before = await readFile(sample);
  await callback();
  assert.equal(document.language, 'json');
  const report = JSON.parse(document.content);
  assert.equal(report.schema, 'structua-inspection/1');
  assert.equal(report.conformance, 'not_determined');
  assert.ok(report.pageCount > 0);
  assert.equal(report.pageCount, report.pages.length);
  assert.deepEqual(await readFile(sample), before);
  selected = [{scheme: 'file', authority: '', fsPath: invalid}];
  await callback();
  assert.ok(errors.at(-1).startsWith('PDF inspection failed:'));
  selected = [{scheme: 'https', authority: 'test.invalid', fsPath: sample}];
  await callback();
  assert.equal(errors.at(-1), 'Choose a local PDF file.');
  selected = [{scheme: 'file', authority: 'remote', fsPath: sample}];
  await callback();
  assert.equal(errors.at(-1), 'Choose a local PDF file.');
  selected = undefined;
  await callback();
  assert.equal(errors.length, 3);
  process.stdout.write(JSON.stringify(report));
}

main().catch(error => { console.error(error); process.exitCode = 1; });
