"""Forward Builder's path list to the project selector without invoking a shell."""
import json
from pathlib import Path
import subprocess
import sys


def main(args):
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
    return subprocess.call(command, cwd=Path(__file__).absolute().parents[2])


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except (ValueError, OSError) as error:
        if "--json" in sys.argv:
            print(json.dumps({"error": str(error)}))
        else:
            print(error, file=sys.stderr)
        sys.exit(2)
