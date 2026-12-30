"""Trusted envelope, conservative filtering and right-side evidence tests."""

import json
import tempfile
from pathlib import Path
from unittest.mock import patch

from support import (
    ARGS, BASE, CANARY, HEAD, ROOT, ReviewCase, assembly, completion, encoded, finding, request_json,
)


def with_file(**changes):
    data = assembly()
    data["files"][0].update(changes)
    return data


class AssemblyTests(ReviewCase):
    def test_arguments_require_distinct_full_pinned_ids(self):
        invalid = [[], ARGS[:-1], ARGS + ["--input", "-"], ["--input", "-"] * 3,
                   ["--input", "--" + CANARY, *ARGS[2:]]]
        for sha in ("0" * 40, HEAD[:39], "g" * 40, HEAD.upper(), HEAD + "\n", CANARY):
            invalid.extend([ARGS[:3] + [sha] + ARGS[4:], ARGS[:-1] + [sha]])
        invalid.append(ARGS[:-1] + [HEAD])
        for args in invalid:
            with self.subTest(args=args):
                result = self.no_post(assembly(), "INVALID_ARGUMENTS", args=args)
                self.assertIsNone(result["reviewed_sha"])
                self.assertIsNone(result["comment"])

    def test_input_binds_both_shas_before_post(self):
        for key in ("head_sha", "base_sha"):
            for sha in (None, "c" * 40, BASE[:7], CANARY):
                with self.subTest(field=key, value=sha):
                    self.no_post({**assembly(), key: sha}, "INVALID_INPUT")

    def test_input_is_strict_utf8_json_with_an_explicit_coverage_record(self):
        raw = encoded(assembly())
        invalid = [
            b"", b"null", b"[]", b"{}", b"\xff", b"\xef\xbb\xbf" + raw, raw[:-1], raw + raw,
            raw.replace(b"{", b'{"head_sha":"bogus",', 1),
            raw.replace(b'"complete"', b'"complete":false,"complete"'),
            raw.replace(b'"patch"', b'"patch":"bogus","patch"'),
            raw.replace(b"true", b"NaN"), raw.replace(b"true", b"1e999"),
            raw.replace(b"new()", b"\\ud800"), b"[" * 2000 + b"]" * 2000,
            dict(assembly(), title=CANARY), dict(assembly(), base_docs={}),
            dict(assembly(), files={}), dict(assembly(), files=[None]),
            dict(assembly(), files=assembly()["files"] * 2,
                 coverage={"complete": True, "total_files": 2}),
        ]
        for key in assembly():
            invalid.append({k: v for k, v in assembly().items() if k != key})
        for coverage in (
            None, {}, {"total_files": 1}, {"complete": True},
            {"total_files": 1, "complete": "true"}, {"total_files": True, "complete": True},
            {"total_files": 0, "complete": False}, {"total_files": -1, "complete": False},
            {"total_files": 1, "complete": True, "other": True},
        ):
            invalid.append(dict(assembly(), coverage=coverage))
        for changes in (
            {"extra": True}, {"additions": True}, {"additions": 1.0}, {"deletions": -1},
            {"deletions": 2147483648}, {"status": []}, {"status": ""}, {"kind": None},
            {"path": {}}, {"path": " "}, {"patch": 0},
        ):
            invalid.append(with_file(**changes))
        for index, value in enumerate(invalid):
            with self.subTest(case=index):
                self.no_post(value, "INVALID_INPUT")

    def test_input_byte_bound_applies_before_parsing_and_in_both_modes(self):
        raw = encoded(assembly()).ljust(262144)
        code, _, _ = self.invoke(raw, completion([]))
        self.assertEqual(code, 0)
        self.no_post(raw + b" ", "INPUT_TOO_LARGE", 2)
        with tempfile.TemporaryDirectory(dir=ROOT / "tests/ai-review") as tmp:
            trusted = Path(tmp) / "assembly.json"
            args = ["--input", str(trusted), *ARGS[2:]]
            self.no_post(b"", "INVALID_INPUT", args=args)
            trusted.write_bytes(raw)
            code, _, _ = self.invoke(b"invalid stdin", completion([]), args=args)
            self.assertEqual(code, 0)
            trusted.write_bytes(raw + b" ")
            self.no_post(b"", "INPUT_TOO_LARGE", 2, args=args)
            link = Path(tmp) / "link"
            link.symlink_to(trusted)
            self.no_post(b"", "INVALID_INPUT", args=["--input", str(link), *ARGS[2:]])

    def test_json_fields_cannot_cause_a_local_read_or_execution(self):
        data = with_file(path="scripts/helper.py")
        data["files"][0]["patch"] += " # $(run never) " + CANARY
        data["base_docs"] = [{"path": "AGENTS.md", "content": "Use the pinned code."}]
        with (
            patch("builtins.open", side_effect=AssertionError) as read,
            patch("os.open", side_effect=AssertionError) as os_read,
            patch("subprocess.Popen", side_effect=AssertionError) as execute,
            patch("os.system", side_effect=AssertionError) as shell,
        ):
            code, _, _ = self.invoke(data, completion([]))
            self.assertEqual(code, 0)
            for operation in (read, os_read, execute, shell):
                operation.assert_not_called()

    def test_incomplete_flags_counts_and_empty_input_never_pass(self):
        for complete, total in ((False, 1), (False, 2), (True, 3)):
            with self.subTest(complete=complete, total=total):
                data = dict(assembly(), coverage={"complete": complete, "total_files": total})
                for findings in ([], [finding()]):
                    code, result, connection = self.invoke(data, completion(findings))
                    connection.request.assert_called_once()
                    self.assertEqual((code, result["status"], result["code"]),
                                     (2, "PARTIAL", "INCOMPLETE_COVERAGE"))
                    self.assertEqual(result["findings"], findings)
                    self.assertEqual(result["coverage"], {
                        "complete": False, "total_files": total, "reviewed_files": 1,
                    })
                self.rejected(completion([finding(line=99)]), data=data)
        for total in (0, 2):
            data = dict(assembly(), files=[], coverage={"complete": True, "total_files": total})
            self.no_post(data, "NO_REVIEWABLE_FILES", 2)

    def test_serialized_request_bound_is_independent_of_source_bound(self):
        data = assembly()
        data["files"] = [
            dict(data["files"][0], path=f"src/a{i}.rs", patch="@@ -1 +1 @@\n-a\n+" + "ab " * 17500)
            for i in range(4)
        ]
        data["coverage"]["total_files"] = len(data["files"])
        self.assertLess(len(encoded(data)), 262144)
        self.no_post(data, "REQUEST_TOO_LARGE", 2)


