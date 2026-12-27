# Local development

## Action

Choose the smallest local check that can answer the question. A documentation edit may only need a diff and link review.

- Run relevant lint, type, design and architecture checks, unit tests, integration tests with isolated fixtures, development builds and debugging without asking. Regenerate affected local code or bindings when needed.
- Use existing tools and dependencies. A temporary development server, simulator or debug process is fine when isolated. Stop processes you started when finished. Leave existing sessions alone.
- Both personal machines are local, including `ssh win` and `ssh mac`. Use Windows for Windows behavior and the Mac for Apple targets. Compare the revision and relevant working changes before relying on a result from the other machine. If they differ, report the gap and preserve both worktrees.
- Run shared checks once. After a fix, rerun the affected cases without asking. Skip unchanged checks, blind retries and duplicate platform runs. Editing, committing, pushing or tagging does not require a full pass.

## Limits

Ask once for the specific scope below if the user has not already authorized it. Give the reason, target and material cost or side effect. A direct request covers that scope. A routine local failure does not require fresh approval to investigate or retest.

- Full suites, unusually long or resource-intensive jobs, and watchers left running after the task.
- Installing software or dependencies, replacing a running app, disrupting another session, physical device operations, release builds, signing, packaging, publishing or deployment.
- Paid APIs, private production data, live transactions, external writes and destructive actions. Use fixtures and disposable resources for routine tests.
- GitHub Actions and other cloud runs require explicit authorization for the target and run, including reruns. Never dispatch automatically when a host is unavailable or a local test fails.
- Commit only on an explicit request in the current message. Push only when requested. Local test permission does not authorize either.

## Design and visual checks

Update the [workspace](../design/workspace.html) or [progress](../design/progress.html) interactive
HTML first. Settle the layout, colors and interactions with sample data before changing React.
Keep page-specific code under `Dev/typescript/ui/pages/`, reuse feature components and import
product styles through `Dev/typescript/styles.css`. Native materials may differ by host.

Compare the rendered preview and the corresponding product page at the default and minimum
window sizes. Allow a few minutes per page in a local browser. Record the host, renderer, sizes,
zoom and states checked. Browser checks leave native window behavior unverified.

| Page | Default / minimum | Check in the rendered UI |
| --- | --- | --- |
| Workspace | 1280×760 / 860×560 | Switch jobs and targets, inspect long paths, review Differences and Identical, filter and sort. Apply stays unavailable without a valid scope. |
| Progress | 620×500 / 440×380 | Inspect running, paused, failed and completed runs. Controls and error details remain reachable as the window shrinks. |

Check keyboard focus, contrast, overflow and increased zoom in both themes. Use fixtures or disposable roots.
Verify actual host integration on affected platforms when authorized. Cross-compilation and
static audits cannot verify native rendering or interaction.

With an existing Playwright installation resolvable by Node, run
`node --test Script/visual/desktop.test.cjs` against a refreshed `dist/`. The checks use
headless Chrome on macOS and Edge on Windows. Allow about 10 seconds and one browser process
tree. All page requests are intercepted locally. The read-only fixture shares sample files
with the workspace design and supplies synthetic IPC responses. It cannot approve operations,
sync files or execute power actions. Keep this separate from the default Node tests.

## Verification levels

Use [test selection](testing-workflow.md) for the executable workflow. From the repository
root run `npm run test:plan` and inspect the owners, missing evidence and cost. Run
`npm run test:changed` at handoff with the same change-intent flags. Plans never compile or run tests.
Execution discovers cases and can compile the selected targets. Add `--stage iterate` for a
preliminary module check. Keep visual, performance, live and native evidence separate.

Select by risk. Time and resource estimates below assume available dependencies and warm caches.
Record actual elapsed time when practical. Report the host, results and any missing evidence.

