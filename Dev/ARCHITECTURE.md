# Development source architecture

SyncDash shares one Rust core across the CLI and Tauri desktop. The desktop uses the same two
React pages on macOS, Windows and Linux. Native capabilities belong behind platform adapters.

## Source roots

```text
Dev/
|-- src/                    Rust synchronization core and CLI
|-- src-tauri/              Tauri desktop crate
`-- typescript/             Shared frontend logic and both webview windows
design/                     Interactive HTML pages and sample data for design review
tools/builder/testing/      Test matrix, change discovery, execution and local evidence
tools/builder/src/          Product build recipes invoked by Builder General
Script/testing/             Scratch and run history helpers
Script/tests/               Frontend and testing workflow behavior by module
Script/visual/              Isolated browser checks of the built webviews
Script/performance/         Workload drivers and local process measurements
Script/audits/              Repository dependency and delivery checks
tests/                      Cargo integration tests across the Rust library boundary
dist/                       Generated webviews embedded by Tauri
```

The root `index.html` and `progress.html` are Vite inputs. Keep interactive design fixtures out of
these entry points, IPC and generated bindings. See [local development](../docs/local-development.md)
for design review, generation and verification.

## Data ownership and lifetime

```text
Workspace -> main IPC -> operations -> Rust run <- CLI
                            |
                            +-> Compare repository -> review -> authorized Apply
                            +-> Compare events -> Workspace
                            +-> Apply events   -> Progress
```

- **Location.** Only `run` selects transport from the root phrases. A `peer://` root delegates
  scanning and Apply to the far-side SyncDash. This process operates `ssh://`, `sftp://`, `ftp://`,
  `ftps://` and `smb://` roots through the synchronous `Vfs` trait. The two SFTP routes share
  staging, server capability checks and leases. System OpenSSH owns the `ssh://` connection.
  A digest of its resolved host, user and port binds the cache, Compare and archive history
  across reconnects. Direct SFTP and peers use the built-in client and OS credential store.
- **OpenSSH clients.** The initiating host owns both directions. One connector selects the
  local OpenSSH profile for endpoint resolution, SFTP, probes, reconnects and block helpers.
  Only the local process can select an alternate file through `SYNCDASH_SSH_CONFIG`.
  Windows launches the system client with fresh pipes and clears inherited Win32-OpenSSH
  descriptor state on that child. Interactive login commands and terminal requests are disabled.
  For `ssh://` with `statvfs@openssh.com` v2, a space query opens a disposable connection,
  checks the endpoint, root and extensions, and converts available fragments to bytes.
  The query cannot replace the primary channel or take over a lease. Direct `sftp://`
  leaves free space unknown.
  SFTP readers explicitly close file handles, including partial reads and parallel ranges.
  An acknowledged close releases the client's negotiated handle slot for later operations
  on the same connection.
- **SSH delta.** The opt-in `|blocks` root requests a bounded, read-only digest or index
  via `syncdash ssh-blocks` on the validated host. Only the scanner touches the helper's
  local files. Paths travel in structured stdin. `delta` with a local counterpart selects
  fresh full evidence for both Compare and archive refresh. The Apply worker rebuilds the
  ordinary private stage with local matches or SFTP `copy-data`. Large files require
  a fresh source digest as well as stream and stage verification, even when no
  blocks matched. Apply then uses the existing preservation and exclusive
  publication path. A proof cannot grant write authority. The primary SFTP
  connection still owns lease recovery.
  For large downloads with whole-file evidence, up to eight read handles fill one
  1 MiB window on that session. A failed window advances no bytes. All handles reopen
  after the endpoint, lease and source checks. The final stream digest covers every range.
- **Name conflicts.** Compare indexes files, directories and links together by normalized
  path before matching by kind. Multiple spellings of one key on either side protect the
  entire subtree on both sides. The planner reports every colliding spelling, skips
  dependent actions and prevents removal of enclosing directories. Identical results,
  sample escalation and archive refresh respect the same exclusions.
- **Per-side paths.** For Copy, Update and Delete, `Op.path` names the executing
  side. An optional `from` retains a different spelling of the same comparison key
  on the opposite side. A new child inherits the nearest matched parent directory's
  spelling. Reversal swaps both names. Apply validates both, reads the origin and
  stages at the destination. Packages carry the payload under its receiving name.
  Move keeps its existing meaning of `from` as the old name on the executing side.
