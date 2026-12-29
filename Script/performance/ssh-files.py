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


def manifest(root, *, retained=False):
    groups = {}
    for path in sorted(check_tree(root), key=lambda f: f.relative_to(root).as_posix()):
        name = path.relative_to(root).as_posix()
        if path.name.startswith(".syncdash.tmp."):
            raise ValueError(f"Unclaimed stage: {path}")
        if (retained or name.startswith(".syncdash/trash/")) and path.name.startswith("interrupted-"):
            if path.stat().st_size != 0:
                raise ValueError(f"Unexpected content in a retained empty stage: {path}")
            continue
        if name.startswith(".syncdash/") or ("/" not in name and name.startswith(".syncdash.")):
            continue
        info = groups.setdefault(name.split("/")[0], [0, 0, hashlib.sha256()])
        data = path.read_bytes()
        info[0] += 1
        info[1] += len(data)
        info[2].update(name.encode("utf8") + b"\0" + hashlib.sha256(data).digest())
    return {key: [n, size, digest.hexdigest()] for key, (n, size, digest) in groups.items()}


def retained_manifest(base, in_root):
    # SSH and shared jobs keep originals in the folder where they changed.
    # Private same-volume Mac jobs use the isolated profile's central trash.
    trash = base
    for part in (("files", ".syncdash", "trash") if in_root else ("syncdash", "trash")):
        trash = trash / part
        checked(trash)
    batches = []
    for batch in trash.iterdir():
        if not batch.name.isdecimal() or not stat.S_ISDIR(checked(batch).st_mode):
            raise ValueError(f"Unexpected trash batch: {batch}")
        root = batch if in_root else batch / "source"
        try:
            checked(root)
        except FileNotFoundError:
            continue
        files = manifest(root, retained=True)
        if files:
            batches.append(files)
    if len(batches) != 1:
        raise ValueError("Expected one batch of overwritten originals")
    return batches[0]


def run(action, directory, nonce, count):
    base = Path(directory)
    windows = sys.platform == "win32"
    if windows and action == "drive":
        import ctypes

        # SSH advertises hardlink support per server, but a specific volume
        # can reject the exclusive publication required by the root lock.
        for drive, parent in (("E:/", "E:"), ("D:/", "D:/Code")):
            flags = ctypes.c_uint32()
            if not ctypes.windll.kernel32.GetVolumeInformationW(
                    drive, None, 0, None, None, ctypes.byref(flags), None, 0):
                continue
            supports_hard_links = flags.value & 0x00400000
            if supports_hard_links and shutil.disk_usage(drive).free >= max(256 * 1024**2, count * 128 * 1024):
                print(json.dumps(parent))
                return
        raise ValueError("No Windows scratch volume supports hard links and has sufficient space")
    allowed = {Path(drive, "0_tmp/testing/SyncDash", "ssh-files-" + nonce)
               for drive in ("E:/", "D:/Code")}
    if not base.is_absolute() or (windows and base not in allowed):
        raise ValueError("Unexpected test directory")
    for parent in reversed(base.parents):
        if windows and action == "prepare" and parent.name in {"0_tmp", "testing", "SyncDash"}:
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
    if action in {"retained", "retained-shared"}:
        print(json.dumps(retained_manifest(base, windows or action == "retained-shared")))
        return
    root = base / "files"
    if action == "prepare":
        root.mkdir()
        group = root / ("Windows edits" if windows else "Mac edits")
        group.mkdir()
        for index in range(count):
            folder = group / f"batch {index // 32:03}"
            if index % 32 == 0:
                folder.mkdir()
            label = "\u7247\u6bb5" if index == 1 or index % 8 == 0 else "mix"
            size = (index * 7919) % 24576 + 1 if index % 137 else 0
            with (folder / f"clip {index:04} #{label}.bin").open("xb") as out:
                out.write(os.urandom(size))
    elif action == "update":
        checked(root)
        group = root / ("Windows edits" if windows else "Mac edits")
        checked(group)
        files = list(check_tree(group))
        if len(files) != count:
            raise ValueError("Unexpected source file count")
        for path in files:
            info = checked(path)
            with path.open("r+b") as stream:
                first = stream.read(1)
                stream.seek(0)
                stream.write(bytes([first[0] ^ 1 if first else 1]))
            os.utime(path, ns=(info.st_atime_ns, info.st_mtime_ns + 5_000_000_000))
    elif action != "verify":
        raise ValueError("Unexpected fixture action")
    checked(root)
    print(json.dumps(manifest(root)))
