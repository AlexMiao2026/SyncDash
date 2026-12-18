# Local development

## Action

Choose the smallest local check that can answer the question. A documentation edit may only need a diff and link review.

- Run relevant lint, type, design and architecture checks, unit tests, integration tests with isolated fixtures, development builds and debugging without asking. Regenerate affected local code or bindings when needed.
- Use existing tools and dependencies. A temporary development server, simulator or debug process is fine when isolated. Stop processes you started when finished. Leave existing sessions alone.
- Both personal machines are local, including `ssh win` and `ssh mac`. Use Windows for Windows behavior and the Mac for Apple targets. Compare the revision and relevant working changes before relying on a result from the other machine. If they differ, report the gap and preserve both worktrees.
- Run shared checks once. After a fix, rerun the affected cases without asking. Skip unchanged checks, blind retries and duplicate platform runs. Editing, committing, pushing or tagging does not require a full pass.

## Limits

Ask once for the specific scope below if the user has not already authorized it. Give the reason, target and material cost or side effect. A direct request covers that scope. A routine local failure does not require fresh approval to investigate or retest.

- Full suites, unusually long or resource-intensive jobs, and watchers left running after the task.
- Installing software or dependencies, replacing a running app, disrupting another session, physical device operations, release builds, signing, packaging, publishing or deployment.
- Paid APIs, private production data, live transactions, external writes and destructive actions. Use fixtures and disposable resources for routine tests.
- GitHub Actions and other cloud runs require explicit authorization for the target and run, including reruns. Never dispatch automatically when a host is unavailable or a local test fails.
- Commit only on an explicit request in the current message. Push only when requested. Local test permission does not authorize either.

## Verify

Report what ran, the host, the result and any meaningful gaps. Preserve release checks and identify missing evidence before release.

## Project commands

Paths below are relative to the repository root.

Choose a focused check for the affected behavior. Prefer a narrow Rust or frontend test filter.

- `npm test` runs Rust and frontend tests. Reserve `npm run test:all` for explicit broad coverage.
- For apply, package, restore, lease or filesystem transactions, consider `npm run test:integration`. For TSX, CSP, IPC registration or permission changes, consider `npm run test:frontend:audit`.
- Rust options include `cargo fmt --all -- --check`, `cargo check --workspace --all-targets` and `cargo clippy -p syncdash-desktop --all-targets --no-deps -- -D warnings`. Use `npm run typecheck` for TypeScript.
- For platform seams in `Dev/ARCHITECTURE.md`, prefer native checks on the affected hosts. `npm run check:cross` can identify gaps. Only claim native coverage with native evidence.
- For changed `#[ts(export_to = ...)]` contracts, run `npm run gen:types`. For frontend delivery, run `npm run build` once for the final changes so the committed `dist/` matches the sources before packaging. Report any pending refresh.

Use the repository Builder for project builds, development launches, optimized artifacts, installers, and running built artifacts. Before any Builder or maintenance action, read `../../0_devControl/builder/skills/builder-workflow/SKILL.md` on macOS or Windows.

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
