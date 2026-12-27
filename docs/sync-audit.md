# File synchronization audit

This audit follows a job from the desktop editor and CLI through root resolution, scanning,
Compare, review, Apply, preservation and history refresh. It covers the shared Rust engine,
the desktop review rules, remote protocols and failure handling. The reference revision before
these changes was `bc59a1b`. See [SSH setup](../README.md#cloud-folders-over-openssh) for examples.

```text
Desktop / CLI -> job -> run
                         +-> ssh://  -> system OpenSSH -> SFTP server
                         +-> sftp:// -> built-in SSH   -> SFTP server
                         +-> peer:// -> built-in SSH   -> matching SyncDash
                         +-> local, mounted and other VFS roots

Scan both -> Compare -> review -> authorized Apply -> scan both -> paired archive
                                       |                (sync jobs with history)
                                  lease, stage, verify, preserve, publish
```

## Findings and changes

| Risk | Evidence and correction | Regression coverage |
|---|---|---|
| **High** · False deletes after a partial run | Refreshing from the source alone could record a deferred addition as synchronized. [Archive reconciliation](../Dev/src/application/run/archive/agreement.rs) now compares both post-Apply snapshots. Deferred differences can keep the previous common version. Conflicts and colliding names cannot create agreement. A failed target refresh leaves the previous file intact. | [Partial runs, late additions, unread subtrees and refresh failure](../Dev/src/application/run/archive/tests/refresh_cases.rs) |
| **High** · History reused across unrelated folders | [Pair binding](../Dev/src/application/run/archive/binding.rs) includes the ordered roots, hosts, case policy and peer endpoint where applicable. A different pair blocks the job. Unbound history cannot authorize deletions. | Retargeting, byte-for-byte backup and tier mismatch cases |
| **High** · Empty second scan on macOS | A duplicated directory descriptor shared the enumeration cursor. The local regression returned zero entries on a second scan of a two-file folder. [The directory reader](../Dev/src/base/fs/local_root/directory.rs) reopens retained directories relative to their handle. | [Repeated local walks](../Dev/src/workflow/pipeline/scan/local/discovery/bulk/tests.rs) and zero changes after two-way SSH sync |
| **High** · Stale operations could displace newer data | [Apply](../Dev/src/workflow/pipeline/apply/execute/destination.rs) uses exclusive Copy publication, checks the Update predecessor before and after staging, checks available Delete evidence, and blocks a dependent recreation if its Move failed. Copy/Delete reversal keeps the digest or link target. | [Changed files, late occupants, same-size replacement, failed Move and changed samples](../Dev/src/workflow/pipeline/apply/tests/stale.rs) |
| **High** · Incomplete evidence or unsupported remote writes | Short samples and incomplete SFTP metadata fail. Ambiguous missing entries require a parent listing. [SFTP negotiation](../Dev/src/base/fs/vfs/sftp/handshake.rs) reads the server's advertised extensions. Apply checks exclusive lease publication and requested SFTP file durability before writing. A requested Unix mode is applied to the staged handle. | Malformed VERSION packets, simulated missing extensions and the OpenSSH fixture |
| **High** · Wrong SSH destination | [System OpenSSH](../Dev/src/base/fs/vfs/sftp/openssh.rs) uses strict host trust and no interactive prompts. Paths travel only in SFTP or the optional read-only helper's stdin. Neither accepts a job-supplied command. A digest of the effective hostname, user and port binds history and Compare. A changed endpoint blocks Apply. Two aliases resolving to the same account are checked for overlapping source and target paths. | Unknown and changed host keys, stale endpoint, alternate alias and private staged permissions |
| **High** · Partial or incompatible peer Apply | [Peer transport](../Dev/src/workflow/transfer/peer.rs) checks protocol compatibility, quotes command arguments for the remote shell and limits network waits. Scans and package Apply honor required markers. Receipt requires the exact byte count. A failed push stops dependent pulls. | Peer probe, shell quoting, package receipt and mount preflight tests |
| **Medium** · Misconfigured jobs and confusing failures | The editor explains SSH paths, preserves remote path case, and keeps archive suggestions local. Generated jobs append a territory before connection options. Invalid hosts, ports, pasted passwords, unsupported flags and duplicate options are rejected. Connection diagnostics avoid echoing SSH banners. | Job and credential tests, path history, generated review vectors and browser tests |

## Mac and Windows over Tailscale

The initial Mac CLI tests ran the shared engine against Windows OpenSSH 9.5 using the existing `win` alias.
Both sides used new temporary folders. The job registry, cache, trash and archive were isolated.
A simulated connection loss stopped a private SSH child. A process restart stopped
only the test CLI. Tailscale, the Windows SSH service and other sessions stayed online.

### Shared recovery, conflict review, directory checks and storage

The baseline was `c492418`. The development CLIs used the unoptimized Cargo test
profile and fresh job registries. Only private test connections and folders were
interrupted. Both machines used their own archives. The Windows client connected to
the Mac through a temporary SSH configuration with strict host verification.

```text
Compare -> verify names + contents -> compare the shared chain and local pin
        -> review conflicts -> authorized Apply under both leases
        -> repair verified split -> transfer -> rescan -> publish both snapshots

Inspect -> preview history repair or compaction -> authorize exact preview
        -> recheck under both leases -> verify both records before retiring data
```

#### History and conflicts

- Both devices initiated syncs with spaces, Unicode names, an empty file and
  same-length edits at the original modification time. An exact restore to an
  earlier agreement stayed in review. A subsequent change invalidated the earlier
  choice. Keeping both saved the other version under a distinct name. Edit versus
  deletion was exercised with both preservation and explicit deletion.
- The Windows server rounded the modification time on a file that was subsequently
  moved. Keeping both initially lost that file's correction. Apply now carries the
  verified timestamp pair from the original name to the conflict copy.
- The fixture temporarily denied publication into the Mac history folder after
  preparation. One Windows snapshot and two matching intents survived. Altering
  either intent stopped Compare. With the exact records restored, the Windows
  client repaired the split before copying the next file. A second interruption
  was repaired through Mac Storage alone. Both repairs preserved the user files.
- With nine versions, the Windows preview and actual reduction both measured
  25,356 bytes across the two roots. Two full versions and seven older IDs
  remained. Two unowned stages stayed visible. A changed retention count, replay
  of the old approval and a same-length change to a compact index were rejected.
  Further synchronization and compaction from the opposite machine succeeded.
- This Windows SFTP service could open a file yet omit its name from a successful
  directory listing. The test reproduced an omission with a 284-character path.
  Native name verification stopped the block-enabled scan. The standard SFTP path
  check also prevented propagation of a false deletion. Both files remained intact.

#### Incremental scan measurements

The same two trees contained 10,000 or 100,000 identical files **per host**,
grouped into directories of up to 128 files. These were dry runs with shared
history enabled, an empty baseline and `|blocks`. A cold run starts with no local
index. The repeat uses the index it just wrote. Neither run clears OS caches.
The byte totals combine both directions at the SSH channel boundary, before
encryption and network framing. The memory column is the Mac CLI peak footprint.

| Files per root | Build and pass | Seconds | Channel bytes | Matched groups | Peak bytes |
|---:|---|---:|---:|---:|---:|
| 10,000 | Baseline, repeat | 117.433 | 45,950,361 | n/a | 22,299,128 |
| 10,000 | Directory checks, cold | 12.183 | 2,643,071 | 0 / 79 | 21,201,376 |
| 10,000 | Directory checks, repeat | 10.302 | 1,663,990 | 79 / 79 | 20,857,336 |
| 100,000 | Baseline, cold | 1,094.261 | 460,365,454 | n/a | 102,875,688 |
| 100,000 | Directory checks, cold | 86.877 | 26,394,672 | 0 / 782 | 98,615,848 |
| 100,000 | Directory checks, repeat | 86.285 | 16,605,958 | 782 / 782 | 125,993,560 |

No competing build was detected during the two 10,000-file repeat samples.
Other builds overlapped the 100,000-file measurements. Treat those timings as
observations. The repeated checks saved network traffic and kept both index files
byte-identical with the same file identifiers and timestamps. Both hosts still
read included content and verified membership. The larger repeat used more peak
memory while the old index and fresh evidence were both resident.

The Windows fixture then changed one byte in each of 100 files in just two of
79 directory groups. Every size and timestamp stayed fixed. Compare identified
the exact 100 paths as conflicts without a baseline. It reused the other 77 groups.
Restoring the bytes gave an empty Compare and matching independent SHA-256 manifests.
The two fixture sizes were 40,828,025 and 408,971,935 bytes per machine.

#### Process recovery and storage accounting

A 10,000-file process interruption left 5,441 completed copies. A fresh authorized
Apply from the same Mac profile completed the other 4,559 with zero skips, errors
or conflicts. Both SHA-256 manifests matched. A dry run found no pending changes.
The strict stage check also found three unreceipted small temporary files. Each
matched a completed file byte for byte. Storage reported all three and their total
of 31,221 bytes. Their names alone could not prove authority to erase them.

### Cross-device history, recovery and diagnostics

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

The [many-file harness](../Script/performance/ssh-files.mjs) ran with `--updates`,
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

[Apply coordination](../Dev/src/workflow/pipeline/apply/coordination.rs) schedules
small SSH updates that cannot use delta transfers on the bounded streaming workers.
[Lease checks](../Dev/src/base/fs/lock/ledger.rs) share one fresh observation among
callers already waiting before its start. The SFTP connection checks independent
ownership records together. A later request always requires a newer observation.

#### Disconnects during small file batches

In the first 4,096-file run, two already-verified files lost their channel during the
last lease check. An update run then exposed a lost SFTP CREATE reply. The server
can have created the private file even when the client times out.

- [Staged publication](../Dev/src/base/fs/vfs/sftp/staged.rs) now requires a fresh
  channel proof after such a reconnect. Apply rechecks the complete staged bytes,
  the source, any predecessor still awaiting preservation and both leases. A failed
  match cannot authorize cleanup of a substituted file.
- [Private file recovery](../Dev/src/workflow/pipeline/apply/execute/preservation.rs)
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

The [shared archive](../Dev/src/application/run/archive/shared/mod.rs) uses immutable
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

The [connection timeline](../Dev/src/application/run/history/connections.rs) on each
client reported one interruption, one recovery and no unreadable lines. Time from the
start of retries to reconnection was 1,020 ms on Mac and 672 ms on Windows. These figures
exclude failure detection. The Windows upload was still advancing while its SSH child
was being stopped. The verified remote offset determines the replay point.

The offline [recovery list](../Dev/src/workflow/pipeline/apply/recovery.rs) did not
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

### Windows clients and Linux SSH servers

These checks started at `e85fc73`. The native Windows CLI ran from a temporary Git
export. Each client kept its own job, archive, leases and recovery records. The
installed desktop apps and the machines' default SSH profiles stayed unchanged.

```text
Windows client -> Tailscale -> Mac OpenSSH      -> APFS test folder
Mac client     -> Tailscale -> Windows OpenSSH  -> NTFS test folder
Mac client     -> Tailscale -> Windows jump host -+
Windows client -> loopback ----------------------+-> Ubuntu internal-sftp
```

The Linux server ran Ubuntu 20.04 under WSL with OpenSSH 8.2, a temporary host key,
a private listener and an SFTP-only account. The Mac used an OpenSSH forwarding
command in a dedicated local profile. Both clients exercised real Linux permissions,
paths and SFTP extensions. No public cloud host or provider firewall was involved.
See [Windows and Linux setup](../README.md#start-on-windows-or-connect-to-a-linux-server)
and [live test instructions](local-development.md).

| Finding | Correction and evidence |
|---|---|
| Windows launched through `ssh win` stalled after sending 9 bytes and receiving none. | The [OpenSSH launcher](../Dev/src/base/fs/vfs/sftp/openssh.rs) clears the [inherited Windows descriptor table](https://github.com/PowerShell/Win32-OpenSSH/issues/2037) for the new SSH process only. The native client completed the Mac and Ubuntu tests in the same outer session. |
| A login profile could override the SFTP subsystem. | Command and terminal defaults are disabled. Resolution, probes, reconnects and block helpers share the initiating client's optional `SYNCDASH_SSH_CONFIG`. A forced terminal and an interactive command in a test profile did not interfere. A missing profile, a mismatched key, a missing folder and a requested but unavailable block helper all failed safely. |
| Space on SSH roots was unknown. | A separate authenticated [statvfs query](../Dev/src/base/fs/vfs/sftp/connection.rs) checks the endpoint, canonical root and capabilities. It uses available fragments for the login user. A 100% reserve blocked a 256 KiB Linux upload without changing the archive or publishing the file. A retargeted alias failed the query while the original session remained readable. |
| A Linux folder contained two names differing only by case. The first spelling could win. | [Compare](../Dev/src/workflow/pipeline/compare/matching.rs) protects the full colliding scope before pairing files, directories or links. On Windows, both spellings, a reserved name and an alternate stream name became four conflicts. On Mac, the Linux case and Unicode test reported six colliding paths, protected two other children in those folders and copied two unrelated files. The archive excluded disputed paths. |
| A single spelling per side compared correctly, but Apply used the destination name on Linux. | Two of four operations failed and a new child created a second folder. [Planning](../Dev/src/workflow/pipeline/compare/planning/names.rs) retains each root's spelling and uses the nearest paired parent for new children. Two successive rounds of Windows and Linux edits each applied all four changes. Both SHA-256 manifests matched their expected paths and each repeat Compare was empty. |
| A 300-file scan reported 48 false conflicts. A separate Apply lost lease validation after 42 of 256 copies. | The Mac server advertised 251 handles. Dropping a reader sent CLOSE without returning the client library's handle slot. [Readers](../Dev/src/base/fs/vfs/sftp/resume.rs) now wait for CLOSE, including early exits and parallel ranges. A low-limit loopback test reproduced the failure before the fix. The live rescan read 300 of 300 files. A fresh Compare left the original receipt intact, and the next Apply completed the 214 outstanding copies. SHA-256 matched on all 256 files. |

The Windows client applied changes in both directions. For two files just over
24 MiB, changing 4 KiB on each side while preserving size and timestamp sent
one 4 MiB block per file. A dropped connection resumed a download at byte
22,020,096. An upload recovered twice, including one unplanned interruption whose
cause was undetermined. After stopping the client process, fresh Compare and
authorized Apply resumed separate downloads and uploads at 5 MiB and 6 MiB.
Simultaneous edits remained separate while two unrelated files synchronized.

With different capitalization on each machine, a 75,498,649-byte download resumed
at byte 4,194,304 after a process exit. In a separate run the Mac source changed
only in capitalization during the interruption. The prior file ID, size and mtime
still matched. The Windows client refused to reuse that checkpoint. The original
destination and private stage retained their previous SHA-256 digests. After
another Compare and Apply, a fresh transfer converged without using the old stage.

For the larger Windows-initiated rerun, each side started with 1,024 small files
spread over 32 folders. The Mac also held a 64 MiB file plus 938 bytes. Stopping
the job's SFTP process mid-download triggered one reconnect. The client resumed at
byte 14,361,600. All 2,049 copies (75,556,320 bytes) completed with zero errors,
skips or conflicts. The independent manifests matched the original union. A repeat
Compare produced zero operations and left the job's archive, hidden files and
recovery directory unchanged.

The Windows client also resumed a download from Ubuntu at byte 7,536,640.
All nine files (33,564,125 bytes) matched by SHA-256 and the next Compare was empty.
From the Mac, two-way jobs against Windows and Ubuntu covered empty files, Unicode,
same-size edits with restored timestamps and a second clean Compare.

The measurements below are medians of five interleaved runs per version on this
Mac, with builds and other tests stopped. The SSH samples used the same Tailscale
route to Windows and test-profile CLIs. The in-memory test used the compiled Rust
test binary and excludes compilation and fixture creation from its internal timer.

| Workload | Before | After |
|---|---:|---:|
| Compare, evidence and two pages, 50,000 entries per root | 190.69 ms | 194.87 ms |
| Peak resident memory for the same process | 50.41 MiB | 50.27 MiB |
| Paranoid Compare of 128 remote files, 57,152 bytes | 2.00 s | 2.25 s |
| Remote hashing phase of that Compare | 936 ms | 1,108 ms |
| `cred test` with OpenSSH | 0.73 s | 1.57 s |

All 128 paths and planned content hashes agreed across runs. Closing readers now
waits for server acknowledgment. The space check uses another authenticated session
and only runs on supported roots for a probe or a write preflight. These measurements
include connection time where applicable and do not predict sustained throughput.

### SSH block updates and transfer management

The Mac initiated both directions. The Windows peer ran a native build from a temporary
Git export, selected for this test by a client environment variable. The machines kept
their installed tools and SSH configuration. [Normal setup](../README.md#changed-block-updates)
requires a matching server CLI and `|blocks`. The standard SFTP path still works without
that helper. An absent or incompatible helper stopped an opted-in job before any lease
or stage was created, including when the Windows folder was empty.

```text
Compare -> full evidence on both hosts -> review -> authorized Apply
                                                     |
                 +-----------------------------------+
                 v
          match 4 MiB blocks -> private stage -> verify -> preserve -> publish
             |                     |
             |                     +-> missing data over SFTP
             +-> read local predecessor or issue remote copy-data
```

The large files contained random bytes. Sizes in GB are decimal. For each successful
case, independent SHA-256 checks on both hosts agreed. A fresh Compare was empty and
left the paired archive unchanged. File payload counts new logical bytes. SSH channel
totals count the two directions at the OpenSSH pipes across Compare, Apply and archive
refresh, including retries and protocol traffic. They exclude network and encryption
overhead. Reordering a whole block preserves its identity. An insertion inside a block
can shift every subsequent boundary.

| Case | Observation |
|---|---|
| 10 GB first upload | The same Apply reconnected at byte 1,335,099,392 and replayed 786,432 queued bytes. Both SHA-256 digests were `29f2646c6625a892d45f36293c9b6c30c07be8f0a1cfb90b3a0e980f17c15574`. |
| 10 GB update toward Windows | Three 4 KiB edits in separate blocks retained the original size and timestamp. A first interruption exposed a handle sharing error and left the original intact. After the fix, a fresh Apply adopted 306,184,192 bytes. A second interruption recovered at 809,500,672. The new process reused 9,685,427,200 bytes and sent 8,388,608 bytes of payload. |
| 10 GB update toward the Mac | Three more 4 KiB edits retained size and timestamp. The transfer resumed at 6,459,228,160, reused 9,987,417,088 bytes and received 12,582,912 bytes of payload. SSH channel totals were 77,719 sent and 13,011,656 received. |
| 50 GB first download | The initial process resumed at 3,974,758,400 and 5,000,601,600 bytes. Stopping that process left 5,450,137,600 bytes on disk, 512,000 beyond the durable receipt. A dry run left both intact. A fresh Apply recovered both leases, verified the tail and adopted the exact stage length. It reconnected nine more times, including a forced loss at 7,452,917,760. |
| 50 GB recovery result | All eleven reconnects succeeded on the first retry. Two losses were injected. The other nine occurred during the live run and the cause was not established. The restarted job took 9,645.16 s including Compare and archive refresh. It received 44,577,342,054 SSH channel bytes to finish 44,549,862,400 file bytes. Both SHA-256 digests were `88293c41625c1fe25032dd684ee432a27a6b343b5b5bf0ad3e3e9b05d3009052`. No stage or receipt remained. |
| 50 GB update toward Windows | Three 4 KiB edits retained size and timestamp. Terminating the private `copy-data` channel caused a successful reconnect at 281,018,368 with no queued bytes replayed. Windows reused 49,987,417,088 bytes and received 12,582,912 payload bytes. The Mac SSH pipes sent 14,516,472 bytes and received 9,745,366. The job took 982.63 s. The new SHA-256 on both hosts was `4f7e6c367896528d7e0bf0847d07fe73c73e66616e13b65f248dbdf6e0ea0a2a`. |
| 50 GB update toward the Mac | Three new 4 KiB edits retained size and timestamp. The Mac continued copying local blocks after the SSH loss at 7,500,013,568 bytes. The next remote read resumed at 13,874,757,632. It reused 49,987,417,088 bytes and received 12,582,912 payload bytes. The Mac SSH pipes sent 801,004 bytes and received 16,873,925. The job took 518.58 s. The new SHA-256 on both hosts was `27b6c1bdd809e3b321c1e88ce2030818cf3fbb701b52aecdc38c894b33a75c4b`. |
| 50 GB upload after client exit | After the late-edit fix, a new set of three 4 KiB edits again kept size and timestamp. Stopping only the Mac test client left a 4,513,071,104-byte Windows stage. The original Windows hash still matched. A dry Compare left the stage, receipt and archive intact. A new Apply recovered both leases and adopted the exact stage length. It reused another 45,478,540,288 bytes on Windows and sent the remaining two blocks (8,388,608 bytes). The restarted job took 945.33 s with 10,023,577 SSH channel bytes sent and 7,649,618 received. Final SHA-256 on both hosts was `dab9c4901c8c8102b69eeb6ec2faee5a99f19f97fc99d329606bb3e7412c4c59`. |
| [4,096 small files](../Script/performance/ssh-files.mjs) | Each host contributed 2,048 files totaling 24,885,298 bytes, across 64 subfolders per side. Names included spaces, `#` and Unicode. Empty files were included. After 128 successful uploads the SFTP child was stopped. The first retry succeeded. All 4,096 copies completed with zero skips, errors or conflicts in 866.579 s. Both SHA-256 manifests over names and contents matched on both hosts. No stage remained. A dry Compare took 35.363 s, returned zero operations and left the archive byte-for-byte unchanged. |
| 2,048 small updates and a conflict | Both hosts started with the same 2,049 files. Each changed 1,024 separate files and both changed one more, keeping all sizes and timestamps. With Quick selected and block evidence enabled, Compare found 2,048 updates and the single conflict. After the first 128 downloads an SSH cut recovered on the first retry. Apply completed 1,024 updates in each direction with zero errors or skips in 1,196.01 s. The shared manifest was `3e52a226de1c94cd6e8b9a41bd78d7616a0ee4607c535ba3407f1247889f2099` on both hosts. The two conflicting hashes each retained their own value. Only that conflict remained on the read-only Compare, which took 25.26 s. |
| Reordered blocks and a short tail | All 20,971,549 bytes were reused in both directions. The two payload counts were zero. Same-size, same-time competing edits produced one conflict and preserved both hashes. |
| Source changed after indexing | The first build published the version indexed before a late, same-size and same-time Windows edit in a reused block, leaving a conflict at the next Compare. On the same 50,339,425-byte workload, a final source proof caught that edit before publication. The previous Mac file, the Windows edit and the rejected stage all survived. A fresh Compare and Apply synchronized the new edit. |
| Mac edit after sending a block | After 4,194,304 bytes reached a 67,109,895-byte Windows stage, an edit changed a byte range inside the sent block without changing size or mtime. The old client published stale data. The [local regression](../Dev/src/application/run/e2e/openssh/blocks.rs) reproduced it. With the final source check, Windows kept its exact prior digest and the Mac kept the edit. The rejected private stage remained unclaimed, its receipt was retired, and a new Compare and Apply transferred 4 MiB. The independent hashes then matched. |

Two prior 10 GB files and three prior 50 GB files were read back from the Mac's
central trash and the Windows root's private trash. All five SHA-256 digests
matched their pre-replacement values. The final upload left no stage or receipt.

The native Windows build passed 31 focused cases. The Mac passed 28 focused
cases, the isolated OpenSSH regression and the live SFTP conformance test
against Windows with the block helper disabled.

Windows OpenSSH accepted two write-only handles to a private stage. A read/write
recovery handle blocked a second writer. The [recovery code](../Dev/src/base/fs/vfs/sftp/resume.rs)
now closes the read verifier, rechecks the path and file metadata and reopens for writing
without creation or truncation. The full staged file must still pass independent verification.

#### Download performance

One request per file handle left the SSH link idle between reads. The
[bounded reader](../Dev/src/base/fs/vfs/sftp/resume/download.rs) fills disjoint
128 KiB slices of one 1 MiB buffer. It only runs with full evidence and `|blocks`.
The primary handle takes the last slice and remains positioned for a short tail or
EOF check. A failed batch advances no bytes. At a negotiated handle limit, the
reader continues on its original handle.

The Mac ran four isolated downloads in the order shown. Each run used a fresh
empty destination and the same random 134,220,412-byte Windows file, full evidence,
one file worker, fsync and verification. Both CLI builds used the Cargo test profile
at optimization level 1. Each destination matched the independent SHA-256 digest
`c9b18a5012f9665d2008bcdd7a605bac998319bb45a47348d5b67cfcc236a87d`.
The rate covers the growth of the private stage between approximately 1 MiB and
2 MiB short of the end. Total elapsed time includes SSH startup, Compare, Apply
and archive refresh. CPU is user plus system time and RSS is the peak reported by
`/usr/bin/time -l` on the Mac. The samples exclude Windows resource usage and are
specific to this route.

| Reader | Stage rate (MB/s) | Elapsed (s) | CPU (s) | Peak RSS (bytes) |
|---|---:|---:|---:|---:|
| Single | 2.387 | 62.82 | 2.31 | 23,052,288 |
| Parallel | 16.622 | 15.21 | 1.63 | 23,248,896 |
| Parallel | 12.136 | 23.34 | 1.71 | 23,281,664 |
| Single | 2.898 | 52.42 | 2.50 | 22,986,752 |

#### Upload performance

Two pairs started with byte-identical random 128 MiB files. Both used `|blocks`
for remote hashing, Paranoid, one worker, fsync and verification. Only the Delta
updates setting differed. On the Mac each successive edit replaced the same 4 KiB
range, 3,000 bytes into block 19 (zero based), without changing the timestamp.
Each pair received the same two new versions. Independent SHA-256 checks after
every Apply agreed. The last Compare on each pair was empty. The four isolated
measurements used the same Mac timing method as the downloads.

| Edit | Upload | SSH sent (bytes) | SSH received (bytes) | Elapsed (s) | CPU (s) | Peak RSS (bytes) |
|---|---|---:|---:|---:|---:|---:|
| 1 | Full | 134,273,452 | 92,306 | 34.09 | 1.11 | 33,357,824 |
| 1 | Incremental | 4,224,725 | 69,219 | 25.79 | 0.98 | 28,098,560 |
| 2 | Incremental | 4,225,069 | 93,813 | 32.51 | 0.98 | 28,835,840 |
| 2 | Full | 134,273,795 | 116,261 | 40.97 | 1.17 | 29,704,192 |

Each incremental upload reused 124 MiB and sent 4 MiB of file payload. Total
outgoing SSH channel bytes fell by 96.85% across the two edits. Elapsed time
fell by 22.33% in this sample. Full-file hashing, server-side copies, preservation
and channel setup still take time.

An earlier trial reverted a file to the exact initial contents. Sync identified
the restored digest as an older generation and selected a download. The table
excludes that trial. The paired runs used new content and checked the direction
of each Update before accepting the measurements.

#### Transfer window

The [browser checks](../Script/visual/desktop.test.cjs) passed 36 cases on macOS Chrome
159.0.8154.113 and Windows Edge 159.0.4402.55 using identical built assets and
synthetic IPC. They cover both themes, concurrent upload and download, keyboard
disclosure, paused transfers, reconnects, rates and an exact offset above 32 bits.
Additional Mac checks used 620 × 500 and 440 × 380 windows through 150% equivalent
zoom. Stop remained visible. The smallest visible transfer text was 11.5 CSS pixels.
Across four states in both themes, the lowest sampled foreground contrast against the
rendered background was 5.45:1. These tests did not launch a packaged webview.

### Restart, longer outages and competing edits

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
The [cache and conflict regressions](../Dev/src/application/run/archive/tests/refresh_cases/protection.rs)
exercise both sampled and whole-file digests.

The [checkpoint](../Dev/src/workflow/pipeline/apply/execute/checkpoint/mod.rs) and
[owner record](../Dev/src/base/fs/lock/owner.rs) serve different purposes. A checkpoint
can resume bytes only under fresh authority. The owner record can release a prior claim
only after the corresponding process has stopped. Losing either proof cannot authorize
a replacement. The [isolated SSH fixture](../Dev/src/application/run/e2e/openssh/checkpoint.rs)
also exercises cooperative cancellation, reopened backends and a damaged partial.
During a resumed download it closes four replacement connections before SSH
negotiation and checks that a fifth connection completes the file.

The local handoff suite passed 1,012 cases and checked 72 generated types.
It skipped 15 opt-in tests, including the two SSH checks run separately above.
The desktop persistence tests reopen both current and legacy comparisons for
review and reject their expired execution authority. All 24 browser tests passed.

### Earlier automatic reconnect checks

The Mac used the existing `ssh://win` route and a six-second request timeout. Each case
kept the original Apply process alive. A Windows file watcher identified the private upload
stage. A macOS filesystem notification identified the partial download. Only the SSH child
belonging to that Apply was terminated. Each successful case included independent SHA-256
checks, zero leftover stages, an empty Compare and an unchanged archive during that Compare.

| Transfer | Observed behavior |
|---|---|
| Mac to Windows, 32 MiB | Windows reported 7,864,320 staged bytes and no visible final file. Apply reopened at byte 7,864,320 and sent the remaining 1,572,864 bytes of the outstanding buffer before continuing. |
| Windows to Mac, 32 MiB | The reader delivered 1,536,000 bytes before the lost connection surfaced. Apply reopened at that offset and completed the same local stage. |
| Two interruptions, 64 MiB upload | The same Apply continued at bytes 8,650,752 and 19,398,656. The final SHA-256 matched on both systems. |
| First reconnect interrupted, 32 MiB download | Terminating the first replacement SSH process during setup triggered attempt 2 of 4. Apply continued at byte 1,536,000. |
| Existing Windows file, 24 MiB update | Windows reported 10,485,760 staged bytes. Apply resumed at exactly that offset. The replacement and the original retained in the Windows root's trash each matched their respective SHA-256 digests. |
| Concurrent Windows edit, 24 MiB update | After interruption the test changed the destination without changing its length or modification time. The resumed upload detected the different destination digest before preservation. Both edits survived. The next Compare reported one `both-changed` conflict. |

[Connection recovery](../Dev/src/base/fs/vfs/sftp/connection.rs) now backs off through
250 ms, 1 s, 2.5 s, 5 s, 10 s, 20 s and 30 s. Each attempt has its own timeout.
A monitored Apply can keep retrying at the cap. Unmonitored recovery retains the four-attempt limit.
[Upload recovery](../Dev/src/base/fs/vfs/sftp/resume.rs) retains up to eight 256 KiB
requests plus a 64 KiB overlap between write calls. It checks the retained bytes before
continuing. The current input buffer can also be outstanding during a failed write.
A resumed copy always reads back the stage. If Compare lacks a full digest, Apply
also reads the source again to reject mixed versions. These checks use extra bandwidth.
The current local execution lane checks the prior destination against full Compare
evidence before transfer and again before preservation on every Update. [Apply regression tests](../Dev/src/workflow/pipeline/apply/tests/stale/resume.rs)
cover changed sources, same-metadata destination edits and required verification.

### Earlier cross-process recovery and conflict checks

These cases predate automatic reconnect. A new CLI process performed each retry.

| Scenario | Observed result |
|---|---|
| Two-way sync | Four Mac files and three Windows files, including empty files, Unicode names and spaces, converged. Changes made on opposite sides flowed in the correct directions. The Mac and Windows independently computed matching SHA-256 digests. The next Compare found zero operations. |
| Interrupted download | Terminating the SSH process after 102,400 bytes of an 8 MiB file originally stranded the Windows lease. With the fix, the failed run left the archive byte-identical and no partial destination. A fresh Apply transferred the file and the next Compare was empty. |
| Interrupted upload | Windows held 3,929,088 staged bytes of a 24 MiB file when the connection closed. No final name was visible. Compare left both the abandoned stage and an unrelated, similarly named test file intact. Apply removed only its own stage, transferred the full file, and passed the independent digest check. |
| Windows edit during interruption | A second 24 MiB upload stopped after 4,455,424 staged bytes. The previous Windows file remained intact. Editing it before retry produced a two-sided conflict. A separate file transferred, the conflict remained visible, and manual resolution led to matching hashes and an empty Compare. |
| Conflicting modifications | One edit on both sides and two opposite edit-versus-delete cases produced three conflicts. Before the fix, two became copies after an unrelated Apply. After the fix all three persisted through two such runs. Manual resolution and two independent deletions converged with matching digests and zero remaining operations. |
| Standard evidence | With Windows as the source, a one-byte edit 1 MiB into an 8 MiB file missed the sample windows. The modification time changed by eight seconds and the other side deleted its copy. Compare reported a conflict that survived an unrelated Apply. |

[Lease recovery](../Dev/src/base/fs/lock/pending.rs) only uses a local record left by the stopped
writer for that endpoint and claim. [Regression tests](../Dev/src/base/fs/lock/pending/tests.rs)
cover corrupt records, changed owners, competing writers, lost acknowledgments and staging path checks.

## Earlier local regression checks

The separate macOS loopback fixture used temporary keys, an isolated configuration,
a loopback listener and the installed OpenSSH client and SFTP server.

| Check | Result |
|---|---|
| `npm run test:all` | 757 Rust tests passed across the workspace, 14 opt-in Rust tests skipped. 171 frontend tests and 14 repository audits passed. All 71 generated types were current. Type generation's own filtered Rust runs are excluded from the count. |
| `cargo test -p syncdash --lib openssh_loopback -- --ignored` | Passed separately. Includes 13 VFS contract cases, mirror operations, archive refresh, a clean second Compare and forced socket loss during upload, readback and download. Late reconnect after verification, missing claim, changed source or alias, cancellation and a server that stays offline all blocked unsafe continuation. |
| `npm run typecheck`, `npm run build` | Passed. Refreshed the tracked web bundle. |
| `node --test Script/visual/desktop.test.cjs` | 24 browser checks passed. The interactive design preview also passed in both themes at 1280 × 760 and 860 × 560 with no horizontal overflow. |
| Rust formatting, workspace Clippy with warnings denied, Git whitespace checks | Passed. |

## Upgrade notes and residual risks

- [Sharing history](../README.md#start-a-two-way-sync-from-either-device) is opt-in.
  Upgrade both clients and start with separate new local archives. Shared metadata
  includes relative names and full digests. Keep it on trusted storage, allow space for
  full snapshots and retain independent file backups. There is no distributed rollback.
  A split publication requires checking and restoring consistent metadata before sync.

- Review the first Compare for each older sync job. Files missing from one root may be copied
  back until the pair has usable history. Successful refresh backs up unbound history and
  history from another evidence tier. Keep archives outside the synchronized trees.
  The second scan adds work, especially over a WAN.
- Upgrade both ends of a `peer://` job together. A conventional `ssh://` server needs SFTP
  v3, write access for leases and `hardlink@openssh.com`. Uploads with default durability also
  require `fsync@openssh.com`. Direct `sftp://` and SSH servers without statvfs v2
  leave space unknown, which can prevent unattended Apply. Check account quotas separately.
- Full verification of prospective changes costs extra reads. Unchanged-looking files can
  still escape a quick or sampled scan. Earlier archives and files that never transferred
  may lack a full publication digest. Choose Paranoid for full evidence on ordinary jobs.
  SSH block updates with a local counterpart already require fresh full evidence on both
  hosts. They save network payload while still reading and staging whole files on disk.
  A change that shifts block boundaries can invalidate all subsequent matches.
  Preserve the original history when switching between app versions.
- An SSH account and hostname do not uniquely identify a disk. DNS aliases, bind mounts,
  changed server storage and a misdirected peer pull mount can still refer to unexpected data.
  Keep mounts distinct and use required root markers where possible. Check actual server access
  with `syncdash cred test` before reviewing a new job.
- Recovery covers individual regular copies and updates of at least 1 MiB on SSH and
  local/SSH pairs. A missing stage restarts the transfer. Invalid inputs stop the attempt
  and can leave hidden files for inspection. Lost ownership records may require manual
  lock investigation. A process exit still requires a fresh Compare and authorized Apply.
  There is no whole-job rollback. Previously discarded history cannot be reconstructed.
- Live transfers used both Mac and Windows clients and an isolated Ubuntu server.
  The installed desktop UI, public cloud servers and live `peer://` execution remain
  unverified. Timing results apply to the tested routes. No installation, deployment
  or personal file synchronization was performed.
