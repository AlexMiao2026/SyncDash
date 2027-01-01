# Phased reduction of SyncDash test work

2026-12-31 · Local implementation complete · See the ledger for conditions and held checks

[Audit and counterexamples](audit.md) · [Numbered verification matrix and ledger](verification.md) · [Existing test workflow](../../docs/TESTING.md)

Fix selection and reporting first. Reduce the number of checks during edits only where the handoff remains complete. Treat performance work as conditional on comparable measurements. There is no case deletion target.

```text
P0 baseline -> P1 handoff -> P2 consumers -> P3 separate evidence
                                                |
                     P4 focused iteration <-----+
                     P5 measurement -> P6 discovery decision
                                      |
                     P7 reconciliation -> P8 handoff
```

All file references start at the repository root. Runner files live in [tools/builder/testing/](../../tools/builder/testing/) and Node tests in [Script/tests/](../../Script/tests/). Policy means [tools/testing/policy.json](../../tools/testing/policy.json). Edit suite declarations and policy together with any affected examples. Run the existing [generator](../../tools/builder/generate.mts) for changed declarations and review its outputs. Never hand-edit `tools/builder/testing/matrix.json`. Replay the base examples as well as the new ones. Roll back only the phase's changes and regenerate from the restored declarations. Preserve concurrent edits and prior safety fixes.

## P0. Freeze the comparison

