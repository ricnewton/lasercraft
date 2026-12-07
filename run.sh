#!/usr/bin/env bash
set -euo pipefail
project_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
cd -- "$project_root"
if [[ "${1:-}" == "--cargo" ]]; then
  shift
  exec cargo "$@"
fi
exec cargo run --locked -- "$@"
