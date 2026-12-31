"""Opt-in local integration checks. Never start a workflow or send a comment."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_archive import archive
from test_collect import ROOT, SHA, test_command
from test_publish import GitHub
import publish
import report


class Local(unittest.TestCase):
    def run_ci(self, root, out, expected):
        env = dict(os.environ, GITHUB_EVENT_NAME="pull_request", RUNNER_TEMP=str(out),
                   GITHUB_RUN_ID="81", GITHUB_RUN_ATTEMPT="2", REPORT_HEAD_SHA=SHA)
        env.setdefault("CARGO_TARGET_DIR", str(out / "target"))
        status = subprocess.run(["bash", "-eo", "pipefail", "-c", test_command()],
                                cwd=root, env=env, timeout=600, capture_output=True)
        self.assertEqual(status.returncode, expected)
        raw = (out / "report.json").read_bytes()
        self.assertNotIn(b"@", raw + status.stderr)
        api = GitHub()
        api.zip = archive(raw, stream=True)
        api.artifacts[0]["size_in_bytes"] = len(api.zip)
        if expected:
            api.jobs[publish.CI][0]["steps"][3]["conclusion"] = "failure"
            api.jobs[publish.CI][0]["conclusion"] = "failure"
            api.runs[publish.CI]["conclusion"] = "failure"
            api.event["workflow_run"]["conclusion"] = "failure"
        self.assertEqual(publish.publish(api, api.event), "created")
        self.assertEqual(publish.publish(api, api.event), "unchanged")
        self.assertEqual(len(api.writes), 1)
        results = report.read_archive(api.zip, 81, 2, SHA)
        body = api.comments[0]["body"]
        advisory = report.advisory(results)
        self.assertLess(len(advisory.encode()), 50_000)
        self.assertLessEqual(len(body.encode()), 60_000)
        self.assertEqual(body.count(advisory), 1)
        return results, body

    def test_actual_catalog_and_command(self):
        with tempfile.TemporaryDirectory() as tmp:
            results, body = self.run_ci(ROOT, Path(tmp), 0)
        catalog = report.catalog()
        self.assertEqual(len(results.keys() - catalog.keys()), 0, "Unregistered test names")
        self.assertEqual(len(catalog.keys() - results.keys()), 0, "Unobserved catalog entries")
        self.assertTrue(all(status == "passed" for status in results.values()))
        self.assertIn("등록 시험 통과 273건", body)
        self.assertIn("| Rust | 266 | 0 | 0 | 0 | 0 |", body)
        self.assertIn("| 하네스 | 7 | 0 | 0 | 0 | 0 |", body)
        print(report.advisory(results).split("<details>", 1)[0].strip())

    def test_real_libtest_failure_ignored_and_unregistered(self):
        source = b'''
#[test] fn cargo_built_binary() { panic!("private @person"); }
#[test] #[ignore = "private @ignored"] fn schedule_backoff() {}
#[test] fn unknown_case() {}
'''
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scripts = root / "scripts"
            scripts.mkdir()
            (scripts / "ci-report").symlink_to(ROOT / "scripts/ci-report")
            subprocess.run(["rustc", "--test", "-", "-o", scripts / "test"],
                           input=source, check=True)
            results, body = self.run_ci(root, root, 101)
        self.assertEqual(results, {("rust", "cargo_built_binary"): "failed",
                                   ("rust", "schedule_backoff"): "ignored",
                                   ("rust", "unknown_case"): "passed"})
        self.assertIn("| 시험 | 실패 |", body)
        self.assertIn("| Rust | 1 | 1 | 1 | 264 | 1 |", body)
        for private in ("unknown_case", "private", "@"):
            self.assertNotIn(private, body)


if __name__ == "__main__":
    unittest.main()
