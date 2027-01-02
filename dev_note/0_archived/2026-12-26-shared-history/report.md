# Cross-device history, recovery and diagnostics

Recorded in `c492418`. See the [test history](../../README.md) for related work.


These tests started from `25c6d54`. Both CLIs used Cargo's unoptimized test profile.
The Mac sent a Git snapshot and a binary patch to a new Windows folder. The Windows
runner verified 920 file digests before testing. The source checkout on Windows
stayed in place. Both directions used dedicated jobs with local state, separate
archives, strict host verification and temporary Mac and Windows file trees.

```text
Mac job + archive     -> SSH over Tailscale -> Windows folder
Windows job + archive -> SSH over Tailscale -> Mac folder

Compare -> verify both versions -> reviewed Apply -> both leases
        -> verify files -> common state on both roots -> local archive
```

#### Small-file performance

The [many-file harness](../../../Script/performance/ssh-files.mjs) ran with `--updates`,
128 files originating on each device, four workers, Delta, fsync and write verification.
Each run copied 256 files, updated all 256, checked both manifests and performed a final
no-change Compare. The initial payload totaled 3,148,158 bytes. Names, sizes and layout
were the same across runs. File contents were newly randomized. The Mac initiated all
runs. The comparisons used the ordinary local archive so both versions used the same
history policy. Shared mode reads both folders in full and has different costs.

| Phase in seconds | Before, two runs | P3, two runs | Change in mean time |
|---|---|---|---|
| First copy | 36.445, 35.868 | 23.922, 23.998 | 33.7% lower |
| Update | 144.940, 138.951 | 33.019, 33.385 | 76.6% lower |
| No-change Compare | 3.557, 3.942 | 3.732, 4.024 | 3.4% higher, overlapping ranges |

The SSH channel counters averaged 33.21 MB before and 31.28 MB after, summed over
the three phases. These are application channel bytes, excluding tunnel overhead.
Two observations per version on a live route only describe this workload. Runs where
another build was observed during a measured phase were excluded. This includes a
repeat of the baseline interrupted by a Windows build. The final P3 runs sampled
the CLI every 500 ms and verified trash contents outside the measured phases.
The earlier baseline runs used only whole-process measurements.

[Apply coordination](../../../Dev/src/workflow/pipeline/apply/coordination.rs) schedules
small SSH updates that cannot use delta transfers on the bounded streaming workers.
[Lease checks](../../../Dev/src/base/fs/lock/ledger.rs) share one fresh observation among
callers already waiting before its start. The SFTP connection checks independent
ownership records together. A later request always requires a newer observation.

#### Disconnects during small file batches

In the first 4,096-file run, two already-verified files lost their channel during the
last lease check. An update run then exposed a lost SFTP CREATE reply. The server
can have created the private file even when the client times out.

- [Staged publication](../../../Dev/src/base/fs/vfs/sftp/staged.rs) now requires a fresh
  channel proof after such a reconnect. Apply rechecks the complete staged bytes,
  the source, any predecessor still awaiting preservation and both leases. A failed
  match cannot authorize cleanup of a substituted file.
- [Private file recovery](../../../Dev/src/workflow/pipeline/apply/execute/preservation.rs)
  checks the exact random name and parents. A confirmed empty file goes to in-root
  trash by exclusive rename. A new stage always uses a new name. A link or unexpected
  contents stop the operation. Lost namespace replies are never replayed.
- Batches of 320 and 128 files each passed two forced disconnects, one during Copy
  and one during Update. Both reconnected on the first retry, with matching SHA-256
  manifests on both hosts, two shared versions and no pending work. These runs
  exercised recovery while unrelated builds were observed and are excluded from
  the speed comparison.
- A second 128-file job interrupted each phase after 64 uploads and 32 downloads.
  Both phases recovered automatically. All 128 retained originals in Mac local trash
  and Windows in-root trash matched the pre-update contents.
- The rerun with 2,048 files per device finished all 4,096 copies and all 4,096
  updates across two forced SSH cuts after 128 files per phase. Reconnection
  succeeded on the first retry in both cases. There were no skipped files, errors
  or conflicts. Each side independently matched both SHA-256 manifests. The two
  agreements each contained 4,096 files. The last Compare was empty, kept the local
  archive byte-identical and left no staging files. Other builds started during the
  run, so its timings are excluded from the performance comparison.

#### Alternating clients

