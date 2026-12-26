# Regression tests from recorded runs

Run `npm run test:recorded` after changes to Compare, retained evidence, Run Scope,
review, run history or these exporters. The same cases run under `npm test`.
Allow seconds with warm caches and longer for Rust compilation. Replay needs no
credentials, jobs, network shares or app state. It never executes Apply.

```text
retained result -> checksum and evidence checks -> sample -> replace private fields
run index       -> schema and field checks --------------> replace private fields
                                                               |
                                                tests/fixtures/recorded/
                                                 /          |          \
                                          Rust Compare   TS review   Rust history
```

## What was captured

The [fixtures](../tests/fixtures/recorded/) come from two Windows desktop results,
a backed-up macOS result and two complete run indexes. All three plans used mirror
mode with sampled evidence. Counts below refer to each recorded result independently.
The same files can appear across runs.

| Fixture | Original operations | Saved operations | Regression |
| --- | ---: | ---: | --- |
| `windows-mirror.json` | 16,550 | 80 | 2 moves, 27 representative copies, 30 updates, 11 file and 10 directory removals. Reversing an update uses the destination size. Sorting and folding preserve execution order. |
| `windows-unreadable.json` | 16,780 | 52 | The old plan includes 9 copies whose source identity was unreadable. Fresh Compare must turn all 9 into non-executable conflicts. |
| `macos-conflicts.json` | 503 | 503 | All 503 target reads failed on empty files. Matching sizes and timestamps cannot establish equality. |
| `windows-history.ndjson` | — | — | All 93 schema 2 summaries, including 7 runs with errors and 2 cancellations. |
| `macos-legacy.ndjson` | — | — | All 84 legacy summaries, including 2 runs with errors and 6 cancellations. Migration uses an artificial registry binding and verifies the original backup byte for byte. |

The JSON files retain historical decisions independently of the engine under test.
Both Windows captures predate digest-protected removals. Replay requires the current
engine to attach the observed target digest. It also checks metadata reconstruction,
Identical pages, per-side totals and operation ordering. The mixed-index rejection
case deliberately combines the two recorded histories to simulate corruption.
Run summaries describe completed or canceled runs. No per-item Apply trace or file
content is included.

## Sampling and privacy

- Keep non-copy rows, hashless copies, both move endpoints, their ancestors and
  unread paths. Sample other copies by depth, zero size and identity type.
  Sample Identical rows by the same properties and timestamp equality.
- Replace path components consistently within a capture. Replace content hashes with
  numbered tokens, retaining the sampled marker and equality relationships. Drop
  filesystem IDs, permissions, private roots, hosts and diagnostic text.
- Map nonzero lengths to powers of two plus their rank. Start file times at 1 ms
  and cap successive gaps at the comparison window plus 1 ms. This preserves the
  window decision. Plan counts and byte totals describe the resulting sample.
- Replace job, record, directory and detail identities within each index. Rank start
  times and round nonzero durations and byte counts down to powers of two. Keep
  outcomes and counts. Aliases have no meaning across files.
- Directory shape, operation frequencies and approximate sizes remain observable.
  Review the diff before sharing. These samples are unsuitable as timing benchmarks
  or execution evidence.

## Refresh from authorized local inputs

Use a fresh output directory outside the checkout. Set `RESULT` to one retained
result JSONL file and `INDEX` to one run index. Run from the repository root.

```sh
out=$(mktemp -d)
SYNCDASH_FIXTURE_OUT="$out/case.json" cargo test -p syncdash-desktop \
  export_recorded_compare -- --ignored < "$RESULT"
python3 Script/fixtures/history.py < "$INDEX" > "$out/history.ndjson"
```

The [Compare exporter](../Dev/src-tauri/src/features/compare/evidence/persistence/recorded.rs)
is test-only and requires a new output file. It reads one checksummed retained result
from stdin, including the older manifest without unread paths. It supports sampled
mirror snapshots with VFS metadata, regular files and directories, and an allowlist
of operation reasons. The [history exporter](../Script/fixtures/history.py) accepts
complete legacy or registered schema 2 Compare and Apply summaries. Neither resolves
paths named in the input. Discard the output of a failed command.

Review the sanitized output before adding it to the fixture directory. Keep raw
inputs and identity maps out of the checkout. Update explicit expectations only
after reviewing the recorded decisions and any intended safety changes. Run
`npm run test:recorded` to verify the replacement, including the privacy allowlist.
