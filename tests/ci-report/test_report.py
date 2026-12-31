import json
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/ci-report"))
import report


class Advisory(unittest.TestCase):
    def test_korean_baseline(self):
        path = ROOT / "tests/catalog/ci-report.json"
        self.assertTrue(path.is_file(), "Missing trusted Korean catalog")
        catalog = report.catalog()
        self.assertEqual(sum(k == "rust" for k, _ in catalog), 248)
        self.assertEqual(sum(k == "harness" for k, _ in catalog), 7)
        self.assertEqual(len(set(catalog.values())), 255)
        for description in catalog.values():
            self.assertRegex(description, "[가-힣]")
        body = report.advisory({k: "passed" for k in catalog})
        self.assertIn("| Rust | 248 | 0 | 0 | 0 | 0 |", body)
        self.assertIn("| 하네스 | 7 | 0 | 0 | 0 | 0 |", body)
        for (_, name), description in catalog.items():
            self.assertIn(description, body)
            self.assertIn(name, body)
        self.assertLess(len(body.encode()), 50_000)

    def test_memory_and_motivation_retain_full_names_and_korean_meaning(self):
        memory = "m06_derive_record_inherits_transitive_lineage_narrow_scope_and_earliest_expiry"
        motivation = "d12_x21_exploration_cap_backoff_and_next_review_schedule"
        body = report.advisory({("rust", memory): "passed", ("rust", motivation): "failed"})
        self.assertIn(f"| 통과 | `{memory}` |", body)
        self.assertIn(f"| 실패 | `{motivation}` |", body)
        self.assertIn("계보", report.catalog()["rust", memory])
        self.assertIn("탐색", report.catalog()["rust", motivation])
        self.assertIn("| Rust | 1 | 1 | 0 | 246 | 0 |", body)

    def test_ignored_unknown_and_missing_are_distinct(self):
        body = report.advisory({
            ("rust", "cargo_built_binary"): "ignored",
            ("rust", "not_public"): "passed",
            ("harness", "empty"): "failed",
        })
        self.assertIn("비신뢰", body)
        self.assertIn("참고", body)
        self.assertIn("미등록", body)
        self.assertIn("미관측", body)
        self.assertIn("| Rust | 1 | 0 | 1 | 247 | 1 |", body)
        self.assertIn("| 하네스 | 0 | 1 | 0 | 6 | 0 |", body)
        self.assertIn("무시 | `cargo_built_binary`", body)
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
