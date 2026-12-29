"""Read one test invocation. Never copy diagnostic text to the artifact."""
import json
import os
from pathlib import Path
import re
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from report import MAX_JSON, MAX_TESTS, NAMES, require, validate

RUST = re.compile(r"test (\S{1,160})(?: - should panic)? \.\.\. (ok|FAILED|ignored(?:, .*)?)")
HARNESS = re.compile(r"(?:PASS ([a-z0-9-]+) \(exit=[0-9]+\)|FAIL ([a-z0-9-]+): exit=[0-9]+)")
MAX_OUTPUT = 1024 * 1024


def parse(output):
    for line in output.decode("utf-8", errors="replace").splitlines():
        if match := RUST.fullmatch(line):
            name, result = match.groups()
            if NAMES["rust"].fullmatch(name):
                status = {"ok": "passed", "FAILED": "failed"}.get(result, "ignored")
                yield dict(kind="rust", name=name, status=status)
        elif match := HARNESS.fullmatch(line):
            passed, failed = match.groups()
            yield dict(kind="harness", name=passed or failed,
                       status="passed" if passed else "failed")


def main():
    raw = sys.stdin.buffer.read(MAX_OUTPUT + 1)
    require(len(raw) <= MAX_OUTPUT)
    rows = []
    for row in parse(raw):
        require(len(rows) < MAX_TESTS)
        rows.append(row)
    run_id = int(os.environ["GITHUB_RUN_ID"])
    attempt = int(os.environ["GITHUB_RUN_ATTEMPT"])
    head = os.environ["REPORT_HEAD_SHA"]
    data = dict(version=1, run_id=run_id, run_attempt=attempt, head_sha=head, tests=rows)
    validate(data, run_id, attempt, head)
    encoded = json.dumps(data, separators=(",", ":")).encode()
    require(len(encoded) <= MAX_JSON)
    root = Path(os.environ["RUNNER_TEMP"])
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        pending = Path(tmp) / "pending"
        require(pending.write_bytes(encoded) == len(encoded))
        # Link only after close. Unlike rename, this cannot replace an existing file.
        os.link(pending, root / "report.json")
    print(f"Collected {len(rows)} advisory test results")


if __name__ == "__main__":
    main()
