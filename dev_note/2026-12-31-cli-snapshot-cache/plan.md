# CLI snapshot build cache

The Builder audit identified a fresh Cargo compilation directory on every CLI
snapshot restore. Reusing an entire writable checkout would also reuse its outputs
and identity. Limit reuse to Cargo intermediates on explicitly selected host storage.

```text
verified snapshot -> fresh tree at leased path -> target/release -> checkout publication
                            |                            ^
                            +-> Cargo build.build-dir ---+
                                build-cache/syncdash-cli-<workspace-id>
```

1. Builder locks the active workspace path and restores matching modification times
   only after verifying unchanged inputs. Each task receives a new checkout ID.
2. The CLI recipe validates the selected directory and passes it only to product
   Cargo. Cargo 1.91 introduced `build.build-dir`. The Dist policy, process checks,
   output validation and publication locations stay the same.
3. Keep desktop and installer paths separate. The Mac desktop preflight checks
   required committed assets. Use the [in-memory Vite audit](../../Script/audits/frontend-dist.audit.mts)
   to establish byte freshness for frontend comparisons.

## Checks

- Source review of `f27cee91`, `ea688d21` and `2dcedd63` confirmed that their recipes
  ignore the private cache variable. On Windows all three publish the workspace's
  `target/release/syncdash.exe` to `tools/builder/out/cli/syncdash.exe`. Builder checks
  that receipt before archiving the workspace. Its history reader retains the older
  timestamp-and-PID paths as well as the new inactive archive paths.
- Cargo 1.91 stabilized `build.build-dir`. The recipe does not check the Cargo version.
  Leave older toolchains unverified and exclude directory allocation from cache-hit
  counts. Source review alone cannot establish host runtime behavior.
- Check file identities on the build host before assuming the archived raw target
  is independent of the cache. Cargo can [link final outputs](https://github.com/rust-lang/cargo/blob/rust-1.91.0/src/cargo/core/compiler/mod.rs#L544-L592)
  to intermediates. Its [file helper](https://github.com/rust-lang/cargo/blob/rust-1.97.0/crates/cargo-util/src/paths.rs#L597-L631)
  prefers a copy on macOS and can use hard links on Windows. Both publication paths
  copy the executable. Keep archived compiler output private and treat it as cache data.
- Validate profile routing, archive ownership and inactive paths in Builder. Check
  both host environments, absent configuration, invalid paths and links in the
  SyncDash adapter suite.
- Compare identical snapshots and a changed CLI marker under the same profile.
  Check the marker in the delivered CLI and attribute adapter work separately.
  Keep timing and product builds separate from adapter checks.
