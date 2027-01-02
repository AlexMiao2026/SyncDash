# SyncDash test selection

Use the [generated matrix](../tools/builder/testing/matrix.json) to match a change to business behavior. The
[planner and runner](../tools/builder/testing/) use the same rules. Run from the Git checkout
root with the dependencies in [package.json](../package.json) and the local Rust toolchain.
Plans and lists never compile or run tests. Execution uses local dependencies and
discovers exact cases after authorization, with Cargo offline. The registered build
recipe lives in [tools/builder/src](../tools/builder/src/main.rs). Use Builder App for product builds.

```sh
export RUN_HISTORY_SOURCE=cli  # Use codex or claude for the corresponding agent.
python3 -B tools/builder/test.py list --json
python3 -B tools/builder/test.py plan --paths Dev/typescript/styles/results.css --node commit --json
python3 -B tools/builder/test.py run --paths Script/tests/test-selection.test.mts --json
```

Omit `--paths` to select current changes. In shared checkouts, name the task's paths,
including both sides of moves. The runner still fingerprints the whole worktree.
Use `--stage publish` without explicit paths for staged verification. The nodes
`edit`, `commit` and `push` use the same risk rules. `release` requires a milestone
and explicit full-suite authorization. CSS changes require diff and visual review.
TypeScript changes retain typechecking. Changes confined to known npm verification
commands use the testing rules. Frontend scripts use delivery checks. Dependencies
and other package changes keep the shared checks. Builder recipes require delivery
review and skip product Clippy. Settings UI changes reach Rust with
`--flag boundary` or a contract change. On Windows use `py -3` in place of `python3`.

## Execution modes

```text
test.py / npm test:changed -> selector -> Quick or Direct ----+-> native checks
                                       -> Standard -> Builder +-> project and host records
```

Use `plan` and then `run` with the same options. A small example is
`python3 -B tools/builder/test.py plan --paths Script/tests/byte-size-format.test.mts --json`.
Add `--mode standard` to queue it or `--mode direct --reason debug` for local diagnosis.
The optional reason is one of `debug`, `toolchain`, `offline` and `other`. Other text is
recorded as `other`. Set `RUN_HISTORY_SOURCE` explicitly before executing.

- **Quick** runs independently when every selected owner declares a local Quick check.
  The logs-ui module is eligible for its own Node check. A source change that adds
  typechecking returns to Standard. Unknown paths still block verification.
- **Standard** is the default for mixed checks, undeclared owners and broader work.
  A Builder worker executes once. CI and a standalone checkout without the bridge
  record independent execution as Direct.
- **Direct** runs locally without the queue. Any explicit mode preserves the selected cases,
  risk floor, review, host evidence and authorization requirements. Treat `execution.preferredMode`
  as guidance and `execution.executionMode` in a run as the actual route.

`list --json` shows each module and declared direct Node selector under `modules`.
Declare `"execution": { "preferredMode": "quick" }` in the owning suite or use
`nodeExecution` in the policy for files selected directly. A nonnegative integer
`expectedDurationMs` is an optional estimate for display. It never stops a run.

## Quick start

Start with the smallest fixture that reproduces the change. Run the affected local
checks first. A test plan, a full regression request and a performance flag all
leave real SSH transfers disabled.

```text
Edit -> affected local checks -> authorized regression if required
Live SSH request -> preview -> 8 files per device -> verify -> clean up
Stress request -> explicit scale and time budget -> separate measurement
```

