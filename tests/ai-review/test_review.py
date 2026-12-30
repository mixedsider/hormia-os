"""Behavior observed by the caller, including the original RED/GREEN tracer."""

import json
import subprocess
import sys

from support import (
    ARGS, BASE, CANARY, ENV, HEAD, MARKER, ROOT, ReviewCase, assembly, completion, finding,
)


class ReviewTests(ReviewCase):
    def test_p1_on_right_addition(self):
        exit_code, result, connection = self.invoke(assembly(), completion([finding()]))
        self.assertEqual(result["status"], "FINDINGS")
        self.assertEqual(exit_code, 1)
        self.assertEqual(result["findings"], [finding()])
        self.assertEqual(result["reviewed_sha"], HEAD)
        self.assertIn("src/lib.rs:2", result["comment"])
        self.assertIn("P1", result["comment"])
        self.assertIn("실패", result["comment"])
        connection.request.assert_called_once()

    def test_real_entrypoint_in_disabled_and_invalid_modes(self):
        for args, code, status in ((ARGS, 3, "SKIPPED"), (["--help", CANARY], 4, "ERROR")):
            with self.subTest(status=status):
                process = subprocess.run(
                    [sys.executable, "-B", "scripts/ai-review/review.py", *args],
                    cwd=ROOT, env={}, input=b"", capture_output=True, timeout=5,
                )
                self.assertEqual(process.returncode, code)
                self.assertEqual(process.stderr, b"")
                self.assertEqual(len(process.stdout.splitlines()), 1)
                self.assertNotIn(CANARY.encode(), process.stdout)
                self.assertEqual(json.loads(process.stdout)["status"], status)

    def test_pass_for_empty_valid_complete_review(self):
        code, result, connection = self.invoke(assembly(), completion([]))
        connection.request.assert_called_once()
        self.assertEqual((code, result["status"], result["code"]), (0, "PASS", "NO_FINDINGS"))
        self.assertEqual(result["coverage"], {
            "complete": True, "total_files": 1, "reviewed_files": 1,
        })
        self.assertEqual(result["findings"], [])
        self.assertIn("독립", result["comment"])

    def test_priorities_deduplication_and_fixed_remedies(self):
        critical = finding(severity="P0", category="data_loss", remediation="preserve_original")
        optional = finding(severity="P2", category="resource_limit", remediation="bound_work")
        items = [optional, finding(), dict(critical, severity="P2"), finding(), critical]
        code, result, _ = self.invoke(assembly(), completion(items))
        self.assertEqual(code, 1)
        self.assertEqual(result["findings"], [critical, finding(), optional])
        self.assertEqual(result["comment"].count("P0"), 1)
        self.assertIn("원본을 보존", result["comment"])
        self.assertIn("시간을 제한", result["comment"])
        data = assembly()
        data["coverage"]["complete"] = False
        code, result, _ = self.invoke(data, completion([optional]))
        self.assertEqual((code, result["status"]), (2, "PARTIAL"))
        self.assertEqual(result["findings"], [optional])
        self.assertNotIn("(PASS)", result["comment"])

    def test_sensitive_locations_never_cross_the_public_boundary(self):
        data = assembly()
        data["files"].append(dict(data["files"][0], path="src/main.rs"))
        data["coverage"]["total_files"] = 2
        private = finding(severity="P0", category="security", remediation="private_review")
        public = finding(path="src/main.rs")
        items = [private, dict(private, category="privacy"), finding(), public]
        code, result, _ = self.invoke(data, completion(items))
        self.assertEqual(code, 1)
        self.assertEqual(result["findings"], [{"category": "private_review"}, public])
        self.assertIn("사람이 비공개로 검토", result["comment"])
        self.assertIn("src/main.rs:2", result["comment"])
        for text in ("src/lib.rs", "security", "privacy", "P0"):
            self.assertNotIn(text, json.dumps(result))
        code, result, _ = self.invoke(assembly(), completion([private]))
        self.assertEqual((code, result["status"]), (1, "FINDINGS"))
        self.assertNotIn("path", json.dumps(result))
        self.assertNotIn("line", json.dumps(result))
        self.assertNotIn(":2", result["comment"])
        for change in ({"line": 1}, {"path": "src/other.rs"}, {"remediation": "handle_error"}):
            with self.subTest(change=change):
                self.rejected(completion([dict(private, **change)]))

    def test_malformed_item_invalidates_entire_review(self):
        mutations = [
            {"severity": "P3"}, {"severity": "nit"}, {"category": "style"},
            {"category": "nitpick"}, {"remediation": "preserve_original"},
            {"explanation": CANARY}, {"reasoning": MARKER}, {"category": []},
            {"remediation": "https://example.invalid"}, {"severity": "@someone"},
            {"path": "src/lib.rs\nAgent: somebody"}, {"path": "../src/lib.rs"},
            {"path": "src/`@name`.rs"}, {"path": "src/unseen.rs"}, {"path": {}},
            {"line": True}, {"line": 2.0}, {"line": "2"}, {"line": 0}, {"line": -1},
            {"line": 1}, {"line": 3}, {"line": 999999}, {"line": None},
        ]
        for mutation in mutations:
            with self.subTest(change=mutation):
                self.rejected(completion([finding(), finding(**mutation)]))
        for bad in (None, 42, CANARY, {}, {"severity": "P0"}):
            with self.subTest(bad=bad):
                self.rejected(completion([bad]))

    def test_cap_before_deduplication(self):
        self.rejected(completion([finding()] * 6))
        self.rejected(completion([finding()] * 2), env={**ENV, "AI_REVIEW_MAX_FINDINGS": "1"})

    def test_strict_content_json_even_when_an_empty_result_is_present(self):
        valid = json.dumps({"reviewed_sha": HEAD, "findings": []})
        invalid = [
            "", "null", "{}", "[]", valid + " " + CANARY, "```json\n" + valid + "\n```",
            valid.replace(HEAD, BASE), valid.replace(HEAD, HEAD[:7]),
            valid.replace(HEAD, HEAD.upper()), valid.replace(HEAD, "@someone"),
            valid.replace("[]", "null"), valid.replace("[]", "{}"),
            valid.replace("[]", "NaN"), valid.replace("[]", "Infinity"),
            valid.replace("[]", "1e999"), valid[:-1] + ', "code":"PASS"}',
            valid.replace("{", '{"findings":[{}],'), valid.replace("{", '{"reviewed_sha":0,'),
            valid.replace("[]", '[{"line":1,"line":2}]'), valid[:-1],
            "[" * 3000 + "]" * 3000,
        ]
        for i, content in enumerate(invalid):
            with self.subTest(case=i):
                reply = completion([])
                reply["choices"][0]["message"]["content"] = content
                self.rejected(reply)

    def test_korean_summary_and_finding_message_are_rendered_in_comment(self):
        summary = "변경된 호출 경로를 검토했습니다. 실패 처리 누락이 1건 확인되었습니다."
        detail = "새 함수 호출 실패 시 예외가 전파됩니다. 오류 분기를 추가하세요."
        item = finding(message=detail)
        code, result, _ = self.invoke(assembly(), completion([item], summary=summary))
        self.assertEqual((code, result["status"], result["summary"]), (1, "FINDINGS", summary))
        self.assertEqual(result["findings"], [item])
        self.assertIn("검토 범위: 1/1개 파일", result["comment"])
        self.assertIn("### 리뷰 요약\n" + summary, result["comment"])
        self.assertIn("### 발견 사항\n- P1 `src/lib.rs:2` " + detail, result["comment"])

        pass_summary = "변경된 파일 1개를 검토했으며 중요 결함은 발견되지 않았습니다."
        code, result, _ = self.invoke(assembly(), completion([], summary=pass_summary))
        self.assertEqual((code, result["status"], result["summary"]), (0, "PASS", pass_summary))
        self.assertIn("### 리뷰 요약\n" + pass_summary, result["comment"])
        self.assertNotIn("### 발견 사항", result["comment"])

    def test_unsafe_prose_in_summary_or_message_is_rejected(self):
        bad_texts = [
            "", "   ", "가" * 401, "줄바꿈\n포함", "멘션 @someone",
            "링크 https://example.invalid", "태그 <script>", "주석 <!-- x -->",
            "코드 ```python", "마크다운 [x](y)", "이미지 ![x](y)",
            "비밀 password = sample", "경로 /etc/passwd", "비디 \u202e숨김",
        ]
        for text in bad_texts:
            with self.subTest(field="summary", text=text[:20]):
                self.rejected(completion([], summary=text))
        for text in bad_texts + ["가" * 301]:
            with self.subTest(field="message", text=text[:20]):
                self.rejected(completion([finding(message=text)]))

    def test_private_review_clears_summary_and_message(self):
        private = finding(severity="P0", category="security", remediation="private_review",
                          message="민감한 경로 설명")
        code, result, _ = self.invoke(
            assembly(), completion([private], summary="민감한 문제가 발견되었습니다.")
        )
        self.assertEqual((code, result["status"], result["summary"]), (1, "FINDINGS", ""))
        self.assertEqual(result["findings"], [{"category": "private_review"}])
        self.assertNotIn("민감한 경로 설명", result["comment"])
        self.assertNotIn("민감한 문제가 발견되었습니다", result["comment"])
        self.assertNotIn("### 리뷰 요약", result["comment"])
        self.assertIn("사람이 비공개로 검토", result["comment"])