| Level | Trigger | Procedure and acceptance | Estimated cost |
| --- | --- | --- | --- |
| 0. Review | Documentation | Review the diff, examples and links, then supply `--reviewed`. | Seconds, minimal load. |
| 1. Module | Local logic or presentation | Run affected cases and direct consumers below. Confirm the intended behavior and failure paths. Review links and diffs for documentation. | Seconds for Node, seconds to minutes for Rust. Low load after compilation. |
| 2. Integration | Shared UI, wire contracts, platform seams or filesystem transactions | Add relevant callers, visual checks, audits or integration tests. Confirm authorization, persisted formats and failure handling across the boundary. | Seconds to minutes. Compilers can use multiple cores and substantial memory. |
| 3. Regression | High-risk changes, major refactors, architecture changes, milestones and release | With authorization, run `npm run test:all`. Require current generated bindings and passing Rust, frontend and audit checks. Track native and release checks separately. | Minutes or longer. High CPU, memory and disk use on a cold build. |

### Module checks

Run commands from the repository root. For frontend cases use
`node --experimental-strip-types --test Script/tests/run-scope.test.mts`, substituting or
appending the relevant paths from `Script/tests/`. Check that the selected cases actually ran.

| Area | Focused checks | Expected behavior |
| --- | --- | --- |
| Jobs and roots | `job-registry.test.mts`, `root-editor.test.mts` | Selection follows stable identity. Failed saves preserve drafts. |
| Compare and review | `compare-workspace.test.mts`, `run-scope.test.mts`, `virtual-geometry.test.mts` | Each target retains its review. Filters fail closed. View order leaves execution order intact. |
| AutoScan and Apply | `autoscan.test.mts`, `execution-safety.test.mts`, `operation-protocol.test.mts` | Stale events and unapproved writes are rejected. |
| Progress | `progress.test.mts`, `post-run-power-action.test.mts` | Replay preserves phase boundaries, active SSH transfers and retry state. Resumed bytes never inflate transfer rates. Hidden graphs stop drawing and refresh on return. Power actions need a grant for the completed run. |
| Retained evidence | `cargo test -p syncdash-desktop compare::evidence::repository::tests` | Expiry preserves evidence. Forget affects only the exact result. |
| [Recorded runs](recorded-fixtures.md) | `npm run test:recorded` | Compare decisions, Run Scope, history migration and privacy checks pass on sanitized local fixtures. |
| Filesystems | `cargo test -p syncdash --lib fs::vfs::conformance` | Each new synchronous backend must pass `Dev/src/base/fs/vfs/conformance.rs` on its supported lane. |
| Root leases | `cargo test -p syncdash --lib fs::lock::tests` | A stale owner cannot release another owner's lease. |
| Apply, packaging and restore | `cargo test -p syncdash --test apply_ops`, substituting `pack_roundtrip` or `version_restore` as appropriate | Changes stay confined and recoverable. |

Use `MemVfs` and the corpus under `Dev/src/application/run/e2e/` for pipeline fixtures.
`LocalVfs` exercises the host filesystem separately. Live shares and credential-store tests
are ignored by default and require separate authorization.

### Integration and delivery checks

