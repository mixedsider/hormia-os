#!/usr/bin/env bash
set -euo pipefail
runner=$PWD/tests/run-suites.sh
fixture=$(mktemp -d)
trap 'rm -rf -- "$fixture"' EXIT
cd "$fixture"
mkdir -p tests/{unit,integration}

check() {
  local status=0 output
  output=$(bash "$runner" 2>&1) || status=$?
  if [[ $status != "$2" || $output != *"$3"* ]]; then
    printf 'FAIL %s: exit=%s\n%s\n' "$1" "$status" "$output" >&2
    exit 1
  fi
  printf 'PASS %s (exit=%s)\n' "$1" "$status"
}

check empty 0 'product suites: 0'
(
  find() { printf 'discovery error\n' >&2; return 42; }
  export -f find
  check discovery-error 42 'discovery error'
)
mkdir 'tests/unit/a b'
printf '%s\n' 'echo second' > tests/unit/z.test.sh
printf '%s\n' 'echo first' > 'tests/unit/a b/x.test.sh'
printf '%s\n' 'echo third' > tests/integration/a.test.sh
printf '%s\n' 'exit 99' > tests/unit/ignore.sh
check discovery 0 $'product suites: 3\nfirst\nsecond\nthird'
printf '%s\n' 'exit 23' > tests/unit/z.test.sh
check failure 23 'tests/unit/z.test.sh'
ln -s missing tests/unit/broken.test.sh
check symlink 1 'tests/unit/broken.test.sh'
mv tests/unit saved
check missing 1 'tests/unit'
touch tests/unit
check not-directory 1 'tests/unit'
