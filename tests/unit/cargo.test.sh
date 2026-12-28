#!/usr/bin/env bash
set -euo pipefail

status=0
output=$(cargo test --locked --workspace --lib --bins --color never -- --color never) || status=$?
printf '%s\n' "$output"
if (( status != 0 )); then
  exit "$status"
fi

summary='^test result: ok\. ([0-9]+) passed;'
error='Missing libtest summary'
while IFS= read -r line; do
  if [[ $line =~ $summary ]]; then
    if (( BASH_REMATCH[1] > 0 )); then
      exit 0
    fi
    error='No tests passed'
  fi
done <<< "$output"
printf '%s\n' "$error" >&2
exit 1
