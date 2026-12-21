# Lina Sigra web preview

Build small fixed decision tables from Sigra functions. Node 22+ recommended. No npm packages required. Run from integrations/web.

~~~sh
node --test test.mjs
node sigra.mjs context pricing.sg discount
node sigra.mjs build pricing.sg pricing.json bc4b31a0b4323d0aea97b3ace66a42e640db09cf6c45f993edc6e22d109eb203 pricing.mjs
node --input-type=module -e "import {run} from './pricing.mjs'; console.log(run(100,20))"
python3 -m http.server 8080 --bind 127.0.0.1
~~~

Open http://127.0.0.1:8080/demo.html for the browser example. The Node command prints 8000 cents. To try a failure, change the minus before discount to plus in a scratch copy and build against the same digest. Expect 8000 vs 12000 and the line of the expression. This locates the failing calculation, not necessarily its underlying cause.

## Using the output

Copy pricing.mjs and pricing.d.mts together into a Next.js app. Import { run } from './pricing.mjs' in the relevant module. Handle RangeError for unapproved inputs. Client bundles expose the table. Keep private rules server-side and recompute authoritative totals there. Never trust a price returned by a browser.

## Supported language

An independent restricted frontend reads top-level fn definitions with Int parameters and Int result, // comments, one expression per body, nonnegative safe integer literals, identifiers, parentheses, calls, +, - and *. No unary minus, recursion, effects, generics, imports or inline contracts. No native compiler required. The parser is not a replacement for native type checking. Only reachable functions are evaluated. Evaluation uses BigInt with safe JS integer bounds on inputs, intermediates and results. The build limits input tokens, evaluated expressions and case count. Use trusted local builds.

The external JSON contract lists each allowed tuple followed by the expected answer. Every listed input is evaluated and compared exactly before emitting a lookup module. Unlisted inputs always throw. This is deliberately finite and unsuitable for broad numeric domains or secrets. No general proof, anti-hardcoding guarantee or automatic optimality claim. Output grows with case count. maxBytes caps raw module size.

## Trust and diagnostics

After independent review, node sigra.mjs hash pricing.json prints the digest to pin in protected CI. Keep the expected digest, checker, tests and release permissions outside agent write access. Computing the expected digest from the candidate during CI defeats the check. Use a clean staging directory, stop on any nonzero exit, and promote only the artifact from a successful build. Existing output survives a failed build. This preview does not configure CI or enforce repository permissions.

context reads one source and emits just the requested function, direct callees, transitive callers and a revision digest. For full projects, run the existing native sigra index FILE and sigra index --check FILE first, then run node sigra.mjs trace /path/to/.sigra/index.json NAME with the exact indexed function name. The reader reports up to 20 adjacent edges and rejects incomplete indexes. It does not check freshness itself. Treat output as project-private. Source byte counts do not measure model token savings.

## Reproduce the hackathon demo

Run these from integrations/web with Node.js 22 or newer.

~~~sh
node tour.mjs
node --test test.mjs
node bench.mjs
~~~

The tour injects a wrong sign in memory, checks for the expected failure and runs the corrected module. It never edits pricing.sg. The browser lab shares core.mjs and loads the contract locally. Its UI is for experimentation, without digest enforcement. Use the CLI and an independently retained digest for reviewed builds.

Small contracts (up to eight cases and four arguments) now use direct comparisons if they fit the byte budget. Otherwise the builder uses the indexed fallback. The generator optimizes the approved input table only. Unused code is excluded from the generated runtime, not deleted from source.

baseline.mjs is the previous emitted pricing module. bench.mjs compares it with pricing.mjs using identical deterministic inputs, two warmups, eleven alternating timed rounds and a checksum comparison. results.json is one recorded run for the lab display. To refresh it after a successful test run, redirect node bench.mjs output to results.json. Numbers depend on the machine. The timing excludes compilation, invalid inputs and UI work. The source excerpt byte count excludes metadata and is not a token count.
