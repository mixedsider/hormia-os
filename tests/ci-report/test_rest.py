import http.client
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/ci-report"))
import publish
from test_archive import archive


class Response(io.BytesIO):
    def __init__(self, data=b"", status=200, **headers):
        super().__init__(data if isinstance(data, bytes) else json.dumps(data).encode())
        self.status = status
        self.headers = headers

    def getheader(self, name, default=None):
        return self.headers.get(name, default)


class Transport(unittest.TestCase):
    def setUp(self):
        self.calls = []
        self.responses = []
        test = self

        class Connection:
            def __init__(self, host, timeout):
                self.host = host
                test.assertIn(timeout, range(1, 31))

            def request(self, method, url, body=None, headers=None):
                test.calls.append((self.host, method, url, headers, body))

            def getresponse(self):
                return test.responses.pop(0)

            def close(self):
                pass

        self.enterContext(patch.object(http.client, "HTTPSConnection", Connection))
        self.api = publish.Rest("fixture")

    def test_api_origin_auth_and_comment_body(self):
        self.responses += [Response({"id": 1}), Response({"id": 99}, status=201)]
        self.assertEqual(self.api.get("/actions/runs/81"), {"id": 1})
        self.api.write("POST", "/issues/19/comments", "본문")
        self.assertEqual(self.calls[0][:3], ("api.github.com", "GET",
                                            "/repos/mixedsider/hormia-os/actions/runs/81"))
        self.assertEqual(self.calls[1][1], "POST")
        self.assertEqual(json.loads(self.calls[1][4]), {"body": "본문"})
        self.assertTrue(all(call[3]["Authorization"] == "Bearer fixture" for call in self.calls))

    def test_redirect_only_for_artifact_never_forwards_token(self):
        address = "https://storage.blob.core.windows.net/results/test?signature=fixture"
        self.responses += [Response(status=302, Location=address), Response(archive())]
        self.assertTrue(self.api.download(91).startswith(b"PK"))
        self.assertEqual(self.calls[0][2], "/repos/mixedsider/hormia-os/actions/artifacts/91/zip")
        self.assertIn("Authorization", self.calls[0][3])
        self.assertNotIn("Authorization", self.calls[1][3])
        self.assertEqual(self.calls[1][2], "/results/test?signature=fixture")
        for url in ("http://storage.blob.core.windows.net/test", "https://attacker.invalid/",
                    "https://host.blob.core.windows.net@evil.invalid/",
                    "https://storage.blob.core.windows.net.evil.invalid/"):
            self.responses.append(Response(status=302, Location=url))
            with self.assertRaises(ValueError):
                self.api.download(91)
        self.responses.append(Response(status=302, Location=address))
        with self.assertRaises(ValueError):
            self.api.get("/pulls/19")
        self.assertEqual(len(self.calls), 7)

    def test_no_partial_overlarge_or_ambiguous_http(self):
        for response in [Response(b"x" * 262145), Response(b"x", **{"Content-Length": "5"}),
                         Response(b"", status=403)]:
            self.responses.append(response)
            with self.assertRaises(ValueError):
                self.api.download(91)
        for data in (b'{"id":1,"id":2}', b'{', b'null'):
            self.responses.append(Response(data))
            with self.assertRaises(ValueError):
                self.api.get("/pulls/19")

    def test_pagination_recounts_and_does_not_follow_link_url(self):
        rows = [dict(id=i) for i in range(1, 102)]
        link = '<https://evil.invalid/>; rel="next"'
        self.responses += [Response(dict(total_count=101, jobs=rows[:100]), Link=link),
                           Response(dict(total_count=101, jobs=rows[100:]))]
        self.assertEqual(self.api.items("/jobs?event=pull_request", "jobs"), rows)
        self.assertIn("?event=pull_request&per_page=100&page=2", self.calls[-1][2])
        self.responses += [Response(rows[:100], Link=link), Response(rows[100:])]
        self.assertEqual(self.api.items("/issues/19/comments"), rows)
        self.assertTrue(all(call[0] == "api.github.com" for call in self.calls))
        for data in (dict(total_count=3, jobs=rows[:1]), dict(total_count=True, jobs=rows[:1]),
                     dict(total_count=2, jobs=rows[:1] * 2), dict(total_count=501, jobs=[])):
            self.responses.append(Response(data))
            with self.assertRaises(ValueError):
                self.api.items("/jobs", "jobs")


class Workflow(unittest.TestCase):
    def test_only_default_branch_code_and_minimal_permissions(self):
        path = ROOT / ".github/workflows/ci-report.yml"
        self.assertTrue(path.exists())
        data = path.read_text()
        for text in ("workflow_run:", "workflows: [CI, Agent policy]", "types: [completed]",
                     "github.ref == 'refs/heads/main'", "github.event.workflow_run.pull_requests[0].number",
                     "cancel-in-progress: false", "contents: read", "actions: read",
                     "pull-requests: write", "persist-credentials: false", "ref: ${{ github.sha }}",
                     "python3 -I -B scripts/ci-report/publish.py"):
            self.assertIn(text, data)
        self.assertRegex(data, r"actions/checkout@[0-9a-f]{40}\b")
        self.assertEqual(data.count("uses:"), 1)
        self.assertEqual(data.count(": write"), 1)
        for text in ("pull_request_target", "head_sha", "secrets.", "download-artifact"):
            self.assertNotIn(text, data)

    def test_cli_never_prints_invalid_payload(self):
        with tempfile.NamedTemporaryFile() as file:
            file.write(b'{"action":"@bad private diagnostic"}')
            file.flush()
            result = subprocess.run(
                [sys.executable, "-I", "-B", "scripts/ci-report/publish.py"],
                cwd=ROOT, env={"GITHUB_EVENT_PATH": file.name, "GH_TOKEN": "fixture"},
                capture_output=True, timeout=5)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stderr, b"")
            self.assertNotIn(b"fixture", result.stdout)
            self.assertNotIn(b"private", result.stdout)
