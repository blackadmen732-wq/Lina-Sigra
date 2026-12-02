# Sigra review on GitHub

`sigra-review.yml` runs [`sigra review`](../../docs/AGENT_INTERFACE.md#sigra-review) on every pull
request. It is a template: it does nothing until a person with admin rights turns it on. The
review only reads, builds and tests; it never merges, pushes or changes code.

## What it does

For each Sigra project (a directory with a `sigra.toml`) that a pull request touches, the
review compares the pull request with its merge base and reports, with files and lines:

- errors, explained: the compiler's diagnostic and the error index's text (ownership errors
  included), and the compiler's fix when it has a verified one;
- effects the program gains, each with the call path that explains it; foreign code it starts to
  trust; new `unsafe` code;
- contract clauses removed or added; tests removed or edited;
- failing tests, each marked as a regression (it passed before the change), a new test, or a test
  that was failing already;
- for failing tests, where the fault probably is and, when the repair engine finds one, a
  verified fix as a diff: a change with which the tests pass and the program's effects stay the
  same;
- what the change does: files, functions, types, constants and calls.

The verdict is **looks good** or **needs attention**, with the reasons. It appears in three
places:

- as annotations on the lines of the pull request;
- in the job summary;
- as one comment on the pull request, which later runs update rather than repeat.

The check fails when the verdict is "needs attention", so the pull request shows it. Whether a
failed check blocks merging is up to the repository's branch protection rules.

## Turning it on

1. Copy the template into the repository's workflows:

   ```bash
   mkdir -p .github/workflows && cp integrations/github/sigra-review.yml .github/workflows/
   ```

2. Check that GitHub Actions is enabled (Settings → Actions → General). Workflows on private
   repositories use the account's Actions minutes.
3. In another repository, set `SIGRA_REF` in the workflow to a release tag or a commit of Lina
   Sigra, so that the compiler does not change under the review. In the Lina Sigra repository
   itself, the workflow builds the compiler of the pull request.
4. Optionally, make the check required in the branch protection rules ("Sigra review / review").

To make the review advisory only, delete the "Verdict" step: the check then always passes,
and the comment and the annotations still say what needs attention.

## Approving what the review flags

The review flags what a person should decide on. The flags in the `sigra review` line of the
workflow approve each kind of finding for every pull request:

| Finding | Flag |
| --- | --- |
| a new effect | `--allow-effect net` (a parent covers its children; repeat or use commas) |
| newly trusted foreign code | `--allow-foreign` |
| new `unsafe` code | `--allow-unsafe` |
| a removed or changed contract clause | `--allow-contract-changes` |
| a removed or edited test | `--allow-test-changes` |

To approve one pull request without changing the workflow, a maintainer merges it despite the
verdict. The comment keeps the record of what was approved.

Other flags: `--max N` sets how many candidate fixes to try per program (100 by default; `0`
only localizes the fault), and `--fix-time SECS` limits the search (120 s by default). Tests
run with the effects and the time limit in each project's `sigra.toml`.

## Security

The review builds and runs the code of the pull request, as any test workflow does. The
workflow is set up for that:

- **The trigger is `pull_request`, never `pull_request_target`.** For a pull request from a
  fork, GitHub runs the jobs with a read-only token and no secrets.
- **Two jobs.** `review` runs the code with only `contents: read`. `comment` posts the report
  and never runs the code; it needs `pull-requests: write` and `issues: write`.
- `persist-credentials: false` keeps the token out of the checkout.
- Values from the pull request reach the scripts through environment variables, never by
  expansion inside a script.
- Text from the program (test names, panic messages) appears in the comment as inline code, so
  it cannot mention people or add HTML.

Two consequences follow:

- **Forks get no comment.** On a pull request from a fork, the comment step cannot write, so it
  is skipped. The annotations and the job summary still show the review.
- **Action versions are tags.** The actions are pinned to major versions (`@v4`). To pin them to
  commits, replace each tag with a full commit hash.

## Running it locally

The same review, for a branch compared with `main`:

```bash
sigra review --all --base $(git merge-base origin/main HEAD)
```

`--markdown` prints the comment, `--json` gives the review to an agent, and `--annotations`
prints the GitHub workflow commands.
