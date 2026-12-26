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
| **High** · Wrong SSH destination | [System OpenSSH](../Dev/src/base/fs/vfs/sftp/openssh.rs) runs a fixed SFTP subsystem with strict host trust and no interactive prompts. File paths stay in SFTP. A digest of the effective hostname, user and port binds history and Compare. A changed endpoint blocks Apply. Two aliases resolving to the same account are checked for overlapping source and target paths. | Unknown and changed host keys, stale endpoint, alternate alias and private staged permissions |
| **High** · Partial or incompatible peer Apply | [Peer transport](../Dev/src/workflow/transfer/peer.rs) checks protocol compatibility, quotes command arguments for the remote shell and limits network waits. Scans and package Apply honor required markers. Receipt requires the exact byte count. A failed push stops dependent pulls. | Peer probe, shell quoting, package receipt and mount preflight tests |
| **Medium** · Misconfigured jobs and confusing failures | The editor explains SSH paths, preserves remote path case, and keeps archive suggestions local. Generated jobs append a territory before connection options. Invalid hosts, ports, pasted passwords, unsupported flags and duplicate options are rejected. Connection diagnostics avoid echoing SSH banners. | Job and credential tests, path history, generated review vectors and browser tests |

## Mac and Windows over Tailscale

The Mac CLI ran the shared engine against Windows OpenSSH 9.5 using the existing `win` alias.
Both sides used new temporary folders. The job registry, cache, trash and archive were isolated.
For the disconnect tests, only the SSH subprocess serving the active SFTP transfer was terminated.
The Tailscale connection and SSH server stayed online.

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

- Review the first Compare for each older sync job. Files missing from one root may be copied
  back until the pair has usable history. Successful refresh backs up unbound history. Keep
  archives outside the synchronized trees. The second scan adds work, especially over a WAN.
- Upgrade both ends of a `peer://` job together. A conventional `ssh://` server needs SFTP
  v3, write access for leases and `hardlink@openssh.com`. Uploads with default durability also
  require `fsync@openssh.com`. SFTP free space is unknown, which can prevent unattended Apply.
- Full verification of prospective changes costs extra reads. Unchanged-looking files can
  still escape a quick or sampled scan. Earlier archives and files that never transferred
  may lack a full publication digest. Choose Paranoid when every byte must be compared.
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
- Live transfers used the Mac as the SSH client and Windows as the OpenSSH server.
  Windows also ran native Rust tests in an isolated Git snapshot. A live Windows SSH client,
  the installed desktop UI, public cloud servers, live `peer://` execution and WAN performance
  remain unverified. No installation, deployment or personal file synchronization was performed.