For a [live SSH check](local-development.md#live-ssh-check), use one pass. Add only
the requested failure or update scenario. Stop on a failure, cancellation or budget
expiry and report what remains unverified. Never turn a routine check into a
sequence of larger runs. Use in-memory inputs for large row counts and test the
specific file boundary with the fewest real files possible.

```sh
npm run test:plan
npm run test:changed -- --stage iterate --module history
npm run test:changed
npm run test:plan -- --stage publish
```

Use the first command to inspect the current work. The second isolates one module during
edits. The third verifies the affected owners and consumers at handoff. The fourth previews
the staged commit after staging only the intended paths. Both commands accept `--help`.
They never stage, commit, push, dispatch CI, install dependencies or start a live sync.

| Option | Use |
| --- | --- |
| `--base REF` | Compare the merge base with HEAD and include current local changes. Defaults to HEAD. |
| `--staged` | Compare the index to HEAD. Publish implies this option. Worktree drift blocks verification. |
| `--stage STAGE` | Choose a checkpoint below. Handoff is the default. Classify always previews. |
| `--module OWNER` | Use a key under `rules` in the matrix. Repeat to add owners. Restriction to just those modules is available during iteration only. |
| `--level 0..3` | Raise the minimum for this run. A lower value cannot weaken a handoff. |
| `--flag NAME` | Declare change intent across the selected paths. Repeat for multiple boundaries. |
| `--reviewed` | Attest that the diff, links, policy changes and any removed tests were reviewed. |
| `--tooling-only REASON` | Explain a shared change with no runtime impact. Otherwise name affected modules or request L3. |
| `--allow-full` | Confirm an already authorized L3 execution. This option alone does not raise the level. |
| `--verified LANE=REFERENCE` | Record existing separate evidence for a listed lane. Use a non-sensitive reference. |
| `--omit LANE=REASON` | Exclude an inapplicable lane with a reason. Lanes required by explicit flags must be verified. |
| `--task ID` | Opt into local evidence reuse for a single task. Use the same unique ID for handoff and publication. |
| `--json` | Include selectors and inputs. Runs also include exact cases, the run ID and results. Use `npm run --silent test:plan -- --json` for machine output. |

For example, after a contract change preview `npm run test:plan -- --flag wire` and
run `npm run test:changed -- --flag wire`. For an authorized full release checkpoint,
use `npm run test:changed -- --stage milestone --allow-full` and supply any required
review or host evidence. With no changes, request a module or a milestone explicitly.

## Data flow

The local `run` and `npm run test:changed` entries submit their arguments to the shared Builder queue when installed. The selector recomputes the scope after admission. Node suites use at most four concurrent files and honor smaller task allocations. Preview, classification and CI remain independent. Every nonempty iteration leaves the build gate incomplete. The CLI compares the original paths,
modules, deletions, exports, package classification and flags with an unrestricted handoff.
It reports the remaining paths and owners, check IDs, required reviews and impact declarations,
risk level, blockers and separate lanes in `pendingHandoff`. This comparison never runs the handoff.
An iteration can exit zero with `verification: partial` and `canContinue: false`, including on a receipt
hit. A genuine empty change still skips. Evaluate handoff independently before continuing.

```text
base + index + worktree + untracked files      change intent + target hosts
                   |                                     |
                   v                                     v
         both sides of each change  -->  owners + risk checks per path
                                                   |
                                       checkpoint + level per owner
                                                   |
                                unique cases + separately required checks
                                   |                          |
                            local verification        host / browser / live
                                   +------------+-------------+
                                                v
                                   evidence for the exact inputs
```

## Builder selection summary

`plan --json` adds a `selection` object beside the native plan. Builder validates it and
computes its digest for `./builder plan ... --selection`. A queued run writes the same object
before it starts or reuses anything, then reports one outcome per step.

```text
test.py plan --json --> selection -------------------------+
queued run --> BUILDER_TEST_SELECTION, before execution ---+--> Builder compares step IDs
           --> receipt outcomes, or BUILDER_TEST_OUTCOMES -+    --> coverage in its history
```

`steps` holds exactly the checks that `run` would start here, in execution order, with the
native selector as ID. Everything else that the plan selects is in `pending`.

| Native concept | Summary |
| --- | --- |
| Check in `checks` | A step. Its reasons name each owner, the stage and the level. |
| Any entry in `blocked` or `required` | No steps. The run stops before its first check, so each check is `deferred`. |
| Intent without a scope, such as `--level 1` with no changes | `manual` item `scope`, because the plan and the run both refuse it. |
| Iteration | Its local checks are steps. Checks and paths left to handoff are `deferred`. A `deferred` item named `handoff` is always present, even when nothing else is missing. |
| `review`, policy changes | `review` until `--reviewed` is passed. Nothing adds that flag for the caller. |
| Impact declaration, full-suite authorization | `manual` until declared or authorized. |
| Separate lane | `host` or `manual` as declared under `lanes` in the [policy](../tools/testing/policy.json). |
| `--reviewed`, `--tooling-only`, `--verified` | `manual`, confirmed by the caller. The run did not check it, so coverage stays `partial`. |
| `--omit` | Keeps its lane with the exclusion as the reason. |
| Unmapped path | `unmapped`, with the path. |

A plan with an entry in `blocked`, such as an unmapped path, still exits 2. Builder then shows its preview as
`failed`, while a queued run records the selection and its pending items.

A blocked queued run ends with receipt status `blocked` and exit 2. Builder history shows its
coverage as `partial` with 0 steps and the number of pending items. The task itself still fails.
All 12 scopes in the December 2026 audit select `review`, so without a confirmation they are
blocked. With every required confirmation their checks run, and coverage is still `partial`.

A step lists `consumers` only as the rules name them. `owner` is the module that owns a changed
path and selected the check through `checks`. `imports` is a module reached through the owner's
`also` or an additive path overlay, as the owner of that check in its suite. It becomes
`contract` when the changed path has an overlay that adds `bindings`, or is a Rust wire export.
Side checks such as typecheck, selectors that no suite owns, such as `integration:apply_ops#ledger_`,
and change-intent flags name no consumer. The full suite lists the union of the checks it replaces
and, like any step, omits the field above Builder's limit of 512 or when a module name is not a
valid Builder label. Covers and reasons still name those modules. Separate lanes are pending items, not steps, so
no step names a `platform` consumer.

An undeclared stage is a handoff, as in the native plan. `--stage classify` never runs
anything and publishes no selection. User-supplied references and reasons stay out of it.

Each outcome is the final state of its check: `passed`, `failed`, `cancelled`, `skipped`
when an earlier failure stopped the run, `blocked` when preparation failed, `stale` when inputs
changed, or `reused` with the source run ID in `from`. Selectors of one Rust target, or Node files of
one batch, share a native command and its state. A run that cannot record its selection exits
2 without a receipt. One interrupted during
preparation reports no outcomes. Without the Builder variables nothing is recorded and the run is
unchanged. Builder's job options accept no stage. Declare one with `./builder workflow syncdash run --stage iterate --paths <files>`.

## Checkpoints and intensity

| Checkpoint | Decision | Exit condition |
| --- | --- | --- |
| Classify | Preview the diff, owners, test groups, costs and required access before execution. | Each path has an owner or an explicit gap. The plan does not claim a test result. |
| Iterate | Run the selected owner's cases during edits. A failing regression should reproduce the bug before the fix. | Report the local outcome and pending handoff requirements. |
| Handoff | Enforce each owner's floor, risk checks and applicable extra checks. | All required evidence is current. Missing required checks block a green handoff. |
| Publish | Reconcile the approved paths against the exact staged tree, then verify the resulting commit and remote if requested. | Reuse current evidence only. No automatic push, full suite or external action. |
| Milestone | Require the full local suite and the targeted host and delivery evidence for this milestone. | Report platform and release readiness separately. |

| Level | Selection | Example | Expected cost |
| --- | --- | --- | --- |
| L0 Review | Inspect diff, examples and links. | README wording | Seconds, negligible load |
| L1 Module | Run `own` plus applicable checks. | Log parsing, four Node cases and typechecking | Seconds warm, compilation may dominate |
| L2 Integration | Add `also` once for the affected boundary. | History migration, 28 local cases plus 10 consumers | Seconds to minutes, temporary disk and compiler memory |
| L3 Regression | Run `npm run test:all` once and keep uncovered requirements. | Archive binding, replacement transaction, architectural refactor | 12 s in one warm Mac run, allow minutes and substantial CPU and disk on a cold build |

The highest level is a reporting summary. A Run Scope change and an independent log parser edit select 65 + 4 cases. The log edit stays at L1. Promote both ends of a changed interface with `boundary`. A single L3 requirement covers the whole default suite. Extra checks such as typechecking remain independent. Authorization follows [local limits](local-development.md#limits). List any missing permission once at classification and continue the eligible work.

### Comparing selection changes

Freeze a revision and the input fingerprint, host, stage, mode, paths, intent flags, required
reviews and lane decisions. Compare the same positive and neighboring negative inputs before
and after the change. For the static survey, use the tracked paths returned by Git discovery
and call `select` on each path at iterate and handoff without inferred diff metadata. Record
equal-level additions separately from raised floors. Count declarations separately from the
discovered non-ignored Rust target/name and Node file/title pairs, executed cases, reused
evidence and side checks. Historical case counts are observations only.

The testing-policy audit resolves named value imports from `#core/` and `#ui/` in direct
behavior tests through the package import map. Each source handoff must reach that witness.
The audit excludes type-only, relative, dynamic and transitive imports. Exact-path additions
preserve the other files' existing owners and floors.

## Reference measurements

At `9c1de05`, the macOS run of [test:all](../package.json) passed 954 cases and checked 71 generated exports. The following are observations from one run with existing caches. Timings exclude some setup and do not predict proportional savings from filtering.

| Group | Cases | Observed test time |
| --- | ---: | ---: |
| Rust core and CLI | 586 + 3 | 3.16 + 0.02 s |
| Apply, pack and restore integration targets | 42 + 17 + 4 | 2.23 + 1.86 + 0.55 s |
| Rust desktop | 112 | 0.35 s |
| Frontend behavior, 35 files | 176 | 0.74 s |
| Static audits, four files | 14 | 0.43 s |

The generated check runs first and covers 24 core and 47 desktop exports. That run left 15 opt-in Rust cases ignored. It excludes TypeScript compilation, lint, rendering, live endpoints, installed-app behavior and performance measurements. The shorter `npm test` also omits generated checks, integration targets and audits.

The initial mapping was evaluated against 860 tracked paths in scope at this revision. All mapped to one of 57 rules or the two direct-file patterns. Every named selector resolved and the union reached all 954 default cases. This measures selection reachability. An untested behavior can still have an owner. The case totals in the examples are pinned to this revision for design verification. Future checks should compare required and forbidden selections, with count changes reviewed against the live inventory.

## Business boundaries and acceptance

| Change | Additional evidence when the boundary changes | Failure to catch |
| --- | --- | --- |
| Job, root, setting or persistence | Job editor, target resolution, route and migration | Lost drafts, changed identity, wrong transport, invalid settings accepted |
| Scan, path safety, VFS or snapshot | Local root, filters, Compare and unreadable subtrees | Escaping a root, treating unknown content as a deletion |
| Compare, plan or archive | Rule vectors, recorded comparisons, retention and stale Apply | Reordered decisions, expired evidence lost, old authority reused |
| Results, filters or Run Scope | Grouping, operation review and desktop decisions | Display order changes execution membership, a failed filter permits Apply |
| Apply, leases, versioning or restore | Guards, isolated file transactions and recovery | Unapproved write, stale overwrite, missing rollback, lost previous version |
| Protocol, peer or packages | Capability checks, resume, chunk and package round trips | Unsupported operation accepted, partial transfer trusted |
| Desktop IPC, windows or events | Capabilities, wire types, lifecycle and request fencing | Wrong window authority, stale events or unapproved power action |
| AutoScan, watch or progress | Lifecycle, execution safety, preferences and renderer | Duplicate scheduling, invalid state transition, hidden work continues |
| History, logs and recorded data | Legacy migration, parser, ledger and privacy checks | Dropped history, incorrect totals or identifiable fixture fields |

Keep synthetic failure cases, isolated filesystem tests and [recorded runs](recorded-fixtures.md) together. Replay committed sanitized fixtures offline. Export only when specifically authorized. A new incident needs a minimal reproducer, an independently reviewed expected outcome and a privacy check before inclusion. Never refresh expected values solely because current output changed. For fixture-only debugging, `npm run test:recorded` already runs 12 cases.

## Selection contract

1. Read NUL-delimited repository-relative paths. Include the requested base-to-HEAD diff, staged and unstaged changes and non-ignored untracked files in scope. Use the merge base for a branch comparison. For publication compare the proposed tree to its parent. Include old and new names on renames and the old path on deletions. Reject a missing base, unmerged entries, unsafe paths or incomplete input. Keep personal notes out of discovery and reports.
2. Match direct Node test and audit files to themselves. Otherwise use the longest matching exact file or directory prefix ending in a slash. Reject ties, unknown paths and stale selectors. Keep valid requirements visible on a blocked plan. New tests run themselves. A removed test needs review of its replacement or the intentional loss of coverage.
3. Combine all matching additive checks with the owning rule, including those for old paths. Check Rust export declarations on both sides independently. Validate every export source against the binding and typecheck requirements even if a path was omitted from the matrix. Keep generated output and generators paired.
4. Include a short change-intent review. Use `boundary` for shared behavior, `wire` for schema changes, `platform` for OS seams, `presentation` for rendering and `resource` for measurable workload changes. Require `high-risk` for changed write authority, data-loss potential, incompatible persistence or broad architectural changes. A path alone cannot decide those semantics. For shared manifests, build files and module roots record affected owners or a reviewed tooling-only explanation. Unbounded runtime impact requires L3.
5. Take the maximum applicable floor per path. A higher requested level may raise it. Iteration normally selects `own`. An exact `iterate` entry in an L1 suite can select a nonempty subset of its own UI checks for a single unflagged, undeleted file with no module or raised level. The geometry pilot defers grouping, display-path and recorded Compare while editing `virtualGeometry.ts`. Hook edits, mixed paths and boundary changes retain the normal route. Handoff always restores all four files and typechecking. At handoff or publication union each path's selectors and additions. Deduplicate by target and exact test identity. Do not follow `also` recursively. Collapse the covered checks to one full command when L3 applies. Carry `separate` candidates forward for an explicit applicability decision.
6. Compare the plan with actual execution. An empty filter or unexpected skip fails a required selection even if the command exits zero. A missing host is unverified. Require a reviewed alternative for any untested invariant. Replan after fixes and reuse only identical successful checks.

### Native delivery checks

Changes to the adapter, its manifest or the project launchers select native Builder verification
at L1 and above. The runner requires a positive Rust test count and a successful exit.
This check is separate from the application test count. Release review still needs host and
packaging evidence. Frontend output changes select the in-memory dist audit. Publication also checks frontend
sources and entry points when a developer forgot to regenerate the bundle.
Earlier matrix examples retain their checks, exclusions and host requirements. A higher
floor must be declared explicitly in the new example for the same inputs.

### Execution details

[Git discovery](../tools/builder/testing/changes.mts) feeds [pure selection](../tools/builder/testing/selection.mts).
[Checkpoint rules](../tools/builder/testing/checkpoint.mts) collect review and host evidence.
[Execution](../tools/builder/testing/runner.mts) accepts typed selectors and fixed command templates.
The L3 path executes the shared `test:all` commands once. The Node reporter verifies file and
title. Cargo target markers delimit each libtest result set, including its summary. Missing or
ambiguous boundaries and equal names from a different file or target fail reconciliation. The package script remains available directly.
The matrix cannot supply arbitrary commands.

| Selector | Resolution |
| --- | --- |
| `core:` and `desktop:` | Discover tests in the core library and desktop binary respectively. Match compiled namespace prefixes, independent of source directory names. |
| `cli`, `integration:apply_ops#ledger_` | Resolve the CLI binary or a named integration target. A suffix narrows by anchored test-name prefix. Exactly two ledger cases matched here. |
| `ui:` and `audit:` | Resolve file stems in [Script/tests](../Script/tests/) and [Script/audits](../Script/audits/). Run selected files in batches and verify each file contributed cases. |
| `bindings`, `typecheck`, `review` | Run `npm run gen:types:check`, `npm run typecheck` or attach a review result respectively. Track them outside the case count. |

Discover Rust cases only for the selected target and host with libtest `--list`, subtract its ignored list, then send exact names with `--exact` in bounded batches. Verify every requested prefix individually before merging names. Keep the target in the identity. Some modules have only consumer tests, including routing and package assembly. A successful command with zero matches cannot validate them. For Rust product edits add format checks at handoff and target-specific lint for affected crates. For TSX and IPC include the relevant frontend and window audits. Refresh generated files deliberately after a contract change, then recheck for drift.

Exit code 0 covers a successful plan, an explicit no-change result or a successful run.
Only an execution result marked PASS clears its selected checkpoint. Iteration is
preliminary. A native failure preserves its exit code, or 128 plus its signal. The selector
uses 1 for verification errors and 2 for blocked or unverified checkpoints. Check
`verification` and `canContinue` in the run report, including when an iteration exits zero. Resolve the reason before relying on the result.

[Task evidence](../tools/builder/testing/evidence.mts) is opt-in. The runner fingerprints the
revision, base, all in-scope worktree files, selection, toolchain, host, relevant environment
and dependency lock data. A matching receipt can replace a repeated run for up to eight
hours. Receipts under the Git directory contain a digest, timestamp, source run ID and totals. A cache hit reports `reusedFrom`.
The runner rereads the inputs before accepting either fresh or reused results. Reassess
external evidence separately. Leave off `--task` to force fresh execution, including
after changing installed dependencies or other inputs outside the checkout.

| Status | Meaning |
| --- | --- |
| PASS | Required checks ran on current inputs with the expected cases and outcomes. |
| FAIL | Assertion, unexpected skip, binding drift or execution failed. |
| BLOCKED | Missing route, unresolved impact, permission or prerequisite prevents a decision. |
| UNVERIFIED | Required behavior lacks evidence on the relevant host or runtime. |
| NOT REQUESTED | Optional scope was excluded with a reason. |

Only PASS on all required items clears the checkpoint. Report each other status separately. An optional item cannot turn a required failure green.

## Run history

After selection and authorization, `test:changed` records inventory preparation (which
can compile Rust), executed groups and the outcome in
`tools/testing/running-history/YYYY-MM/<runId>.json` and the host's Builder General
history. Set `RUN_HISTORY_DIR` to an absolute directory to redirect only the host copy.
Both initial writes must succeed before discovery. Plans and classify previews write
neither copy.

`npm test` and the `test:rust`, `test:recorded`, `test:integration`, `test:frontend`,
`test:frontend:audit`, `test:all`, `typecheck`, `gen:types`, `gen:types:check` and
`check:cross` scripts also record executions. Each invocation runs the shared
[commands](../tools/builder/testing/suites.mts) with a single record. For cross-checks
an UNVERIFIED target returns 2 and records partial. A compile failure takes precedence and returns 1. Arguments after npm's `--` reach
the last command. Use `--plan` to show steps without executing them. Explicit Rust
case discovery with `npm run test:rust -- -- --list` invokes Cargo and can compile.
With `test:rust` or `test:integration`, Cargo discovery and `--no-run` both record
a build under `tools/builder/running-history/`. The npm alias prints its run ID to stderr.
Set `RUN_HISTORY_SOURCE=codex` or `claude` for agent runs. Wrap uncovered direct checks
once with the shared `0_devControl/test_support/run_history.py` recorder.
Standalone `npm run build` and `npm run dev` record frontend runs. Under Builder they
inherit the adapter record. Vite version queries use the root command.
Direct and npm calls to `Script/gen-types.mjs` record generation as a build and
`--check` as a test. Both reuse an enclosing run. Help and plan requests skip Cargo.
The manually dispatched Linux CLI workflow records
build, smoke and packaging steps and prints their run IDs in the job log.

History cannot authorize a checkpoint or replace a task receipt. A no-change or review-only
request is `skipped`. Reused receipts report `reusedCases` separately from fresh passes.
A nonempty iteration or unverified lane makes coverage `partial`. Changed inputs make
it `stale`. The CLI still owns the exit code, diagnostic details and JSON report.
Native stdout and stderr, including Node test messages, assertion causes and stack frames,
are captured separately per command except for the full Cargo workspace step, which captures
both streams in order to retain target identity. The CLI prints a short stderr excerpt after each
command and keeps stdout available for JSON. For the full report, open
`syncdash-diagnostics/<diagnosticRef>` under the executor's host history directory
(on macOS, `~/Library/Application Support/Builder General/run-history` by default).
The private log stays on the executor. Older logs are removed after seven days when a
new one opens. A command stdout larger than 32 MiB blocks parsing after capture.
Keep raw diagnostics private and share only reviewed excerpts.

Run `python3 -B tools/builder/test.py run --paths Script/tests/test-runner.test.mts` to check
the lifecycle against isolated inputs and a disposable host directory.

### Preparation costs

The JSON `preparation` counters and history step results record calls and elapsed milliseconds
for Node parsing, both Cargo lists per selected target, tool versions, task lookup when enabled
and the final input reread. Treat counters as details of their enclosing step. Keep queue delay
and test execution separate. Each task hit still requires current inventory and tool versions.
No compiled artifact or cross-run inventory cache is used.

## Separate checks

The E2E `openssh.rs` entry and its child fixtures require L3 plus loopback and live SFTP
decisions. The production client retains L2 and native-host coverage. E2E `lanes.rs` requires
decisions for `live-sftp`, `live-smb`, `live-ftp`, `live-ftps` and `exfat-volume`. Its sibling
`unicode.rs` only adds live SFTP. Both keep local conformance. Give an inapplicability reason
for each optional omission. Leave applicable missing evidence unverified. No selection starts
a live transfer, mounts a volume or authorizes an ignored test.

| Trigger | Procedure and acceptance | Planning cost |
| --- | --- | --- |
| Changed UI behavior or layout | Follow [visual checks](local-development.md#design-and-visual-checks). Check the affected page at both sizes and themes. Use existing Playwright against refreshed assets where available. | About 10 s for the existing 24 browser cases, minutes for manual states |
| Host-specific filesystem, watcher, window or permission changes | Use the affected native host and disposable roots. Verify revision and local edits. Inspect each [cross-check](../Script/check-cross.mjs) result, including UNVERIFIED (exit 2). | Minutes per affected host, compiler and app resources |
| Backend-specific live behavior | Select an individual authorized loopback, credential, volume or share case. Never use a blanket ignored-test run. Keep default sync dry-run. | Endpoint dependent, may touch local or remote state |
| Resource-sensitive changes | Run the [relevant benchmark](PERFORMANCE_GUIDE.md) alone on a stable host before and after. Hold fixture, profile and observation window constant. | Reserve exclusive time, record actual CPU, memory and elapsed time |
| Shipped assets or packaging | Check both frontend entry points and their generated diff. For registered builds check Builder catalog and use the selected Builder workflow. Track release work independently. | Seconds for assets, potentially minutes for builds and packaging |

The [read-only Apply fixture](../tests/apply_ops/retention.rs) sets the intended Unix mode
explicitly. It checks that both deleted and replaced originals retain mode `0444`
even under a restrictive creation mask.

## Maintaining the rules

The native runner reads a complete snapshot so Git can replay earlier acceptance examples.
The [generator](../tools/builder/generate.mts) also assembles [Builder parameters](BUILD.md).
Plans covering changed declarations and the policy audit reject stale snapshots.

```text
tools/testing/modules/<id>/suite.json --+
tools/testing/policy.json --------------+--> tools/builder/testing/matrix.json --> selector
```

1. Edit the [owning suite](../tools/testing/modules/) and add consumers to `also`.
   Use exact paths or a directory ending in `/**`. The `tier` becomes the risk floor.
   The local `checks` use stable IDs such as `core-pipeline-apply` for `core:pipeline::apply::`,
   `integration-apply_ops` for `integration:apply_ops` and `ui-log-parsing` for `ui:log-parsing`.
   Keep native selectors in `also` and separate host requirements in `separate`. Declare a new
   lane under `lanes` in the policy as `host` or `manual`.
   Add acceptance examples, overlays and intent flags to [policy](../tools/testing/policy.json).
   Run `node --experimental-strip-types tools/builder/generate.mts` after editing these sources.
2. Give Node files a simple stem and use top-level `test('literal title', ...)` calls.
   The workspace group keeps the original selector and its consumers connected to the
   candidate, execution, filter and lookup files. Each child can also run independently.
   Apply keeps the two `ledger_` names at the integration root for history selection.
   Register new Cargo targets in [Rust discovery](../tools/builder/testing/rust.mts) and the full inventory.
3. Run `npm run test:changed -- --stage iterate --module testing`. The
   [policy audit](../Script/audits/testing-policy.audit.mts) also runs at handoff for
   testing changes and in the default full suite. It checks file ownership, stale
   patterns, named tests, export coverage and example selections. Matrix changes replay
   examples from the base revision as well. Keep examples stable as case counts evolve.
4. If a regression escapes a focused check, reproduce it and update the selector or
   consumer list. Use [direct commands](local-development.md#module-checks) while investigating.
   Report missed coverage and measure selection overhead before expanding the default scope.

## Builder job defaults

[Task classes](../tools/builder/config/workloads.json) cover this project's modules and checks. `logs-ui` uses one job and `apply` uses two. Keep single-file, sequential and unknown work at one. Parallel tests default to two jobs. Tests never receive the idle cold-build increase. A long runtime alone does not justify more jobs. A grouped run shares one grant.

Agents may lower a request or justify an increase up to four jobs within the machine budget. Only a user may manually exceed those limits. From the Builder checkout, use `./builder workflow syncdash run --project-cores syncdash=1 --paths <files>` after previewing the same selection. On Windows use `.\builder.cmd`. From the project entry, set `BUILDER_TASK_CORES` for that invocation only in Standard mode. A fixed request above the machine budget waits for an idle Builder queue and runs alone, limited by available logical processors. Keep tighter tool limits. Quick and Direct do not reserve queue capacity. Leave shared settings unchanged.

Update the class declaration with new modules and checks. Check coverage with `./builder project validate syncdash --json` from the Builder checkout.