A Windows-initiated batch copied 128 files in each direction, then updated all 256.
Independent checks matched both working folders and the SHA-256 values of all 256
displaced originals, split between Windows local trash and Mac in-root trash. Both
clients reported two Windows-authored agreements and zero remaining differences.

The clients started four successive Applies, alternating macOS, Windows, macOS and
Windows. Each used its own source as the local folder. Both clients returned identical
version pages and agreed on the six final files. Independent SHA-256 manifests matched
for the data and all four metadata versions. A final Compare from each client found
zero operations and zero conflicts.

| Observation | Result |
|---|---|
| First Compare | No shared folder or local archive created |
| Reverse initiator | Rename, deletion, new file and same-size edit with the original timestamp recognized |
| Concurrent edits | Edit versus edit and edit versus delete stayed unresolved while another file synced. Version 3 recorded both conflicts |
| Resolution | Version 4 recorded zero conflicts. The second client could read older pages pinned to the same head |
| Already identical pair | CLI Compare found zero operations. Explicit `--apply` established a two-file baseline without copying payloads |

The [shared archive](../../../Dev/src/application/run/archive/shared/mod.rs) uses immutable
metadata snapshots and separate local pins. Tests also cover a missing ledger, split or
rolled-back history, damaged version contents, policy drift and a changed generation
between Compare and Apply. Shared metadata requires durable staging even when a device
only sends file contents. Preflight checks the SFTP flush extension on both ends.
Missing archive parents cannot be used to route the local pin back into a sync folder.
Before publishing, both copies of the latest snapshot are checked again by streaming
their contents. A same-length edit under its original name blocks the next agreement
and leaves the client's local archive intact.

During a 44,040,196-byte Windows-to-Mac download, the fixture flipped one byte in
the Mac history at 6,348,800 staged bytes and restored its timestamp. The file
transfer completed with matching SHA-256. Apply reported the damaged history and
left the previous generation and local archive in place. Windows also refused that
history. Restoring the original metadata and authorizing Apply produced a second
agreement. Both clients then had zero pending operations.

#### Real disconnects and restarts

Each file had 44,040,196 bytes. The first interruption stopped only the SSH child of
the test CLI. A separate transfer stopped the CLI process and left its staged file.
No host network adapter, SSH service or other user's session was stopped.

| Client and operation | Live reconnect | After process exit |
|---|---|---|
| Mac downloading from Windows | Resumed at byte 6,553,600 after one retry | Receipt confirmed 4,300,800 bytes. Staged and resumed at 6,553,600 |
| Windows uploading to Mac | Resumed at byte 13,893,632 with 1,835,008 queued bytes replayed | Receipt confirmed zero bytes. Staged and resumed at 6,291,456 |

The [connection timeline](../../../Dev/src/application/run/history/connections.rs) on each
client reported one interruption, one recovery and no unreadable lines. Time from the
start of retries to reconnection was 1,020 ms on Mac and 672 ms on Windows. These figures
exclude failure detection. The Windows upload was still advancing while its SSH child
was being stopped. The verified remote offset determines the replay point.

The offline [recovery list](../../../Dev/src/workflow/pipeline/apply/recovery.rs) did not
contact the remote folder. An explicit check reported actual staged lengths. A new
Compare left the partial intact. An authorized Apply then verified the partial, resumed
and retired the receipt. Independent manifests matched and the other device's Compare
was empty. In a separate case the Windows source changed by one byte inside the
downloaded prefix without changing length or timestamp. SyncDash rejected the old
receipt and left the partial's SHA-256 unchanged. A new transfer matched the edited file.

#### Desktop and connection checks

- The live read-only probe took 824 ms to connect and 5 ms to check the Windows folder.
  In reverse it took 296 ms and 6 ms. Both servers advertised the required hard links
  and file flushes. An absent Windows folder returned `folder_missing` and stayed absent.
  These single observations do not establish throughput or write permission.
- A hidden macOS Tauri harness opened the registered job from a real receipt, checked
  the two byte counts, read four shared versions, replayed the reconnect and ran a live
  probe. A stale revision was refused. The progress window could invoke none of the
  four main-window commands.
- The Windows test harness ran all four feature handlers using live roots and a recorded
  reconnect. It refused a stale revision, a wrong target and a stale history cursor.
  Both Chrome on macOS and Edge on Windows passed 40 interface cases using fixtures.
  The Windows SSH session could not create a native WebView2 window (invalid window
  handle, `0x80070578`). Native Windows rendering was not verified.
