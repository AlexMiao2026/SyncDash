# SyncDash contributor guide

- **Conversation.** Match the user's language in replies, progress updates and questions unless the user requests another language. Reply in Chinese when the user writes in Chinese.
- **Project content.** Use US English for code, comments, documentation, product text and commit messages regardless of the language of the user's instructions.

Leave the user's personal `.docs/0 dev note.md` untouched.

## Start here

- Read the relevant guides in `~/Code/0_devControl/user-dev/` on Mac or `D:/Code/0_devControl/user-dev/` on Windows before planning, implementation or review. They take precedence within the authorized scope.
- [README](README.md) covers features, modes, usage and builds. [Architecture](Dev/ARCHITECTURE.md) defines source placement, data ownership and platform boundaries. [Local development](docs/local-development.md) covers design, checks, Builder and permissions.
- Use `rg` and `rg --files` to trace implementations and callers. Before restructuring, sketch the target tree and dependency direction. Preserve functionality and update all callers together without compatibility shims. Fix warnings at their source. Update README and module headers when behavior or invariants change.
- Keep comments that explain verified contracts, non-obvious invariants, external facts, intentional exceptions or ownership. Remove restatements. Test behavior, safety and supported formats. Keep repository-wide dependency and delivery policies in `Script/audits/`.

- Use one dated [plan folder](dev_note/README.md) per task. Keep private notes under its ignored `local/` directory.

## Safety and ownership

- `scan -> compare -> apply` defaults to dry-run. Require explicit Apply authorization for writes. Report conflicts, preserve replaced or deleted data through trash or versioning, and reject missing, malformed, stale, unsupported or incomplete evidence at its source.
- The CLI and Tauri desktop share the Rust core. Follow [the Rust layer contract and its logging exception](Dev/src/lib.rs). Only `run` routes transport. Root phrases determine location and credentials stay in the OS store.
- A successful Compare is immutable evidence. Only explicit forget removes it. Keep expired results viewable, require fresh Compare after restart for execution, and set invalid stored results aside unchanged with a warning in `app.jsonl`.
- Run Scope owns membership in engine plan order. Sorting, grouping, folding and path display never change it. Pending or failed filters block Apply. Manual Apply requires authenticated Differences and executable rows.
- Keep window authorities separate. Tauri commands delegate to features. Frontend IPC stays in `Dev/typescript/core/infrastructure/tauri/`. Keep wire fields `snake_case`, annotate 64-bit values for JSON-compatible TypeScript numbers and regenerate via `npm run gen:types`.
- Start UI work in the corresponding [design page](docs/local-development.md#design-and-visual-checks). Keep one current HTML file per window. Confine experiments to [dated test folders](design/test/README.md) and load them only through an explicit A/B selection. Use [app.html](design/app.html) for navigation and [index.html](design/index.html) for review controls and layout checks. Match layout, colors and basic interaction across webviews. Use the `Dev/typescript/styles.css` entry, shared tokens and webview zoom. Text needs at least 11 px and 4.5:1 contrast. Avoid inline styles and opacity for dim text.

## Verification and collaboration

- Run affected local checks first. Full regression never includes live transfers or stress runs. For an authorized SSH check, use the [small fixture](docs/local-development.md#live-ssh-check) once. Never scale up, repeat a workload, or add a full rewrite without a specific request. Stop at the time budget and report gaps.
- Preview affected owners with `python3 -B tools/builder/test.py plan` and use `run` with the same inputs. Follow [Test selection](docs/TESTING.md) for risk flags, focused iteration and `npm run test:changed` at handoff. Update [module suites](tools/testing/modules/) and [policy](tools/testing/policy.json) with new boundaries, then regenerate the matrix per the testing guide. Resolve missing routes, zero matches and required host checks before claiming coverage.
- On a Mac, Builder can place Cargo output on another volume. Before running Cargo or `--mode direct` tests by hand in the main checkout, use the same folder with `export CARGO_TARGET_DIR="$(../builder_app/builder target-dir syncdash --root "$PWD" --default target)"`.
- Check the exact staged inputs with `npm run test:plan -- --stage publish` before an authorized commit. Reuse matching evidence. Pass `--allow-full` only for an authorized full run. A test command never authorizes publication.
- Run focused local checks, tests, generation, development builds and debugging as needed. Both `ssh win` and `ssh mac` are local. Skip duplicate runs. Ask before full suites, installs, release work, cloud runs or external changes unless already authorized.
- Preserve unrelated work. Check status, branch, history and targeted diffs before edits and after waits. Use focused patches and explicit pathspecs. Never stage, revert or commit others' work.
- Commit only on explicit request in the current message, directly on `main` unless another branch is requested. Push only when requested.

## Shared Agent Skills

- The shared skill catalog is `/Users/xuanbomiao/Code/0_devControl/agent-skills` on macOS and `D:\Code\0_devControl\agent-skills` on Windows. Do not infer its location relative to this project. Its `CATALOG.md` lists the canonical skill names and the install, discovery and invocation rules.
- A documented path or skill mention is not standing authorization to install, commit, merge, rebase, push, deploy, or modify external state.
