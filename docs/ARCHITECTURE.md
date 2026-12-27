# SyncDash architecture

[Source placement](../Dev/ARCHITECTURE.md) · [Protocol](SYNC_PROTOCOL.md) · [Recovery](RECOVERY.md) · [Build](BUILD.md)

## Data ownership and lifetime

```text
Workspace -> main IPC -> operations -> Rust run <- CLI
                            |
                            +-> Compare repository -> review -> authorized Apply
                            +-> Compare events -> Workspace
                            +-> Apply events   -> Progress
```


The Rust library serves both shells. The desktop stores immutable Compare results.
The workspace composes review and execution in [useWorkspaceExecution](../Dev/typescript/ui/pages/workspace/controller/composition/useWorkspaceExecution.ts).
[Result restoration](../Dev/typescript/ui/pages/workspace/runtime/compare/useCompareResultRestore.ts)
only looks up and reconciles evidence. A restored result cannot grant Apply.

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


## Module boundaries

The [scan metrics](../Dev/src/workflow/pipeline/scan/metrics.rs) describe the local and VFS walkers.
The SFTP adapter separates [session setup](../Dev/src/base/fs/vfs/sftp/connect.rs)
from [attribute handling](../Dev/src/base/fs/vfs/sftp/metadata.rs) and the existing reconnect coordinator.
[Cooperative control](../Dev/src/services/obs/progress/control.rs) preserves the root lease during pauses.
[Phase counters](../Dev/src/services/obs/progress/phase.rs) publish exact terminal events.
