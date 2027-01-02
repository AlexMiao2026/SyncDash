# SSH block updates and transfer management

Recorded in `e85fc73`. See the [test history](../../README.md) for related work.


The Mac initiated both directions. The Windows peer ran a native build from a temporary
Git export, selected for this test by a client environment variable. The machines kept
their installed tools and SSH configuration. [Normal setup](../../../README.md#changed-block-updates)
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
| [4,096 small files](../../../Script/performance/ssh-files.mjs) | Each host contributed 2,048 files totaling 24,885,298 bytes, across 64 subfolders per side. Names included spaces, `#` and Unicode. Empty files were included. After 128 successful uploads the SFTP child was stopped. The first retry succeeded. All 4,096 copies completed with zero skips, errors or conflicts in 866.579 s. Both SHA-256 manifests over names and contents matched on both hosts. No stage remained. A dry Compare took 35.363 s, returned zero operations and left the archive byte-for-byte unchanged. |
| 2,048 small updates and a conflict | Both hosts started with the same 2,049 files. Each changed 1,024 separate files and both changed one more, keeping all sizes and timestamps. With Quick selected and block evidence enabled, Compare found 2,048 updates and the single conflict. After the first 128 downloads an SSH cut recovered on the first retry. Apply completed 1,024 updates in each direction with zero errors or skips in 1,196.01 s. The shared manifest was `3e52a226de1c94cd6e8b9a41bd78d7616a0ee4607c535ba3407f1247889f2099` on both hosts. The two conflicting hashes each retained their own value. Only that conflict remained on the read-only Compare, which took 25.26 s. |
| Reordered blocks and a short tail | All 20,971,549 bytes were reused in both directions. The two payload counts were zero. Same-size, same-time competing edits produced one conflict and preserved both hashes. |
| Source changed after indexing | The first build published the version indexed before a late, same-size and same-time Windows edit in a reused block, leaving a conflict at the next Compare. On the same 50,339,425-byte workload, a final source proof caught that edit before publication. The previous Mac file, the Windows edit and the rejected stage all survived. A fresh Compare and Apply synchronized the new edit. |
| Mac edit after sending a block | After 4,194,304 bytes reached a 67,109,895-byte Windows stage, an edit changed a byte range inside the sent block without changing size or mtime. The old client published stale data. The [local regression](../../../Dev/src/application/run/e2e/openssh/blocks.rs) reproduced it. With the final source check, Windows kept its exact prior digest and the Mac kept the edit. The rejected private stage remained unclaimed, its receipt was retired, and a new Compare and Apply transferred 4 MiB. The independent hashes then matched. |

Two prior 10 GB files and three prior 50 GB files were read back from the Mac's
central trash and the Windows root's private trash. All five SHA-256 digests
matched their pre-replacement values. The final upload left no stage or receipt.

The native Windows build passed 31 focused cases. The Mac passed 28 focused
cases, the isolated OpenSSH regression and the live SFTP conformance test
against Windows with the block helper disabled.

Windows OpenSSH accepted two write-only handles to a private stage. A read/write
recovery handle blocked a second writer. The [recovery code](../../../Dev/src/base/fs/vfs/sftp/resume.rs)
now closes the read verifier, rechecks the path and file metadata and reopens for writing
without creation or truncation. The full staged file must still pass independent verification.

#### Download performance

One request per file handle left the SSH link idle between reads. The
[bounded reader](../../../Dev/src/base/fs/vfs/sftp/resume/download.rs) fills disjoint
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

The [browser checks](../../../Script/visual/desktop.test.cjs) passed 36 cases on macOS Chrome
159.0.8154.113 and Windows Edge 159.0.4402.55 using identical built assets and
synthetic IPC. They cover both themes, concurrent upload and download, keyboard
disclosure, paused transfers, reconnects, rates and an exact offset above 32 bits.
Additional Mac checks used 620 × 500 and 440 × 380 windows through 150% equivalent
zoom. Stop remained visible. The smallest visible transfer text was 11.5 CSS pixels.
Across four states in both themes, the lowest sampled foreground contrast against the
rendered background was 5.45:1. These tests did not launch a packaged webview.
