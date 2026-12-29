"""Project-side entry. Source: builder_app/tools/queue_entry.py. Use only the standard library."""
import os
from pathlib import Path
import subprocess


def require_caller():
    caller = os.getenv("RUN_HISTORY_SOURCE")
    if caller not in {"codex", "claude", "cli", "desktop", "hook", "ci", "builder"}:
        raise ValueError("Set RUN_HISTORY_SOURCE to codex, claude, cli, desktop, hook, ci or builder")
    return caller


def dispatch(project, entry, args, *, receipt=False, repository=None):
    """Only an outer execution can submit. A worker can still collect its receipt."""
    require_caller()
    worker = os.getenv("BUILDER_QUEUE_WORKER") == "1"
    configured = os.getenv("BUILDER_QUEUE_BRIDGE")
    if (worker or os.getenv("CI")) and not (worker and receipt and configured):
        return
    from runpy import run_path
    root = Path(entry).resolve().parents[2]
    repo = repository or root
    linked = (repo / ".git").is_file()
    if configured:
        helper = Path(configured)
        if not helper.is_absolute():
            raise ValueError("BUILDER_QUEUE_BRIDGE must be an absolute path.")
    else:
        if linked:
            # Git hooks can point at a different repository via the environment.
            env = {k: v for k, v in os.environ.items() if not k.upper().startswith("GIT_")}
            try:
                common = subprocess.check_output(
                    ["git", "--no-optional-locks", "-C", str(repo), "rev-parse",
                     "--path-format=absolute", "--git-common-dir"], env=env, encoding="utf-8")
            except subprocess.CalledProcessError as error:
                raise ValueError("Cannot resolve the linked Git worktree.") from error
            repo = Path(common.rstrip("\r\n")).parent
        apps = repo.parent.parent / "Rust_Tauri" if project in {"comsolrunner", "lidglow"} else repo.parent
        helper = apps / "builder_app/tools/project_queue.py"
    if not helper.is_file():
        if linked or configured:
            raise ValueError("Builder queue not found. Set BUILDER_QUEUE_BRIDGE to its tools/project_queue.py.")
        return
    bridge = run_path(str(helper))
    if worker:
        return bridge["take_receipt"]()
    bridge["submit"](project, entry, args)
    if linked or configured:
        raise ValueError("Builder declined this checkout. Check the project registration and queue version.")