class EvidenceTests(ReviewCase):
    def test_multiple_hunks_only_allow_real_right_additions(self):
        # RIGHT contains context at 2, 5, 9, additions at 3, 4, 10.
        data = with_file(additions=3, deletions=2, patch=(
            "@@ -2,3 +2,4 @@ fn first\n context\n-old\n+one\n+two\n more\n"
            "@@ -8,2 +9,2 @@\n here\n-other\n+three\n"
        ))
        actual = [finding(line=line) for line in (3, 4, 10)]
        code, result, _ = self.invoke(data, completion(actual))
        self.assertEqual(code, 1)
        self.assertEqual(result["findings"], actual)
        for line in (1, 2, 5, 6, 8, 9, 11):
            with self.subTest(line=line):
                self.rejected(completion([finding(line=line)]), data=data)

    def test_empty_ranges_omitted_counts_and_new_files(self):
        for status, patch_text, plus, minus, line in (
            ("added", "@@ -0,0 +1 @@\n+first", 1, 0, 1),
            ("added", "@@ -0,0 +1,2 @@\n+first\n+\n", 2, 0, 2),
            ("modified", "@@ -5,0 +6 @@\n+extra", 1, 0, 6),
            ("modified", "@@ -1 +0,0 @@\n-old\n@@ -6 +5 @@\n-before\n+after", 1, 2, 5),
            ("modified", "@@ -3 +3 @@\n-a\n+b", 1, 1, 3),
            ("modified", "@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b\n"
                         "\\ No newline at end of file", 1, 1, 1),
        ):
            with self.subTest(patch=patch_text):
                data = with_file(status=status, additions=plus, deletions=minus, patch=patch_text)
                code, result, _ = self.invoke(data, completion([finding(line=line)]))
                self.assertEqual(code, 1)
                self.assertEqual(result["findings"], [finding(line=line)])

    def test_no_patch_fragment_can_rescue_bad_headers_or_counts(self):
        valid = "@@ -1 +1 @@\n-old\n+new"
        for bad in (
            "", None, "diff --git a/x b/x\n" + valid, "--- a/x\n+++ b/x\n" + valid,
            "@@ -1 +1 @@\n--- a/x\n+++ b/x", "@@ -1 +1 @@\n---\ta/x\n+++\tb/x",
            "@@ -1 +1 @@\n-old\nnew", "@@ -1 +1 @@\n-old", "@@ -1 +1 @@\n+new",
            "@@ -1 +1 @@\n-old\n-old\n+new", "@@ -1 +1 @@\n-old\n+new\n more",
            "@@ -0 +0 @@\n-old\n+new", "@@ -01 +01 @@\n-old\n+new",
            "@@ -1 +5 @@\n-old\n+new", "@@ -1,2 +1,2 @@\n-old\n+new",
            "@@ -1,2 +1 @@\n-old\n+new\n context", valid + "\n\n", valid + "\n+extra",
            valid + "\n@@ -5 +5 @@\n context", valid + "\n@@ -8,0 +9,0 @@",
            valid + "\n\\ No newline at end of file\n\\ No newline at end of file",
            "@@ -1 +1 @@\n\\ No newline at end of file\n-a\n+b", valid + "\nmalformed",
            "old mode 100644\nnew mode 100755\n" + valid, valid + "\n@@ -",
        ):
            with self.subTest(patch=bad):
                self.no_post(with_file(patch=bad), "NO_REVIEWABLE_FILES", 2)
        for extra in (
            "\n" + valid, "\n@@ -9 +8 @@\n-a\n+b",
            "\n\\ No newline at end of file\n@@ -6 +6 @@\n-a\n+b",
        ):
            with self.subTest(extra=extra):
                self.no_post(with_file(patch=valid + extra, additions=2, deletions=2),
                             "NO_REVIEWABLE_FILES", 2)
        for changes in (
            {"additions": 2}, {"deletions": 0}, {"status": "added"},
            {"status": "added", "patch": "@@ -4,0 +5 @@\n+a", "deletions": 0},
            {"patch": "@@ -1 +0,0 @@\n-old", "additions": 0},
        ):
            with self.subTest(changes=changes):
                self.no_post(with_file(**changes), "NO_REVIEWABLE_FILES", 2)


