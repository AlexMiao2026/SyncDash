"""Forward Builder's path list to the project selector without invoking a shell."""
import json
import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))


def main(args):
    stages = [arg.split("=", 1)[1] if "=" in arg else following
              for arg, following in zip(args, [*args[1:], ""])
              if arg == "--stage" or arg.startswith("--stage=")]
    classify = stages[-1:] == ["classify"]
    execute = args[:1] in (["run"], ["changed"]) and "--help" not in args and not classify
    if execute:
        from queue_entry import dispatch, require_caller
        require_caller()
    root = Path(__file__).absolute().parents[2]
    command = ["node", "--experimental-strip-types", "tools/builder/testing/cli.mts"]
    paths = False
    expecting = False
    for arg in args:
        if arg.startswith("--"):
            if expecting:
                raise ValueError("--paths requires one or more relative paths")
            paths = expecting = arg == "--paths"
            if paths:
                continue
        if paths:
            command.append("--path")
            expecting = False
        command.append(arg)
    if expecting:
        raise ValueError("--paths requires one or more relative paths")
    if execute:
        command[3] = "run"
        if os.getenv("BUILDER_QUEUE_WORKER") != "1":
            # Ask the same native planner before admission. The executor rechecks
            # the selection after waiting and owns the only history record.
            preview = subprocess.run([*command[:3], "admit", *command[4:], "--json"],
                                     cwd=root, stdout=subprocess.PIPE)
            if preview.returncode:
                if "--json" in args:
                    sys.stdout.buffer.write(preview.stdout)
                else:
                    print(preview.stdout.decode("utf-8"), file=sys.stderr)
                return preview.returncode
            plan = json.loads(preview.stdout)
            decision = plan["execution"]
            dispatch("syncdash", __file__, args[1:], execution=decision)
            os.environ["SYNCDASH_TEST_EXECUTION"] = decision["executionMode"]
    code = subprocess.call(command, cwd=root)
    return code if code >= 0 else 128 - code


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except (ValueError, OSError) as error:
        if "--json" in sys.argv:
            print(json.dumps({"error": str(error)}))
        else:
            print(error, file=sys.stderr)
        sys.exit(2)
