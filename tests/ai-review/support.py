"""Offline end-to-end tests through the CLI and the HTTP boundary."""

import http.client
import io
import json
import socket
import ssl
import sys
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/ai-review"))
import review


HEAD = "a" * 40
BASE = "b" * 40
ARGS = ["--input", "-", "--head-sha", HEAD, "--base-sha", BASE]
ENV = {"AI_REVIEW_ENABLED": "true", "OPENROUTER_API_KEY": "synthetic-review-key"}
CANARY = "PRIVATE_FIXTURE_CANARY"
MARKER = "<!-- hormia-ai-review-v1 -->"


def assembly():
    return {
        "head_sha": HEAD,
        "base_sha": BASE,
        "coverage": {"complete": True, "total_files": 1},
        "files": [{
            "path": "src/lib.rs",
            "status": "modified",
            "kind": "text",
            "additions": 1,
            "deletions": 1,
            "patch": "@@ -1,2 +1,2 @@\n fn run() {\n-    old();\n+    new();",
        }],
        "base_docs": [],
    }


def finding(**changes):
    return {
        "severity": "P1", "category": "crash", "remediation": "handle_error",
        "path": "src/lib.rs", "line": 2, **changes,
    }


def completion(findings, summary=None):
    payload = {"reviewed_sha": HEAD, "findings": findings}
    if summary is not None:
        payload["summary"] = summary
    content = json.dumps(payload, ensure_ascii=False)
    return {"choices": [{
        "finish_reason": "stop",
        "message": {"role": "assistant", "content": content},
    }]}


def encoded(obj):
    return obj if isinstance(obj, bytes) else json.dumps(obj).encode()


def request_json(connection):
    connection.request.assert_called_once()
    return json.loads(connection.request.call_args.kwargs["body"])


class ReviewCase(unittest.TestCase):
    def invoke(self, data, reply, *, args=ARGS, env=ENV, status=200, headers=None, failure=None):
        source = io.BytesIO(encoded(data))
        out, err = io.StringIO(), io.StringIO()
        with (
            patch.object(socket, "create_connection", side_effect=AssertionError) as network,
            patch.object(ssl.SSLContext, "load_default_certs"),
            patch.object(http.client, "HTTPSConnection") as https,
        ):
            connection = https.return_value
            response = connection.getresponse.return_value
            body = encoded(reply)
            response.status = status
            if headers is None:
                headers = {"Content-Type": "application/json", "Content-Length": str(len(body))}
            response.getheader.side_effect = headers.get
            response.read.return_value = body
            if failure:
                stage, exception = failure
                getattr(response if stage == "read" else connection, stage).side_effect = exception
            with redirect_stdout(out), redirect_stderr(err):
                exit_code = review.main(args, env, source)
            network.assert_not_called()
            self.assertLessEqual(https.call_count, 1)
            self.assertLessEqual(connection.request.call_count, 1)
            if https.called:
                connection.close.assert_called_once_with()
            self.https = https
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(len(out.getvalue().splitlines()), 1)
        self.assertNotIn(ENV["OPENROUTER_API_KEY"], out.getvalue())
        self.assertNotIn(CANARY, out.getvalue())
        result = json.loads(out.getvalue())
        self.assertEqual(set(result), {
            "status", "code", "reviewed_sha", "summary", "coverage", "findings", "comment",
        })
        if result["reviewed_sha"] is not None:
            comment = result["comment"]
            self.assertEqual(comment.splitlines()[:3], [
                MARKER, "Agent: hormia-ai-review", "Reviewed-SHA: " + HEAD,
            ])
            self.assertEqual(comment.count(MARKER), 1)
            self.assertNotIn("@", comment)
            self.assertNotIn("://", comment)
        return exit_code, result, connection

    def no_post(self, data, code, exit_code=4, **kwargs):
        actual, result, connection = self.invoke(data, completion([]), **kwargs)
        self.assertEqual(self.https.call_count, 0)
        self.assertEqual(connection.request.call_count, 0)
        self.assertEqual(actual, exit_code)
        self.assertEqual(result["status"], {2: "PARTIAL", 3: "SKIPPED", 4: "ERROR"}[exit_code])
        self.assertEqual(result["code"], code)
        self.assertFalse(result["coverage"]["complete"])
        self.assertEqual(result["coverage"]["reviewed_files"], 0)
        self.assertEqual(result["findings"], [])
        return result

    def rejected(self, reply, code="INVALID_RESPONSE", *, data=None, **kwargs):
        exit_code, result, connection = self.invoke(
            assembly() if data is None else data, reply, **kwargs
        )
        connection.request.assert_called_once()
        self.assertEqual((exit_code, result["status"], result["code"]), (4, "ERROR", code))
        self.assertEqual(result["findings"], [])
        self.assertFalse(result["coverage"]["complete"])
        self.assertEqual(result["coverage"]["reviewed_files"], 0)
        self.assertNotIn("src/lib.rs", result["comment"])
        return connection
