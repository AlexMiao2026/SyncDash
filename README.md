# SyncDash (`syncdash`)

SyncDash is a safety-first, multi-target file synchronization tool for the command line and desktop. Its core workflow is:

```text
scan roots -> compare snapshot tables -> review a plan -> apply selected operations
```

Snapshots, plans, progress events, and run records are inspectable JSONL artifacts. The same Rust library powers the CLI and the Tauri v2 desktop app, so both shells use the same comparison, safety, transport, and apply logic.

SyncDash supports local folders, mounted shares, [cloud folders over OpenSSH](#cloud-folders-over-openssh), direct SFTP, FTP/FTPS, native SMB, and SSH peers. It detects content-identical moves, maintains sync archives, verifies transfers, and preserves replaced data. See [recovery limits](docs/RECOVERY.md) and the [dated test reports](dev_note/README.md).

## What it provides

- Three modes: source-authoritative `mirror`, bidirectional `sync`, and add-only `enrich`.
- One source with multiple selectable targets; each source/target pair keeps its own Compare result and review state.
- JSONL snapshot and plan files suitable for inspection, piping, archiving, and peer execution.
- BLAKE3 evidence, move detection, optional FastCDC delta transfer and changed-block SSH updates, write verification, and a durable hash cache.
- Atomic staged writes, root leases, disk-space and deletion-ratio checks, trash, optional versioning, and dry-run defaults.
- FFS-compatible include/exclude masks, Unicode normalization, case handling, Windows-name validation, symlink policies, and Unix-mode preservation.
- Optional shared two-way history, a transfer recovery center, read-only SSH diagnostics and per-run reconnect events.
- A React 19 desktop UI for jobs, Compare, Run Scope, review, Apply, AutoScan, progress, logs, and CSV export.
- Hub-and-spoke synchronization through ordinary local/VFS roots or a `peer://` root whose far-side SyncDash scans and applies locally.

## Architecture

```text
SyncDash/
├── Dev/                        product source
│   ├── src/                    Rust core library and CLI
│   │   ├── base/               foundation, persisted model, and filesystem boundaries
│   │   ├── services/           observability and durable stores
│   │   ├── workflow/           scan/compare/apply pipelines and transfer
│   │   ├── application/        startup, jobs, run history, and orchestration
│   │   └── shell/cli/          command-line contract and dispatch
│   ├── src-tauri/              Tauri desktop crate
│   │   └── src/                app, contracts, features, and grouped IPC commands
│   └── typescript/
│       ├── core/               types, pure domain/application logic, and infrastructure
│       ├── ui/features/        feature-owned React components and hooks
│       ├── ui/pages/           workspace and progress controllers, runtime, and views
│       ├── ui/shared/          focused reusable UI primitive families
│       ├── ui/windows/         thin independent window composition roots
│       ├── styles.css          webview stylesheet entry
│       └── styles/             shared tokens, controls and window styles
├── docs/                       architecture, protocol, recovery and delivery
├── dev_note/                   dated plans and verification
├── design/                     interactive HTML previews with synthetic data
├── Script/                     generators, tests, visual checks, performance fixtures and audits
├── tests/                      Rust integration tests
├── tools/builder/              cross-platform project Builder adapter and test runner
├── tools/testing/              test modules, selection policy and test parameters
└── dist/                       committed frontend output embedded by Tauri
```

[Architecture](docs/ARCHITECTURE.md) · [Sync protocol](docs/SYNC_PROTOCOL.md) · [Build](docs/BUILD.md) · [Tests](docs/TESTING.md)

The full placement and dependency rules are in [`Dev/ARCHITECTURE.md`](Dev/ARCHITECTURE.md).
Rust dependencies point downward through the layers; `Dev/src/lib.rs` is the authoritative Rust
contract. Multi-responsibility branches recursively separate models, policy/state, persistence,
coordination, execution, and delivery; architecture audits reject upward dependencies and generic
catch-all directories. `run` selects the transport once. A VFS root such as `ssh://studio/srv/audio` is
operated by this process, while `peer://host/path` delegates scanning and apply to SyncDash on the
peer.

## Sync behavior

| Mode | New item | Changed item | Deleted item | Move |
|---|---|---|---|---|
| `mirror` | Copy source to target | Source wins | Remove target extra | Replay on target |
| `sync` | Fill either side | Use the last-sync archive; concurrent edits conflict | Propagate only with archive evidence | Replay on the other side |
| `enrich` | Copy source to target | Update only when source is newer | Keep it | No move pairing |

Without a usable archive, `sync` fills missing items, reports differences and possible moves, and avoids attributing a missing file to deletion. Keep a separate local archive outside both roots for each ordered pair and case policy. After a successful Apply, SyncDash rescans both sides and advances history only for entries that agree at the selected evidence tier. This adds a target scan, including on remote jobs.

**Restoring older content.** If the two files differ and either matches a known older version, Sync reports a possible restore for review. A disconnected replica and a deliberate rollback can have the same bytes. Check both versions before choosing a winner. A skipped restore stays unresolved during unrelated syncs. Sync also checks that the other copy is still absent immediately before propagating a deletion.

**Upgrading existing jobs.** An older archive without a pair binding cannot authorize deletes. Review the first Compare carefully because missing files can be copied back. The first successful refresh keeps an immutable backup of the unbound archive and writes paired history. A job pointing at another pair's bound archive stops. Offline `compare --archive` ignores mismatched history with a warning.

The `rigor` preset selects the usual scan and verification settings. [SSH block updates](#changed-block-updates) require full scans of both hosts and verification of large transfers.

| Rigor | Evidence read during a scan | Cache | Verify writes | Typical use |
|---|---|---|---|---|
| `quick` | Metadata only | — | No | Structural review |
| `fast` | Sample changed surfaces | Yes | No | Cloud or media collections |
| `balanced` | Sample changed surfaces | Yes | Yes | Frequent external-drive sync |
| `standard` | Fresh samples for every file | No | Yes | Default daily use |
| `paranoid` | Every byte | No | Yes | Migration or media audit |

Files below 4 MiB are fully read when sampling; larger files use 256 KiB windows at the head, middle, and tail. When sampled digests agree but mtimes diverge, SyncDash escalates to full hashing before deciding equality. `evidence`, cache, and verification fields can override a preset explicitly.

Two timestamps within the run's mtime equality window count as the same instant. The 2-second default is a floor for FAT and SMB rounding, not a fixed tolerance: each run raises the window to the coarser of the two backends' declared mtime precision, so a root that reports whole minutes — an FTP LIST listing — is compared on a minute-wide window. The window a comparison used is recorded with its result, and the desktop's timestamp cues read that number rather than the default.

A directory the scan is refused — a Windows ACL that excludes the running account, a macOS TCC gate on `~/Desktop` or an external volume — does not stop the walk. The scan records the subtree as unread, keeps going, and reports every such path in one pass; the snapshot header carries them, and compare then leaves both sides blind at and under each one. Nothing inside an unread subtree is copied, deleted, or counted as a difference, and the desktop banner, the CLI preflight warning, and the plan header all name the paths so the remedy is per path rather than per run. This matters because a directory is recorded when its parent lists it: without the suppression it would sit in the table with zero children, and under `mirror` zero children is a delete for every file the other side still holds. Excluding an unreadable path in the job's filter also works — the filter is consulted before the path is reported. Only an unreadable *root* still fails the scan, because there is no evidence left to suppress against.

Current snapshot tables use strict schema 2. Headers, evidence kinds, entry shapes, root-relative paths, and content identities are validated exactly; missing or unknown fields are rejected. Move pairing requires a full BLAKE3 identity on each candidate, so a fully hashed small file in a sampled scan can still pair while a sampled digest can never authorize a move. Legacy schema 1 is accepted only at the archive-migration boundary, which retains an immutable backup and migration receipt.

## CLI quick start

Use `syncdash --help` and `syncdash <command> --help` for the complete contract.

```bash
syncdash jobs
syncdash run photos                         # Compare only
syncdash run photos --apply                 # Apply and refresh the archive
syncdash run --all                          # Run every configured job
syncdash gui                                # Open the desktop app

syncdash scan ./source --out source.jsonl
syncdash scan ./target --out target.jsonl
syncdash compare --source source.jsonl --target target.jsonl \
  --mode mirror --out plan.jsonl
syncdash apply plan.jsonl                   # Dry-run
syncdash apply plan.jsonl --apply

syncdash pack plan.jsonl --out package.tar
syncdash apply-pack package.tar             # Validate and dry-run
syncdash apply-pack package.tar --apply
```

Other commands manage territories and generated jobs, credentials and backend capabilities, root markers, logs, trash, version history, restore, peer chunks, and package reception.

## Job configuration

Jobs are TOML files in `%APPDATA%\syncdash\jobs\` on Windows and `~/.config/syncdash/jobs/` on macOS and Linux:

```toml
schema = 5
job_id = "0123456789abcdef0123456789abcdef"
mode = "sync"
source = 'D:\Data\Photos'
targets = ['ssh://studio/srv/photos']
archive = 'D:\SyncDash\archives\photos.jsonl'

# shared_history = true                # opt in on both clients with new local archives
# rigor = "standard"                    # quick | fast | balanced | standard | paranoid
# evidence = "sampled"                  # none | sampled | full
# include = ["*"]
# exclude = ["*/.cache/", "*/*.tmp"]    # FFS-compatible masks
# case_sensitive = false
# require_marker = true
# max_delete_ratio = 0.5
# versioning = true
# autoscan_interval_secs = 30
# autoscan_auto_apply = false
```

`targets` is the only current target authority and contains at least one root. The registry assigns `job_id`; identity survives rename but changes after delete/recreate. Schema v1-v3 jobs migrate on load to canonical targets, AutoScan names, evidence policy, and current filters. Schema 4 jobs keep their existing settings and local history. Saving writes schema 5. Upgrade all clients that open these jobs before saving. Older versions may refuse the new schema.

Each target has an independent Compare/Apply scope. Editing or swapping roots persists the exact selected target and invalidates evidence whose configuration revision no longer matches. Use one target per `sync` job or peer job.

## Cloud folders over OpenSSH

Enter `ssh://[user@]host[:port]/absolute/path` in **Source** or **Target**. The host can be an OpenSSH alias, a reachable DNS name, a Tailscale address or a bracketed IPv6 address. The folder must already exist. Standard SSH sync only needs SyncDash on the local machine. Optional changed-block transfers need the matching CLI on the server.

1. Configure the system OpenSSH client for noninteractive access. Verify the server fingerprint independently and establish host trust first. SyncDash refuses unknown and changed keys. It uses the configured user, port, identities, agent and jump host when applicable. An explicit `|key=` names an existing local file with an absolute or `~/` path. Never paste passwords or key contents into a job.
2. Check the directory and advertised extensions with `syncdash cred test "ssh://studio/srv/photos"`. This check does not test write permissions. Apply needs write access on both roots for leases and SFTP v3 with `hardlink@openssh.com`. With the default `fsync = true`, file uploads also require `fsync@openssh.com`. Servers without the required extensions can still participate in Compare.
3. Select **Compare** or run `syncdash run photos`. Review directions, conflicts, removals and available space before authorizing Apply. Keep the archive on a local or mounted filesystem.

The SSH network timeout defaults to 20 seconds. Set `|timeout=60` for a slower link (1–86400 seconds). Use a new archive and Compare again after redirecting a host alias. Keep each root distinct even when different names or mounts reach the same storage.

SSH and SFTP batch independent requests for files up to 64 KiB on one connection. Each file keeps its own verification, preservation and publication steps. The small-file window starts with up to four workers and adjusts to latency and failures within the job's `parallel` setting and both roots' limits. The SSH ceiling is eight workers for small files and four for larger ones.

To limit new file payload during Apply, append `|limit_kib=2048` to an SSH or SFTP root for 2 MiB/s. Values range from 1 to 1,048,576 KiB/s. Both directions and all workers share the lower configured limit. The limit excludes metadata, verification reads, transport overhead and bytes reused on the receiving device.

### Start on Windows or connect to a Linux server

The computer running SyncDash starts the SSH connection. In **Sync** mode, files can travel in both directions over that connection. The server does not need an SSH login back to the client.

| Start SyncDash on | Local folder | SSH folder |
|---|---|---|
| Windows | `D:\Data\Photos` | `ssh://mac-tail/Users/alex/Photos` |
| Windows or macOS | Any local folder | `ssh://alice@cloud.example.org:2222/srv/photos` |
| macOS | `/Users/alex/Photos` | `ssh://win/D:/Data/Photos` |

On Windows, check that the system **OpenSSH Client** is available. Configure the alias in `%USERPROFILE%\.ssh\config` for the account running SyncDash. For a Mac on Tailscale, use its tailnet name or address and Mac login. Enable Remote Login on the Mac for that account. Verify the server key before connecting. An alias on the Mac is only available on Windows if you also configure it there.

```sshconfig
Host mac-tail
    HostName mac-name.example.ts.net
    User alex
```

Run `syncdash cred test "ssh://mac-tail/Users/alex/Photos"` in PowerShell. In the app, select the local folder and enter the SSH path in the other root. Choose **Sync**, save a separate job for this pair, then **Compare**. After reviewing the plan, choose **Apply**. Continue a stopped job on its original client with the same archive and recovery records. When the server is Windows, use forward slashes and the drive letter in its SSH path. SyncDash checks Windows filenames and skips Unix permissions on drive paths.

For a Linux VM, use the absolute path visible to the server's SFTP account. Standard sync can use an SFTP-only login. A jump host or a non-default port can be set in the local OpenSSH profile. For a dedicated profile, set `SYNCDASH_SSH_CONFIG` to the absolute path of a trusted local config file in the environment that launches SyncDash. This selects OpenSSH's `-F` profile. Leave it unset for the system client's normal configuration. A missing or relative profile fails the connection. Jobs cannot supply a profile or proxy command. Interactive login commands and terminal requests are disabled for transfers.

For `ssh://` servers advertising `statvfs@openssh.com` version 2, **cred test** reports available space and Apply checks the writing side before transferring file data. SyncDash uses a separate connection and counts only space available to the login account. Allow for the full staging file and retained originals. Check account quotas separately. A changed endpoint, a missing profile or folder, or inconsistent capacity figures block Apply. If the server lacks the extension or the query times out, review the space warning before Apply. A warning can prevent unattended AutoApply.

### Start a two-way sync from either device

Use **Basics → Share sync history across devices** to let a second client pick up the last agreed file states. Ordinary jobs keep their own local archives. For a new shared pair, follow these steps.

1. Upgrade both clients. Start with a reviewed pair of folders. Resolve outstanding deletions, conflicts and interrupted transfers using the original job before switching. A new pair has no previous deletion evidence.
2. On each device choose **Sync**, a single target, **Report** for conflicts and a new, separate local archive file outside both folders. Keep the old archives for reference. In TOML set `schema = 5`, `shared_history = true` and `on_conflict = "report"`. Local, mounted, SSH and SFTP folders are supported.
3. Keep the same filters, deletion policy, case handling, symlink policy and mode settings. Each device may use its own folder as Source and the other as Target. Run **Compare**, review the plan and **Apply** on one device. Run a new **Compare** on the other before starting there.
4. In **Log → History**, choose **Read both folders**. The newest entries show the initiating platform, time, agreed file count and bytes, and conflicts at Compare. The CLI equivalent is `syncdash shared-history photos`. Pass the returned `head` with `--head` and the number already shown with `--offset` for later pages.

When both folders already match, open **Log → Pairing → Preview baseline** and review the matching files, bytes and exclusions. **Apply baseline** checks the folders again and writes only the folder identities, shared history and local archive. A difference, conflict, incomplete scan or changed preview stops this operation. The command-line equivalent uses the approval value printed by the preview.

```sh
syncdash baseline photos
syncdash baseline photos --apply APPROVAL_FROM_PREVIEW
```

Shared mode reads file contents in full on both sides, including during history refresh. The optional matching SSH helper can verify files on their owning device to reduce network traffic. Each new agreement adds a complete metadata snapshot to both `.syncdash/` folders. This includes relative names and digests. File contents, credentials, client logs and resumable transfer receipts stay separate. Keep versioning or backups for restoring actual files. Only use trusted folders. Shared history requires the SFTP hard-link and file flush extensions even if file uploads have `fsync` disabled. A published snapshot can be up to 128 MiB, and a pair supports up to 99,999 generations. There is no automatic pruning.

Keep each client's archive and the internal metadata on both sides. A missing generation, incompatible settings or damaged history can block sync. Protect both copies and restore verified metadata if that happens. Avoid deleting history to clear a warning.

### Pair a second device

For a shared Sync job with one local folder and one `ssh://` folder, establish the first agreement on one device. Then use **Log → Pairing → Show pairing code**. Copy it privately to a trusted device. It contains folder paths, rules, folder IDs and the shared generation. The code omits credentials, key paths and the initiating device's SSH profile. Its checksum detects damage. Verify the sender separately.

On the receiving device, open **Log → Pairing**, paste the code and enter a new job name and a return SSH alias such as `ssh://mac`. **Review job** shows the local source, remote target, filters and safety settings without connecting. **Create job** verifies the two identities and current agreement, checks helper compatibility when `|blocks` is enabled and pins a separate local archive. It leaves AutoScan and automatic Apply off. Run a new Compare before syncing. Re-export the code if the agreement changes.

The CLI writes the code as UTF-8 JSON and reads it from standard input. Keep the file outside the synced folders. These examples use a shell with input redirection.

```sh
syncdash pair-export photos > pairing.json
# On the receiving device
syncdash pair-import photos --host ssh://mac < pairing.json
syncdash pair-import photos --host ssh://mac --apply APPROVAL_FROM_PREVIEW < pairing.json
```

### Schedule background jobs

Open **Log → Queue** with a saved job and target selected. Choose a priority, a start delay and a repeat interval in minutes. A repeat interval of zero runs once. **Queue Compare** is read-only. **Queue Sync** authorizes future writes for that saved revision and requires automatic Apply enabled on the job. The queue runs on this device while SyncDash is running.

Under **Background sync**, turn on **Keep running when the window closes** to hide the main window without stopping the queue. Use the menu bar or system tray to reopen SyncDash, pause new dispatches, resume or quit. A queue pause lets the active job finish and survives restart. **Start at login** is a separate opt-in for this account. Turn it off before disabling background mode. Both options default to off. Sign-out, sleep and quitting stop execution. A missing tray keeps the regular window behavior.

One job runs at a time. Ready jobs run by priority, then due time. **Pause** stops active work at a safe checkpoint and releases the worker for other targets. **Resume** keeps the schedule. **Run now** starts a fresh Compare at the next opportunity. A restart preserves pauses, resumes interrupted work with a new Compare and coalesces missed intervals. A scheduled job waits if AutoScan is watching its target.

A changed job configuration requires a new schedule. Conflicts and unsafe preflight results stop for review. Open Differences to review queued results alongside existing selections. A transient connection failure during Compare or preflight, or a scheduled transfer waiting for SSH reconnect, releases the worker. A fresh Compare runs after a one-minute delay and eligible transfers resume from verified stages. An unconfirmed write requires review. Manual transfers keep their normal reconnect behavior.

### Undo a sync

Open **Log → Undo → Read runs** for the selected job and target. Choose a run, enter an exact relative path such as `Studio/mix.wav` or `Studio`, or leave the path blank for the whole run. **Preview undo** verifies the current files and retained originals. A protected item blocks the selection. Narrow the path and preview again to handle other files. **Apply undo** covers every preview page and stops AutoScan for the job. Run Compare again afterward.

```sh
syncdash undo photos
syncdash undo photos --run RUN_ID --path Studio
syncdash undo photos --run RUN_ID --path Studio --apply APPROVAL_FROM_PREVIEW
```

After an interruption, look for **Recovered after interruption** on the initiating device. SyncDash saves the intended inverse before changing a file, then records the observed result. Preview checks unfinished writes against the current file, the retained original and any interrupted move. Later changes are protected. Use **Apply undo** only after reviewing the preview. An unresolved transaction stops scheduled writes to the pair.

Only recorded changes from new job runs with local, mounted, SSH or SFTP roots and default retention paths are eligible. Shared pairs keep identical records on both roots and can undo from either device. Ordinary jobs store records on the initiating device. Undo preserves displaced files under `.syncdash/restore/undo-<session>/` and leaves previous agreement history intact. A stopped operation can leave a completed prefix. Preview it again before continuing. See [recovery limits](docs/RECOVERY.md#undo-recorded-changes).

### Repair shared history and manage storage

If one device published the last version before the connection broke, Compare checks both preparation records, the previous version, settings and the available snapshot. A verified interruption appears in the preview. Compare leaves both folders untouched. The next authorized Apply repairs the missing history under both folder locks before changing files. A missing or changed record stops recovery.

To repair only history, or to review disk use, select the saved job and open **Log → Storage → Inspect folders**. **Apply history repair** writes the verified missing metadata. Inspect again before cleanup. Check the source and target totals for history, trash, file versions and unfinished transfers. Local trash covers all jobs. Unmatched stages can belong to another device. They remain in place.

For a shared job, **Keep last** defaults to 10 full versions and accepts a minimum of two. Review the count and estimated bytes, then choose **Compact history** to compact older metadata. Each device retains all version IDs for offline clients. The history page shows the remaining complete versions. Cleanup preserves user files, trash, file versions and transfer stages. It does not reset the generation counter. Run Compare again after maintenance.

```sh
syncdash storage photos --keep 10
syncdash storage photos --keep 10 --apply APPROVAL_FROM_PREVIEW
```

### Clean up recovery storage

Open **Log → Storage → Repair recovery storage → Inspect recovery files** to find missing or inconsistent version index entries, unreferenced groups and interrupted cleanup. Review the preview before applying. SyncDash rechecks the evidence under both folder locks, backs up an existing index, and repairs only entries with a matching receipt and verified local payloads. It archives an interrupted cleanup record without resuming deletions. Unreferenced data stays in place. Inspect remote version stores from the device that owns them.

```sh
syncdash repair-storage JOB
syncdash repair-storage JOB --apply PREVIEW_ID
```

Open **Log → Storage → Recovery storage** after a successful sync. Choose a maximum age, a capacity in MiB and how many recent runs to protect. Zero turns off either limit. Set at least one limit and keep at least one run. The oldest eligible groups go first when either limit is reached. **Preview cleanup** reports managed bytes, estimated savings, affected records and protected groups.

**Apply cleanup** permanently removes the reviewed groups. It also disables a previous automatic policy when the checkbox is clear. **Apply and enable cleanup** opts this device into the same limits after future successful syncs for this job and folder pair. You can turn it off while the remote host is offline. A different configuration or folder identity cannot reuse old consent.

The policy covers verified undo records and their matching trash or indexed local versions, plus fully confirmed rejected SSH stages. Protected data may keep usage over the limit. Shared cleanup removes both copies of an eligible record. Active transfers, unknown files, interrupted journals, successful Compare results and shared agreement history remain protected.

```sh
syncdash cleanup photos --days 30 --max-mib 2048 --keep-latest 5 --automatic
syncdash cleanup photos --days 30 --max-mib 2048 --keep-latest 5 --automatic --apply APPROVAL_FROM_PREVIEW
syncdash cleanup photos --status
syncdash cleanup photos --apply disable
```

### Changed-block updates

1. Make the matching `syncdash` CLI available on the server's noninteractive SSH PATH. The account must allow the read-only `syncdash ssh-blocks` command as well as the SFTP subsystem. Check it with `syncdash cred test "ssh://studio/srv/Audio|blocks"`, even for an empty folder. SyncDash never installs it for you.
2. Enable **Delta updates** (`delta = true`). Use one local or mounted folder and one SSH root ending in `|blocks`, for example `ssh://win/D:/Data/Projects|blocks` or `ssh://studio/srv/Data|timeout=60|blocks`.
3. Run a fresh **Compare**. Compare and archive refresh hash both sides in full without relying on cached size or timestamps. When changing evidence tiers, review any differences before applying. SyncDash keeps a copy of the previous archive beside its replacement. If the helper is missing or incompatible, fix the server PATH or remove `|blocks` and compare again.

### Incremental directory checks

Desktop AutoScan subscribes to both folders before its initial full Compare. It uses FSEvents on macOS, ReadDirectoryChangesW on Windows and inotify on Linux. Windows also checks the USN journal cursor where available. An OpenSSH folder with `|blocks` and a matching CLI can send change notifications over a separate read-only channel. Without a reliable feed, AutoScan polls both folders at the configured interval.

For eligible Quick, Fast and Balanced jobs, changes refresh the affected paths on both sides. A restart, periodic verification, directory change, lost events, uncertain membership or a destructive decision can require a full scan. A shared pair can reuse a full-hash baseline only while both folder journals and the agreed history revision remain current. Affected files are hashed again on both sides, including equal-size edits with unchanged timestamps. A new agreement, pending repair or unexpected sibling change forces a fresh walk. Standard, Paranoid and nonshared SSH delta jobs retain their full-scan requirements. Automatic Apply always requires fresh verification. Manual Compare keeps its normal job policy.

For files smaller than 4 MiB, the matching SSH helper verifies groups of up to 128 files and 16 MiB in the same directory. Compare still walks the folders. The helper checks the names against a native listing and reads included files on their owning machine. A matching digest lets the client reuse the indexed hashes for the entire group. A complete, unchanged directory that fits one group needs no per-file name or hash exchange with the helper. Changed groups return fresh file hashes. This catches equal-size edits with an unchanged timestamp.

Use `syncdash run photos -v` to see pages checked and matched, native directories checked and whole directories reused. An unchanged complete index stays in place. Both ends need the updated CLI for `|blocks`. Remove the flag for standard SFTP. Some Windows SFTP servers silently omit long paths. A native listing mismatch or an ambiguous missing Windows path stops the operation. Move the test or sync roots closer to the drive root before comparing again.

### Large file transfers

Updates with both files between 4 MiB and 4 TiB use a 4 MiB block index. On download, matching blocks at any offset are read from the local predecessor. On upload, the server can reuse matching blocks from any offset with the SFTP `copy-data` extension. A server without that extension receives an ordinary upload. A new file or small file needs a full transfer. Large downloads with whole-file evidence can read up to eight ranges at once on one SSH connection. Changes that shift the block boundaries can require a full transfer.

The destination needs room for a full private stage plus the preserved original. With **Delta updates** and `|blocks`, SyncDash verifies the stage and hashes the current source again on its own host for files of at least 4 MiB, even with optional write verification off. This catches late edits to blocks already sent or reused. Full-file checks still take disk time on both hosts. A matching prefix at restart can be checked on the server without downloading all its bytes. The CLI reports logical payload separately from reused blocks and recovered prefixes. Verbose SSH channel totals include scans, metadata, proofs, file transfer and retries, excluding encryption and network framing.

### Following and resuming a transfer

The **Progress** window shows large SSH files (1 MiB or more), their direction, stage, progress and reconnect attempts. Expand a file for its full path, exact resume offset, new file data and reused bytes. The file speed measures new payload. Its time estimate accounts for reused blocks and pauses during reconnects. The cumulative charts show work completed across the phase.

**While Apply is running**, keep SyncDash open. After both roots are locked, interrupted `ssh://` and `sftp://` transfers retry transient failures automatically. The delay starts at 250 ms and reaches 30 seconds between attempts. There is no attempt limit while Apply owns both leases. You can cancel while waiting. Initial connections and Compare still have bounded retries. Progress logs show the resumed byte offset.

If SSH drops just before publication, Apply checks the sealed file again on the new connection. It rechecks the source, any existing file awaiting replacement and both leases. If the server created an empty private file but its reply was lost, SyncDash keeps that file in the destination's `.syncdash/trash/` and starts a new stage. Unexpected contents or a substituted link block that copy. Lost replies to final publication, moves or deletes require a fresh Compare.

**After cancellation or restart**, reconnect from the same machine and account. Run a fresh **Compare**, review the remaining changes and choose **Apply**. Saved results remain available for inspection. They cannot start writes after a restart.

- For regular copies and updates of at least 1 MiB between a local folder and an SSH folder, or two SSH folders, Apply checks for a saved private staging file. Keep the SyncDash data directory and the private staging files intact until recovery finishes.
- Apply checks the job's roots, leases, file evidence and staged bytes before continuing at the verified length. It reads the entire stage before publication, even with `verify_writes = false`. Recovery can require additional reads across the network. Smaller files start over.
- A changed source, destination or partial can stop recovery. Review the reported path and compare again. A rejected partial can remain hidden for inspection. SyncDash never retries a rename, deletion or publication whose outcome is uncertain.
- A matching local owner receipt can release an interrupted process's exact claim on the next authorized Apply. A running owner, an unrecognized lease or a missing receipt prevents takeover. Compare alone leaves the locks and staging files untouched.

**Conflict protection.** Before replacing an existing file, Compare obtains full content evidence for both versions. Apply checks the destination before staging and again before preserving the original. Reversing the direction swaps the evidence. A newly synchronized file can also carry a full digest in its sync archive. This lets a later Compare catch edits outside sampled regions before an overwrite or deletion, even if the file size and timestamp were restored. If a verification read contradicts a cached digest, Compare repeats once with fresh reads. If a copy disproves the source digest, run Compare again to read the changed file.

Outside full-evidence mode, quick and sampled scans can still miss changes to otherwise identical-looking files. Reversing a new Copy to a deletion uses the evidence gathered for that Copy. Choose Paranoid when you need a full content comparison before reversing it.

In **Differences**, an ordinary file conflict starts at **Skip conflict**. Choose **Keep source**, **Keep target** or **Keep both** where offered. The source and target are the folders in this job, so the roles may switch on another device. Review the selected actions before Apply.

- When both files exist, **Keep both** keeps the source at the original name and saves the target under a conflict name on both devices.
- When only the edit survives, **Keep both** preserves it under a conflict name on both devices and leaves the original name deleted. A choice that accepts a deletion is labeled **Delete source** or **Delete target**.
- If a file matches an older agreed version, review the possible restore. Applying unrelated changes leaves it unresolved. AutoScan pauses unattended Apply for conflicts and health warnings, including a high combined share of replacements and deletions.

The CLI can preview a choice for one conflict with `syncdash conflicts photos`. Review the paths and steps. Pass that choice's approval with `syncdash conflicts photos --apply APPROVAL_FROM_PREVIEW`. SyncDash compares again and rejects stale evidence. Run Compare again after applying a choice.

Tailscale can provide the network route to an ordinary SSH server. [Tailscale SSH](https://tailscale.com/docs/features/tailscale-ssh) also has its own access policy. A connected network alone does not establish SFTP access or extension support. Check the actual destination with `cred test`. See [OpenSSH client configuration](https://man.openbsd.org/ssh_config) for host aliases and jump hosts.

### Inspect interrupted transfers and connections

- **Log → Recovery** lists saved transfer receipts on this device even when offline. **Check sizes** contacts the selected job and checks matching stages on the current page. The recorded offset may lag the bytes already staged. **Open job** selects the saved job and target when still available. Review a fresh **Compare** and choose **Apply** to verify and resume. An invalid or rejected receipt does not authorize a write.
- **Log → Connections → Test connection** checks the selected SSH folders and separates connection time from folder lookup. This read-only check cannot prove write permission or available space. The panel shows support for hard links, file flushes and space queries. Use `cred test` for further server details. Select a recorded run to inspect its disconnects, retry attempts and recoveries without reconnecting.
- Use zero-based `--target-index` for another target. History, recovery and connection event queries support `--offset`. Older logs may lack structured reconnect events.

```sh
syncdash recovery
syncdash recovery --check photos --target-index 0
syncdash diagnose photos
syncdash logs list
syncdash logs connections RECORD_ID
```

## Roots and peer execution

A root is either a local path/UNC mount or a credential-free phrase:

```text
ssh://studio/srv/photos
ssh://alice@100.101.102.103:2222/srv/photos|timeout=60
ssh://alice@[2001:db8::10]/srv/photos|key=~/.ssh/id_ed25519
sftp://user@host/path
ftp://host/path
ftps://host/path
smb://user@host/share/path
peer://host/path|exe=~/bin/syncdash|mount=\\host\share\path
```

OpenSSH manages authentication for `ssh://`. Direct `sftp://user@host/path` and `peer://` use the built-in SSH client and support `|key=` or passwords managed through the OS credential store with `syncdash cred`. Use `ssh://` for agent support. Unknown schemes, unsupported options, duplicate options and inline passwords are rejected.

For ordinary VFS roots, this process scans and writes through the backend. A peer job probes the far-side build, asks it to scan its local disk, compares locally, sends a verified package for far-side Apply, handles any source-side operations through `mount=`, and then refreshes the archive. Upgrade both peers together. The current protocol checks peer identity, package length and required root markers. A push-only plan can run without a mount. Plans with source-side actions require a separate mount exposing the peer tree. Quiet peer commands allow 300 seconds by default. An explicit timeout overrides both peer deadlines.

Packages are tar containers with one plan, payload entries, and a versioned manifest. Before extraction or target mutation, `apply-pack` validates structure, schema, operation counts, the exact plan/manifest/payload set, and per-file, plan, and combined BLAKE3 digests. Duplicate, missing, extra, malformed, or digest-incoherent members reject the package.

The supported multi-endpoint topology is hub-and-spoke: create one job and archive per spoke, then use `run --all` or `run --prefix`. This gives predictable pairwise attribution without requiring a resident peer-to-peer database.

## Safety and recovery

- Apply is dry-run by default. Only `--apply` or an authenticated desktop Apply can mutate roots.
- Absolute, drive-prefixed, traversal-shaped, and SyncDash-internal operation paths are rejected before a backend opens.
- Writes stage beside the destination, verify as configured, and publish atomically. Moves claim and verify the exact source before no-replace publication.
- `.syncdash.lock` anchors an immutable generational lease ledger. Ownership is explicit; a missed heartbeat never guesses that another writer is dead.
- Preflight blocks a run when a root or required marker is missing, space is insufficient, an SSH alias has changed its resolved host, user or port, or the backend cannot meet the lease or SFTP durability requirements. Delete ratios, free-space reserve, incomplete scans and case mismatches appear in review. Unattended AutoApply stops on warnings or blockers.
- Replaced or deleted files go to the local trash store when eligible. Shared jobs, remote roots and other volumes retain originals in the affected root's `.syncdash/trash/`. With versioning enabled, local roots use `.version_syncDash/`. Restore previews by default, checks the index and selected payloads, holds the root lease and retains displaced content under `.syncdash/restore/<session>/`.
- Comparison keys normalize Unicode to NFC and fold case by default. Each side keeps its own spelling. For example, adding `Audio/track.wav` on Windows uses an existing `audio` folder on Linux. If two names on the same side match one key, Compare marks every colliding spelling as a conflict. Apply protects those paths and their contents on both sides. Rename them to distinct names and Compare again. Windows filename restrictions are checked separately.
- A subtree no scan could read is excluded from the comparison on both sides rather than treated as empty, so a permission problem on one root can never delete the other root's copies. Entries that vanished mid-walk are the separate, genuinely-absent case and are reported as such.

## Desktop app

The desktop app provides job and multi-target editing, folder picking and drag-and-drop, path history and health checks, Compare, a two-sided plan table, per-row direction review, identical-item browsing, CSV export, and logs.

Use **Compare** (F5) to build a plan. The toolbar summarizes the selected actions and transfer size.
**Review sync**, **Review mirror** or **Review enrich** (F9) opens the review for that job. You can
hide Jobs or collapse Run Scope to make room for long paths. Both panels keep the current selection.
The bars beside action and report counts show their share of all differences, including results
outside the current filters.

Large comparisons render the visible section of the folder tree and table. Scrolling leaves
the review and its selected rows unchanged. SyncDash keeps the full comparison on disk and
uses a compact in-memory view for browsing Identical files. See the
[performance audit](dev_note/0_archived/2026-12-25-compare-performance/report.md) for measured costs and limitations.

The result workspace separates three concerns:

- **Result Set** selects Differences or the authenticated Identical snapshot.
- **Run Scope** controls execution membership through result type, search, folders, and advanced masks.
- **View** controls grouping, sorting, folding, columns, and path presentation without changing execution.

Every successful desktop Compare receives a random 128-bit `result_id` and is published as an immutable, checksummed artifact in the machine-local Compare-result repository. The index records the exact job identity, configuration revision, target, and latest result for each scope. Switching jobs or targets restores the complete in-session workspace—including review decisions, filters, view, and viewport—and there is no session scope limit that silently discards it. The backend's four-entry hot cache only limits memory; unloading an entry never forgets its disk artifact.

After an application restart, an exact or latest immutable result can be loaded again for inspection, Identical queries, and export. Its execution status is deliberately `application_restarted`, so Apply remains unavailable until a new Compare verifies the filesystem again; review and presentation edits from the previous process are not persisted. Closing a workspace or dismissing an AutoScan candidate does not delete evidence. Permanent deletion occurs only through the explicit forget operation, reached with **Forget Result** in the result bar. It states what it discards and requires confirmation, it is unavailable while a run, an AutoScan verification, a restore, or an open review could still depend on that evidence, and the confirmation is re-answered against current state before anything is discarded. The result leaves the workspace only once the backend has actually forgotten it; a post-commit cleanup failure is reported as a warning rather than pretending the deletion did not commit.

Opening the repository at startup reads every retained result in full. A result this build cannot validate—damaged, or written by a build whose record format this one no longer reproduces—is set aside instead of stopping SyncDash: it leaves the index, its file moves unchanged into the repository's `set-aside` folder, and a warning in `app.jsonl` names it and the reason. A set-aside result is never restored, shown, or applied; run Compare again for a current result.

Apply is available only for checked executable rows in a current authenticated Differences result. The backend binds authorization to the job identity, revision, target, plan, capabilities, health report, and exact row decisions, then rechecks them before reserving execution.

Long operations run off the UI thread and use a phase-aware progress window with pause, cooperative stop, rates, ETA, errors, and optional post-run actions. AutoScan belongs to the backend and tracks an exact job identity, revision, target, generation, and ticket. Every trigger performs Compare. AutoApply requires `autoscan_auto_apply = true` in the job, fresh health checks and a one-use authorization.

Progress shows cumulative bytes and item counts side by side. **Active** tracks time since the
first event, excluding pauses. The final elapsed time includes preparation and pauses. Paused
and completed charts hold their last reading. Hidden charts redraw when the window returns.

Open the [offline app](design/app.html) and choose **Progress** in the workspace footer.
Use **‹ SyncDash** to return with your filters intact. The [design review](design/index.html)
adds sample states, light and dark themes, window sizing and layout checks. Both use the same
[workspace](design/workspace.html) and [progress](design/progress.html) pages with no access
to the sync engine or power settings. See the [design guide](design/README.md) for A/B comparisons.

Run logs are streamed under the configured log directory:

```text
runs.jsonl
app.jsonl
<run-id>/summary.json
<run-id>/plan.jsonl
<run-id>/run.jsonl
<run-id>/errors.jsonl
<run-id>/items.jsonl
```

The plan records intent; `items.jsonl` records actual per-operation outcomes. Interrupted runs retain the artifacts already flushed and remain marked unfinished.

## Development, testing, and builds

From the checkout root, use `python3 -B tools/builder/test.py plan` to preview modules,
risk levels and selectors. Use `run` with the same inputs to discover and execute cases.
The npm aliases `test:plan` and `test:changed` invoke the same selector. For a fast iteration try
`npm run test:changed -- --stage iterate --module history`. See the
[testing workflow](docs/TESTING.md) for handoff, approval and staged verification.

`npm run typecheck` covers TypeScript. `npm test` covers Rust library and binary tests plus Node behavior tests. Use `npm run test:integration` for filesystem transactions and `npm run test:frontend:audit` for source, IPC and test policy checks. Reserve `npm run test:all` for explicit full-suite verification.

Run `npm run test:recorded` to replay [sanitized Windows and macOS runs](docs/recorded-fixtures.md)
through Compare, desktop review and history migration. The tests use repository fixtures and
isolated temporary directories. They never open live jobs or execute Apply.

Local regression uses no live SSH transfers. A separate [live SSH check](docs/local-development.md#live-ssh-check)
defaults to eight files per device and a 90-second work budget. Preview it without opening a connection
with `node Script/performance/ssh-files.mjs --plan`. Large benchmarks require a separate request.

For delivery, regenerate changed Rust exports with `npm run gen:types` and refresh the committed `dist/` once with `npm run build` if the frontend changed. Optimized macOS builds embed it without requiring Node. Run these [local development steps](docs/local-development.md) as needed and report any pending generation.

Use the repository Builder for builds and launches. Its Windows and macOS launchers share the Rust implementation under `tools/builder/`:

```bash
./builder.command info
./builder.command dev
./builder.command build dist
./builder.command build 123
./builder.command build cli
./builder.command run dist
```

Use the equivalent `builder.bat` commands on Windows. Tiers `1`, `2`, and `3` are Dist, Max, and Release; compact inputs build them sequentially. These optimized tiers package only the desktop artifact: on Windows it stays inside the checkout under `tools/builder/out/tiers/<tier>/`, outside every build and deep cleanup target, so cleanup and `-c` leave it in place and running and only purge removes it; macOS publishes it to the durable Builder artifact store. `build cli` is the sole standalone-CLI path, uses the Dist policy, and writes `target/release/syncdash[.exe]`, then keeps a durable copy in `tools/builder/out/cli/` on Windows or the Builder artifact store on macOS; desktop tier builds never build the CLI implicitly. `--dry-run --host windows|macos` prints the complete plan without building or launching anything.

Backend behavior is checked by `Dev/src/base/fs/vfs/conformance.rs`; end-to-end mode behavior lives
in `Dev/src/application/run/e2e/`. Live SFTP, SMB, FTP, FTPS, and exFAT lanes require their
documented `SYNCDASH_E2E_*` environment variables and an explicit
`cargo test -- --ignored` invocation; the SMB conformance lanes read `SYNCDASH_SMB_ROOT` and
`SYNCDASH_SMB_URL` instead. On macOS, run only the isolated SSH fixture with
`cargo test -p syncdash --lib openssh_loopback -- --ignored`. It uses temporary keys, a private
configuration, a loopback listener, the system OpenSSH client and `/usr/libexec/sftp-server`.
Running every ignored test also reaches macOS FSEvents and a real OS-credential-store round trip.
