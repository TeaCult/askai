#!/usr/bin/env bash
# askai.sh: Convenient shell entrypoint delegating to the askai multi-backend CLI.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec "${SCRIPT_DIR}/askai" "$@"
