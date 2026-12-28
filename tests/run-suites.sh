#!/usr/bin/env bash
set -euo pipefail
list=$(mktemp)
trap 'rm -f -- "$list"' EXIT
for dir in tests/unit tests/integration; do
  if [[ ! -d $dir || -L $dir ]]; then
    printf 'Invalid suite directory: %q\n' "$dir" >&2
    exit 1
  fi
  find "$dir" \( -type l -o -name '*.test.sh' \) -print0 | LC_ALL=C sort -z >> "$list"
done
mapfile -d '' -t suites < "$list"
for suite in "${suites[@]}"; do
  if [[ ! -f $suite || ! -s $suite || -L $suite ]]; then
    printf 'Invalid suite path: %q\n' "$suite" >&2
    exit 1
  fi
done
printf 'product suites: %s\n' "${#suites[@]}"
for suite in "${suites[@]}"; do
  bash "$suite" || {
    status=$?
    printf 'FAIL %q (exit=%s)\n' "$suite" "$status" >&2
    exit "$status"
  }
done