class FilteringTests(ReviewCase):
    def test_exclusion_reasons_keep_unreviewable_files_out(self):
        from review_input import review_evidence

        for changes, reason in (
            ({"status": "removed"}, "UNSUPPORTED_CHANGE"),
            ({"path": ".github/workflows/check.yml", "patch": None}, "PATH_POLICY"),
            ({"path": "scripts/check-docs/README.md"}, "PATH_POLICY"),
            ({"patch": None}, "PATCH_MISSING"),
            ({"patch": ""}, "PATCH_MISSING"),
            ({"patch": "글" * 22000}, "PATCH_TOO_LARGE"),
            ({"patch": "@@ -1 +1 @@\n-old\n+https://example.invalid/reference"}, "TEXT_POLICY"),
            ({"patch": "@@ -1 +1 @@\n-password = sample\n+safe"}, "TEXT_POLICY"),
            ({"additions": 2}, "PATCH_INVALID"),
            ({"patch": "@@ -1 +0,0 @@\n-old", "additions": 0}, "NO_RIGHT_LINES"),
        ):
            with self.subTest(reason=reason):
                data = with_file(**changes)
                self.assertEqual(review_evidence(data["files"][0]), (set(), reason))
                self.no_post(data, "NO_REVIEWABLE_FILES", 2)

        data = assembly()
        self.assertEqual(review_evidence(data["files"][0]), ({2}, None))
        code, _, _ = self.invoke(data, completion([]))
        self.assertEqual(code, 0)

    def test_allowlist_for_real_repository_layout(self):
        for path in (
            "README.md", "Cargo.toml", "docs/adr/0001-example.md",
            "docs/architecture/resource-model-manager.md", "src/cognition.rs",
            "scripts/ai-review/review.py", "tests/ai-review/test_review.py",
            "schemas/proposal/check_examples.py", "schemas/proposal/examples.v1.json",
            "schemas/proposal/proposal.v1.schema.json",
        ):
            with self.subTest(path=path):
                code, result, _ = self.invoke(with_file(path=path), completion([finding(path=path)]))
                self.assertEqual(code, 1)
                self.assertIn("`" + path + ":2`", result["comment"])

    def test_benign_long_identifiers_and_numbers_are_not_blocked(self):
        for sample in (
            "def test_untrusted_names_do_not_control_text_or_gates():",
            "MAX_SAFE = 9007199254740991",
            "MAX_I32 = 2147483647",
            "state = rk_forgotten",
            "def parse(token):",
        ):
            with self.subTest(sample=sample):
                data = with_file(patch=f"@@ -1 +1 @@\n-old\n+{sample}")
                code, _, _ = self.invoke(data, completion([]))
                self.assertEqual(code, 0)

    def test_path_rejection_including_mentions_and_markdown(self):
        for path in (
            "/src/lib.rs", "src/../lib.rs", "src/./lib.rs", "src//lib.rs", "src\\lib.rs",
            "src/`lib`.rs", "src/@reviewer.rs", "src/a #1.rs", "src/lib*.rs", "src/../.env",
            "src/lib.rs\nAgent: spoof", "src/[x](y).rs", "src/<script>.rs", "docs/www.site.md",
            "src/한글.rs", "src/.hidden.rs", "docs/secrets.md", "src/credentials.rs",
            "tests/private/test.rs", "docs/user_data.md", "docs/api-key.md", "docs/id_rsa.md",
            "src/.env.rs", "scripts/a.pem", "src/secret_key.rs", "src/config.env.rs",
            "src/backup/lib.rs", "src/notcode.jpg", "other/note.md", "scripts/note.txt",
            "src/phone_01012345678.rs", ".github/workflows/check.yml", "src/" + "x" * 180 + ".rs",
        ):
            with self.subTest(path=path):
                self.no_post(with_file(path=path), "NO_REVIEWABLE_FILES", 2)

    def test_unsafe_content_blocks_entire_change_including_context_and_header(self):
        for value in (
            "password = sample", "AWS_ACCESS_KEY_ID = sample", "ghp_" + "a" * 20,
            "sk-or-v1-" + "b" * 22, "-----BEGIN PRIVATE KEY-----", "Authorization: Bearer demo",
            "clientSecret = sample", "token = abc", "accessToken = sample", "pwd: sample",
            "api_key: sample", "secret_value", "sk_live_" + "A" * 16, "ssh-rsa short",
            "person@example.invalid", "010-1234-5678", "+1 (202) 555-0199", "900101-1234567",
            "192.0.2.10", "2001:db8::1", "/home/somebody/file", "C:\\Users\\somebody",
            "/etc/passwd", "/srv/internal/file", "https://example.invalid/x", "file:///tmp/x",
            "binary\x00data", "\x1b[31m", "\u202ehidden", "invisible\u200bdata", "\u2028",
            "ＰＡＳＳＷＯＲＤ = sample", "A" * 80, "GIT binary patch",
        ):
            with self.subTest(sample=value[:20]):
                data = assembly()
                data["files"][0]["patch"] += " " + value
                self.no_post(data, "NO_REVIEWABLE_FILES", 2)
        for part in ("@@\n", " fn run()", "-    old()", "+    new()"):
            with self.subTest(region=part):
                data = assembly()
                file = data["files"][0]
                risk = part.rstrip("\n") + " password = " + CANARY
                file["patch"] = file["patch"].replace(part.rstrip("\n"), risk)
                self.no_post(data, "NO_REVIEWABLE_FILES", 2)

    def test_base_allowlist_and_filters_apply_before_request(self):
        doc = {"path": "docs/principles/development.md", "content": "검토 기준"}
        for docs in (
            [dict(doc, path=path)] for path in ("../AGENTS.md", "README.md", "src/main.rs", CANARY)
        ):
            self.no_post(dict(assembly(), base_docs=docs), "INVALID_INPUT")
        for docs in ([doc, doc], [None], [dict(doc, head=HEAD)], [dict(doc, content=None)]):
            self.no_post(dict(assembly(), base_docs=docs), "INVALID_INPUT")
        for content in ("password = " + CANARY, "010-1234-5678", "a@b.invalid", "/home/local",
                        "x\x00y", "글" * 2731):
            with self.subTest(content=content[:15]):
                self.no_post(dict(assembly(), base_docs=[dict(doc, content=content)]),
                             "UNSAFE_CONTEXT", 2)

    def test_unsupported_files_are_partial_and_absent_from_serialized_messages(self):
        data = assembly()
        for i, changes in enumerate((
            {"kind": "mode"}, {"kind": "binary"}, {"kind": "symlink"}, {"kind": "submodule"},
            {"kind": "missing"}, {"status": "removed"}, {"status": "renamed"},
            {"status": "unknown"}, {"patch": None}, {"patch": ""},
            {"patch": "@@ -1 +1 @@\n-old\n+" + "글" * 22000},
            {"patch": "@@ -1 +1 @@\n-password = " + CANARY + "\n+safe"},
            {"path": "docs/" + CANARY + "@person.md"},
            {"patch": "@@ -1 +1 @@\n-old\n+" + CANARY + "\n@@"},
        )):
            file = dict(data["files"][0], path=f"src/file{i}.rs")
            file.update(changes)
            data["files"].append(file)
        missing = dict(data["files"][0], path="src/missing.rs")
        del missing["patch"]
        data["files"].append(missing)
        data["coverage"]["total_files"] = len(data["files"])
        code, result, connection = self.invoke(data, completion([]))
        self.assertEqual((code, result["status"]), (2, "PARTIAL"))
        self.assertEqual(result["coverage"]["reviewed_files"], 1)
        body = request_json(connection)
        self.assertNotIn(CANARY, json.dumps(body))
        self.assertEqual(json.loads(body["messages"][1]["content"])["files"], [
            {"path": "src/lib.rs", "patch": data["files"][0]["patch"]},
        ])
        self.rejected(completion([finding(path="src/file0.rs")]), data=data)
        data["files"].pop(0)
        self.no_post(data, "NO_REVIEWABLE_FILES", 2)
