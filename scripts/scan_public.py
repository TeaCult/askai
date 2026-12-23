#!/usr/bin/env python3
"""Scan a Git snapshot or reachable history without printing sensitive values."""
import argparse
import re
import subprocess
import sys

PATTERNS = {
    "provider token": re.compile(
        rb"(?:gh[pousr]_[A-Za-z0-9]{25,}|github_pat_[\w_]{25,}|"
        rb"sk-(?:proj-|ant-)?[A-Za-z0-9_-]{22,}|AIza[\w-]{35}|"
        rb"AKIA[A-Z0-9]{16}|xox[baprs]-[\w-]{15,}|eyJ[\w-]{15,}\.[\w-]{12,}\.[\w-]{12,})"
    ),
    "private key": re.compile(rb"-----BEGIN (?:[A-Z0-9]+ )?PRIVATE KEY-----"),
    "private LAN address": re.compile(rb"\b(?:192\.168\.\d{1,3}\.\d{1,3}|10\.\d{1,3}\.\d{1,3}\.\d{1,3}|172\.(?:1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3})\b"),
    "agent session identifier": re.compile(
        rb"\b(?:codex\s+session|session(?:\s+(?:uuid|id))?)\s*[:=]?\s*"
        rb"[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}\b", re.I
    ),
}


def git(*args):
    return subprocess.check_output(["git", *args])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ref", default="HEAD")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--snapshot", action="store_true", help="scan the tip tree and commit only")
    mode.add_argument("--all-refs", action="store_true", help="scan all reachable refs and tags")
    parser.add_argument("--ocr", action="store_true", help="also scan PNGs using tesseract")
    args = parser.parse_args()
    hits = []

    def scan(raw, label):
        for name, pattern in PATTERNS.items():
            for match in pattern.finditer(raw):
                hits.append((label, raw.count(b"\n", 0, match.start()) + 1, name))

    def scan_identity(raw, label):
        # Commit and annotated tag identities should use a publication-safe email.
        headers = raw.split(b"\n\n", 1)[0]
        for match in re.finditer(rb"^(?:author|committer|tagger) [^\n]*<([^>]+)> ", headers, re.M):
            if not match.group(1).lower().endswith(b"users.noreply.github.com"):
                hits.append((label, 1, "non-noreply Git identity"))

    revision = ["--all"] if args.all_refs else [args.ref]
    if args.snapshot:
        commits = {git("rev-parse", f"{args.ref}^{{commit}}").strip()}
        entries = [
            (meta.split()[2], path)
            for entry in git("ls-tree", "-r", "-z", args.ref).split(b"\x00") if entry
            for meta, path in [entry.split(b"\t", 1)]
            if meta.split()[1] == b"blob"
        ]
    else:
        commits = set(git("rev-list", *revision).splitlines())
        entries = []
        for entry in git("rev-list", "--objects", *revision).splitlines():
            sha, _, path = entry.partition(b" ")
            if path and git("cat-file", "-t", sha.decode()).strip() == b"blob":
                entries.append((sha, path))

    for sha in sorted(commits):
        raw = git("cat-file", "commit", sha.decode())
        label = f"commit {sha[:8].decode()}"
        scan(raw, label)
        scan_identity(raw, label)

    tags = 0
    for line in git("for-each-ref", "--format=%(refname) %(objecttype) %(objectname)", "refs/tags").splitlines():
        ref, kind, sha = line.split()
        try:
            target = git("rev-parse", f"{ref.decode()}^{{commit}}").strip()
        except subprocess.CalledProcessError:
            if not args.all_refs:
                continue
            target = None
        if not args.all_refs and target not in commits:
            continue
        label = f"tag {sha[:8].decode()}"
        scan(ref, label)
        if kind == b"tag":
            raw = git("cat-file", "tag", sha.decode())
            scan(raw, label)
            scan_identity(raw, label)
        tags += 1

    count = 0
    for sha, path in entries:
        raw = git("cat-file", "blob", sha.decode())
        if b"\x00" in raw:
            if not (args.ocr and path.lower().endswith(b".png")):
                continue
            raw = subprocess.run(["tesseract", "stdin", "stdout"], input=raw, capture_output=True, check=True).stdout
        scan(raw, f"{path.decode(errors='replace')} ({sha[:8].decode()})")
        count += 1

    for label, line, name in hits:
        print(f"{label}:{line} {name}", file=sys.stderr)
    print(f"Scanned {count} blobs, {len(commits)} commits, {tags} tags; {len(hits)} high-confidence findings.")
    return int(bool(hits))


if __name__ == "__main__":
    raise SystemExit(main())
