"""Synthetic Actions runner, GitHub REST and model boundaries. Never use real credentials."""

import base64
import copy
import http.client
import io
import json
import socket
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import Mock, patch
from urllib.parse import parse_qs, urlsplit

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/ai-review-actions"))
sys.path.insert(0, str(ROOT / "scripts/ai-review"))
import publisher
import review
from openrouter import _read_response

REPO = "mixedsider/hormia-os"
RID = 1514833805
BASE, HEAD, MERGE, TAG = (c * 40 for c in "bacd")
OLD, NEW, LEFT, RIGHT = (c * 40 for c in "1234")
DISPATCH = ".github/workflows/ai-review-dispatch.yml"
NAME = "AI review dispatch"
KEY = "synthetic-model-key"
BOT = {"id": 41898282, "type": "Bot", "login": "github-actions[bot]"}
USER = {"id": 12, "type": "User", "login": "contributor"}
MARKER = "<!-- hormia-ai-review-v1 -->"
WHEN = "2026-01-02T00:00:00Z"
NOW = "2026-01-02T00:00:03Z"
LABEL = {"name": "ai-reviewed"}
REF = f"tags/hormia-ai-review-reservations/{RID}/71"
FILENAME = "src/lib.rs"
PATCH = "@@ -1 +1 @@\n-old();\n+new();"
CANARY = "UNTRUSTED_FIXTURE_VALUE"


def repo():
    return {"id": RID, "full_name": REPO, "private": False, "default_branch": "main",
            "visibility": "public", "fork": False}


def entry(path, sha, mode="100644", kind="blob"):
    return {"path": path, "sha": sha, "mode": mode, "type": kind}


def history(event, **fields):
    return {"id": 81, "event": event, "actor": USER, "created_at": WHEN, **fields}


