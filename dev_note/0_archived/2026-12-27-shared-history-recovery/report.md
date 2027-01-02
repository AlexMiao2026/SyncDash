# Shared recovery, conflict review, directory checks and storage

Recorded in `a480a54`. See the [test history](../../README.md) for related work.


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