- **Sync history.** The archive binds an ordered root pair and case policy. Refresh compares
  both post-Apply snapshots. Deferred differences and edit-versus-delete conflicts can keep
  their last common generation. Conflicts and ambiguous names cannot establish a new agreement.
- **Shared sync history.** Schema 5 opts a two-way job into `run/archive/shared/`.
  This is a separate agreement for one physical pair. Sorted lease ledger IDs bind the
  stream across reversed clients. The scope includes the comparison policies. The local
  archive pins the ordered endpoints and the last witnessed version for that client.
  Earlier jobs keep the same configuration revision when the new option is off.
  Full, uncached scans and conflict reporting prevent a change of initiator from
  selecting a different conflict winner. Each version records relative entries, a
  platform and a conflict count. File payloads and local run logs stay separate.

  ```text
  Compare -> verify paired heads or proven split + client pin -> immutable plan
  Apply   -> leases -> recheck -> repair split -> operations -> scan both -> reconcile
          -> verify stages -> paired intents -> publish both -> retire intents -> pin
  Storage -> inspect -> exact approval -> leases -> repair or compact -> verify
  ```

  Each generation binds the physical pair, policy and parent. A missing last copy
  requires two matching preparation records and a fully verified surviving snapshot.
  Earlier gaps, incompatible settings and mismatched records block execution.
  A read-only preview never repairs metadata. Cleanup checks the selected snapshots,
  preserves a contiguous range of IDs in two verified indexes, and only then removes
  older tables. At least two complete versions stay available. Local pins continue to
  recognize compacted generations. Unrecognized stages are reported and left in place.
- **Conflict review.** Compare generates alternatives only for supported, unambiguous
  regular files. The plan digest covers these alternatives. The UI can select a choice
  for an original row index. Rust expands it from authenticated evidence. A reviewed
  rename checks its peer, both names, the held file and its published contents. Only
  a successful move can supply its timestamp correction to the dependent copy.
  A skipped possible restore retains its previous agreement across unrelated changes.
  Two-way file deletions and reversed copies depend on fresh peer absence. Reversing
  the deletion back to a copy drops that condition and uses exclusive publication.
- **Mutation evidence.** The plan records each Update or Chmod predecessor. For the
  local execution lane, including SFTP, `run/local/protection.rs` promotes the bytes
  at risk to full hashes. Reversing an Update swaps the two proofs in Rust and the
  TypeScript preview. Apply rechecks the predecessor twice. Older results remain
  viewable and cannot authorize a replacement without the necessary evidence.
  After successful publication, the archive may retain the stream digest alongside a
  sample or size and mtime. It can veto a destructive action on a later Compare.
  If verification contradicts a cache-enabled scan, discard that plan and repeat
  both scans once without reuse. A second disagreement stops Compare. A failed
  copy can evict a disproved cache entry, never populate it from a failed stream.
- **Incremental SSH verification.** The filtered walk owns membership and spelling.
  The per-root hash cache supplies candidate pages only. Below 4 MiB, the SSH helper
  verifies each included file and returns either the matching page digest or a full
  digest vector. A page binds ordered paths, sizes, raw seconds and content IDs.
  Both hosts bound requests by wire bytes, file count and bytes to read. Incomplete
  proof frames, a changed file or a failed child process invalidate the scan.
  The helper checks a native name digest for each visited folder, including excluded
  names without reading their contents. A complete indexed leaf fitting one page
  can send ordered stamps and a name digest. A mismatch requires fresh file hashes.
  A complete, identical per-root index needs no rewrite. Standard SFTP rejects
  ambiguous Windows path lengths before a missing file can authorize a write.
- **Small SSH files.** Known updates below the 4 MiB delta threshold use the
  bounded streaming pool. Larger or unknown-size delta candidates remain serial.
  `fs/lock/ledger.rs` groups waiting checks only when they precede the same fresh
  ownership observation. The SFTP lane reads independent lease facts together on
  one session. No elapsed-time cache authorizes writes. Scan diagnostics distinguish
  the source and target even during the common Refresh phase.
