# SyncDash build and delivery

From the sibling Builder App directory run `./builder catalog --json` first.
On Windows use `.\builder.cmd`. Check the selected host and the `syncdash` targets.
Preview the exact request, for example `./builder plan build syncdash dist --json`.
Use the matching Builder command to execute it.

[Target declarations](../tools/builder/config/targets.json) select `dist` by default
on both platforms. Each desktop target marked `installTier` contributes its name to the
generated `installTiers` for its supported platforms. [Test controls](../tools/testing/parameters.json) define the
options exposed to Builder. After editing either source, run
`node --experimental-strip-types tools/builder/generate.mts` from the project root.
Commit the [generated parameters](../tools/builder/parameters.json) with their inputs.
The test policy audit compares them and rejects drift. The Advanced tests section accepts the
`edit`, `commit` and `push` checkpoints and a list of repository-relative paths.
Omitting the fields preserves the selector's own defaults. Builder schedules
the task and applies the host's resource budget. Use the project's separately
authorized milestone procedure for a full release check.

```text
Builder App -> shared engine -> tools/builder/src/main.rs
                                |-- commands and project paths
                                |-- desktop tiers, CLI and installers
                                |-- process checks and publication
                                +-- cleanup and legacy adoption
```

| Owner | Outputs and constraints |
|---|---|
| Cargo workspace | `target/` is disposable. Preserve a running CLI and its leases. |
| Vite | `dist/` contains committed assets for both webviews. Refresh with `npm run build` and review the diff. |
| Rust DTO generator | `Dev/typescript/core/types/generated/` is tracked. Use `npm run gen:types` after changing exports. |
| Windows packaging | `tools/builder/out/` holds tiers, CLI and installers. Only purge includes it. |
| Mac packaging | Use the Builder artifact store. Check the app identifier, version and disk image before publishing. |
| Legacy adoption | Keep historical output paths isolated in [legacy.rs](../tools/builder/src/legacy.rs) and the [cleanup manifest](../tools/builder/cleanup.toml). |

The native adapter check runs its tests and Clippy through the project launcher.
The [webview audit](../Script/audits/frontend-dist.audit.mts) compares the complete committed file set and bytes
against an in-memory Vite build. Mac desktop tiers can still embed these files without Node.
The installer path runs the Tauri frontend hook. Keep release qualification separate from packaging.

Local Mac packages use Tauri’s ad hoc signing identity. The signature seals the complete
app bundle, including the property list and resources. Builder checks the signature
before publication. This local signing mode does not provide Developer ID notarization.

## Packaging one tier

From the Builder App checkout, preview `./builder plan build syncdash dist --build-option syncdash.package=true --json` to package without installing. For a local installation, preview `./builder plan build syncdash dist --install syncdash --json` instead. Run an installation only with authorization. The Mac installation replaces the local app and launches it. Windows opens the verified setup wizard.

The following commands describe the internal adapter calls made by Builder. The project recipe accepts one of `dist`, `max` or `release`. It passes that tier’s
Cargo release settings to Tauri and prints its name in the build phase. Numbered
selections and combinations are only valid for desktop builds.

| Recipe command | Behavior |
|---|---|
| `build installer <tier>` | Package and verify the macOS app and DMG or Windows NSIS setup. Publish without installing, launching or revealing the result. Stop if a required output is in use. |
| `build installer` | Keep the original Release build, process handling and output reveal. |
| `app-self [tier]` | On macOS, verify, install and launch the app. Omitting the tier keeps the Max default. |

All tiers use the existing installer locations. A later package can replace a previous
tier’s output. Both packaging paths need Node and npm, restore locked dependencies as
needed and run the frontend build, which may refresh tracked files in `dist/`.

## Project commands

Use the repository Builder for project builds, development launches, optimized artifacts, installers, and running built artifacts. Before any Builder or maintenance action, read `../../Rust_Tauri/builder_app/engine/skills/builder-workflow/SKILL.md` on macOS or Windows.

```bash
./builder.command info
./builder.command dev
./builder.command build dist
./builder.command build 123
./builder.command build cli
./builder.command run dist
```

On Windows, use the corresponding `builder.bat` commands. `cargo check`/`test`, type generation, and the documented `npm run build` dist refresh remain direct commands. Optimized Dist, Max, Release, and compact numbered tiers build only the desktop artifact; on Windows it stays inside the checkout under `tools/builder/out/tiers/<tier>/`, outside every build and deep cleanup target, so cleanup and `-c` leave it in place and running and only purge removes it; macOS publishes it to the durable Builder artifact store. `build cli` is the sole standalone-CLI Builder path, uses Dist policy, and writes `target/release/syncdash[.exe]`, then keeps a copy in `tools/builder/out/cli/` on Windows or the durable store on macOS; optimized desktop tiers never build it implicitly.

A desktop process may be closed by Builder when replacing its binary. A running `syncdash` CLI may be applying changes and holding root leases, so report it and obtain explicit approval before terminating it. Interactive GUI acceptance remains the user's step unless they ask for a launch.

## CLI snapshot storage

With a CLI snapshot and an explicit trusted storage profile, Builder prepares a fresh
source tree at a leased path and supplies `build-cache/syncdash-cli-<workspace-id>` on
the execution host. Separate workspaces retain separate caches on a shared disk.
The CLI recipe passes that directory to Cargo as `CARGO_BUILD_BUILD_DIR` for intermediate
files. Each run still publishes from its own `target/release` and uses a new checkout ID.
An unavailable selected directory fails the build. Unprofiled snapshots, ordinary
checkouts and desktop packaging keep their existing paths.

Reuse requires a snapshot containing this recipe and Cargo 1.91 or later on the build
host. Older snapshots ignore the directory and keep the workspace target. The recipe
does not probe Cargo's version or guarantee a fallback on older toolchains. A directory
or successful build alone provides no evidence of reuse. Compare product compiler
invocations across identical snapshots separately from adapter compilation.
