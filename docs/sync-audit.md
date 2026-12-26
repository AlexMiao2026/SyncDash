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

### Automatic reconnect during Apply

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

[Connection recovery](../Dev/src/base/fs/vfs/sftp/connection.rs) uses four attempts with
delays of 250 ms, 1 s, 2.5 s and 5 s. Each attempt also has the configured timeout.
[Upload recovery](../Dev/src/base/fs/vfs/sftp/resume.rs) retains up to eight 256 KiB
requests plus a 64 KiB overlap between write calls. It checks the retained bytes before
continuing. The current input buffer can also be outstanding during a failed write.
A resumed copy always reads back the stage. If Compare lacks a full digest, Apply
also reads the source again to reject mixed versions. These checks use extra bandwidth.
Updates on an SSH pair read the previous destination once before transfer and repeat
that check after an interruption. [Apply regression tests](../Dev/src/workflow/pipeline/apply/tests/stale/resume.rs)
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

## Local regression checks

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
- Update plans do not contain a full prior destination digest. A same-kind edit made after
  Compare but before staging can escape detection. Replaced data goes to trash or version
  history. Run Compare again if another program has been writing. Sampled evidence can miss
  edits outside sampled windows. Choose full evidence when that matters.
- An SSH account and hostname do not uniquely identify a disk. DNS aliases, bind mounts,
  changed server storage and a misdirected peer pull mount can still refer to unexpected data.
  Keep mounts distinct and use required root markers where possible. Check actual server access
  with `syncdash cred test` before reviewing a new job.
- Resume offsets live only in the running Apply. After retry exhaustion, cancellation or exit,
  a new Apply restarts an unfinished file from byte zero. There is no whole-job rollback.
  Inaccessible private stages can remain. A process killed before it saves a pending release,
  or a lost local record, can still require manual lock investigation. Previously discarded
  conflict history cannot be reconstructed from a surviving file alone.
- The real Windows test exercised its OpenSSH server. Native SyncDash execution on Windows,
  installed desktop behavior, public cloud servers, live `peer://` execution and WAN performance
  remain unverified. No installation, deployment or personal file synchronization was performed.
