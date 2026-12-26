"""Build, verify and retire one host's private fixture for ssh-files.mjs."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import sys


def checked(path):
    info = path.lstat()
    if stat.S_ISLNK(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400:
        raise ValueError(f"Redirected path: {path}")
    return info


def check_tree(folder):
    for path in folder.iterdir():
        info = checked(path)
        if stat.S_ISDIR(info.st_mode):
            yield from check_tree(path)
        elif stat.S_ISREG(info.st_mode):
            yield path
        else:
            raise ValueError(f"Unexpected file type: {path}")


def manifest(root):
    groups = {}
    for path in sorted(check_tree(root), key=lambda f: f.relative_to(root).as_posix()):
        name = path.relative_to(root).as_posix()
        if path.name.startswith(".syncdash.tmp."):
            raise ValueError(f"Unclaimed stage: {path}")
        if "/" not in name and name.startswith(".syncdash."):
            continue
        info = groups.setdefault(name.split("/")[0], [0, 0, hashlib.sha256()])
        data = path.read_bytes()
        info[0] += 1
        info[1] += len(data)
        info[2].update(name.encode("utf8") + b"\0" + hashlib.sha256(data).digest())
    return {key: [n, size, digest.hexdigest()] for key, (n, size, digest) in groups.items()}


def run(action, directory, nonce, count):
    base = Path(directory)
    windows = sys.platform == "win32"
    if not base.is_absolute() or (windows and base != Path(
            "D:/Code/0_temporary/testing/SyncDash", "ssh-files-" + nonce)):
        raise ValueError("Unexpected test directory")
    for parent in reversed(base.parents):
        if windows and action == "prepare" and parent.name in {"0_temporary", "testing", "SyncDash"}:
            parent.mkdir(exist_ok=True)
        checked(parent)
    if windows and action == "prepare":
        base.mkdir()
        (base / "owner").write_text(nonce, encoding="ascii")
    checked(base)
    if base.resolve() != base:
        raise ValueError("Relocated test directory")
    if windows:
        checked(base / "owner")
        if (base / "owner").read_text(encoding="ascii") != nonce:
            raise ValueError("Foreign test directory")
    if windows and action == "remove":
        for _ in check_tree(base):
            pass
        shutil.rmtree(base)
        return
    root = base / "files"
    if action == "prepare":
        root.mkdir()
        group = root / ("Windows edits" if windows else "Mac edits")
        for index in range(count):
            folder = group / f"batch {index // 32:03}"
            folder.mkdir(parents=True, exist_ok=True)
            label = "mix" if index % 8 else "\u7247\u6bb5"
            size = (index * 7919) % 24576 + 1 if index % 137 else 0
            with (folder / f"clip {index:04} #{label}.bin").open("xb") as out:
                out.write(os.urandom(size))
    elif action != "verify":
        raise ValueError("Unexpected fixture action")
    checked(root)
    print(json.dumps(manifest(root)))
