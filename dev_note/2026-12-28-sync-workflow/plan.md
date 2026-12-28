# Sync workflow, December 28

Keep the registered job, root ledgers, immutable Compare and existing Apply transaction authoritative.
Only explicitly reviewed actions can create a baseline, import a job or undo a run.

```text
design/workspace -> workspace controllers -> Tauri commands -> desktop features
                      CLI -------------------------------> run
                                                           |-- pairing / baseline
                                                           |-- undo -> retained originals
                                                           |-- watch -> incremental scan
                                                           +-- Apply -> bounded SFTP batches
                                                                        + per-file receipts
```

1. Group small SSH transfers, share in-flight work only within a batch and respect limits.
2. Arm native watchers before bootstrap. Consume bounded local and SSH changes, invalidate
   on gaps and preserve the full verification interval and fresh-evidence rules.
3. Bind recovery to a run, both folder identities, actual published hashes and retained
   originals. Preview the exact selection and refuse later edits under both leases.
4. Exchange a credential-free policy, resolve the opposite direction on the receiving
   device and allow a separately approved metadata-only first agreement.

## Decisions

- Batch up to 16 requests on a pinned SFTP session. Keep individual stage, digest
  and lease checks. A shared payload budget covers both directions of one Apply.
- Treat notifications as hints. Subscribe before bootstrap, discard snapshots on
  gaps and use scheduled polling to recover an interrupted SSH journal. Reuse
  eligible observations only within one AutoScan generation.
- Keep private undo records outside the synchronized trees. Mirror records and
  preserve originals inside shared roots so the opposite device can recover them.
  Undo preserves displaced files and never rewinds the agreement ledger.
- Exchange a credential-free invitation after the first agreement. Verify the
  receiving device's roots, helper, rules and head before creating a new job.
  A metadata-only baseline cannot execute file changes.

## Verification

Generation exported 98 types across the core and desktop crates on macOS
(`run-1118b4e7f1ae4d5d8dd69aabe3dd5ad4`). The following focused checks
ran before the local commit on macOS arm64.

| Scope | Result | Elapsed | Run |
|---|---|---:|---|
| Maintenance, watch, SSH, AutoScan, logs UI and Apply | 219 passed, preliminary L1 | 52.2 s | `run-5937d7c6c9934b23976a51876c918974` |
| TypeScript | Passed | 3.6 s | `run-0987b3e7a634498f96937de7d59a5057` |
| Tracked frontend assets | Refreshed | 1.1 s | `run-06e0a51db8f5456f81881374348eb9b0` |
| Static audits, including IPC and both embedded webviews | 21 passed | 1.7 s | `run-88faa03447524e2f8756d421b3d57f55` |
| Local CLI with two isolated profiles and one sample file | Passed | 0.9 s | `run-a534095afc8e4ef3bfa78a924bd75211` |

The CLI created a baseline for matching folders, applied an update and opened
the undo record with the roots reversed. An equal-length edit with the same
timestamp blocked the earlier approval. After restoring the expected bytes,
a new preview and undo restored the original, retained the displaced copy
and reported no changes on repeat review.

Full L3 regression, native UI and watcher behavior, live SSH, device pairing,
cross-platform recovery and performance measurements remain unverified.
