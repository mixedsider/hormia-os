import json
from support import (BASE, CANARY, FILENAME, HEAD, LEFT, MERGE, NEW, OLD, PATCH, RIGHT,
                     Pipeline, Service, entry)


class Snapshot(Pipeline):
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
