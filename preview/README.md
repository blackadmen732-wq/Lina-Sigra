# Sigra Code 0.2 preview (Python)

This folder is the original Lina Sigra preview, kept working and unchanged:

- **Sigra Code 0.2**: a small interpreter for programs written with Eldorian keywords
  (`es`, `se`, `o`, `sava`, `fora`, `toma`, `dela`, `norae`, ...).
- **Sigra Wire**: the Eldorian text codec with CRC-16 packets (`lina_sigra.py`, `sigra_runtime.py`).
- **The word registry**: `lina_eldoria_lexicon.json`, byte-for-byte the same as EdgeBot's copy.

It is the experimental starting point, not the permanent language. The compiled language that
replaces Sigra Code lives in `../compiler` and is specified in `../spec/SPEC.md`. Sigra Wire and the
word registry carry forward: they will be ported out of Python, not dropped (see `../PLAN.md`).

## Run a program

Use Python 3.8 or newer, from this folder:

    cd preview
    python3 sigra.py examples/sela.sg
    python3 sigra.py examples/fibonacci.sg
    python3 -m unittest discover -s tests

A Sigra Code program looks like this.

    risk es 91
    se risk >= 80:
        sava "PAUSE"
    o:
        sava "WATCH"

Use "es" to assign a value and "=" to compare expressions. "o" combines
conditions and "o:" starts an else block. Start a comment with "--" at the
beginning of a line or after a space.

The parser reports errors against the original Sigra line. It accepts numbers,
strings, booleans, flat lists, arithmetic, comparisons, branches, loops, top-level
functions, and the built-in statements used in the bundled examples. "risa"
reads text. Blocks use spaces for indentation.

The interpreter evaluates Sigra statements directly. This preview uses Python
as its implementation language and has no Python expression fallback. Arbitrary
Python functions, object attributes, and imports are outside the grammar.
Run reviewed examples locally. This preview has limits on execution steps,
function depth, and output, and has not been reviewed as a security sandbox.

## Built-in helpers (v0.2)

    sava "risk " + letra(91)        -- letra (letter): a number, vora/falsa or nul as text
    sava lorga([35, 62, 91])        -- lorga (long): the length of a list or a text
    x es [1, 2] + [3]               -- lists join with +

"+" stays strict: text joins only with text, so "risk " + 91 is an error that tells you to use letra(...).
Built-in names can't be redefined. A list holds at most 1,000 values.

Limits are set by whoever runs the program (the host): run(source, steps=..., output=..., depth=...).
From the command line, use --steps (default 10,000). python3 sigra.py --version prints the version.

## Sigra Wire

    python3 lina_sigra.py encode "Crème brûlée -12.5"
    python3 lina_sigra.py decode "1001 2030 0098 0099"

The decoder requires a complete message frame and reports bad tokens. Negative
decimals stay together. Accented French text survives NFC normalization and
unknown words use the data marker 0092. The text codec normalizes case and
punctuation.

An instruction such as 'pesa @starline "Mi ama Eldoria."' prints a local packet.
The crc16-ccitt-v1 packet uses the order-sensitive CRC-16 from EdgeBot PR #32,
over the UTF-8 bytes of its tokens joined by single spaces. The CRC covers token
text, including unknown words. Destination metadata, sender identity, and
authorization belong to the host. There is no network transport in this preview.

## Word registry and bot rules

The bundled registry matches EdgeBot's copy byte for byte. In Code, "es" assigns
a value. In existing EdgeBot rules, "es" is the comparison word. The rules grammar
and Decision Replay receipts stay with EdgeBot. Use the exact evaluator version
identified by a saved receipt to replay it.

## License

Same as the repository: Apache License 2.0, copyright (c) 2026 Jahf Mark Aldonza. See `../LICENSE`, `../NOTICE` and `../README.md`.