- **Live SSH recovery.** `fs/vfs/sftp/connection.rs` serializes reconnects per root.
  Only an Apply monitored for cancellation and ownership loss can retry transient
  failures indefinitely. Delay caps at 30 seconds. Each new channel must validate the
  endpoint, capabilities, root and active lease. `resume.rs` seeks reads and bounds
  queued writes. Control reads revalidate delivered prefixes. If a lease check opens a
  new channel after sealing, Apply must recheck the private file, full source digest,
  any predecessor still in place and lease before publication. Direct commits on a
  stale channel fail. A lost private CREATE reply goes back to Apply for inspection.
  Only a missing name or a confirmed empty regular file moved to in-root trash
  permits a fresh exclusive create with a different token. No ambiguous namespace
  mutation is replayed.

  ```text
  Compare -> authorized Apply -> both leases -> private stage -> verify -> preserve -> publish
                                      |             ^               |
                                saved receipt -----+        retire receipt first
  ```

- **Process restart.** `fs/lock/owner.rs` creates a local write-ahead receipt before
  publishing a claim on either root of an SSH pair. Recovery requires the latest
  matching generation and the OS file lock released by the former process. A failed
  remote release after workers stop can also leave an exact `pending-releases/`
  record. Compare consumes neither record. A stale heartbeat cannot grant ownership.
- **Transfer checkpoints.** `pipeline/apply/execute/checkpoint/` binds a local receipt
  in `sftp-recovery/` to both endpoint and ledger identities, direction, path and
  observed inputs. Eligible copies and updates start at 1 MiB. A receipt names only
  a random sibling of the planned path. Reopening a local stage also requires the
  same single-link file identity. Reconstruct the copy hash from the prefix, verify
  the stage and source, then retire the receipt before any preservation or publication.
  A published hard link must never be reopened as a writable partial. The normal
  fresh Compare, review, Run Scope and Apply gates remain in force after restart.
- **Recovery and connection panels.** `pipeline/apply/recovery.rs` owns the
  bounded receipt codec and offline listing. Version 2 adds a checksummed display
  label. A legacy receipt remains readable. Only an explicit check can open the
  job's roots, verify the slot against both ledger IDs and inspect the stage length.
  `run/diagnostics.rs` projects connection and folder timings, negotiated features
  and typed failures. `run/history/connections.rs` reads structured retry events
  from the selected recorded run independently of the ordinary log preview.
  The desktop reopens the saved target by ID, revision and index. Only the main
  window can invoke these queries. Opening a job never grants Apply.
- **Evidence.** `features/compare/evidence` retains both snapshots, the plan and Compare options.
  Its disk index maps each random 128-bit `result_id` to immutable evidence and tracks the latest
  result per `(job_id, config_revision, target_index)`. File sizes use bytes. Use the result's
  `mtime_window_ms` for equality cues. The four-entry hot cache keeps immutable plan arrays
  shared with review and export, plus Identical rows projected during validation. Full snapshots
  and options remain in the checksummed artifact. Eviction leaves that artifact intact.
- **Review.** `core/application/compare-workspace` preserves filters, decisions and presentation
  for all reviewed scopes in the current process, without a silent limit. Only Run Scope controls
  membership, in engine plan order. The backend authenticates the exact result and reviewed rows.
  Restart expires execution until a fresh Compare. Navigation, closing a workspace and dismissing
  a candidate keep evidence. Only explicit forget removes it. Startup moves invalid artifacts
  unchanged to `set-aside`, reports them in `app.jsonl` and excludes them from restore and Apply.
- **Activity.** Rust owns AutoScan and the active run. Commands, filesystem notifications and
  verification deadlines wake the worker. Stop and ticket completion take priority. The event
  sink throttles progress by phase, coalesces replay snapshots and sends status and diagnostics
  to the owning window. Large SSH transfers emit one snapshot per phase transition and
  at most four intermediate snapshots per second per file. Replay retains active files,
  the most recent terminal file and one reconnect state per root. Per-item outcomes go
  directly to the ledger. Hidden graphs stop drawing
  while event processing continues. Redraw the current snapshot on return and release listeners
  and timers on unmount. Throughput uses bytes or items per second of active time. Consult the
  run's `items.jsonl` for actual operation outcomes.

## First-principles structure rules

The tree is organized by reasons to change, not by file size or syntax:

1. **Authority stays with its invariant.** The module that decides whether evidence, a token, or a
   transition is valid also owns the state required to prove that decision.
2. **Pure decisions precede effects.** Models, codecs, validation, and policy are separated from
   persistence, transport, window events, and filesystem mutation.
3. **Orchestrators compose; leaves implement.** A domain façade names the workflow and its public
   surface. Child modules implement one model, policy, repository operation, or execution phase.
