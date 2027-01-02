# Performance checks

[Recorded results](../dev_note/0_archived/2026-12-25-compare-performance/report.md) · [Local limits](local-development.md#limits)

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
