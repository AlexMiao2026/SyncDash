# SyncDash test selection audit

2026-12-31 · First standalone review · Snapshot `40f59ac` on `main`

[Implementation plan](plan.md) · [Verification matrix and ledger](verification.md) · [Current selection contract](../../docs/TESTING.md)

**Fix incomplete handoffs before reducing work.** The first useful reduction is a narrower edit loop for one isolated module. Repeated Rust discovery is a second candidate, subject to evidence that the inventory stays exact. No source case has been established as redundant. This review covers repository declarations, static selection and existing local history. It did not execute tests, compile code, access endpoints or measure performance.

## Baseline and evidence limits

| Unit at this revision | Count | How to interpret it |
|---|---:|---|
| Tracked paths in the selection survey | 1,165 | Single-path inputs from Git, excluding personal notes |
| Suite owners | 64 | Direct Node test and audit selectors are additional entry points |
| Rust product and integration declarations | 950 | 886 under `Dev/`, 64 under `tests/`. Counts of `#[test]` include conditional and ignored cases |
| Builder adapter declarations | 19 | Separate `tools/builder/src/` verification with a positive pass count |
| Node behavior declarations | 238 | Top-level `test(` calls in 44 `Script/tests/*.test.mts` files |
| Node audit declarations | 22 | Same count in six `Script/audits/*.audit.mts` files |

