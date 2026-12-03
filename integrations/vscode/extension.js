// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//
// The Sigra extension: it starts `sigra lsp` and connects it to the editor. Everything the
// editor shows (diagnostics, hover, definitions, outline, formatting, completion) comes from the
// compiler.

const vscode = require("vscode");
const { LanguageClient } = require("vscode-languageclient/node");

let client;

function serverOptions() {
  const config = vscode.workspace.getConfiguration("sigra");
  const command = config.get("path") || "sigra";
  const env = Object.assign({}, process.env);
  const language = config.get("language");
  if (language) {
    env.SIGRA_LANG = language;
  }
  return { command, args: ["lsp"], options: { env } };
}

async function start() {
  client = new LanguageClient("sigra", "Sigra", serverOptions(), {
    documentSelector: [{ scheme: "file", language: "sigra" }],
  });
  try {
    await client.start();
  } catch (err) {
    const command = vscode.workspace.getConfiguration("sigra").get("path") || "sigra";
    vscode.window.showErrorMessage(
      `Sigra: could not start \`${command} lsp\` (${err.message || err}). Build the compiler and put it on the PATH, or set "sigra.path".`
    );
  }
}

async function stop() {
  if (client) {
    const c = client;
    client = undefined;
    await c.stop().catch(() => {});
  }
}

function activate(context) {
  context.subscriptions.push(
    vscode.commands.registerCommand("sigra.restartServer", async () => {
      await stop();
      await start();
    }),
    vscode.workspace.onDidChangeConfiguration(async (e) => {
      if (e.affectsConfiguration("sigra")) {
        await stop();
        await start();
      }
    })
  );
  return start();
}

function deactivate() {
  return stop();
}

module.exports = { activate, deactivate };