4. **Stable formats have explicit owners.** Persisted schemas and wire DTOs do not live inside a UI,
   command handler, or execution loop.
5. **Shells stay thin.** CLI dispatch, Tauri commands, and React window roots translate external
   input and delegate inward; they do not become parallel business-logic layers.
6. **Depth must be earned.** A cohesive single-purpose file stays flat. A directory is introduced
   only when a domain has multiple independently changing responsibilities; generic `utils` and
   catch-all `common` branches are not substitutes for ownership.
7. **Tests follow behavior ownership.** Cross-module invariants live beside the domain façade;
   persistence and execution helpers remain private so tests protect behavior rather than layout.

## Recursive grouping grammar

Every branch applies the same ownership grammar recursively. A domain creates only the groups it
actually needs; empty ceremonial layers are forbidden.

| Group | Owns | May depend on |
| --- | --- | --- |
| `model/` | domain vocabulary, identities, immutable evidence | lower-level contracts only |
| `policy/` | pure validation, classification, and decisions | model |
| `state/` | in-memory state machines and transition invariants | model and policy |
| `repository/` | domain-facing query and mutation coordination | model, policy, state, persistence |
| `persistence/` | codecs, schemas, paths, migrations, and storage I/O | model and lower-level adapters |
| `controller/` or `use_cases/` | one user/workflow intent across domain collaborators | the groups above |
| `runtime/` or `execution/` | long-lived workers and effectful execution phases | controller inputs and adapters |
| `components/` | rendering and interaction surfaces | presentation models and controllers |
| `hooks/` | React ownership and reusable UI orchestration | application state and presentation models |

The inward direction inside a feature is normally `delivery -> controller -> repository/state ->
policy -> model`; persistence and platform adapters sit beside the state they serve, never inside a
command handler or component. Names such as `utils`, `helpers`, `common`, and `misc` are rejected
when a more specific owner exists.

A file earns a child directory when it changes for two or more independent reasons, combines pure
decisions with effects, owns multiple mutable authorities, or implements multiple separately testable
use cases. Size is diagnostic, not the rule: one cohesive state machine may remain large, while a
short file that mixes authorization and persistence should split. `mod.rs`, page roots, and window
roots are façades: they document the domain, declare children, expose the intended surface, and
perform only the minimal composition that belongs to the whole branch.

## Rust core and CLI

```text
Dev/src/
├── base/
│   ├── foundation/         paths, time, formatting, naming, machine and volume identity
│   │   └── host.rs         the supported-host set, behind a compile_error! backstop
│   ├── model/              persisted plan, event, table, chunk, and digest vocabulary
│   └── fs/                 filesystem boundaries, VFS backends, staging, locks, and watches
│       ├── local_root/     confined handles, per-host namespace transactions, cloud placeholders
│       ├── lock/           ledger format, record store, fail-closed policy, and the guard
│       ├── meta.rs         the one spelling of the file-id and unix mode a snapshot records
│       ├── watch/          platform-neutral cursors over a pure reducer and the FSEvents backend
│       └── vfs/
│           ├── absence.rs  confirming a name is gone rather than momentarily unreachable
│           └── local/      the backend, its volume tables, staged writes, and metadata
├── services/
│   ├── obs/                logging and live progress
│   └── store/
│       ├── localid/        per-host volume identity binding machine-local scan state
│       ├── scan_state/     bound format, location, reporting, and rebuild policy
│       └── version/        format, content caps, writer, retention, and transactional restore
├── workflow/
│   ├── pipeline/
│   │   ├── scan/           the shared row and acceleration-table rules, over two lanes:
│   │   │                   local/ (state, progress, discovery, stable hashing) and
│   │   │                   vfs/ (discovery and streamed hashing)
│   │   ├── compare/        matching, evidence, planning policy, and conflicts
│   │   ├── guard/caps/     backend limitations, listed before a run and never gating it
│   │   ├── name_safety.rs  the one Windows name-hazard decision, used by compare and apply
│   │   └── apply/          validation, lease, reporting, coordination, and execution
│   └── transfer/           peer transport and verified packages
├── application/
│   ├── boot.rs             process initialization shared by both shells
│   ├── job/
│   │   ├── model.rs        persisted job vocabulary
│   │   ├── policy/         validation and runtime projection
│   │   └── persistence/    codec, migrations, registry, and mutation/ (fence, roots, save,
│   │                       delete, seed)
│   └── run/
│       ├── archive/        target and lock, publication, refresh and shared/ agreements
│       ├── diagnostics.rs  read-only SSH checks for a selected target
│       ├── e2e/            cross-lane pipeline smoke and safety checks (test-only)
│       ├── history/        model, codec, migration, recording, queries, retention, and the
│       │                   run-log directory relocation
│       ├── local/          Compare, guarded Apply, and execution-loop orchestration
│       ├── peer/           configuration, probe, package, Compare, and guarded Apply
│       ├── recovery.rs     bind an explicit stage check to both ledger IDs
│       ├── roots.rs        root-phrase resolution shared by both lanes
│       └── watch/          watch validation, trigger state machine, and behavior tests
├── shell/cli/
│   └── commands/           jobs, snapshots, packages, recovery, history, and system delivery
├── lib.rs                  stable public module map and dependency contract
└── main.rs                 CLI composition root
```

