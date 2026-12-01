# Lina Sigra

Lina Sigra is becoming an independent, compiled, statically typed systems language. This branch
is the 0.3 foundation work: see `docs/AUDIT.md` for the audit of the existing code.

The original Sigra Code 0.2 preview (Python interpreter, Sigra Wire codec and the word registry)
now lives, unchanged and runnable, in [`preview/`](preview/README.md):

    cd preview
    python3 sigra.py examples/sela.sg
    python3 -m unittest discover -s tests

## License

Copyright (c) 2026 Jahf Mark Aldonza.

Licensed under the GNU Affero General Public License v3.0 only (AGPL-3.0-only); see `LICENSE`. In short:
you may use, study, change and share this code; if you share it or a changed version, or run a changed version
for others over a network, you must make the full source available under the same license, keep this copyright
notice, and mark what you changed. The license also includes a patent grant.

For a different license (for example, to use Lina Sigra inside a closed product), contact the copyright holder.

This covers this repository only (Sigra Code, Sigra Wire and the word registry). EdgeBot, its strategies and
its Decision Replay are not part of it.

## Trademark

"Lina Sigra", "Sigra Code" and "Sigra Wire" are trademarks of Jahf Mark Aldonza. The license covers the code,
not the names: a changed version must not be presented as the official Lina Sigra.
