#!/usr/bin/env python3
"""Compare wall time and reported input tokens for a fixed short prompt."""
import argparse
import re
import statistics
import subprocess
import time
from pathlib import Path

PROVIDERS = {
    "agy": ["--agy", "--model", "helium"],
    "codex": ["--codex", "--model", "sol"],
    "deepinfra": ["--api", "deepinfra", "--model", "deepseek-ai/DeepSeek-V4.1-Flash-1214"],
}
PROMPT = "Reply with the number 42 only."


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/release/askai"))
    parser.add_argument("--provider", action="append", choices=PROVIDERS)
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("--repeats must be positive")
    binary = args.binary.resolve()
    if not binary.is_file():
        parser.error(f"binary does not exist: {binary}")
    print(f"Binary size: {binary.stat().st_size:,} bytes", flush=True)
    print("| Provider | Successful / attempted | Median seconds | Median input tokens |", flush=True)
    print("| --- | ---: | ---: | ---: |", flush=True)
    unsuccessful = False
    for name in args.provider or PROVIDERS:
        elapsed = []
        tokens = []
        for _ in range(args.repeats):
            started = time.monotonic()
            try:
                result = subprocess.run(
                    [str(binary), *PROVIDERS[name], "--oneturn", "--verbose", "--no-web",
                     "--no-files", "--timeout", "90", PROMPT],
                    capture_output=True, text=True, encoding="utf-8", errors="replace",
                    stdin=subprocess.DEVNULL, timeout=100, check=False,
                )
            except subprocess.TimeoutExpired:
                unsuccessful = True
                continue
            if result.returncode != 0 or "42" not in result.stdout:
                unsuccessful = True
                continue
            elapsed.append(time.monotonic() - started)
            # Agy reports fresh and cached input separately.
            metric = r"context tokens \(last request\)" if name == "agy" else "input tokens"
            match = re.search(metric + r"=(\d+)", result.stderr)
            if match:
                tokens.append(int(match.group(1)))
        seconds = f"{statistics.median(elapsed):.2f}" if elapsed else "unavailable"
        traffic = f"{statistics.median(tokens):g}" if tokens else "unavailable"
        print(f"| {name} | {len(elapsed)}/{args.repeats} | {seconds} | {traffic} |", flush=True)
    return int(unsuccessful)


if __name__ == "__main__":
    raise SystemExit(main())
