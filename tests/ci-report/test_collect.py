"""Exercise the actual Debian test step with a controlled scripts/test."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap
import unittest

ROOT = Path(__file__).resolve().parents[2]
CI = (ROOT / ".github/workflows/ci.yml").read_text()
SHA = "b" * 40


def test_command():
    step = CI.split("      - name: Run tests\n", 1)[1].split("\n      - ", 1)[0]
    command = step.split("        run: ", 1)[1]
    return textwrap.dedent(command.removeprefix("|\n"))


class Collector(unittest.TestCase):
    def test_artifact_write_failure_and_no_clobber(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp, "report.json")
            env = dict(RUNNER_TEMP=tmp, TMPDIR=tmp, GITHUB_RUN_ID="81",
                       GITHUB_RUN_ATTEMPT="2", REPORT_HEAD_SHA=SHA)
            command = [sys.executable, "-I", "-B", str(ROOT / "scripts/ci-report/collect.py")]
            data = b"".join(f"test case{i} ... ok\n".encode() for i in range(60))
            # A 1 KiB file limit forces a real partial write, then EFBIG.
            limited = ["bash", "-ec", 'trap "" XFSZ; ulimit -f 1; exec "$@"', "bash"]
            failed = subprocess.run(limited + command, env=env, input=data, capture_output=True)
            self.assertNotEqual(failed.returncode, 0)
            self.assertIn(b"File too large", failed.stderr)
            self.assertFalse(path.exists())
            self.assertEqual(list(Path(tmp).iterdir()), [])
            path.write_bytes(b"existing")
            collision = subprocess.run(command, env=env, input=data, capture_output=True)
            self.assertNotEqual(collision.returncode, 0)
            self.assertEqual(path.read_bytes(), b"existing")
            self.assertEqual(list(Path(tmp).iterdir()), [path])

    def run_step(self, lines, status=0, event="pull_request", collector=True, stall=False):
        with tempfile.TemporaryDirectory() as tmp:
            scripts = Path(tmp, "scripts")
            scripts.mkdir()
            command = test_command()
            if stall:
                (scripts / "ci-report").mkdir()
                (scripts / "ci-report/collect.py").write_text(
                    "import signal, time\nsignal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
                    "print('collector started', flush=True)\ntime.sleep(2)\n"
                    "print('unexpected completion')\n")
                command = command.replace("timeout --kill-after=5s 30s ",
                                          "timeout --kill-after=0.2s 0.5s ")
            elif collector:
                (scripts / "ci-report").symlink_to(ROOT / "scripts/ci-report")
            script = scripts / "test"
            script.write_text("#!/bin/bash\necho once >> count\ncat input\n"
                              "echo 'private stderr @someone' >&2\n"
                              f"exit {status}\n")
            script.chmod(0o700)
            Path(tmp, "input").write_bytes(lines)
            result = subprocess.run(
                ["bash", "-eo", "pipefail", "-c", command], cwd=tmp,
                env=dict(PATH=os.environ["PATH"], RUNNER_TEMP=tmp,
                         GITHUB_EVENT_NAME=event, GITHUB_RUN_ID="81",
                         GITHUB_RUN_ATTEMPT="2", REPORT_HEAD_SHA=SHA),
                timeout=10, capture_output=True,
            )
            self.assertEqual(result.returncode, status)
            self.assertEqual(Path(tmp, "count").read_text(), "once\n")
            path = Path(tmp, "report.json")
            data = path.read_bytes() if path.exists() else b""
            for private in [b"private", b"@", b"::warning", b"https://"]:
                self.assertNotIn(private, result.stderr + data)
            self.assertIn(b"private stderr @someone", result.stdout)
            if stall:
                self.assertIn(b"collector started", result.stdout)
                self.assertFalse(b"unexpected completion" in result.stdout)
                self.assertIn(b"Test report unavailable", result.stdout)
            if b"::warning" in lines:
                start, diagnostic, end = (result.stdout.splitlines()[0],
                                         b"::warning::private @someone", result.stdout.splitlines()[-1])
                self.assertRegex(start, rb"^::stop-commands::[a-f0-9-]{36}$")
                self.assertEqual(end, b"::" + start.split(b"::")[-1] + b"::")
                self.assertIn(diagnostic, result.stdout)
            return json.loads(data) if data else None

    def test_collector_timeout_drains_and_preserves_status(self):
        for status in (0, 23):
            with self.subTest(status=status):
                self.assertIsNone(self.run_step(b"x" * 2_000_000, status, stall=True))

    def test_normal(self):
        self.assertEqual(self.run_step(
            b"harness self-tests\nPASS discovery-error (exit=42)\n"
            b"product tests\nproduct suites: 2\nrunning 1 test\n"
            b"test domain::accounting::exact_error_codes ... ok\n"
            b"test result: ok. 1 passed; 0 failed; 0 ignored;\n"
        ), dict(version=1, run_id=81, run_attempt=2, head_sha=SHA, tests=[
            dict(kind="harness", name="discovery-error", status="passed"),
            dict(kind="rust", name="domain::accounting::exact_error_codes", status="passed"),
        ]))

    def test_failure_and_untrusted_output(self):
        report = self.run_step(
            b"test broken ... FAILED\nFAIL tests/unit/cargo.test.sh (exit=101)\n"
            b"::warning::private @someone\nthread 'broken' panicked at private\n"
            b"test [private](https://example.invalid) ... ok\n", 101)
        self.assertEqual(report["tests"], [dict(kind="rust", name="broken", status="failed")])
        report = self.run_step(b"FAIL missing: exit=1\nprivate diagnostic\n", 1)
        self.assertEqual(report["tests"], [dict(kind="harness", name="missing", status="failed")])

    def test_ignored_and_unregistered(self):
        report = self.run_step(
            b"test future_case ... ignored, private @person\n"
            b"test panic_case - should panic ... ok\ntest another ... ignored\n")
        self.assertEqual([(r["name"], r["status"]) for r in report["tests"]],
                         [("future_case", "ignored"), ("panic_case", "passed"),
                          ("another", "ignored")])

    def test_missing_data_and_duplicates(self):
        self.assertEqual(self.run_step(b"No tests passed\n", 1)["tests"], [])
        self.assertIsNone(self.run_step(b"test a ... ok\ntest a ... FAILED\n", 1))

    def test_limit_drains_and_preserves_exit_even_without_collector(self):
        data = b"test first ... ok\n" + b"x" * 2_000_000
        for status, collector in [(23, True), (0, True), (42, False)]:
            with self.subTest(status=status):
                self.assertIsNone(self.run_step(data, status, collector=collector))

    def test_no_artifact_for_push_or_manual(self):
        for event in ["push", "workflow_dispatch"]:
            self.assertIsNone(self.run_step(b"test x ... ok\n", event=event))

    def test_only_pr_uploads_one_bounded_file_after_failure(self):
        self.assertEqual(CI.count("./scripts/test"), 1)
        self.assertIn("actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02", CI)
        upload = CI.split("      - name: Run tests\n", 1)[1].split("\n      - ", 1)[1]
        self.assertIn("if: always() && github.event_name == 'pull_request'", upload)
        self.assertIn("path: ${{ runner.temp }}/report.json", upload)
        self.assertIn("name: ci-report-${{ github.run_id }}-${{ github.run_attempt }}", upload)
        self.assertIn("continue-on-error: true", upload)
        self.assertIn("\n    timeout-minutes: 10\n", CI)
        self.assertIn("\n        timeout-minutes: 1\n", upload)
        self.assertNotIn("write", CI)