Dependencies point from `shell -> application -> workflow -> services -> base`. Follow
[the Rust layer contract](src/lib.rs) for ordering within `base` and the logging macro exception.
`lib.rs` maps the physical tree directly to stable public modules such as `syncdash::fs` and
`syncdash::pipeline`. Durable run history belongs to `run::history` because it binds run records
to jobs and orchestration.
Within the workflow layer, `pipeline/compare/` separates matching from planning policy and evidence,
while `transfer/pack/` separates its format, deterministic creation, staging, and application.
`pipeline/scan/local/discovery/bulk/` separates the macOS traversal loop from the record decoder,
because a misparsed `getattrlistbulk` record yields a plausible entry rather than an error.
`pipeline/scan/local/` and `pipeline/scan/vfs/` each own traversal and hashing as sibling
capabilities, while the decisions the two lanes are not allowed to answer differently — the row
under construction, the evidence label it becomes, and how the acceleration tables are read — sit
above both in `pipeline/scan/model.rs` and `pipeline/scan/state.rs`. `pipeline/apply/` keeps plan
validation and lease/reporting policy outside the mutation executor.
Application-level peer orchestration recursively separates connection configuration, probing,
package lifetime, Compare, Apply policy, and execution. The CLI façade dispatches into
capability-owned command groups rather than implementing every command in one match.

## Tauri desktop backend

```text
Dev/src-tauri/src/
├── app.rs                  state construction, window lifecycle, and command registration
├── contracts/              Rust-to-TypeScript wire DTOs grouped by feature
├── features/
│   ├── autoscan/           authority, model, state, controller, runtime, and worker
│   ├── compare/
│   │   ├── export/          filename, row presentation, rendering, receipts, and the write
│   │   │                    transaction
│   │   ├── reveal.rs        the local-root path gate for File Manager reveal
│   │   ├── workspace.rs     job-state classification and the restore revision fence
│   │   └── evidence/
│   │       ├── model/       errors, scope identity, result, execution, and verification data
│   │       ├── persistence/ strict codecs, index integrity, paths, and disk I/O
│   │       ├── repository/  publication, exact lookup, query, mutation, and verification
│   │       └── state/       cache, registry, expiry, workspace, and execution status
│   ├── operations/
│   │   ├── apply/          preparation, review, and authorized execution
│   │   ├── authorization/  challenges, target policy, Compare/Apply review, and token store
│   │   ├── compare/        review, approval, and authorized execution
│   │   ├── decisions.rs    shared row-authentication rules for reviewed operations
│   │   ├── events/         run-event model, repository, sink, and throttle
│   │   ├── execution/      shared execution guards and error classification
│   │   ├── lifecycle/      run vocabulary, the locked active-run state, leases, preparation,
│   │   │                   reservation, control, and the progress-window mount/arm handshake
│   │   ├── projection.rs   operation state projected for delivery
│   │   └── target/         registered target resolution and revision validation
│   ├── jobs/               editor readiness, target resolution, and mutation effects
│   └── settings/           authorization, transactional save, and log selection
├── ipc/
│   ├── commands/
│   │   ├── autoscan.rs     AutoScan arm, disarm, and status delivery
│   │   ├── compare/        workspace, export, identical results, and reveal delivery
│   │   ├── desktop/        progress-window lifecycle commands and power actions
│   │   ├── job_editor.rs   job-editor endpoint readiness delivery
│   │   ├── jobs/           query, projection, mutation, and event delivery
│   │   ├── logs/           run and sync history, recovery, connection checks and artifact reveal
│   │   ├── operations/     thin Apply/Compare role checks and use-case delegation
│   │   └── settings/       query, save, and selection delivery
│   └── native/             dialogs and native adapters shared by commands
├── secure_random.rs        secure opaque identifiers for desktop authorities and evidence
├── window.rs               stable window identities shared across delivery boundaries
└── main.rs                 desktop entry point only
```