- **Change** the [ledger](verification.md#phase-ledger) and document the comparison method in `docs/TESTING.md`. Record revision, intended paths, host, mode, flags, stage, selection, required reviews and external decisions. Distinguish declarations, resolved cases, executed work and reused evidence.
- **Scope** Retire the historical 954-case count as a current acceptance target. Keep that measurement with its revision. Delete no tests.
- **Verify and exit** with V01–V02. Reproduce the static snapshot or explain drift by path. Preserve positive and negative selections for every later pilot.
- **Rollback** any incomparable reference data. Repeat only the affected baseline extraction against the agreed revision.

## P1. Stop incomplete iteration from clearing handoff

- **Change** `tools/builder/testing/selection.mts`, `checkpoint.mts` and `cli.mts` with `Script/tests/test-selection.test.mts` and `test-runner.test.mts`. Derive the unrestricted handoff from the original changes and intent using the same pure rules. Report missing paths, checks, reviews, impact declarations, risk floors and lanes separately. Preserve the user's narrow iteration and its local exit code. Keep iteration preliminary in CLI JSON, both histories and the Builder receipt, including a matching task hit. Keep true no-change handling distinct.
- **Scope** Stop using the numeric maximum as the sole completeness decision. Retain it for cost display. Keep review, full authorization and staged drift gates. Do not schedule the comparison plan.
- **Verify and exit** with V03–V06. Every incomplete iteration reports `canContinue: false`. A subsequent independently evaluated complete handoff can pass.
- **Rollback** the detailed comparison if inconsistent. Keep a conservative stop on preliminary continuation and require an explicit handoff.

## P2. Repair direct consumer selection

- **Change** policy, `Script/audits/testing-policy.audit.mts` and `Script/tests/test-selection.test.mts`. Classify all 12 pairs in A2 against the actual assertions. Add exact-path overlays for confirmed consumers at the existing floor. Start with `configPills.ts` and `formSchema.ts`. Include generated vector consumers while retaining bindings and typecheck. Preserve the four children of the workspace group. Record any fixture-only exception with a named alternative and rationale. Use existing TypeScript parsing support for a maintained import check if it can distinguish value imports reliably.
- **Scope** Avoid module-wide additions when only a specific file needs a consumer. Keep existing owners, group expansion and all named assertions. Adding only to `also` leaves L1 handoffs uncovered.
- **Verify and exit** with V07–V09. Each pair has an explicit disposition. Every required selector appears once and neighboring files avoid unrelated additions.
- **Rollback** incorrect overlays individually. Keep unresolved consumer checks explicit at handoff and suspend narrowing that owner.

## P3. Match fixture files to the right evidence decisions

- **Change** policy, `Script/tests/test-selection.test.mts` and `docs/TESTING.md`. Add the exact E2E `openssh.rs` path to the existing directory's L3 rule. Split `lanes.rs` from `unicode.rs` for applicability. Keep SFTP and conformance, add existing SMB, FTP and FTPS lane names to the former and declare a distinct exFAT volume decision. Record why an optional lane does not apply or why required evidence is unavailable.
- **Scope** Stop treating live SFTP as the only backend decision for the shared fixture. Preserve production SSH rules, ignored status, mandatory flags and separate authorization for each live or loopback action.
- **Verify and exit** with V10–V12 using plans and synthetic decisions only. Every requested backend is visible. A missing required result stays unverified.
- **Rollback** any overbroad match. Keep a manual backend checklist for unresolved paths and withhold a complete handoff for missing required evidence.

## P4. Pilot a smaller geometry iteration

- **Change** `tools/testing/modules/results/suite.json`, `tools/builder/testing/catalog.mts`, `selection.mts`, policy and `Script/tests/test-selection.test.mts` only if the pilot justifies a path-specific iteration subset. First use the existing direct `Script/tests/virtual-geometry.test.mts` entry for a focused edit. Inspect `useVirtualRows.ts`, `useVirtualScopeFolders.ts` and `virtualGeometry.ts`. Cover row lookup at exact offsets and bounded scroll projection before enabling automatic narrowing.
- **Scope** Remove grouping, display-path and recorded-compare from the isolated geometry edit loop only. Keep those three at handoff, typechecking, presentation evidence, boundary consumers and the full mixed-path union. Never narrow a shared formatter, changed hook, requested higher level or unresolved dependency through this rule.
- **Verify and exit** with V13–V14. Show four Node files becoming one in this iteration and zero lost handoff obligations. If selection overhead outweighs the benefit, retain explicit direct iteration and close the automatic proposal as declined.
- **Rollback** the subset and any unused schema extension. Restore the four-file route from the suite.

## P5. Measure preparation separately

- **Change** `tools/builder/testing/cli.mts`, `tools/builder/testing/runner.mts`, `tools/builder/testing/rust.mts`, `tools/builder/testing/evidence.mts` and `Script/tests/test-runner.test.mts` to record bounded counters for Node parsing, per-target listing, version queries, receipt lookup and input recheck. Keep the current history envelope and one record per run in each destination. Keep identifiers and raw output private.
- **Scope** Exclude double-counted elapsed time across nested steps. Retain diagnostic attribution, queue time separately, current host checks and full input fingerprints. Do not add a cache in this phase.
- **Verify and exit** with V15–V16. Compare matched local workloads in isolation. Advance to P6 only if duplicate discovery is material and distinguishable from compilation and queue delay.
- **Rollback** intrusive instrumentation if it perturbs the workload or breaks history consumers. Keep the baseline and decline an unmeasurable optimization.

## P6. Reduce discovery only with equivalent inventory evidence

- **Change** `tools/builder/testing/rust.mts`, `tools/builder/testing/runner.mts`, `tools/builder/testing/evidence.mts` and `Script/tests/test-rust.test.mts` conditionally. Evaluate one Cargo resolution per selected target followed by both list operations on that exact compiled test artifact. Require the same target, profile, features, runtime environment and runner semantics on each supported host. If equivalence is unavailable, retain Cargo for both lists. Evaluate any cross-run inventory reuse separately and require a complete identity before skipping discovery.
- **Scope** Remove only demonstrably redundant Cargo setup. Preserve both list results, ignored subtraction, each prefix check, exact target/name identity, tool versions, eight-hour task limit, explicit opt-in, current lane review and the final input reread. No receipt keyed solely by revision, count or timestamp.
- **Verify and exit** with V17–V19. Require identical inventories and outcomes, fewer measured invocations and reproducible elapsed benefit without higher resource cost. A documented no-change decision is valid if these conditions fail.
- **Rollback** to the current discovery path and invalidate evidence from an incompatible format. Replan with fresh discovery. Do not discard unrelated task records.

## P7. Reconcile actual execution and preserve failure witnesses

- **Change** `tools/builder/testing/runner.mts`, `tools/builder/testing/node.mts`, `tools/builder/testing/suites.mts` and `Script/tests/test-runner.test.mts` where the full output loses file or target identity. Use structured results or independently scoped groups for equal names. Keep the one full command and shared suite definitions. Compare failures as well as successful totals.
- **Scope** Remove only duplicate invocations with identical target, case, environment and obligations. Remove no behavioral assertions on the strength of equal names. Retain adapter checks, binding drift, typecheck, lint, format, recovery, authorization, privacy and host decisions outside any covered subset.
- **Verify and exit** with V20–V22. A duplicate name from the wrong file or target cannot replace a missing case. Existing independent checks still run once.
- **Rollback** a faulty parser. Treat ambiguous full results as unverified and require scoped evidence before relying on them.

## P8. Reconcile policy, costs and final handoff

- **Change** `docs/TESTING.md`, `docs/local-development.md` where the workflow changes, and the ledger. Review `tools/builder/config/workloads.json` if check IDs changed. Compare baseline and candidate selections for all affected inputs. Include negative controls, measured costs, declined optimizations and residual coverage gaps.
- **Scope** Remove superseded instructions only after replacement is demonstrated. Preserve historical observations, existing review controls, task opt-in, authorization and one execution per identical obligation. Keep the complete regression available at the required checkpoint.
- **Verify and exit** with V23–V25. Record focused results, separately authorized evidence and any blocked work. Publication requires an exact staged plan when separately requested. A green local run cannot substitute for absent platform evidence.
- **Rollback** the latest narrowing with unexplained differences, regenerate and verify affected routes. Keep the independent completeness fixes and document outstanding work.
