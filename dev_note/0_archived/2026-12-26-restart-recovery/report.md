# Restart, longer outages and competing edits

Recorded in `b39d89e`. See the [test history](../../README.md) for related work.


The follow-up used a five-second request timeout and the shared Rust engine in a Mac
CLI test build. Process interruption killed only that CLI. Outage injection terminated
only its private OpenSSH child and selected replacement connections. A fresh CLI
process ran Compare and explicitly authorized Apply after each process interruption.
Independent SHA-256 checks and a final empty Compare covered each completed transfer.

| Case | Observation |
|---|---|
| 32 MiB upload and 24 MiB download | A fresh Apply continued at the observed lengths of 5,241,856 and 3,174,400 bytes. A dry run left each stage and both ownership receipts intact. |
| Two process kills during a 32 MiB download | A competing process was refused while the first owner was paused. Each restart used the current stage length, first 4,198,400 and then 9,523,200 bytes. |
| Simultaneous upload and download | One interrupted Apply left two distinct receipts. A fresh process resumed the 32 MiB upload at byte 14,680,064 and the 30 MiB download at byte 1,126,400. Both hashes matched. No stage or receipt remained and Compare was empty. |
| Interrupted updates over existing files | An 18 MiB upload resumed at 3,668,992 bytes and a 17 MiB download at 5,324,800. The previous version stayed visible during interruption. Each original retained in trash matched its pre-transfer hash. |
| Extended outage during a 16 MiB upload | Fourteen successive replacement connections were stopped over 285.73 seconds. Attempt 15 succeeded in the same Apply and resumed at byte 4,194,304. |
| Restart followed by an outage during a 128 MiB download | A new process resumed at byte 33,587,200. Six more SSH connections were interrupted. Attempt 7 resumed the same Apply at byte 58,982,400. Both hosts computed SHA-256 `9dfacd72416391f5e09ce7e7bc140204f59c344b2da445a4ac6560395042e9bf`. |
| Changed source inside a confirmed prefix | After a process kill the Windows source changed at byte 1,048,576, with size and timestamp restored. The resumed download was rejected before publication. Retiring the invalid receipt prevented the next authorized run from repeatedly adopting the same prefix. |
| Invalid checkpoints | Changes to an upload prefix, a download prefix, the local receipt or the source stopped adoption. Suspect files stayed untouched. A newly authorized transfer could finish. |
| Same-size edits with the original timestamp | After Compare, the test changed a byte at 1 MiB outside the sampled regions. Both directions and an interrupted upload preserved both versions and the archive. The next standard Compare reported one conflict in all three cases. |
| Destination edited while the process was stopped | The Windows edit followed a 4,455,424-byte upload prefix. The Mac edit followed a 4,198,400-byte download prefix. Both kept size and timestamp. A fresh Compare reported a conflict, and applying an unrelated file left the two versions and the staged prefix byte-for-byte intact in each case. |
| Conflict retention | A Fast Windows edit, a Balanced Mac edit and delete-versus-edit in both directions each remained one conflict after an unrelated file synchronized. The timestamp-preserving edits retained their SHA-256 digests. |
| Disproved scan cache | A same-size, same-time edit at byte zero reproduced a repeated Compare error. A single uncached retry recovered the conflict. In both directions a 6 MiB first copy also rejected a stale digest. After invalidation, the next Apply succeeded with matching hashes and left the rejected stage untouched. |
| Windows drive permissions | A live SFTP test exposed successful chmod replies without the requested Unix mode change. Drive-rooted paths now use Windows naming rules and omit Unix mode propagation. The SFTP conformance and pipeline checks passed after the fix. |

Native Windows tests also exposed an open receipt handle blocking the next atomic
progress update. Closing that handle before replacement fixed the access error.
With the current Rust changes applied to an isolated Git export of `fa0dab9`, Windows
passed 88 focused library tests, 39 `apply_ops` tests and 16 `pack_roundtrip` tests.
The [cache and conflict regressions](../../../Dev/src/application/run/archive/tests/refresh_cases/protection.rs)
exercise both sampled and whole-file digests.

The [checkpoint](../../../Dev/src/workflow/pipeline/apply/execute/checkpoint/mod.rs) and
[owner record](../../../Dev/src/base/fs/lock/owner.rs) serve different purposes. A checkpoint
can resume bytes only under fresh authority. The owner record can release a prior claim
only after the corresponding process has stopped. Losing either proof cannot authorize
a replacement. The [isolated SSH fixture](../../../Dev/src/application/run/e2e/openssh/checkpoint.rs)
also exercises cooperative cancellation, reopened backends and a damaged partial.
During a resumed download it closes four replacement connections before SSH
negotiation and checks that a fifth connection completes the file.

The local handoff suite passed 1,012 cases and checked 72 generated types.
It skipped 15 opt-in tests, including the two SSH checks run separately above.
The desktop persistence tests reopen both current and legacy comparisons for
review and reject their expired execution authority. All 24 browser tests passed.
