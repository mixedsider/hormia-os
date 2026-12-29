import json
from types import SimpleNamespace
from unittest.mock import patch

from support import (BASE, CANARY, FILENAME, HEAD, LEFT, MERGE, NEW, OLD, PATCH, RIGHT,
                     Pipeline, Service, entry)

import snapshot
from review_input import assemble
from review_protocol import encode


class Snapshot(Pipeline):
    def test_local_exclusion_sink_distinguishes_policy_and_budget_without_serializing(self):
        rows, after = [], {}
        for i, (name, mode, text) in enumerate((
            ("docs/check.md", "100644", "safe"),
            (".github/workflows/check.yml", "100644", "safe"),
            ("scripts/check-docs/README.md", "100644", "safe"),
            ("scripts/check-docs/check.py", "100644", "password = " + CANARY),
            ("tests/docs-quality/test_docs.py", "100644", "https://example.invalid/reference"),
            ("src/link.rs", "120000", "safe"),
            ("docs/missing.md", "100644", None),
            ("docs/extra.md", "100644", "irrelevant"),
        ), 1):
            oid = str(i) * 40
            after[name] = (mode, oid)
            rows.append(dict(filename=name, status="added", sha=oid, additions=1, deletions=0,
                             changes=1, patch=None if text is None else "@@ -0,0 +1 @@\n+" + text))
        review = SimpleNamespace(base=BASE, head=HEAD, changed=len(rows), additions=len(rows), deletions=0)
        expected = dict(base_sha=BASE, head_sha=HEAD, base_docs=[], coverage={
            "complete": False, "total_files": len(rows),
        }, files=[dict(path="docs/check.md", status="added", kind="text", patch=rows[0]["patch"],
                       additions=1, deletions=0)])
        reasons = []
        with (patch.object(snapshot, "comparison", return_value=(rows, {}, after)),
              patch.object(snapshot, "MAX_INPUT", len(encode(expected)))):
            captured = snapshot.build(None, review, on_excluded=reasons.append)
            self.assertEqual(captured, expected)
            self.assertEqual(snapshot.build(None, review), expected)
        self.assertEqual(reasons, ["PATH_POLICY", "PATH_POLICY", "TEXT_POLICY", "TEXT_POLICY",
                                   "UNSUPPORTED_CHANGE", "PATCH_MISSING", "SNAPSHOT_TOO_LARGE"])
        assembled = assemble(encode(captured), HEAD, BASE)
        self.assertEqual(assembled.right, {"docs/check.md": {1}})
        self.assertFalse(assembled.complete)
        self.assertEqual(assembled.total, len(rows))

    def test_exclusion_sink_stays_empty_when_comparison_totals_disagree(self):
        row = dict(filename=FILENAME, status="modified", sha=NEW, additions=1,
                   deletions=1, changes=2, patch=None)
        review = SimpleNamespace(base=BASE, head=HEAD, changed=1, additions=0, deletions=1)
        before, after = {FILENAME: ("100644", OLD)}, {FILENAME: ("100644", NEW)}
        reasons = []
        with (patch.object(snapshot, "comparison", return_value=([row], before, after)),
              self.assertRaises(ValueError)):
            snapshot.build(None, review, on_excluded=reasons.append)
        self.assertEqual(reasons, [])

    def test_merge_base_and_head_trees_not_tip_or_mutable_pull_files(self):
        self.assertEqual(self.through("engine"), 0)
        reads = [(path, query) for method, path, query in self.gh.calls if method == "GET"]
        self.assertIn((f"compare/{BASE}...{HEAD}", {}), reads)
        self.assertIn(("git/commits/" + MERGE, {}), reads)
        self.assertIn(("git/commits/" + HEAD, {}), reads)
        for tree in (LEFT, RIGHT):
            self.assertIn(("git/trees/" + tree, {"recursive": ["1"]}), reads)
        self.assertNotIn(("pulls/71/files", {}), reads)

    def test_cap_truncation_and_count_disagreements_stop(self):
        for key, changes in (
            ("pr", {"changed_files": 300}), ("pr", {"changed_files": 2}),
            ("pr", {"deletions": 0}), ("pr", {"additions": True}),
            ("compare", {"base_commit": {"sha": MERGE}}), ("compare", {"total_commits": 250}),
            ("compare", {"commits": [{"sha": BASE}]}), ("compare", {"files": []}),
            ("compare", {"ahead_by": 2}), ("compare", {"status": "behind"}),
            ("before", {"truncated": True}), ("after", {"truncated": 0}),
            ("after", {"sha": LEFT}), ("after", {"tree": [entry(FILENAME, OLD)]}),
            ("after", {"tree": [entry(FILENAME, NEW)] * 2}),
            ("after", {"tree": [entry(FILENAME, NEW), entry("docs/unreported.md", OLD)]}),
            ("after", {"tree": [entry(FILENAME, NEW, kind="commit")]}),
        ):
            with self.subTest(key=key, changes=changes):
                self.gh = Service()
                getattr(self.gh, key).update(changes)
                self.expect_stop()
                self.assertEqual(self.engines, [])

    def test_nonregular_modes_malformed_and_unsafe_patches_are_never_pass(self):
        for mode, kind, patch in (
            ("100755", "blob", PATCH), ("120000", "blob", PATCH),
            ("160000", "commit", PATCH), ("100644", "blob", None),
            ("100644", "blob", PATCH + "\n+unaccounted"),
            ("100644", "blob", "@@ -1 +1,2 @@\n-a\n+b"),
            ("100644", "blob", PATCH.replace("new", "password = " + CANARY)),
            ("100644", "blob", PATCH + "a" * 17000),
        ):
            with self.subTest(mode=mode, length=len(patch or "")):
                case = Pipeline()
                case.setUp()
                try:
                    case.gh.after["tree"][0].update(mode=mode, type=kind)
                    case.gh.compare["files"][0]["patch"] = patch
                    self.assertEqual(case.through(), 0)
                    self.assertEqual(case.models, [])
                    self.assertEqual(case.engines[0][1]["files"], [])
                    self.assertFalse(case.engines[0][1]["coverage"]["complete"])
                    self.assertNotIn("PASS", case.gh.comments[0]["body"])
                finally:
                    case.doCleanups()

    def test_mixed_partial_preserves_safe_finding_and_skips_unsafe_files(self):
        extra = [("docs/spec.md", "100644", "blob"), ("src/link.rs", "120000", "blob"),
                 ("src/password.rs", "100644", "blob")]
        for i, (name, mode, kind) in enumerate(extra, 5):
            blob = str(i) * 40
            self.gh.after["tree"].append(entry(name, blob, mode, kind))
            self.gh.compare["files"].append({
                "filename": name, "status": "added", "sha": blob, "changes": 1, "additions": 1,
                "deletions": 0, "patch": "@@ -0,0 +1 @@\n+" + ("word" if i == 5 else CANARY),
            })
        self.gh.pr.update(changed_files=4, additions=4)
        self.findings = [{"category": "crash", "severity": "P1", "remediation": "handle_error",
                          "path": "docs/spec.md", "line": 1}]
        self.assertEqual(self.through(), 0)
        self.assertEqual(self.engines[0][1]["coverage"], {"complete": False, "total_files": 4})
        self.assertNotIn(CANARY, json.dumps(self.engines))
        self.assertNotIn(CANARY, json.dumps(self.models))
        self.assertNotIn("PASS", self.gh.comments[0]["body"])
        self.assertIn("docs/spec.md:1", self.gh.comments[0]["body"])

    def test_recheck_after_reading_immutable_trees(self):
        def move(gh, method, path):
            if path == "git/trees/" + RIGHT:
                gh.pr["head"]["sha"] = BASE
        self.gh.hook = move
        self.expect_stop()
        self.assertEqual(self.engines, [])
