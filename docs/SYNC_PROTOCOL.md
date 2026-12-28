# Synchronization protocol

[Architecture](ARCHITECTURE.md) · [Recovery](RECOVERY.md)

```text
job -> route -> scan both roots -> Compare -> review -> authorized Apply
                                                        |
                       paired archive <- rescan <- preserve and publish
```

Paths below refer to the Rust modules in [Dev/src](../Dev/src).

## Transport and evidence

- **Location.** Only `run` selects transport from the root phrases. A `peer://` root delegates
  scanning and Apply to the far-side SyncDash. This process operates `ssh://`, `sftp://`, `ftp://`,
  `ftps://` and `smb://` roots through the synchronous `Vfs` trait. The two SFTP routes share
  staging, server capability checks and leases. System OpenSSH owns the `ssh://` connection.
  A digest of its resolved host, user and port binds the cache, Compare and archive history
  across reconnects. Direct SFTP and peers use the built-in client and OS credential store.
- **OpenSSH clients.** The initiating host owns both directions. One connector selects the
  local OpenSSH profile for endpoint resolution, SFTP, probes, reconnects and block helpers.
  Only the local process can select an alternate file through `SYNCDASH_SSH_CONFIG`.
  Windows launches the system client with fresh pipes and clears inherited Win32-OpenSSH
  descriptor state on that child. Interactive login commands and terminal requests are disabled.
  For `ssh://` with `statvfs@openssh.com` v2, a space query opens a disposable connection,
  checks the endpoint, root and extensions, and converts available fragments to bytes.
  The query cannot replace the primary channel or take over a lease. Direct `sftp://`
  leaves free space unknown.
  SFTP readers explicitly close file handles, including partial reads and parallel ranges.
  An acknowledged close releases the client's negotiated handle slot for later operations
  on the same connection.
- **SSH delta.** The opt-in `|blocks` root requests a bounded, read-only digest or index
  via `syncdash ssh-blocks` on the validated host. Only the scanner touches the helper's
  local files. Paths travel in structured stdin. `delta` with a local counterpart selects
  fresh full evidence for both Compare and archive refresh. The Apply worker rebuilds the
  ordinary private stage with local matches or SFTP `copy-data`. Large files require
  a fresh source digest as well as stream and stage verification, even when no
  blocks matched. Apply then uses the existing preservation and exclusive
  publication path. A proof cannot grant write authority. The primary SFTP
  connection still owns lease recovery.
  For large downloads with whole-file evidence, up to eight read handles fill one
  1 MiB window on that session. A failed window advances no bytes. All handles reopen
  after the endpoint, lease and source checks. The final stream digest covers every range.
- **Name conflicts.** Compare indexes files, directories and links together by normalized
  path before matching by kind. Multiple spellings of one key on either side protect the
  entire subtree on both sides. The planner reports every colliding spelling, skips
  dependent actions and prevents removal of enclosing directories. Identical results,
  sample escalation and archive refresh respect the same exclusions.
- **Per-side paths.** For Copy, Update and Delete, `Op.path` names the executing
  side. An optional `from` retains a different spelling of the same comparison key
  on the opposite side. A new child inherits the nearest matched parent directory's
  spelling. Reversal swaps both names. Apply validates both, reads the origin and
  stages at the destination. Packages carry the payload under its receiving name.
  Move keeps its existing meaning of `from` as the old name on the executing side.

## History and review

- **Sync history.** The archive binds an ordered root pair and case policy. Refresh compares
  both post-Apply snapshots. Deferred differences and edit-versus-delete conflicts can keep
  their last common generation. Conflicts and ambiguous names cannot establish a new agreement.
- **Shared sync history.** Schema 5 opts a two-way job into `run/archive/shared/`.
  This is a separate agreement for one physical pair. Sorted lease ledger IDs bind the
  stream across reversed clients. The scope includes the comparison policies. The local
  archive pins the ordered endpoints and the last witnessed version for that client.
  Earlier jobs keep the same configuration revision when the new option is off.
  Full, uncached scans and conflict reporting prevent a change of initiator from
  selecting a different conflict winner. Each version records relative entries, a
  platform and a conflict count. File payloads and local run logs stay separate.

  ```text
  Compare -> verify paired heads or proven split + client pin -> immutable plan
  Apply   -> leases -> recheck -> repair split -> operations -> scan both -> reconcile
          -> verify stages -> paired intents -> publish both -> retire intents -> pin
  Storage -> inspect -> exact approval -> leases -> repair or compact -> verify
  ```

  Each generation binds the physical pair, policy and parent. A missing last copy
  requires two matching preparation records and a fully verified surviving snapshot.
  Earlier gaps, incompatible settings and mismatched records block execution.
  A read-only preview never repairs metadata. Cleanup checks the selected snapshots,
  preserves a contiguous range of IDs in two verified indexes, and only then removes
  older tables. At least two complete versions stay available. Local pins continue to
  recognize compacted generations. Unrecognized stages are reported and left in place.
