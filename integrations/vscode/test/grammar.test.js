// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
//
// Tokenizes Sigra code with the grammar, using the TextMate engine VS Code itself uses, and
// checks the scopes of the interesting tokens.

const assert = require("assert");
const fs = require("fs");
const path = require("path");
const vsctm = require("vscode-textmate");
const oniguruma = require("vscode-oniguruma");

const root = path.join(__dirname, "..");
const wasm = fs.readFileSync(require.resolve("vscode-oniguruma/release/onig.wasm")).buffer;

async function grammar() {
  await oniguruma.loadWASM(wasm);
  const registry = new vsctm.Registry({
    onigLib: Promise.resolve({
      createOnigScanner: (p) => new oniguruma.OnigScanner(p),
      createOnigString: (s) => new oniguruma.OnigString(s),
    }),
    loadGrammar: async () => vsctm.parseRawGrammar(fs.readFileSync(path.join(root, "syntaxes/sigra.tmLanguage.json"), "utf8"), "sigra.tmLanguage.json"),
  });
  return registry.loadGrammar("source.sigra");
}

// every token of every line, as [text, innermost scope, all scopes]
function tokenize(g, text) {
  let stack = vsctm.INITIAL;
  const out = [];
  for (const line of text.split("\n")) {
    const r = g.tokenizeLine(line, stack);
    for (const t of r.tokens) {
      out.push([line.slice(t.startIndex, t.endIndex), t.scopes[t.scopes.length - 1], t.scopes]);
    }
    stack = r.ruleStack;
  }
  return out;
}

function scopeOf(tokens, text, nth = 0) {
  const found = tokens.filter((t) => t[0].trim() === text);
  assert.ok(found.length > nth, `no token ${JSON.stringify(text)} in ${JSON.stringify(tokens.map((t) => t[0]))}`);
  return found[nth][1];
}

const SAMPLE = `import util.text

/* a block comment /* nested */ still a comment */
pub struct Account {
    pub owner: String,
    balance: Int,
}

pub fn withdraw(mut a: Account, amount: Int) -> Result<Int, String> uses console, fs.read
    requires amount > 0
{
    if a.balance < amount { return Err(f"short by {amount - a.balance:?}") }
    a.balance -= amount
    println("done\\n")   // a line comment
    Ok(0x1F + 1_000 + 2.5e3.to_int())
}

test "withdraw refuses overdrafts" panics "precondition failed" {
    let x = None
}
`;

(async () => {
  const g = await grammar();
  const t = tokenize(g, SAMPLE);
  assert.strictEqual(scopeOf(t, "import"), "keyword.control.import.sigra");
  assert.strictEqual(scopeOf(t, "util.text"), "entity.name.namespace.sigra");
  assert.strictEqual(scopeOf(t, "still a comment"), "comment.block.sigra");
  assert.strictEqual(scopeOf(t, "pub"), "storage.modifier.sigra");
  assert.strictEqual(scopeOf(t, "struct"), "keyword.declaration.type.sigra");
  assert.strictEqual(scopeOf(t, "Account"), "entity.name.type.sigra");
  assert.strictEqual(scopeOf(t, "String"), "support.type.primitive.sigra");
  assert.strictEqual(scopeOf(t, "withdraw"), "entity.name.function.sigra");
  assert.strictEqual(scopeOf(t, "mut"), "storage.modifier.sigra");
  assert.strictEqual(scopeOf(t, "Result"), "support.type.sigra");
  assert.strictEqual(scopeOf(t, "uses"), "keyword.other.uses.sigra");
  assert.strictEqual(scopeOf(t, "console, fs.read"), "support.constant.effect.sigra");
  assert.strictEqual(scopeOf(t, "requires"), "keyword.other.contract.sigra");
  assert.strictEqual(scopeOf(t, "if"), "keyword.control.sigra");
  assert.strictEqual(scopeOf(t, "Err"), "support.constant.variant.sigra");
  assert.strictEqual(scopeOf(t, "short by"), "string.interpolated.sigra");
  assert.strictEqual(scopeOf(t, "amount", 1), "meta.interpolation.sigra");
  assert.strictEqual(scopeOf(t, ":?}"), "punctuation.section.interpolation.end.sigra");
  assert.strictEqual(scopeOf(t, "-="), "keyword.operator.assignment.sigra");
  assert.strictEqual(scopeOf(t, "println"), "entity.name.function.call.sigra");
  assert.strictEqual(scopeOf(t, "\\n"), "constant.character.escape.sigra");
  assert.strictEqual(scopeOf(t, "// a line comment"), "comment.line.double-slash.sigra");
  assert.strictEqual(scopeOf(t, "0x1F"), "constant.numeric.hex.sigra");
  assert.strictEqual(scopeOf(t, "1_000"), "constant.numeric.integer.sigra");
  assert.strictEqual(scopeOf(t, "2.5e3"), "constant.numeric.float.sigra");
  assert.strictEqual(scopeOf(t, "test"), "keyword.declaration.test.sigra");
  assert.strictEqual(scopeOf(t, '"withdraw refuses overdrafts"'), "entity.name.function.test.sigra");
  assert.strictEqual(scopeOf(t, "panics"), "keyword.other.panics.sigra");
  assert.strictEqual(scopeOf(t, "None"), "support.constant.variant.sigra");

  // every keyword of the compiler is highlighted as some keyword, constant or modifier
  const keywords = fs.readFileSync(path.join(root, "../../compiler/src/frontend/lexer.rs"), "utf8");
  const words = [...keywords.matchAll(/^\s+"([a-z]+)" => Tok::/gm)].map((m) => m[1]);
  assert.ok(words.length > 25, "keywords not found in the lexer");
  for (const w of words) {
    const s = tokenize(g, `${w} `)[0][1];
    assert.ok(/^(keyword|storage|constant|variable\.language)/.test(s), `keyword ${w} has scope ${s}`);
  }
  // so are the reserved words, as errors
  assert.strictEqual(tokenize(g, "trait ")[0][1], "invalid.reserved.sigra");
  console.log("grammar: ok");
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
