# Transfer recovery

[Protocol](SYNC_PROTOCOL.md) · [Test selection](TESTING.md) · [Historical evidence](../dev_note/README.md)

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
