"""Synthetic failure receipts stop the publisher without using secrets or network."""

import json
import subprocess
import sys
from pathlib import Path

from support import CANARY, KEY, Pipeline, publisher


MESSAGE = "AI review stopped. Manual review required."


def diagnostic(label):
    return f"{MESSAGE}\n::error::{label}\n"


class EngineFailure(Pipeline):
    def failure(self, receipt, label, *, child_exit=4):
        self.assertEqual(self.through("prepare"), 0)
        result_path = publisher.local(self.env, "result")
        calls = []

        def child(cmd, **options):
            calls.append(cmd)
            if isinstance(receipt, Exception):
                raise receipt
            raw = receipt if isinstance(receipt, bytes) else json.dumps(receipt).encode()
            return subprocess.CompletedProcess(cmd, child_exit, stdout=raw, stderr=CANARY.encode())

        self.runner = child
        outcome = self.stage("engine"), self.logs[-1]
        self.assertEqual(self.stage("engine"), 1)
        self.assertEqual(self.stage("publish"), 1)
        self.assertEqual(self.logs[-1], MESSAGE + "\n")
        self.assertEqual([route for route, _ in self.gh.posts], ["git/tags", "git/refs"])
        self.assertEqual(self.gh.comments, [])
        self.assertEqual(result_path.read_bytes(), b"")
        self.assertEqual(len(calls), 1)
        self.assertEqual(outcome, (1, diagnostic(label)))

    def test_fixed_receipts_timeout_and_process_errors(self):
        for code in ("INVALID_INPUT", "INVALID_CONFIG", "TRANSPORT_ERROR", "TIMEOUT",
                     "INVALID_RESPONSE", "INVALID_SCHEMA", "PROVIDER_ERROR", "HTTP_ERROR"):
            with self.subTest(code=code):
                self.case({"code": code}, code)
        for status in (400, 401, 402, 403, 408, 429, 502, 503):
            with self.subTest(status=status):
                self.case({"code": "HTTP_ERROR", "http_status": status}, f"HTTP_ERROR:{status}")
        self.case(subprocess.TimeoutExpired([CANARY], 45, output=KEY.encode()), "TIMEOUT")
        self.case(OSError(CANARY), "PROCESS_ERROR")

    def case(self, receipt, label, **options):
        case = EngineFailure()
        case.setUp()
        try:
            case.failure(receipt, label, **options)
        finally:
            case.doCleanups()

    def test_publisher_allows_only_fixed_response_reasons(self):
        for reason in ("HTTP_ENCODING", "ENVELOPE_JSON", "CHOICE_SHAPE",
                       "FINISH_LENGTH", "MESSAGE_REFUSAL"):
            with self.subTest(reason=reason):
                self.case({"code": "INVALID_RESPONSE", "reason": reason},
                          f"INVALID_RESPONSE:{reason}")
        for receipt in (
            {"code": "INVALID_RESPONSE", "reason": CANARY},
            {"code": "INVALID_RESPONSE", "reason": "FINISH_LENGTH\r\n::warning::synthetic"},
            {"code": "INVALID_RESPONSE", "reason": "FINISH_LENGTH%0A::warning::synthetic"},
            {"code": "INVALID_RESPONSE", "reason": ["FINISH_LENGTH"]},
            {"code": "INVALID_RESPONSE", "reason": "MESSAGE_SHAPE", CANARY: CANARY},
            {"code": "INVALID_RESPONSE", "reason": "HTTP_FRAMING", "http_status": 429},
            {"code": "HTTP_ERROR", "reason": "HTTP_ENCODING", "http_status": 429},
            {"code": "PROVIDER_ERROR", "reason": "MESSAGE_REFUSAL"},
        ):
            with self.subTest():
                self.case(receipt, "PROCESS_ERROR")

    def test_untrusted_child_output_or_status_is_never_reported(self):
        for receipt in (b"", CANARY.encode(), {"code": CANARY}, {"code": []},
                        {"code": "INVALID_CONFIG", "extra": CANARY},
                        {"code": "HTTP_ERROR", "http_status": CANARY},
                        {"code": "HTTP_ERROR", "http_status": 429.0},
                        {"code": "HTTP_ERROR", "http_status": 499},
                        {"code": "TIMEOUT", "http_status": 429}):
            with self.subTest():
                self.case(receipt, "PROCESS_ERROR")
        for status in (-9, 3, 91, 0):
            with self.subTest(status=status):
                self.case({"code": "INVALID_CONFIG"}, "PROCESS_ERROR", child_exit=status)
        self.case({"code": "INVALID_CONFIG"}, "PROCESS_ERROR", child_exit=True)

    def test_real_launcher_and_child_report_invalid_configuration_without_connection(self):
        self.assertEqual(self.through("prepare"), 0)
        env = {**self.env, "AI_REVIEW_EFFORT": "synthetic-invalid-effort", "OPENROUTER_API_KEY": KEY}
        launch = Path(publisher.__file__ or "")
        result = subprocess.run([sys.executable, "-I", "-B", str(launch), "engine"],
                                env=env, capture_output=True, timeout=10)
        self.assertEqual(result.stderr, b"")
        self.assertEqual((result.returncode, result.stdout),
                         (1, diagnostic("INVALID_CONFIG").encode()))
        self.assertEqual(publisher.local(self.env, "result").read_bytes(), b"")

    def test_invalid_prepared_input_does_not_start_child(self):
        self.assertEqual(self.through("prepare"), 0)
        publisher.local(self.env, "input").write_bytes(CANARY.encode())
        self.assertEqual(self.stage("engine"), 1)
        self.assertEqual(self.logs[-1], diagnostic("INVALID_INPUT"))
        self.assertEqual(self.engines, [])
        self.env["GITHUB_RUN_ATTEMPT"] = "2"
        self.assertEqual(self.stage("engine"), 1)
        self.assertEqual(self.logs[-1], diagnostic("INVALID_INPUT"))
        self.assertEqual(self.engines, [])
        self.env["GITHUB_RUN_ATTEMPT"] = "1"
        self.assertEqual(self.stage("publish"), 1)
        self.assertEqual(self.gh.comments, [])