- For TSX, CSP, IPC registration and permissions, use `npm run typecheck` and `npm run test:frontend:audit` as applicable. For related filesystem transactions, `npm run test:integration` runs all three Cargo integration targets. `npm test` combines Rust library and binary tests with frontend behavior tests.
- Rust options include `cargo fmt --all -- --check`, `cargo check --workspace --all-targets` and `cargo clippy -p syncdash-desktop --all-targets --no-deps -- -D warnings`. For [platform seams](../Dev/ARCHITECTURE.md#platform-seams), `npm run check:cross` can identify compile gaps.
- Regenerate changed Rust wire types and rule vectors via `npm run gen:types`. Never hand-edit `Dev/typescript/core/types/generated/`. For frontend delivery run `npm run build` once after final edits and inspect the committed `dist/` diff for both entry points. Report any pending refresh.

### SSH recovery checks

The opt-in Mac loopback case accepts only the fixture key. It checks SFTP, read-only
block proofs, publication, competing edits and interruption recovery in disposable roots.

```sh
cargo test --locked -p syncdash --lib openssh_loopback -- --ignored
```

For a native Windows client, start PowerShell on Windows (including through `ssh win`).
Use a trusted Mac alias on the Tailscale route. Set the URL to an existing, empty
test folder created for this run. The client must have noninteractive SFTP access.
Use a dedicated local OpenSSH file via `SYNCDASH_SSH_CONFIG` if the default profile
is unsuitable. Keep the outer SSH environment intact to exercise Windows pipe handling.

```powershell
$env:SYNCDASH_E2E_SFTP_URL = 'ssh://mac-tail/absolute/path/to/empty-test-folder|timeout=30'
cargo test --locked -p syncdash --lib -- --ignored --exact --test-threads=1 `
  run::e2e::lanes::sftp_live_lane `
  run::e2e::unicode::nfc_and_nfd_agree_across_a_real_windows_mac_pair
```

Check that two tests ran. For a Linux endpoint, use a separate scratch folder on the
server and run just `run::e2e::lanes::sftp_live_lane`. Standard SSH sync works with
an SFTP-only account. The live tests use randomly named subfolders under the supplied
root and preserve connection options. Check that the folder is empty again afterward.
Use the same client for Compare and Apply. Repeat in both directions with a temporary
job, isolated recovery data and independent SHA-256 manifests. See the
[Windows and Linux checks](sync-audit.md#windows-clients-and-linux-ssh-servers).

To check [shared history](../README.md#start-a-two-way-sync-from-either-device),
use the same two folders and a new archive on each client. Enable `shared_history` in
both schema 5 jobs. Use the same case handling, filters and Report conflict policy.
Start on one device and check the other device's `shared-history` output. Reverse the
initiator for a rename, deletion and a same-size edit. Then edit a file on both sides,
edit a second file while deleting its counterpart and sync an unrelated addition.
Verify both conflicts survive. Resolve them, compare from each client and check the
SHA-256 manifests and history pages.

In temporary folders only, interrupt history publication between the two commits.
Verify that Compare reports a recoverable split without writing and that changing
either preparation record blocks recovery. Check automatic repair on the next Apply
from the second client and history-only repair through `storage`. Preview cleanup
with `--keep 2`, reject a changed retention count, and verify both indexes from the
opposite device. Preserve at least one offline client pin across compaction.

Run `diagnose JOB` on each client. Include an absent folder and verify it stays absent.
For an interrupted transfer save `recovery` output before `recovery --check JOB`.
Check that Compare leaves the partial intact and the next approved Apply verifies the
prefix before resuming. Use `logs connections RECORD_ID` to check the retry and recovery
events. A separate edit to the staged part of the source should reject the old receipt
without modifying the previous partial.

### Live SSH check

Start with affected local checks. Use the [SSH fixture](../Script/performance/ssh-files.mjs)
only for a requested live check with a trusted `win` alias, Python 3 on both hosts
and a matching Mac CLI. Preview the work before allocating any files.

```sh
node Script/performance/ssh-files.mjs --plan
node Script/performance/ssh-files.mjs --cli /path/to/syncdash --apply
```

The default creates **8 files per side** in private `0_tmp/testing/SyncDash/`
folders. It checks all 16 copies, both SHA-256 manifests, absence of unclaimed
stages and a final read-only Compare. The work budget is **90 seconds** across
all phases. A timeout, cancellation or failure ends the run. Cleanup checks
ownership, with a separate 15-second allowance for remote cleanup. Both paths
are printed in case the remote host becomes unreachable.

- For overwrite protection, add `--updates` once. Both trash manifests must
  match the originals. For history, add `--shared-history`.
- For reconnect behavior, use `--files-per-side 16 --parallel 2 --interrupt-after 4`.
  Only this job's SFTP child is stopped. The interruption applies to each selected
  transfer phase. Normal checks make no forced interruptions.
- For a shorter check, lower `--budget-seconds`. Stop at the first failure and
  address it with the smallest reproducer. Report incomplete coverage.

### Separate stress measurements

Routine live checks allow 2–32 files per side and at most 90 seconds. Larger
experiments require a separate request, `--stress`, an explicit `--files-per-side`
and an explicit `--budget-seconds`. Keep rewrites off unless separately requested.
Remote cleanup gets up to 180 seconds for a stress run. Report Copy, Update and
unchanged Compare separately. Large measurements never gate routine regression.

For directory proofs, record `directory_pages`, `matched_pages` and SSH channel
bytes. A same-size edit with the old timestamp must invalidate its page.

Add `--blocks` to test the
[matching server CLI](../README.md#changed-block-updates). An isolated test binary
can be selected with `SYNCDASH_SSH_BLOCKS_EXE` in the **client process environment**.
Use a trusted absolute path with forward slashes and single-word path components, ending
in `syncdash` or `syncdash.exe`. The job cannot supply a helper path.
Run timing comparisons alone on the same route with the same settings.

Only for an explicitly requested large-file benchmark, reproduce the [large-file checks](sync-audit.md#ssh-block-updates-and-transfer-management)
in disposable folders, isolate the job, archive, trash, cache and recovery records. First
check space on both hosts for the input, full stage and retained originals.
`syncdash cred test` can report available space on OpenSSH servers with statvfs v2.
Check any account quota separately.

1. Create a random 10,000,000,000-byte file on the Mac and a separate 50,000,000,000-byte
   file on Windows. Use a separate pair for each. Record SHA-256 locally on the originating host.
2. Select Sync, Standard, Delta updates, four workers, fsync and write verification.
   Use `|blocks` on the remote folder. Review Compare before each authorized Apply.
3. Interrupt only the test process's private SFTP connection while staging. For the
   restart case stop only the test client. Record the actual length of the private stage
   and confirm a fresh Compare leaves it intact. Check the adopted length on Apply.
4. Change 4 KiB in three different 4 MiB blocks, keeping length and timestamp unchanged.
   Run in each direction. For an aligned, uninterrupted update expect 12 MiB of file
   payload. Count SSH protocol traffic separately from the logical file counters.
5. Verify both final hashes, retained originals and the absence of outstanding receipts
   and stages. A final Compare should produce no changes to either files or history.
   Before cleanup check the resolved paths and ownership of the disposable folders.

### Performance checks

Use the [performance workloads](performance.md) for the Compare engine, desktop repository,
retained results and large workspaces. The large Rust cases are ignored in ordinary test runs.

For resource changes, trace the affected code path first. Measure a baseline and repeat on a
stable host with the same build profile, fixture size, run phase and observation interval.
Run measurements alone. Compare foreground, hidden and restored windows where relevant. Record
average and peak usage for affected resources, including CPU, GPU, memory, disk or network.
Verify that rendering, controls and results are preserved. Keep measurement separate from tests
and builds.

## Builder

Use the repository Builder for project builds, development launches, optimized artifacts, installers, and running built artifacts. Before any Builder or maintenance action, read `../../Rust_Tauri/builder_app/engine/skills/builder-workflow/SKILL.md` on macOS or Windows.

```bash
./builder.command info
./builder.command dev
./builder.command build dist
./builder.command build 123
./builder.command build cli
./builder.command run dist
```

On Windows, use the corresponding `builder.bat` commands. `cargo check`/`test`, type generation, and the documented `npm run build` dist refresh remain direct commands. Optimized Dist, Max, Release, and compact numbered tiers build only the desktop artifact; on Windows it stays inside the checkout under `tools/builder/out/tiers/<tier>/`, outside every build and deep cleanup target, so cleanup and `-c` leave it in place and running and only purge removes it; macOS publishes it to the durable Builder artifact store. `build cli` is the sole standalone-CLI Builder path, uses Dist policy, and writes `target/release/syncdash[.exe]`, then keeps a copy in `tools/builder/out/cli/` on Windows or the durable store on macOS; optimized desktop tiers never build it implicitly.

A desktop process may be closed by Builder when replacing its binary. A running `syncdash` CLI may be applying changes and holding root leases, so report it and obtain explicit approval before terminating it. Interactive GUI acceptance remains the user's step unless they ask for a launch.