class Service:
    def __init__(self):
        self.workflow = {"id": 32, "name": NAME, "path": DISPATCH, "state": "active"}
        self.run = {
            "id": 44, "workflow_id": 32, "name": NAME, "path": DISPATCH,
            "event": "pull_request", "status": "completed", "conclusion": "success",
            "run_attempt": 1, "repository": repo(), "head_repository": repo(),
            "head_branch": "feature/70-check", "head_sha": HEAD, "pull_requests": [],
            "created_at": NOW,
        }
        self.event = copy.deepcopy({"action": "completed", "repository": repo(),
                                    "workflow": self.workflow, "workflow_run": self.run})
        self.job = {
            "id": 55, "run_id": 44, "run_attempt": 1, "head_sha": HEAD,
            "name": f"hormia-ai-review 71 opened {BASE}", "labels": ["ubuntu-24.04"],
            "status": "completed", "conclusion": "success", "workflow_name": NAME,
            "head_branch": self.run["head_branch"],
            "steps": [{"name": name, "number": i, "status": "completed", "conclusion": "success"}
                      for i, name in enumerate(["Set up job", "Signal review", "Complete job"], 1)],
        }
        self.pr = {
            "id": 733, "number": 71, "state": "open", "draft": False, "merged": False,
            "created_at": WHEN, "comments": 0, "labels": [], "user": USER,
            "head": {"repo": repo(), "ref": self.run["head_branch"], "sha": HEAD},
            "base": {"repo": repo(), "ref": "main", "sha": BASE},
            "body": "Closes #70\nAgent: author\n" + CANARY, "title": CANARY,
            "changed_files": 1, "additions": 1, "deletions": 1,
        }
        self.compare = {
            "status": "diverged", "ahead_by": 1, "behind_by": 1, "total_commits": 1,
            "commits": [{"sha": HEAD}], "base_commit": {"sha": BASE},
            "merge_base_commit": {"sha": MERGE},
            "files": [{"filename": FILENAME, "status": "modified", "sha": NEW,
                       "additions": 1, "deletions": 1, "changes": 2, "patch": PATCH}],
        }
        self.before = {"sha": LEFT, "truncated": False, "tree": [entry(FILENAME, OLD)]}
        self.after = {"sha": RIGHT, "truncated": False, "tree": [entry(FILENAME, NEW)]}
        self.comments, self.timeline, self.pulls = [], [], [copy.deepcopy(self.pr)]
        self.contents = {}
        self.routes = {
            "": repo(),
            "actions/workflows/ai-review-dispatch.yml": self.workflow,
            "actions/runs/44": self.run,
            "actions/runs/44/attempts/1/jobs": {"total_count": 1, "jobs": [self.job]},
            "git/ref/heads/main": {"ref": "refs/heads/main", "object": {"sha": BASE, "type": "commit"}},
            f"commits/{HEAD}/pulls": self.pulls,
            "pulls/71": self.pr,
            "issues/71/comments": self.comments, "issues/71/timeline": self.timeline,
            f"compare/{BASE}...{HEAD}": self.compare,
            f"git/commits/{MERGE}": {"sha": MERGE, "tree": {"sha": LEFT}},
            f"git/commits/{HEAD}": {"sha": HEAD, "tree": {"sha": RIGHT}},
            f"git/trees/{LEFT}": self.before, f"git/trees/{RIGHT}": self.after,
        }
        self.calls, self.posts, self.tags = [], [], {}
        self.ref = None
        self.actor = BOT
        self.hook = lambda *args: None

    def ready(self):
        self.pr["created_at"] = "2026-01-01T00:00:00Z"
        self.pulls[0]["created_at"] = self.pr["created_at"]
        self.job["name"] = f"hormia-ai-review 71 ready_for_review {BASE}"
        self.timeline.append(history("ready_for_review"))

    def comment(self, user, body):
        item = {"id": 100 + len(self.comments), "user": user, "body": body}
        self.comments.append(item)
        self.pr["comments"] += 1
        return item

    def handle(self, method, path, query, data):
        if method == "POST":
            self.posts.append((path, data))
            if path == "git/tags":
                obj = {**data, "sha": TAG, "object": {"sha": data["object"], "type": data["type"]}}
                self.tags.setdefault(TAG, obj)
                return 201, obj
            if path == "git/refs":
                if self.ref is not None:
                    return 422, {}
                self.ref = {"ref": data["ref"], "object": {"type": "tag", "sha": data["sha"]}}
                return 201, self.ref
            if path == "issues/71/comments":
                return 201, self.comment(BOT, data["body"])
            if path == "issues/71/labels" and data == {"labels": ["ai-reviewed"]}:
                self.pr["labels"].append(LABEL)
                self.timeline.append(history("labeled", actor=self.actor, label=LABEL,
                                             id=991, created_at=NOW))
                return 200, self.pr["labels"]
        if method == "PATCH" and path.startswith("issues/comments/"):
            item, = [comment for comment in self.comments if path == f'issues/comments/{comment["id"]}']
            item["body"] = data["body"]
            return 200, item
        if method != "GET":
            raise AssertionError("unexpected write")
        if path == "git/ref/" + REF:
            return (200, self.ref) if self.ref else (404, {})
        if path == "git/tags/" + TAG:
            return 200, self.tags[TAG]
        if path == "contents/" + DISPATCH:
            ref = query["ref"][0]
            raw = self.contents.get(ref, (ROOT / DISPATCH).read_bytes())
            return 200, {"path": DISPATCH, "type": "file", "encoding": "base64", "size": len(raw),
                         "content": base64.encodebytes(raw).decode()}
        obj = self.routes[path]
        if isinstance(obj, list):
            start = 100 * (int(query["page"][0]) - 1)
            assert query["per_page"] == ["100"]
            obj = obj[start:start + 100]
        if path.startswith("git/trees/"):
            assert query == {"recursive": ["1"]}
        return 200, obj

    def request(self, method, target, body=None, headers=None):
        assert headers["Authorization"] == "Bearer synthetic-github"
        url = urlsplit(target)
        assert target.startswith("/repos/" + REPO) and not url.netloc
        path = url.path.removeprefix("/repos/" + REPO).lstrip("/")
        query = parse_qs(url.query)
        self.calls.append((method, path, query))
        status, obj = self.handle(method, path, query, json.loads(body) if body else None)
        self.status = status
        self.obj = copy.deepcopy(obj)
        self.headers = {"Content-Type": "application/json; charset=utf-8"}
        self.hook(self, method, path)
        self.raw = json.dumps(self.obj).encode()
        self.headers.setdefault("Content-Length", str(len(self.raw)))

    def getresponse(self):
        return self

    def getheader(self, name, default=None):
        return self.headers.get(name, default)

    def read(self, size):
        return self.raw[:size]

    def close(self):
        pass