Contracts, window identities, and shared primitives are leaves. Features own state and safety
invariants. The IPC root owns window-role authorization but imports the same lower-level identities
as feature event delivery; features never depend upward on IPC. Commands validate the caller and
delegate to features rather than becoming a second business-logic layer. `app` is the only
composition root and the only place that registers the complete command surface.

Commands never call other command modules. Keep shared native adapters under `ipc/native`.
Apply and Compare handlers authorize the window, extract state and arguments, then delegate
target validation, preparation, review and execution to `features/operations`. Use
`spawn_blocking` and the `ProgressEvent` stream for blocking engine work. Commands that create a
`WebviewWindow` must be async. Destroy child windows on close.

## TypeScript and React

```text
Dev/typescript/
├── core/
│   ├── types/generated/    Rust-owned snake_case wire contracts and rule vectors
│   ├── domain/             pure compare, job, path, and run logic
│   ├── application/        pure reducers, authorities, review state, and use-case policy
│   │                       (compare-workspace/repository/ splits scope index, lookup,
│   │                       lifecycle, publication, and explicit forgetting)
│   ├── infrastructure/     window-scoped Tauri adapters and durable browser preferences
│   └── shared/             framework-free formatting helpers
├── ui/
│   ├── features/           feature-owned components, controllers, hooks, and models
│   ├── pages/
│   │   ├── workspace/
│   │   │   ├── components/ page-owned toolbar, sidebar, status bar, and results section
│   │   │   ├── controller/ route composition and typed runtime-to-view adapters
│   │   │   ├── model/      page vocabulary and immutable presentation inputs
│   │   │   ├── presentation/ complete page views with no platform effects
│   │   │   ├── view-model/ derived Compare result presentation
│   │   │   └── runtime/    use-case groups: execution, state authorities, and platform effects
│   │   └── progress/       controller over launch, controls, power, events, and window runtime
│   ├── shared/
│   │   ├── components/     focused feedback, floating, menu, and overlay primitive families
│   │   ├── errors/         window-level error boundary and reporting surface
│   │   ├── hooks/          reusable scroll, zoom, and status bindings
│   │   ├── icons/          shared icon set
│   │   ├── interaction/    the interaction-layer stack and command resolution
│   │   └── status/         the status authority and its React binding
│   └── windows/
│       ├── main/           thin workspace-window composition root
│       └── progress/       thin independent progress-window composition root
├── styles.css              shared stylesheet entry and import order
└── styles/                 CSP-safe styles organized by owner
```

`types/generated/` also holds the compare-plan rule vectors. A handful of engine rules are
necessarily re-derived in TypeScript — a direction toggle cannot cost an IPC round trip and a
six-figure table cannot cost one per keystroke — so Rust emits its own answers there through the
same `npm run gen:types` path as the wire contracts, and the frontend tests replay them. Rust stays
the owner; the generated file is what makes that ownership checkable instead of stated. The same
file carries the compare-policy constants the frontend spells out to the operator, for the same
reason: a hand-copied engine value is a second owner waiting to disagree. Values that vary per run
— the mtime equality window, which each comparison widens for coarse backends — are published on
the result instead and never re-derived.

Dependencies point from `ui -> infrastructure/application -> domain -> generated types`. Domain
and application code do not import React, Tauri, or browser persistence. All `@tauri-apps` imports
and literal IPC invocations live in `core/infrastructure/tauri`. Consumers name the command
families they call; there is no aggregate module, and the window-authority boundary is asserted by
the frontend-contracts audit rather than stated in a comment. Shared UI cannot depend on a
feature, page, or window. Window roots depend on exactly one page; the progress page cannot reach
workspace features or authority.
Feature and page `model/` branches cannot reach platform delivery; `components/` cannot reach
runtime effects; page controllers cannot bypass runtime to import infrastructure; page façades
import exactly one controller. Generic file or directory names such as `support`, `helpers`, and
`utils` are rejected by the source-tree audit because every branch must name the responsibility it
owns; empty ceremonial branches are rejected as well.

## Platform seams

