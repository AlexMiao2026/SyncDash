# SyncDash build and delivery

From the sibling Builder App directory run `./builder catalog --json` first.
On Windows use `.\builder.cmd`. Check the selected host and the `syncdash` targets.
Preview the exact request, for example `./builder plan build syncdash dist --json`.
Use the matching Builder command to execute it.

[Target declarations](../tools/builder/config/targets.json) select `dist` by default
on both platforms. [Test controls](../tools/testing/parameters.json) define the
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
