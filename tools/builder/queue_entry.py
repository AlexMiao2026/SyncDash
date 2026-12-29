"""Project-side entry. Source: builder_app/tools/queue_entry.py. Use only the standard library."""
import os
from pathlib import Path
import subprocess


MODES = ("standard", "quick", "direct")
REASONS = ("debug", "toolchain", "offline", "other")


def preference(value):
    """Validate a module declaration. Estimates never control selection or timeouts."""
    if (not isinstance(value, dict) or set(value) - {"preferredMode", "expectedDurationMs"}
            or value.get("preferredMode", "standard") not in ("quick", "standard")):
        raise ValueError("Invalid execution preference")
    if "expectedDurationMs" in value:
        duration = value["expectedDurationMs"]
        if type(duration) is not int or duration < 0:
            raise ValueError("Expected a nonnegative duration in milliseconds")
    return {"preferredMode": "standard", **value}


def execution(preferences, mode=None, reason=None):
    """Plan without entering the queue. Only a nonempty all-Quick selection opts in."""
    if mode is not None and mode not in MODES:
        raise ValueError("Invalid execution mode")
    preferred = "quick" if set(preferences) == {"quick"} else "standard"
    decision = {"preferredMode": preferred, "executionMode": mode or preferred}
    if reason:
        decision["reason"] = reason if reason in REASONS else "other"
    return decision


def _validate(decision):
    if (not isinstance(decision, dict) or set(decision) - {"preferredMode", "executionMode", "reason"}
            or decision.get("preferredMode") not in ("standard", "quick")
            or decision.get("executionMode") not in MODES
            or ("reason" in decision and decision["reason"] not in REASONS)):
        raise ValueError("Invalid execution metadata")


def require_caller():
    caller = os.getenv("RUN_HISTORY_SOURCE")
    if caller not in {"codex", "claude", "cli", "desktop", "hook", "ci", "builder"}:
        raise ValueError("Set RUN_HISTORY_SOURCE to codex, claude, cli, desktop, hook, ci or builder")
    return caller


def recorded_run(Run, *args, execution, **fields):
    """Extend the project's standalone v1 recorder without importing its module here."""
    require_caller()
    _validate(execution)
    if "reason" in fields:
        raise ValueError("Pass the reason in execution metadata")

    class ExecutionRun(Run):
        def _start_run(self):
            require_caller()
            super()._start_run()

        def _publish(self, initial=False):
            # Extend a snapshot only once the recorder has validated the other fields.
            self._data.update(self._extra)
            if initial and self._data["executionMode"] != "standard":
                self._data["queueRunId"] = None
                self._data.pop("queueTaskId", None)
            super()._publish(initial)

        def update(self, **metadata):
            if "reason" in metadata:
                raise ValueError("Cannot change an execution reason")
            if "diagnosticRef" in metadata:
                self._check_active()
                if metadata["diagnosticRef"] != self.run_id + ".log":
                    raise ValueError("Invalid diagnostic reference")
                self._extra["diagnosticRef"] = metadata.pop("diagnosticRef")
            try:
                super().update(**metadata)
            finally:
                self._extra.clear()

        def finish(self, status, **metadata):
            if "reason" in metadata:
                raise ValueError("Cannot change an execution reason")
            if "signal" in metadata:
                self._check_active()
                signal = metadata.pop("signal")
                if type(signal) is not int or signal <= 0 or metadata.get("exitCode") != -signal:
                    raise ValueError("Invalid termination signal")
                self._extra["signal"] = signal
            try:
                super().finish(status, **metadata)
            finally:
                self._extra.clear()

    run = ExecutionRun(*args, **fields)
    run._data.update(execution)
    run._extra = {}
    return run


def _queue_args(args, decision):
    # Forward only the category, leaving the project's other options and literal tail alone.
    options = list(args)
    for index, arg in enumerate(options):
        if arg == "--":
            break
        if arg.startswith("--reason="):
            options[index] = "--reason=" + decision.get("reason", "")
        elif arg == "--reason" and index + 1 < len(options):
            options[index + 1] = decision.get("reason", "")
    return options


def dispatch(project, entry, args, *, receipt=False, repository=None, execution=None):
    """Only an outer execution can submit. A worker can still collect its receipt."""
    require_caller()
    worker = os.getenv("BUILDER_QUEUE_WORKER") == "1"
    if execution is not None:
        _validate(execution)
        if worker:
            execution["executionMode"] = "standard"
        else:
            if execution["executionMode"] == "standard":
                # Successful submission exits. Only CI or a standalone checkout returns.
                _bridge(project, entry, _queue_args(args, execution), receipt, repository, worker)
                execution["executionMode"] = "direct"
            for key in ("BUILDER_QUEUE_RUN_ID", "BUILDER_QUEUE_TASK_ID", "BUILDER_TEST_RECEIPT"):
                os.environ.pop(key, None)
            return
    return _bridge(project, entry, args, receipt, repository, worker)


def _bridge(project, entry, args, receipt, repository, worker):
    configured = os.getenv("BUILDER_QUEUE_BRIDGE")
    if (worker or os.getenv("CI")) and not (worker and receipt and (configured or project == "builder")):
        return
    from runpy import run_path
    root = Path(entry).resolve().parents[2]
    repo = repository or root
    linked = (repo / ".git").is_file()
    if configured:
        helper = Path(configured)
        if not helper.is_absolute():
            raise ValueError("BUILDER_QUEUE_BRIDGE must be an absolute path.")
    elif project == "builder":
        # Builder can run under any checkout name, including a linked worktree.
        helper = root / "tools/project_queue.py"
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
    if (linked and project != "builder") or configured:
        raise ValueError("Builder declined this checkout. Check the project registration and queue version.")
