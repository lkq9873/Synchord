#!/usr/bin/env python3
"""Create a marked independent state copy without opening any service.

Only file bytes and metadata are read from the source. Possible credential
names, links and special files abort capture. A changing source also aborts;
the incomplete destination is retained and a fresh destination is required.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat


PRIVATE_NAME = re.compile(
    r"(^|[._-])(auth|oauth|credentials?|tokens?|secrets?|passwords?|keyrings?)([._-]|$)",
    re.IGNORECASE,
)


def open_regular(path):
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
    descriptor = os.open(path, flags)
    if not stat.S_ISREG(os.fstat(descriptor).st_mode):
        os.close(descriptor)
        raise ValueError(f"Refusing a nonregular file: {path}")
    return os.fdopen(descriptor, "rb")


def manifest(folder):
    result = {}
    for base, directories, names in os.walk(folder, followlinks=False):
        for name in directories + names:
            path = Path(base) / name
            if PRIVATE_NAME.search(name) or name == ".env":
                raise ValueError(f"Refusing a possible credential path: {path}")
            if path.is_symlink():
                raise ValueError(f"Refusing a link: {path}")
        for name in names:
            path = Path(base) / name
            digest = hashlib.sha256()
            size = 0
            with open_regular(path) as stream:
                for block in iter(lambda: stream.read(1024 * 1024), b""):
                    digest.update(block)
                    size += len(block)
            result[path.relative_to(folder).as_posix()] = {
                "bytes": size,
                "sha256": digest.hexdigest(),
            }
    return result


def copy_regular(source, destination):
    # copytree handles directory links without following them. Recheck file
    # names and open without following links before reading any file body.
    source = Path(source)
    if PRIVATE_NAME.search(source.name) or source.name == ".env":
        raise ValueError(f"Refusing a possible credential path: {source}")
    if source.is_symlink():
        raise ValueError(f"Refusing a link: {source}")
    with open_regular(source) as reader:
        descriptor = os.open(destination, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(descriptor, "wb") as writer:
            shutil.copyfileobj(reader, writer, 1024 * 1024)
    shutil.copystat(source, destination, follow_symlinks=False)
    return destination


def capture(source, destination):
    source = source.resolve(strict=True)
    destination = destination.resolve()
    if source == destination or source in destination.parents or destination in source.parents:
        raise ValueError("The copy must be independent and outside the source tree")
    if destination.exists():
        raise ValueError("The destination must not already exist")
    before = manifest(source)
    destination.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    shutil.copytree(source, destination, symlinks=True, copy_function=copy_regular)
    destination.chmod(0o700)
    after = manifest(source)
    copied = manifest(destination)
    if before != after or before != copied:
        raise ValueError("Source changed during capture; retain this attempt and capture a fresh copy")
    raw = json.dumps(before, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
    digest = hashlib.sha256(raw).hexdigest()
    (destination / "history-migration-source-manifest.json").write_bytes(raw)
    marker = {"formatVersion": 1, "sourcePath": str(source), "sourceManifestSha256": digest}
    (destination / "history-migration-copy.json").write_text(json.dumps(marker, indent=2) + "\n")
    return {
        "copy": str(destination), "files": len(before),
        "bytes": sum(item["bytes"] for item in before.values()),
        "sourceManifestSha256": digest,
        "sourceBeforeEqualsAfter": True, "copyEqualsSource": True,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path)
    parser.add_argument("--copy", required=True, type=Path)
    args = parser.parse_args()
    print(json.dumps(capture(args.source, args.copy), indent=2))


if __name__ == "__main__":
    main()