SyncDash supports exactly three hosts — Windows, macOS, and Linux — declared once in
`Dev/src/base/foundation/host.rs` behind a `compile_error!` backstop. Because that backstop exists,
platform routers are written as exhaustive arms over the supported set and carry no "some other OS"
fallback; porting to a fourth host is a compiler-driven checklist, not an archaeology project.

Five rules govern every platform-conditional line:

1. **`cfg` selects mechanisms, never semantics.** A `#[cfg]` or `cfg!` may decide which syscall
   this host calls. It may never decide what a tree's semantics are — case sensitivity, mtime
   precision, symlink support, name rules, placeholder hydration state. Those are capabilities:
   probed from the volume, declared by the far side, or `Unknown`, carried through `VfsCaps` and
   recorded in evidence. `cfg!(windows)` describes this build's host; for anything reachable over a
   root phrase, the host is the wrong authority.
2. **One seam per domain, shaped like `services/store/localid/`.** The domain's `mod.rs` owns the
   platform-neutral contract vocabulary plus a router whose `cfg` predicates mirror the sibling
   files that implement it. Siblings are named for their mechanism (`fsevents.rs`, `bulk/`,
   `dataless.rs`) when the mechanism is the identity, or for their host (`windows.rs`, `macos.rs`,
   `linux.rs`) when they group syscalls — never `unix.rs`, which names a family rather than one of
   the three supported hosts. `cfg` lives in exactly three places: the router, the sibling heads,
   and Cargo target dependencies — never mid-function in shared logic.
3. **Pure halves compile everywhere.** Every mechanism splits into a pure half — decoding,
   reduction, classification — compiled under `#[cfg(any(target_os = "…", test))]` so every host
   type-checks and unit-tests it (`base/fs/watch/reducer.rs` is the reference), and a syscall half
   exercised by host-specific tests. Cross-platform behavior contracts stay ungated so each lane
   answers to the same specification.
4. **Wire vocabulary is platform-complete.** A ts-rs type keeps its full variant set on every
   target; a platform-gated producer is acknowledged with
   `cfg_attr(not(...), expect(dead_code, reason = "…"))` at the type, never by removing variants.
   The generated TypeScript union is one contract for all hosts. The same acknowledgement fits an
   internal seam vocabulary whose outcomes are host-independent even where one arm cannot produce
   them all — `expect` rather than `allow`, so it lapses loudly once a new lane does.
5. **Platform verification.** Prefer native checks on the affected Windows and macOS
   hosts. `npm run check:cross` can check foreign targets when toolchains permit. Record any
   unverified targets. A cross-check alone cannot establish native runtime behavior.
   The pure-half rule keeps foreign logic compilable under `test`.

The host-facing exceptions are deliberate: `NameRules::host()` really is about this process's path
layer, shell conveniences (`ipc/native/reveal.rs`, `power.rs`) really do run on this host, and
`foundation::machine::os_name()` exists to stamp provenance into artifacts — the string is the
data, so `std::env::consts::OS` is correct there and nowhere else.

## Placement guide

| New responsibility | Owner |
| --- | --- |
| Persisted engine vocabulary or codec | `Dev/src/base/model/` |
| Content identity, or whether a digest is verifiable | `Dev/src/base/model/digest.rs` |
| A fact this machine or a volume reports about itself | `Dev/src/base/foundation/` |
| A per-OS syscall lane | its domain's seam, shaped per "Platform seams" |
| Filesystem/VFS capability | `Dev/src/base/fs/` |
| Settings, cache, trash, or version storage | `Dev/src/services/store/` |
| Scan/compare/apply behavior | `Dev/src/workflow/pipeline/` |
| Job or run orchestration | `Dev/src/application/` |
| CLI-only behavior | `Dev/src/shell/cli/` |
| Desktop state or safety invariant | `Dev/src-tauri/src/features/` |
| Desktop wire type | `Dev/src-tauri/src/contracts/` |
| Tauri command exposure | `Dev/src-tauri/src/ipc/commands/` |
| Pure frontend policy | `Dev/typescript/core/domain/` or `application/` |
| Tauri/local-storage integration | `Dev/typescript/core/infrastructure/` |
| Reusable feature presentation or controller | the owning `Dev/typescript/ui/features/` branch |
| Workspace or progress page orchestration | the owning `Dev/typescript/ui/pages/` branch |
| Window bootstrap only | `Dev/typescript/ui/windows/` |
