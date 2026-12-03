// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//
// The client's logic, with the editor and the protocol library replaced by stand-ins: which
// command it starts, with which environment, and that it restarts when the settings change.

const assert = require("assert");
const Module = require("module");

const settings = { path: "", language: "" };
const started = [];
let stopped = 0;
let configListener;
const commands = {};
const errors = [];

class LanguageClient {
  constructor(id, name, server, client) {
    this.server = server;
    this.client = client;
  }
  async start() {
    started.push(this);
    if (this.server.command === "missing-sigra") {
      throw new Error("spawn missing-sigra ENOENT");
    }
  }
  async stop() {
    stopped++;
  }
}

const vscode = {
  workspace: {
    getConfiguration: () => ({ get: (k) => settings[k] }),
    onDidChangeConfiguration: (f) => {
      configListener = f;
      return { dispose() {} };
    },
  },
  commands: {
    registerCommand: (name, f) => {
      commands[name] = f;
      return { dispose() {} };
    },
  },
  window: { showErrorMessage: (m) => errors.push(m) },
};

const load = Module._load;
Module._load = function (request, ...rest) {
  if (request === "vscode") return vscode;
  if (request === "vscode-languageclient/node") return { LanguageClient };
  return load.call(this, request, ...rest);
};

const ext = require("../extension.js");

(async () => {
  const context = { subscriptions: [] };
  await ext.activate(context);
  assert.strictEqual(started.length, 1);
  assert.strictEqual(started[0].server.command, "sigra");
  assert.deepStrictEqual(started[0].server.args, ["lsp"]);
  assert.deepStrictEqual(started[0].client.documentSelector, [{ scheme: "file", language: "sigra" }]);
  assert.strictEqual(context.subscriptions.length, 2);

  // changing the language restarts the server with SIGRA_LANG set
  settings.language = "es";
  settings.path = "/opt/sigra/bin/sigra";
  await configListener({ affectsConfiguration: (s) => s === "sigra" });
  assert.strictEqual(stopped, 1);
  assert.strictEqual(started.length, 2);
  assert.strictEqual(started[1].server.command, "/opt/sigra/bin/sigra");
  assert.strictEqual(started[1].server.options.env.SIGRA_LANG, "es");

  // other settings do not
  await configListener({ affectsConfiguration: () => false });
  assert.strictEqual(started.length, 2);

  // the restart command
  await commands["sigra.restartServer"]();
  assert.strictEqual(started.length, 3);

  // a compiler that cannot be started is reported, not thrown
  settings.path = "missing-sigra";
  await commands["sigra.restartServer"]();
  assert.strictEqual(errors.length, 1);
  assert.ok(errors[0].includes("missing-sigra lsp"), errors[0]);

  await ext.deactivate();
  console.log("client: ok");
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
