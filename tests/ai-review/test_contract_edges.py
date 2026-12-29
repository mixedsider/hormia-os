"""Public contract checks for the standalone CLI and provider envelope."""

import json
import subprocess
import sys

from support import ARGS, ROOT, ReviewCase, assembly, completion, finding


class ContractEdgeTests(ReviewCase):
    def test_cli_emits_utf8_even_with_ascii_stdout_default(self):
        proc = subprocess.run(
            [sys.executable, "-B", str(ROOT / "scripts/ai-review/review.py"), *ARGS],
            input=b"", capture_output=True, check=False,
            env={"PYTHONIOENCODING": "ascii", "AI_REVIEW_ENABLED": "false"},
        )
        self.assertEqual(proc.returncode, 3)
        self.assertEqual(proc.stderr, b"")
        self.assertIn("비활성화", json.loads(proc.stdout.decode("utf-8"))["comment"])

    def test_preserve_optional_p2_without_classifying_it_as_required(self):
        advisory = finding(severity="P2")
        code, result, transport = self.invoke(assembly(), completion([advisory]))
        transport.request.assert_called_once()
        self.assertEqual((code, result["status"], result["code"]), (0, "PASS", "P2_ONLY"))
        self.assertIn("중요 결함 없음 (PASS)", result["comment"])
        self.assertIn("참고", result["comment"])
        self.assertEqual(result["findings"], [advisory])

    def test_normalized_stop_accepts_provider_case_and_optional_native_reason(self):
        for reason in ("STOP", "END_TURN", None):
            with self.subTest(reason=reason):
                reply = completion([])
                reply["choices"][0]["native_finish_reason"] = reason
                code, result, transport = self.invoke(assembly(), reply)
                transport.request.assert_called_once()
                self.assertEqual((code, result["status"]), (0, "PASS"))
