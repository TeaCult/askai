#!/usr/bin/env python3
"""Create a portable release archive and SHA-256 checksum."""
import argparse
import hashlib
from pathlib import Path
import tarfile
import zipfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", required=True)
    parser.add_argument("--binary", required=True, type=Path)
    args = parser.parse_args()
    target = Path("dist")
    target.mkdir(exist_ok=True)
    files = [args.binary, Path("LICENSE"), Path("README.md")]
    if args.binary.suffix == ".exe":
        archive = target / f"askai-{args.platform}.zip"
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as output:
            for path in files:
                output.write(path, path.name)
    else:
        def portable_owner(info):
            info.uid = info.gid = 0
            info.uname = info.gname = ""
            return info

        archive = target / f"askai-{args.platform}.tar.gz"
        with tarfile.open(archive, "w:gz") as output:
            for path in files:
                output.add(path, arcname=path.name, recursive=False, filter=portable_owner)
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    archive.with_suffix(archive.suffix + ".sha256").write_text(
        f"{digest}  {archive.name}\n", encoding="ascii"
    )
    print(archive)


if __name__ == "__main__":
    main()
