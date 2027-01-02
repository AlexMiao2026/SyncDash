# Windows clients and Linux SSH servers

Recorded in `25c6d54`. See the [test history](../../README.md) for related work.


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
See [Windows and Linux setup](../../../README.md#start-on-windows-or-connect-to-a-linux-server)
and [live test instructions](../../../docs/local-development.md).

| Finding | Correction and evidence |
|---|---|
| Windows launched through `ssh win` stalled after sending 9 bytes and receiving none. | The [OpenSSH launcher](../../../Dev/src/base/fs/vfs/sftp/openssh.rs) clears the [inherited Windows descriptor table](https://github.com/PowerShell/Win32-OpenSSH/issues/2037) for the new SSH process only. The native client completed the Mac and Ubuntu tests in the same outer session. |
| A login profile could override the SFTP subsystem. | Command and terminal defaults are disabled. Resolution, probes, reconnects and block helpers share the initiating client's optional `SYNCDASH_SSH_CONFIG`. A forced terminal and an interactive command in a test profile did not interfere. A missing profile, a mismatched key, a missing folder and a requested but unavailable block helper all failed safely. |
| Space on SSH roots was unknown. | A separate authenticated [statvfs query](../../../Dev/src/base/fs/vfs/sftp/connection.rs) checks the endpoint, canonical root and capabilities. It uses available fragments for the login user. A 100% reserve blocked a 256 KiB Linux upload without changing the archive or publishing the file. A retargeted alias failed the query while the original session remained readable. |
| A Linux folder contained two names differing only by case. The first spelling could win. | [Compare](../../../Dev/src/workflow/pipeline/compare/matching.rs) protects the full colliding scope before pairing files, directories or links. On Windows, both spellings, a reserved name and an alternate stream name became four conflicts. On Mac, the Linux case and Unicode test reported six colliding paths, protected two other children in those folders and copied two unrelated files. The archive excluded disputed paths. |
| A single spelling per side compared correctly, but Apply used the destination name on Linux. | Two of four operations failed and a new child created a second folder. [Planning](../../../Dev/src/workflow/pipeline/compare/planning/names.rs) retains each root's spelling and uses the nearest paired parent for new children. Two successive rounds of Windows and Linux edits each applied all four changes. Both SHA-256 manifests matched their expected paths and each repeat Compare was empty. |
| A 300-file scan reported 48 false conflicts. A separate Apply lost lease validation after 42 of 256 copies. | The Mac server advertised 251 handles. Dropping a reader sent CLOSE without returning the client library's handle slot. [Readers](../../../Dev/src/base/fs/vfs/sftp/resume.rs) now wait for CLOSE, including early exits and parallel ranges. A low-limit loopback test reproduced the failure before the fix. The live rescan read 300 of 300 files. A fresh Compare left the original receipt intact, and the next Apply completed the 214 outstanding copies. SHA-256 matched on all 256 files. |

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
