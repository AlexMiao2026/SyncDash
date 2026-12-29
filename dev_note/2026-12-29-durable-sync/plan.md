# Durable sync jobs

Keep one owner for each operation. A queued job always starts with a fresh
Compare. The desktop keeps control of evidence, execution and user consent.

```text
design/workspace -> Log panels -> main-window IPC -> desktop queue -> run lifecycle
CLI / desktop -> run -> watched Compare -> scoped reads or full verification
                     -> authorized Apply -> completed change -> local undo journal
                                                            -> final receipt(s)
                     -> retention preview -> policy grant -> lease and recheck
```

1. Record completed operations durably while the two leases are held. Recover
   the verified prefix on the initiating device and protect later edits.
2. Reuse shared observations only inside an uninterrupted watch generation
   with unchanged folder identities, rules and agreement. Keep conservative
   full verification for ambiguous events and write decisions.
3. Persist job identity, revision, target, schedule, priority and pause state.
   Serialize background jobs with foreground work and reject stale consent.
4. Add a storage preview, age and size limits, and explicit opt-in to recurring
   cleanup. Protect active work, retained dependencies and unknown data.

## Checks

Use focused local selectors, isolated fixtures, TypeScript and UI delivery
checks. One live Tailscale pass is bounded to eight files per side and 90
seconds of work. No full regression, release packaging or stress runs.

### Results on macOS

- A 292-case selection passed in 42.8 s across five Rust targets and 12
  Node files, including the desktop, IPC, Rust layer, test policy and bundled
  frontend audits. Builder recorded `run-09fa06b2462849d9be01e34b92c0ef41`.
- The final queue bootstrap and recovery dependency changes passed 105
  overlapping checks in 71.9 s. Builder recorded
  `run-23a2587f56a94e138df58d3bf9919651`. The selectors cover current
  Compare evidence, watch behavior and protected storage.
- Generated 106 Rust-owned TypeScript contracts. Typecheck, the Vite bundle,
  Rust formatting and Clippy for both affected crates passed.
- Five focused browser cases passed in headless Chrome at default zoom.
  The fixture exercised the workspace at 1280 × 760 in dark mode and 860 ×
  560 in light mode with synthetic main-window IPC. Checks covered scheduling,
  pause, interrupted run labels, preview invalidation, compaction and repair.
- Stopped an isolated local CLI process immediately after its first completed
  copy. A new process recovered one verified change, reacquired the leases,
  undid the selected change and synced all six files successfully.
- Separate private fixtures exercised trash and version cleanup. Both rejected
  stale approval, kept the newest run, applied the saved capacity limit on a
  later sync and allowed offline disable. An unknown file survived version
  cleanup and the index retained the current version.
- One live shared-history smoke check used the Mac CLI and Windows OpenSSH
  over Tailscale. Eight files went in each direction. Apply took 6.769 s
  and the final read-only Compare took 1.290 s. Both manifests matched the
  16-file, 197,718-byte agreement. No skips, errors, conflicts, remaining
  operations or stages. The fixture retired both disposable folders.

The live check covered normal bidirectional transfer and agreement. Interruption
and journal handling used isolated local fixtures. No live outage, native
watcher or packaged desktop session was exercised. Full regression, stress
loads, release builds and installs were outside this run.
