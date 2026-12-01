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

Licensed under the Apache License, Version 2.0; see `LICENSE` and `NOTICE`. In short, you may use, change and
share this code, including in commercial and closed-source products, provided you keep the copyright and
license notices and mark files you changed. The license includes an express patent grant. Programs you write in
Sigra and compile with this compiler are yours, under any license you choose.

Contributors keep the copyright in their contributions and license them under the same terms; see
`CONTRIBUTING.md`.

License history: until 2026-12-01 this repository was published under AGPL-3.0-only (and briefly under MIT).
Copies obtained under those licenses keep those terms. From 2026-12-01 the repository is licensed under
Apache-2.0.

This covers this repository only (the compiler, runtime, standard library, specification, Sigra Wire, the word
registry and the preview). EdgeBot, its strategies and its Decision Replay are not part of it.

## Trademark

"Lina Sigra", "Sigra Code" and "Sigra Wire" are trademarks of Jahf Mark Aldonza. The Apache License does not
grant permission to use these names (section 6): a changed version must not be presented as the official
Lina Sigra.