class Pipeline(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.temp = Path(tmp.name)
        self.gh = Service()
        self.env = {
            "GITHUB_EVENT_NAME": "workflow_run", "GITHUB_EVENT_PATH": str(self.temp / "event"),
            "GITHUB_REPOSITORY": REPO, "GITHUB_REPOSITORY_ID": str(RID),
            "GITHUB_REF": "refs/heads/main", "GITHUB_SHA": BASE, "GITHUB_WORKFLOW_SHA": BASE,
            "GITHUB_WORKFLOW_REF": REPO + "/.github/workflows/ai-review.yml@refs/heads/main",
            "GITHUB_RUN_ID": "999", "GITHUB_RUN_ATTEMPT": "1", "RUNNER_TEMP": tmp.name,
            "GITHUB_OUTPUT": str(self.temp / "output"), "AI_REVIEW_ENABLED": "true",
            "AI_REVIEW_EFFORT": "medium", "AI_REVIEW_MAX_FINDINGS": "5", "AI_REVIEW_MODEL": "",
            "AI_REVIEW_OTHER": CANARY, "UNRELATED": CANARY,
        }
        self.engines, self.models, self.logs = [], [], []
        self.findings = []
        self.summary = None
        self.reply = lambda result: result
        self.runner = self.child
        network = patch.object(socket, "create_connection", side_effect=AssertionError("offline"))
        self.addCleanup(network.stop)
        self.network = network.start()
        self.addCleanup(self.network.assert_not_called)

    def model(self, config, body, metrics):
        self.models.append(json.loads(body))
        answer = {"reviewed_sha": HEAD, "findings": self.findings}
        if self.summary is not None:
            answer["summary"] = self.summary
        raw = json.dumps({"choices": [{"finish_reason": "stop", "message": {
            "role": "assistant", "content": json.dumps(answer, ensure_ascii=False),
        }}]}).encode()
        headers = {"Content-Type": "application/json", "Content-Length": str(len(raw))}
        response = Mock(status=200, getheader=Mock(side_effect=headers.get), read=Mock(return_value=raw))
        return _read_response(response, metrics)

    def child(self, cmd, *, input, env, timeout, **options):
        self.engines.append((cmd, json.loads(input), env, timeout, options))
        argv = cmd[cmd.index("--input"):]
        if "--diagnostic" in cmd:
            argv = cmd[cmd.index("--diagnostic"):]
        output = io.StringIO()
        with patch.object(review, "post", side_effect=self.model), redirect_stdout(output):
            code = review.main(argv, env, io.BytesIO(input))
        raw = json.dumps(self.reply(json.loads(output.getvalue()))).encode() + b"\n"
        return subprocess.CompletedProcess(cmd, code, stdout=raw, stderr=b"")

    def stage(self, stage):
        event, output = Path(self.env["GITHUB_EVENT_PATH"]), Path(self.env["GITHUB_OUTPUT"])
        event.write_text(json.dumps(self.gh.event))
        output.write_text("")
        env = self.env.copy()
        if stage == "engine":
            env["OPENROUTER_API_KEY"] = KEY
        else:
            env["GH_TOKEN"] = "synthetic-github"
        out = io.StringIO()
        with (patch.object(http.client, "HTTPSConnection", return_value=self.gh) as https,
              patch.object(subprocess, "run", side_effect=self.runner),
              redirect_stdout(out), redirect_stderr(out)):
            code = publisher.main(stage, env)
        if stage == "engine":
            https.assert_not_called()
        for request in https.call_args_list:
            self.assertEqual(request.args[0], "api.github.com")
        self.logs.append(out.getvalue())
        for value in (KEY, CANARY, "synthetic-github", PATCH, "Traceback"):
            self.assertNotIn(value, out.getvalue() + output.read_text())
        for line in output.read_text().splitlines():
            key, value = line.split("=", 1)
            self.assertIn(key, ("pr", "tag"))
            self.env[{"pr": "VERIFIED_PR", "tag": "RESERVATION_SHA"}[key]] = value
        return code

    def through(self, last="publish"):
        for stage in ("identify", "reserve", "prepare", "engine", "publish"):
            code = self.stage(stage)
            if code or stage == last:
                return code

    def expect_stop(self):
        self.assertNotEqual(self.through(), 0)
        self.assertEqual(self.models, [])
        self.assertFalse(any(route.startswith("issues/") for route, data in self.gh.posts))
