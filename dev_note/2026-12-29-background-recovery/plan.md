# Background sync and recovery

```text
login / tray -> resident desktop -> one queue worker -> fresh Compare and Apply
                                    ^                        |
                                    +-- delayed offline job -+
Apply -> intent -> preserve / publish -> completed change -> verified Undo
Storage -> inspect orphaned data and indexes -> review -> recheck under both leases
```

1. Keep the main window and queue alive on close when background mode is enabled.
   Provide native open, queue and quit controls plus optional startup at login.
2. Bound reconnect waits for scheduled jobs and retain verified checkpoints.
   Return uncertain writes and conflicts for review.
3. Make the undo journal describe each pending mutation before it starts.
   Reconcile interrupted changes without automatically overwriting later edits.
4. Preview recovery storage repairs and only apply verified metadata changes.
   Leave unrecognized files in place.

## Checks

Use affected module and UI checks. Run one isolated Tailscale fixture with eight
files per device and a 90-second budget. No stress run or full regression.

## Results

- Generated Rust bindings, checked TypeScript, built the frontend and ran Clippy
  with warnings denied. Affected checks passed in two overlapping selections
  (249 cases and 125 cases). Five desktop fixture checks passed at two sizes.
- The one 90-second Tailscale fixture used eight files per side. Both scans
  saw eight files and 98,859 bytes. Apply skipped all 16 with one error before
  copying. The runner filtered out the detailed error. Both temporary roots
  were confirmed removed. No stress test or rewrite was run.
- The selected Windows external volume reported exFAT without hard links.
  Exclusive SFTP publication requires them even for the first root lock.
  Preserve diagnostics and use volume capabilities to choose scratch storage.
  A read-only Windows check selected the internal NTFS volume after the fix.
  End-to-end transfer after this change remains unverified.
- Native tray, actual login launch and the full regression suite were outside
  the focused checks. No login item was enabled during development.
