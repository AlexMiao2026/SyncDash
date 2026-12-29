# Builder and test ownership

```text
tools/builder/config/targets.json + tools/testing/parameters.json -> parameters.json
tools/testing/{policy.json,modules/*/suite.json} -> matrix.json -> selector -> native runner
tests/apply_ops.rs -> apply_ops/{copy,moves,move_failures,retention,execution,...}
Script/tests/compare-workspace*.test.mts -> compareWorkspaceFixtures.mts
```

1. Preserve the five registered build targets, defaults, test controls and native recipes.
2. Split the 64 owners from global policy and preserve historical checkpoint replay.
3. Keep all 42 Apply and 24 workspace cases discoverable. Keep the two ledger names at the root.
4. Check generated inputs, routing, direct selectors, type safety and affected local tests.
   Exclude live endpoints, release work and full regression.

## Verification

- Compared against `b450d26`. All 42 Apply and 24 workspace test bodies match.
  The old parameters and all 64 owners retain their values, checks and floors.
  The testing, workspace and Apply owners also cover their new sources.
- Ran `node --experimental-strip-types tools/builder/generate.mts` and reviewed the diff.
  The generated matrix retains the original acceptance examples and includes the workspace file group.
- Previewed `python3 -B tools/builder/test.py plan --reviewed` and ran
  `python3 -B tools/builder/test.py run --reviewed` with `RUN_HISTORY_SOURCE=codex`.
  Mac arm64 L2 handoff passed 224 cases across three Rust targets and 13 Node files.
  Formatting, core Clippy, typechecking and the policy audit passed.
  Run `run-625a888bb20c48dc84bc02b34cae5f42` took 44.5 seconds in history with no reuse.
  This note was added afterward.
- No Windows, live transfers, full regression, packaging or installation checks were run.
