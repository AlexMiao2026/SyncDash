# SyncDash performance audit

The goal was to finish the same work with at most one third of the original CPU time
and memory. The 5,000-folder renderer met that goal for CPU and **peak** footprint.
Its mean footprint remained at 38% of baseline. The 50-folder renderer and both Rust
fixtures also used less memory, with smaller reductions. There is no whole-app ratio
from these measurements.

## Results

Baseline `d9cb51f` and the optimized tree used identical synthetic data. Each cell shows
the baseline followed by the optimized value. Times are in milliseconds and memory is in
MiB. The figures are medians of three fresh processes per revision and workload.

| Workload | CPU time | Elapsed time | Peak physical footprint | Mean physical footprint |
| --- | ---: | ---: | ---: | ---: |
| 50,000 differences in 5,000 folders | 3,127 → 531 | 2,131 → 1,240 | 526.1 → 165.0 | 365.7 → 139.6 |
| 50,000 differences in 50 folders | 558 → 477 | 1,277 → 1,274 | 176.3 → 159.0 | 148.5 → 136.5 |
| Mirror Compare, 50,000 files per side | 2,790 → 380 | 2,900 → 400 | 44.44 → 39.88 | — |
| Publish, reopen, restore and page, 20,000 files per side | 10,230 → 2,080 | 10,310 → 2,170 | 19.42 → 15.27 | — |

- **Workspace.** After 20 scroll jumps in the 5,000-folder case, the renderer had
  1,629 DOM nodes versus 101,409. Retained JS heap fell from 68.8 to 19.7 MiB. Scrolling
  used 225 ms of CPU versus 1,914 ms. With 50 folders, elapsed time changed by just 3 ms.
  The renderer already used about 80 MiB before loading the plan, above the 59 MiB target.
- **Compare.** The fixture creates two validated snapshots with ASCII and Unicode paths.
  It verifies 5,000 copies, 5,000 updates, 5,000 deletions, 40,000 identical files and two
  128-row pages, including a filtered page. The table includes setup and assertions.
- **Repository.** Each job has 4,000 differences and 16,000 identical files. The artifact
  stayed at 11,093,921 bytes. Publication fell from 6,522 to 757 ms, reopening from
  858 to 648 ms and restoring the workspace from 854 to 651 ms. Reading eight 2,000-row
  pages dropped from 1,595 to 1.12 ms once the validated result was in memory.
- **Retained results.** A separate in-memory run kept four such jobs alive at once.
  Mean physical footprint over 4.9 seconds fell from 42.48 to 19.91 MiB. This is one
  steady-state sample per version with no disk persistence. Each final page was verified
  after the hold. The measurement includes process and allocator overhead.

## What changed

```text
snapshots -> filtered path indexes -> ordered Compare -> immutable JSONL
                                             |
                                             +-> shared plan + Identical index
                                                     |
                                                     +-> Run Scope -> visible rows

filesystem events + commands + deadlines -> AutoScan -> verification
Apply outcomes -> item ledger             status + diagnostics -> progress window
```

- Sorted ASCII snapshots can borrow their entries. Other inputs use packed normalized
  keys. Ordered joins preserve first-observation spelling, Unicode matching and diagnostics.
  Conflict-copy retention now uses the same filtered index, so even a retention limit of zero
  leaves unread subtrees alone.
- Publication buffers writes before checksumming. Full snapshots remain in the immutable
  artifact. A loaded result shares its plan arrays and packs Identical paths into
  a single UTF-8 buffer with one end offset per row.
  Unfiltered pages only materialize the requested slice. Search still scans the paths.
- The workspace virtualizes the folder list, keeps the keyboard destination mounted
  and reuses scope and review calculations while scrolling. Consecutive row indices with
  the same direction form lossless review keys. Apply still checks the exact decisions
  against the authenticated result in plan order.
- AutoScan used a fixed 100 ms wakeup. It now waits for events, commands or the next
  deadline. Item outcomes still reach `items.jsonl`. The progress window receives phase
  state and diagnostics, updates counts incrementally and defers collapsed details.
  These paths were checked for behavior. Their resource impact was not measured separately.

## Measurement boundaries

Apple M5 Pro, 18 CPU cores, 48 GiB, macOS 27.4, Rust 1.97.1, Node 24.18.1 and
Chrome 159.0.8154.113. Each workload ran separately from builds and other tests.
CPU time sums processor time across threads, so it can exceed elapsed time.
The rows measure different processes and must not be added together.

The headless browser loaded the built frontend with isolated IPC fixtures at 1280 × 760
in dark mode. It opened a plan, expanded Run Scope, verified 20 table movements and
filtered to 10,000 updates. CPU and wall time sum the four phases, excluding explicit
garbage collection between phases. Chrome DevTools reports cumulative renderer CPU.
The macOS sampler sums physical footprints of those renderer PIDs roughly every 25 ms
through the last collection. It includes idle renderer overhead and excludes the browser,
GPU, test driver and Rust process. Peaks are sampled and can miss short spikes.

Rust used unoptimized Cargo test binaries timed directly with `/usr/bin/time -l`.
CPU is user plus system time. Memory is the OS peak footprint. Those runs did not
sample mean memory. The fixtures do not run live synchronization or access user files.
Packaged Tauri, WebKit, WebView2, idle and hidden windows, GPU usage, live transfers and
network backends still need separate measurements before drawing conclusions about them.

## Reproduce

Use a quiet machine, the same build profile and fresh processes. Build both sets of
test binaries before measuring. For the baseline, copy just the ignored benchmark
modules, their module declarations and the recording fixture helpers to a separate
checkout of `d9cb51f`. Use the committed `dist` for each revision with the same
[driver](../Script/performance/desktop.cjs). Playwright must resolve in Node and
Chrome must be available on macOS. The [physical footprint sampler](../Script/performance/footprint.py)
requires macOS. The browser driver can also run alone with Edge on Windows.

```sh
cargo test --locked -p syncdash --lib --no-run
cargo test --locked -p syncdash-desktop --bin syncdash-desktop --no-run
```

Set `CORE` and `DESKTOP` to the executable paths printed by Cargo. Run each command
separately. Verify one passing case for each Rust invocation. Repeat three times for
the table and keep the retained-cache sample separate.

```sh
node Script/performance/desktop.cjs dist 5000 | python3 Script/performance/footprint.py
node Script/performance/desktop.cjs dist 50 | python3 Script/performance/footprint.py

/usr/bin/time -l "$CORE" --ignored --exact --nocapture --test-threads=1 \
  pipeline::compare::tests::performance::mirror_50k_with_evidence_and_pages

repo=features::compare::evidence::repository::tests::durability::performance
/usr/bin/time -l "$DESKTOP" --ignored --exact --nocapture --test-threads=1 \
  "${repo}::retained_compare_20k"
python3 Script/performance/footprint.py "$DESKTOP" --ignored --exact --nocapture \
  --test-threads=1 "${repo}::retained_hot_cache_4x20k"
```
