"""Sanitize one SyncDash run index from stdin or an explicit file, before export.

Only the observed complete v1 and registered v2 index shapes are supported.
Neither job configuration nor any artifact named in an index is opened.
"""

import json
import os
import re
import sys
from pathlib import Path


def require(valid):
    if not valid:
        raise ValueError


def unique_fields(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs))
    return obj


def number(value):
    require(type(value) is int and 0 <= value < 2**64)
    return value


def bucket(value):
    return 0 if number(value) == 0 else 1 << (value.bit_length() - 1)


def sanitize(rows):
    require(rows and all(type(row) is dict for row in rows))
    current = "schema" in rows[0]
    common = "ts_ms kind done skipped errors bytes elapsed_ms cancelled warnings ops_found finished"
    extra = "schema record_id subject artifacts" if current else "job run_id detail"
    fields = set(common.split() + extra.split())
    require(all(row.keys() == fields for row in rows))
    stamps = sorted({number(row["ts_ms"]) for row in rows})
    require(stamps[-1] < 2**63)
    times = {stamp: (rank + 1) * 1000 for rank, stamp in enumerate(stamps)}
    aliases = {}

    def alias(template, value):
        require(type(value) is str and value.strip())
        group = aliases.setdefault(template, {})
        return template.format(group.setdefault(value, len(group) + 1))

    def identity(prefix, value):
        require(re.fullmatch("[0-9a-f]{32}", value))
        return alias(prefix + "{:031x}", value)

    def directory(value):
        require(re.fullmatch(r"[0-9]{8}-[0-9]{6}-[\w-]+", value))
        return alias("20000101-000000-run-{:03}", value)

    def detail(value):
        require(re.fullmatch(r"[^/\\]+\.jsonl", value))
        return alias("detail-{:03}.jsonl", value)

    for row in rows:
        require(row["kind"] in ("apply", "compare"))
        compare = row["kind"] == "compare"
        require(type(row["cancelled"]) is bool and row["finished"] is True)
        require(compare == (row["ops_found"] is not None))
        out = {key: number(row[key]) for key in ("done", "skipped", "errors", "warnings")}
        out.update(
            ts_ms=times[row["ts_ms"]], kind=row["kind"], cancelled=row["cancelled"],
            finished=True, ops_found=number(row["ops_found"]) if compare else None,
            bytes=bucket(row["bytes"]), elapsed_ms=bucket(row["elapsed_ms"]),
        )
        if current:
            require(number(row["schema"]) == 2)
            subject, artifacts = row["subject"], row["artifacts"]
            require(subject.keys() == {"job_name", "binding", "target_index"})
            binding = subject["binding"]
            require(binding.keys() == {"kind", "job_id"} and binding["kind"] == "registered")
            out.update(schema=2, record_id=identity("1", row["record_id"]), subject={
                "job_name": alias("job-{:02}", subject["job_name"]),
                "binding": {"kind": "registered", "job_id": identity("2", binding["job_id"])},
                "target_index": number(subject["target_index"]),
            })
            if compare:
                require(artifacts == {"kind": "summary_only"})
                out["artifacts"] = {"kind": "summary_only"}
            elif artifacts["kind"] == "directory":
                require(artifacts.keys() == {"kind", "run_id"})
                out["artifacts"] = {"kind": "directory", "run_id": directory(artifacts["run_id"])}
            else:
                require(artifacts.keys() == {"kind", "file_name"} and artifacts["kind"] == "legacy_file")
                out["artifacts"] = {"kind": "legacy_file", "file_name": detail(artifacts["file_name"])}
        else:
            run, file_name = row["run_id"], row["detail"]
            if compare:
                require(run is None and file_name is None)
            else:
                require((run is None) != (file_name is None))
            out.update(
                job=alias("job-{:02}", row["job"]),
                run_id=directory(run) if run is not None else None,
                detail=detail(file_name) if file_name is not None else None,
            )
        yield json.dumps(out, separators=(",", ":"))


if __name__ == "__main__":
    try:
        require(len(sys.argv) in (1, 2))
        if len(sys.argv) == 2:
            path = Path(os.path.expandvars(sys.argv[1]))
            require(not path.is_symlink() and path.is_file())
            raw = path.read_bytes()
        else:
            raw = sys.stdin.buffer.read()
        records = [json.loads(line, object_pairs_hook=unique_fields) for line in raw.decode().splitlines()]
        # Validate the complete input before sending any records over stdout or SSH.
        result = "\n".join(sanitize(records)) + "\n"
    except (AttributeError, KeyError, OSError, RecursionError, TypeError, ValueError):
        sys.exit("Cannot export a missing, malformed or unsupported SyncDash index.")
    sys.stdout.buffer.write(result.encode("ascii"))
