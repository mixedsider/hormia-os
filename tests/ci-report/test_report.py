import json
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/ci-report"))
import report


def mixed_results():
    # Only libtest reports ignored cases. Harness cases always pass or fail.
    statuses = ("passed", "failed", "ignored")
    return {key: statuses[i % (3 if key[0] == "rust" else 2)]
            for i, key in enumerate(report.catalog())}


class Advisory(unittest.TestCase):
    def assert_sections(self, body, results):
        catalog = report.catalog()
        expected = {}
        for status, title in (("failed", "실패"), ("ignored", "무시"), ("passed", "통과")):
            rows = [f"- `{key[1]}` {text}" for key, text in catalog.items()
                    if results.get(key) == status]
            if rows:
                expected[f"등록 시험 {title} {len(rows)}건"] = rows
        intro, *sections = body.split("<details>")
        self.assertNotIn("`", intro)
        self.assertEqual(len(sections), len(expected))
        for section in sections:
            summary, rows = section.strip().split("\n\n", 1)
            self.assertTrue(summary.startswith("<summary>") and summary.endswith("</summary>"))
            title = summary.removeprefix("<summary>").removesuffix("</summary>")
            self.assertIn(title, expected)
            self.assertTrue(rows.endswith("\n\n</details>"))
            self.assertCountEqual(rows.removesuffix("\n\n</details>").splitlines(),
                                  expected.pop(title))
        self.assertFalse(expected)

    def test_korean_baseline(self):
        path = ROOT / "tests/catalog/ci-report.json"
        self.assertTrue(path.is_file(), "Missing trusted Korean catalog")
        catalog = report.catalog()
        self.assertEqual(sum(k == "rust" for k, _ in catalog), 291)
        self.assertEqual(sum(k == "harness" for k, _ in catalog), 7)
        self.assertEqual(len(set(catalog.values())), 298)
        for description in catalog.values():
            self.assertRegex(description, "[가-힣]")
        results = {k: "passed" for k in catalog}
        body = report.advisory(results)
        self.assert_sections(body, results)
        self.assertIn("| Rust | 291 | 0 | 0 | 0 | 0 |", body)
        self.assertIn("| 하네스 | 7 | 0 | 0 | 0 | 0 |", body)
        for (_, name), description in catalog.items():
            self.assertIn(description, body)
            self.assertIn(name, body)
        self.assertLess(len(body.encode()), 50_000)

    def test_complete_mixed_report_leaves_room_for_new_cases(self):
        catalog = report.catalog()
        results = mixed_results()
        body = report.advisory(results)
        self.assertLess(len(body.encode()), 50_000)
        payload = sum(len((name + text).encode()) for (_, name), text in catalog.items())
        # Bound formatting overhead separately from the full Korean catalog.
        self.assertLess(len(body.encode()) - payload, 3_000)
        self.assert_sections(body, results)

    def test_memory_and_motivation_retain_full_names_and_korean_meaning(self):
        memory = "m06_derive_record_inherits_transitive_lineage_narrow_scope_and_earliest_expiry"
        motivation = "d12_x21_exploration_cap_backoff_and_next_review_schedule"
        results = {("rust", memory): "passed", ("rust", motivation): "failed"}
        body = report.advisory(results)
        self.assert_sections(body, results)
        self.assertIn("계보", report.catalog()["rust", memory])
        self.assertIn("탐색", report.catalog()["rust", motivation])
        self.assertIn("| Rust | 1 | 1 | 0 | 289 | 0 |", body)

    def test_ignored_unknown_and_missing_are_distinct(self):
        results = {
            ("rust", "cargo_built_binary"): "ignored",
            ("rust", "not_public"): "passed",
            ("harness", "empty"): "failed",
        }
        body = report.advisory(results)
        self.assertIn("비신뢰", body)
        self.assertIn("참고", body)
        self.assertIn("미등록", body)
        self.assertIn("미관측", body)
        self.assertIn("| Rust | 1 | 0 | 1 | 290 | 1 |", body)
        self.assertIn("| 하네스 | 0 | 1 | 0 | 6 | 0 |", body)
        self.assert_sections(body, results)
        self.assertNotIn("not_public", body)
        self.assertNotIn("전체 통과", body)
        self.assertNotIn("PASS", body)

    def test_missing_does_not_imply_success(self):
        for missing in [None, {}]:
            body = report.advisory(missing)
            self.assertIn("확인할 수 없습니다", body)
            self.assertNotIn("통과", body)

    def test_only_catalog_text_can_be_shown(self):
        body = report.advisory({("rust", "fake @reviewer [link](https://bad)"): "failed"})
        for raw in ("fake", "@", "https", "reviewer"):
            self.assertNotIn(raw, body)
        for text in ["@person", "[해당 시험](https://bad)", "검사\n두 줄", "<img>", "시험 | 내용"]:
            data = json.dumps(dict(rust={"x": text}, harness={"empty": "정상 시험"})).encode()
            with self.subTest(text=text), self.assertRaises(ValueError):
                report.read_catalog(data)