- **Conflict review.** Compare generates alternatives only for supported, unambiguous
  regular files. The plan digest covers these alternatives. The UI can select a choice
  for an original row index. Rust expands it from authenticated evidence. A reviewed
  rename checks its peer, both names, the held file and its published contents. Only
  a successful move can supply its timestamp correction to the dependent copy.
  A skipped possible restore retains its previous agreement across unrelated changes.
  Two-way file deletions and reversed copies depend on fresh peer absence. Reversing
  the deletion back to a copy drops that condition and uses exclusive publication.
- **Mutation evidence.** The plan records each Update or Chmod predecessor. For the
  local execution lane, including SFTP, `run/local/protection.rs` promotes the bytes
  at risk to full hashes. Reversing an Update swaps the two proofs in Rust and the
  TypeScript preview. Apply rechecks the predecessor twice. Older results remain
  viewable and cannot authorize a replacement without the necessary evidence.
  After successful publication, the archive may retain the stream digest alongside a
  sample or size and mtime. It can veto a destructive action on a later Compare.
  If verification contradicts a cache-enabled scan, discard that plan and repeat
  both scans once without reuse. A second disagreement stops Compare. A failed
  copy can evict a disproved cache entry, never populate it from a failed stream.

## SSH verification

- **Incremental SSH verification.** The filtered walk owns membership and spelling.
  The per-root hash cache supplies candidate pages only. Below 4 MiB, the SSH helper
  verifies each included file and returns either the matching page digest or a full
  digest vector. A page binds ordered paths, sizes, raw seconds and content IDs.
  Both hosts bound requests by wire bytes, file count and bytes to read. Incomplete
  proof frames, a changed file or a failed child process invalidate the scan.
  The helper checks a native name digest for each visited folder, including excluded
  names without reading their contents. A complete indexed leaf fitting one page
  can send ordered stamps and a name digest. A mismatch requires fresh file hashes.
  A complete, identical per-root index needs no rewrite. Standard SFTP rejects
  ambiguous Windows path lengths before a missing file can authorize a write.
- **Small SSH files.** Known updates below the 4 MiB delta threshold use the
  bounded streaming pool. Larger or unknown-size delta candidates remain serial.
  `fs/lock/ledger.rs` groups waiting checks only when they precede the same fresh
  ownership observation. The SFTP lane reads independent lease facts together on
  one session. No elapsed-time cache authorizes writes. Scan diagnostics distinguish
  the source and target even during the common Refresh phase.
  For files up to 64 KiB, `sftp/batch.rs` groups up to 16 independent requests
  on a pinned session. It dispatches metadata, verified downloads, first writes
  and stage reads concurrently. A file keeps its own handle, result and publication
  checks. The scheduler adapts small-file admission to latency and failures.
  A single optional `limit_kib` budget paces new payload across both directions.

## Change journals

The desktop subscribes before bootstrap. A generation owns both subscriptions,
one pending set per root and an in-memory snapshot pair. The SSH block helper
accepts a read-only watch request and sends length-prefixed JSON frames with a
monotonic sequence, cursor, reset flag and paths. The first frame confirms the
subscription. Idle streams send heartbeats every five seconds. A lost channel,
invalid sequence or timeout discards the pair and falls back to full polling.
After a successful poll, an eligible SSH pair can retry the subscription at a
scheduled interval, at least a minute after fallback. The new bootstrap uses the
next ticket in the same generation and replaces that interval's poll.
More than 512 pending paths or 256 KiB in a feed requires a full scan.

FSEvents, ReadDirectoryChangesW and inotify provide relative path hints.
On Windows the optional NTFS USN cursor detects a changed journal or a gap.
No administrator permission or journal creation is requested. Persisted cursors
cannot seed file observations after restart. For eligible jobs the worker
refreshes the same paths on both sides, verifies parent names and reads dirty
files without cached hashes. A periodic scan, uncertain directory membership,
an action outside the refreshed paths or an executable unattended plan requires
a complete Compare. A full scan in progress never queues a repeat just because
it took longer than its interval.

## Shared setup

A pairing invitation carries two folder names and ledger identities, the shared
head, helper requirement and explicit job rules. Its checksum detects transport
damage. It grants no remote access. The receiver supplies a local SSH alias,
reviews the job and explicitly approves creation. Import requires the same
head and ledger IDs, matching rules, a compatible opted-in helper and an
available job name. A separate archive pins the observed head on this device.

For matching folders, the baseline preview binds both full-content tables and
the initial shared revision. Applying it checks for zero differences, then
checks the tables again under both leases using the ordinary shared publication
transaction. It has no file-operation execution path. Undo uses a separate
[run record and review](RECOVERY.md#undo-recorded-changes).
