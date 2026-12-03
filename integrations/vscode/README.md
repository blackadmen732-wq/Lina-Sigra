# Sigra for Visual Studio Code

Highlighting for Lina Sigra (`.sg` files), and everything else from the compiler itself through
[`sigra lsp`](../../docs/AGENT_INTERFACE.md):

- **diagnostics as you type**, saved or not, with the error code (`E0501`), the related places
  and the help; the same as `sigra check`;
- **hover**: the signature and effects of a function, type, field or variant;
- **go to definition**, across modules;
- **outline** of a file;
- **formatting** with `sigra fmt` (Format Document);
- **completion** of names, keywords, and fields and methods after `.`.

Diagnostics can be in Spanish: set `"sigra.language": "es"`. The codes stay the same, so
`sigra explain E0501 --lang es` explains any of them.

## Install

The extension starts the Sigra compiler, so build it first and put it on the `PATH`:

```bash
cargo build --release --manifest-path compiler/Cargo.toml
```

```bash
export PATH="$PWD/compiler/target/release:$PATH"
```

Then, to try the extension from this directory: open `integrations/vscode` in VS Code, run
`npm install`, and press F5. A second VS Code window opens with the extension loaded.

To install it for everyday use, package it with VS Code's packaging tool and install the file:

```bash
cd integrations/vscode && npm install && npx @vscode/vsce package
```

```bash
code --install-extension sigra-0.3.0.vsix
```

The extension is not on the Visual Studio Marketplace. Publishing it needs a publisher account,
which is the owner's decision.

## Settings

| Setting | Default | What |
| --- | --- | --- |
| `sigra.path` | `sigra` | The compiler: a command on the `PATH`, or a full path |
| `sigra.language` | (empty) | `en` or `es` for the diagnostics; empty follows `SIGRA_LANG` |

Changing a setting restarts the server. The command **Sigra: Restart the language server** does it
by hand.

## Tests

```bash
cd integrations/vscode && npm install && npm test
```

`npm test` tokenizes Sigra code with the grammar, using the TextMate engine VS Code uses, and
checks that every keyword of the compiler's lexer is highlighted; it also runs the client's logic
against stand-ins for the editor. `cargo test` in `compiler/` checks the manifest and that the
client starts `sigra lsp`. The server itself is tested in `compiler/tests/lsp.rs`.