These counts cannot establish how many cases a particular host will run. The 954-case result in [the testing guide](../../docs/TESTING.md#reference-measurements) describes `9c1de05`. Only compiled, non-ignored Rust names per target and parsed Node names per file establish current executable scope. Bindings, lint, format, typecheck, review and separate evidence have distinct outcomes.

```text
modules/*/suite.json + policy.json -> generate.mts -> matrix.json
Git inputs + intent -> select -> checkpoint -> executor rechecks scope
                                              |
                           discover + tool versions -> task receipt?
                                              |        hit / fresh
                                    reread inputs -> history + Builder decision
```

[Suite compilation](../../tools/builder/testing/catalog.mts) owns the conversion of stable IDs to native selectors. [Selection](../../tools/builder/testing/selection.mts) already deduplicates checks and expands workspace children. [Rust discovery](../../tools/builder/testing/rust.mts) unions overlapping prefixes per target. [Execution](../../tools/builder/testing/runner.mts) calls the full suite once at L3. Adding a second deduplication pass over command strings would miss the problems below.

## A1. A matching level can conceal pending work

For each tracked path, compare the sets from `select(matrix, {paths: [path], stage})` at `iterate` and `handoff`. **329 of 1,165** had equal selected levels and at least one extra handoff check or separate lane. The survey supplied no diff content, dynamic export detection, package classification, deletion, explicit modules, flags or requested minimum. It counts paths, not observed incorrect builds. Review and impact prerequisites can add more differences at [checkpoint](../../tools/builder/testing/checkpoint.mts).

- `Dev/typescript/core/domain/runs/logs.ts` stays L1. Iteration can run only `ui:log-parsing`. Handoff adds `typecheck`.
- `Dev/typescript/styles/results.css` stays L0. Iteration sees `review`. Handoff also requires review confirmation and a decision on `visual`.
- With `--module`, iteration can exclude entire paths. An omitted archive binding change still requires L3 at handoff even if all visible rows look complete.

[The CLI](../../tools/builder/testing/cli.mts#L167) derives partial coverage from unverified lanes and the maximum pending level. Iteration can omit lanes before that comparison. Its [publication logic](../../tools/builder/testing/cli.mts#L53) permits continuation for passed, reused and skipped outcomes. A local success may therefore issue `canContinue: true` for incomplete work. The text saying “Preliminary only” cannot protect a machine consumer. See P1.

## A2. Twelve source-to-test relationships need review

Resolve named value imports from `#core/` and `#ui/` in the 44 behavior files using [package imports](../../package.json). Exclude type-only clauses and specifiers. Deduplicate by source path and importing test file. Compare each source's handoff checks, including group expansion, with `ui:<importing file stem>`. **12 of 68 pairs** lack that direct selector. The [policy audit](../../Script/audits/testing-policy.audit.mts) checks that test files select themselves. That direction does not establish which source changes select the tests.

| Source relative to `Dev/typescript/` | Owner | Missing direct selectors |
|---|---|---|
| `ui/features/roots/model/configPills.ts` | roots | `ui:config-pills` |
| `core/domain/jobs/formSchema.ts` | job-editor | `ui:settings-authority` |
| `core/types/generated/comparePlanRuleVectors.ts` | ipc | `ui:compare-plan-rules` |
| `core/types/generated/rigorPresets.ts` | ipc | `ui:job-fields` |
| `core/application/operations/operationReview.ts` | apply-review | `ui:compare-workspace` |
| `ui/features/apply-review/model/applyReviewTotals.ts` | apply-review | `ui:compare-workspace` |
| `core/domain/compare/plan.ts` | plan-contract | `ui:compare-workspace`, `ui:operation-review` |
| `core/application/compare-workspace/compareWorkspaceModel.ts` | workspace | `ui:recorded-compare`, `ui:run-scope` |
| `core/application/compare-workspace/compareWorkspaceExecution.ts` | workspace | `ui:run-scope` |
| `core/infrastructure/preferences/compareWorkspacePreferences.ts` | workspace | `ui:run-scope` |

For example, changing the inclusive warning threshold in the pill renderer can leave root-editor tests green. Accepting fractional retention in settings can leave job-form round trips green. Both have existing direct witnesses. Some imports may only construct fixtures. Inspect their assertions before broadening a rule. This survey excludes transitive imports, relative paths, dynamic imports, helper modules and type-only uses. It makes no claim of complete behavioral coverage.

## A3. A directory rule misses its sibling file

[Policy overlays](../../tools/testing/policy.json#L11) match the `Dev/src/application/run/e2e/openssh/` directory at L3 with loopback and live SFTP decisions. The sibling [openssh.rs](../../Dev/src/application/run/e2e/openssh.rs) defines the ignored macOS loopback entry, yet gets only orchestration L2 without those decisions. The similarly named production SFTP client under `base/fs/vfs/sftp/` has its own valid rule.

[lanes.rs](../../Dev/src/application/run/e2e/lanes.rs#L232) defines ignored SFTP, SMB, FTP, FTPS and exFAT cases. Its overlay lists only live SFTP alongside local conformance. The neighboring `unicode.rs` has a different scope. A changed SMB fixture can therefore pass local selection without any SMB evidence decision. Adding an applicability question must never execute an ignored case.

## A4. Receipt reuse still pays for discovery

[CLI preparation](../../tools/builder/testing/cli.mts#L137) discovers names and calls [environment](../../tools/builder/testing/evidence.mts) before reading an opt-in task receipt. At L3, core, CLI, desktop, apply_ops, pack_roundtrip and version_restore each request the full and ignored lists. That is **12 Cargo list invocations plus Cargo and rustc version queries**, even on a matching receipt. Listing can compile. The receipt key currently includes the resulting inventory. Moving the lookup earlier without equivalent identity would allow stale names or a newly ignored test to escape.

Existing project history from 2026-12-30 00:00 through 2026-12-31 23:33 UTC contains seven successful `Inventory and toolchain` steps in tiered macOS records. Sorted durations in milliseconds were 43, 78, 89, 99, 189, 20,605 and 110,033. Median **0.099 s**, sum **131.136 s**. The largest step belonged to a failed run and the next to a partial run. These mixed steps include more than list calls. They do not identify cache state or a universal bottleneck. No time saving can be assigned to a proposed change from this sample.

## A5. Narrow the edit loop selectively

[Results](../../tools/testing/modules/results/suite.json) selects grouping, geometry, display paths and recorded Compare for an isolated `virtualGeometry.ts` edit. Its two production hooks project rows and scope folders. The direct geometry file exercises scroll projection. Inspect row-boundary coverage before proposing a one-file iteration. Keep all four at handoff and restore consumers for boundary changes. A shared formatter is a poor first candidate because logs, progress, grouping, jobs and views import it.

Retain Apply authorization, stale Compare rejection, Run Scope membership, archive and restore transactions, interruption recovery, permissions, wire drift, host-specific behavior and recorded-fixture privacy. Different failure modes under a shared selector are independent protections. Any future removal needs a named surviving assertion and an independently demonstrated failure it still catches.
