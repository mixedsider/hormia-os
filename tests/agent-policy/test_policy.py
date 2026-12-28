import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/agent-policy"))
import policy

BODY = "Branch: fix/12-one\nAgent: a\nWrite-Scope: src/, README.md\nDepends-On: #2"
PR = "Closes #12\nAgent: a"


class Metadata(unittest.TestCase):
    def test_valid(self):
        self.assertEqual(policy.parse(PR.replace("\n", "\r\n") + "\n\n설명"), (12, "a"))
        self.assertEqual(policy.parse(BODY, 12),
                         ("fix/12-one", "a", ["src/", "README.md"], [2]))

    def test_ambiguous(self):
        for extra in ["\nAgent: a", "\n\nagent : b", "\n\nFixes #3", "\n\n~~~",
                      "\n\n<pre>\nAgent: b\n</pre>", "\nCloses #12"]:
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                policy.parse(PR + extra)
        for body in ["    " + PR, "~~~\n" + PR, PR + " ", PR.replace("12", "0"),
                     PR.replace(": a", ": unassigned")]:
            with self.assertRaises(ValueError):
                policy.parse(body)

    def test_fields_amid_markdown_prose(self):
        self.assertEqual(policy.parse("## Summary\nFix parser for the agent branch.\n\n"
                                      "Closes #12\n\n## Owner\nAgent: a\n\n"
                                      "Run `./scripts/test`.\n\n```text\nAgent: example\n```\n"
                                      "<!--\nCloses #123\n-->\n"), (12, "a"))
        self.assertEqual(policy.parse("## Task\n\n" + BODY.replace(
            "README.md", "docs/Quick Start!.md") + "\n\n### Notes\n- Fix the examples.", 12),
            ("fix/12-one", "a", ["src/", "docs/Quick Start!.md"], [2]))

    def test_hidden_fields_do_not_satisfy_metadata(self):
        for body in [f"<!--\n{PR}\n-->\n", f"```\n{PR}\n```\n", f"<pre>\n{PR}\n</pre>\n",
                     f"<pre><!-- note -->\n{PR}\n</pre>\n",
                     f"<!-- note --><pre>\n{PR}\n</pre>\n"]:
            with self.subTest(body=body), self.assertRaises(ValueError):
                policy.parse(body)

    def test_literal_comment_markers_cannot_hide_duplicate_fields(self):
        for prefix in ("\n\n", "\n\nText <!-- note\n--> "):
            with self.subTest(prefix=prefix), self.assertRaises(ValueError):
                policy.parse(PR + prefix + "Literal `<!--`\n\nAgent: b\n\nLiteral `-->`\n")

    def test_issue(self):
        for old, new in [("#2", "#12"), ("#2", "#0"), ("#2", "#2,#2"), ("12", "13"),
                         ("fix", "hotfix"), ("src/", "../"), ("src/", "a//b"),
                         ("src/", "*"), ("src/", "/a"), ("Agent", "agent")]:
            with self.assertRaises(ValueError):
                policy.parse(BODY.replace(old, new), 12)


def pull(n, target, slug):
    return dict(number=n, state="open", body=PR.replace("12", str(target)),
                head=dict(ref=f"fix/{target}-{slug}", sha="a"*40),
                base=dict(ref="main", sha="b"*40), changed_files=1, draft=True)


def issue(n, body):
    return dict(number=n, state="open", body=body, labels=[dict(name="status:review")])


class Check(unittest.TestCase):
    repo = "org/project"

    def setUp(self):
        self.pr = pull(20, 12, "one")
        self.peer = pull(21, 13, "two")
        self.primary = issue(12, BODY)
        self.other = issue(13, BODY.replace("12-one", "13-two").replace(
            "src/, README.md", "src2/").replace("#2", "none"))
        self.dep = dict(number=2, state="closed", state_reason="completed")
        self.file = dict(status="renamed", filename="src/a", previous_filename="README.md")
        self.lists = {"issues": [self.primary, self.other], "pulls": [self.pr, self.peer],
                      "pulls/20/files": [self.file]}
        self.links = {20: 12, 21: 13}
        self.event = dict(number=20, repository=dict(default_branch="main"),
                          pull_request=pull(20, 12, "one"))

    def get(self, route):
        return {"pulls/20": self.pr, "issues/2": self.dep}[route]

    def pages(self, route):
        yield from self.lists[route]
        if route == "issues":
            for pr in self.lists["pulls"]:
                yield dict(number=pr["number"], state="open", pull_request=dict(url="url"))

    def linked(self, n):
        return self.links[n]

    def test_duplicate_records(self):
        for route in ("pulls", "pulls/20/files"):
            rows = self.lists[route]
            rows.append(rows[0])
            self.pr["changed_files"] = 2 if route.endswith("files") else 1
            self.reject()
            rows.pop()

    def test_cap(self):
        self.pr["changed_files"] = 3000
        self.lists["pulls/20/files"] = [dict(status="added", filename=f"src/{i}")
                                       for i in range(3000)]
        self.reject()

    def test_valid(self):
        policy.validate(self, self.event)

    def test_active_reservation_requires_an_owner(self):
        self.lists["pulls"].remove(self.peer)
        self.other["body"] = str(self.other["body"]).replace("Agent: a", "Agent: unassigned")
        self.reject()

    def test_file_cannot_reserve_path_of_reserved_directory(self):
        self.lists["pulls"].remove(self.peer)
        self.other["body"] = "Branch: fix/13-two\nWrite-Scope: src\nDepends-On: none\nAgent: a"
        self.reject()

    def test_file_cannot_reserve_ancestor_of_reserved_file(self):
        self.lists["pulls"].remove(self.peer)
        self.other["body"] = ("Branch: fix/13-two\nWrite-Scope: README.md/examples.txt\n"
                              "Depends-On: none\nAgent: a")
        self.reject()

    def reject(self):
        with self.assertRaises(ValueError):
            policy.validate(self, self.event)

    def test_changes(self):
        for obj, key, bad in [
            (self.file, "filename", "src2/new"), (self.file, "previous_filename", "README.md2"),
            (self.file, "previous_filename", None), (self.file, "status", "unknown"),
            (self.pr, "changed_files", 2), (self.pr, "changed_files", 3000),
            (self.pr, "changed_files", True), (self.pr["head"], "sha", "c"*40),
            (self.pr["base"], "sha", "d"*40), (self.pr["base"], "ref", "dev"),
            (self.pr["head"], "ref", "fix/12-two"), (self.pr, "body", PR+"b"),
            (self.primary, "labels", []), (self.primary, "state", "closed"),
            (self.dep, "state", "open"), (self.dep, "state_reason", "not_planned"),
            (self.dep, "number", 3), (self.links, 20, 13), (self.links, 21, 12),
            (self.peer, "body", None), (self.other, "body", None),
            (self.peer, "body", PR), (self.other, "body", self.other["body"].replace("src2/", "src/x")),
        ]:
            with self.subTest(key=key, bad=bad):
                old = obj[key]
                obj[key] = bad
                try:
                    self.reject()
                finally:
                    obj[key] = old

    def test_peer_only_issue_and_duplicate(self):
        self.lists["pulls"].remove(self.peer)
        self.other["body"] = self.other["body"].replace("src2/", "src/")
        self.reject()
        self.other["labels"] = []
        policy.validate(self, self.event)
        self.lists["issues"].append(self.other)
        self.reject()

    def test_dependencies_are_issues(self):
        self.dep["pull_request"] = {}
        self.reject()

    def test_duplicate_link(self):
        self.peer.update(pull(21, 12, "one"))
        self.links[21] = 12
        self.reject()

    def test_incomplete_pr_scan(self):
        self.lists["issues"].append(dict(number=21, state="open", pull_request=dict(url="url")))
        self.lists["pulls"].remove(self.peer)
        self.reject()

    def test_invalid_status_case(self):
        self.lists["pulls"].remove(self.peer)
        self.other["labels"] = [dict(name="Status:Review")]
        self.other["body"] = None
        self.reject()

    def test_regular_file_under_directory(self):
        self.file.clear()
        self.file.update(status="added", filename="src/새 파일.txt")
        policy.validate(self, self.event)

    def test_end_snapshot(self):
        original = self.get
        reads = iter([self.pr, dict(self.pr, body=PR+"b")])
        self.get = lambda route: next(reads) if route == "pulls/20" else original(route)
        self.reject()


class Boundary(unittest.TestCase):
    def setUp(self):
        self.api = policy.GitHub("org/project", "fake")
        self.node = dict(number=12, repository=dict(nameWithOwner="org/project"))
        self.connection = dict(totalCount=1, pageInfo=dict(hasNextPage=False), nodes=[self.node])
        self.response = dict(data=dict(repository=dict(pullRequest=dict(
            closingIssuesReferences=self.connection))))
        self.api.request = lambda url, data=None: (self.response, "")

    def test_link(self):
        self.assertEqual(self.api.linked(20), 12)
        for obj, key, value in [
            (self.node["repository"], "nameWithOwner", "other/project"),
            (self.connection, "nodes", []), (self.connection, "totalCount", 2),
            (self.connection["pageInfo"], "hasNextPage", True),
            (self.response, "errors", [{"message": "denied"}])
        ]:
            old = obj.get(key)
            obj[key] = value
            with self.assertRaises(ValueError):
                self.api.linked(20)
            obj[key] = old

    def test_pages(self):
        urls = []
        def request(url):
            urls.append(url)
            if len(urls) == 1:
                return list(range(100)), '<next>; rel="next"'
            return [100], ""
        self.api.request = request
        self.assertEqual(list(self.api.pages("issues")), list(range(101)))
        self.assertIn("&page=2", urls[1])

    def test_advertised_page_missing(self):
        pages = iter([(list(range(100)), '<next>; rel="next"'), ([], "")])
        self.api.request = lambda url: next(pages)
        with self.assertRaises(ValueError):
            list(self.api.pages("issues"))

    def test_partial(self):
        for response in [({}, ""), ([1], '<next>; rel="next"'), (list(range(101)), "")]:
            self.api.request = lambda url: response
            with self.assertRaises(ValueError):
                list(self.api.pages("pulls"))


class Entry(unittest.TestCase):
    def test_event_to_api(self):
        import io
        import json
        from contextlib import redirect_stdout, redirect_stderr
        from unittest.mock import patch

        case = Check()
        case.setUp()
        api = policy.GitHub(case.repo, "fake")

        def request(url, data=None):
            if url == "graphql":
                target = case.links[data["variables"]["number"]]
                node = dict(number=target, repository=dict(nameWithOwner=case.repo))
                refs = dict(nodes=[node], totalCount=1, pageInfo=dict(hasNextPage=False))
                return dict(data=dict(repository=dict(pullRequest=dict(
                    closingIssuesReferences=refs)))), ""
            route = url.removeprefix("repos/org/project/").split("?")[0]
            if route in case.lists:
                return list(case.pages(route)), ""
            return case.get(route), ""

        api.request = request
        output = io.StringIO()
        with patch.object(policy, "GitHub", return_value=api), redirect_stdout(output), \
                redirect_stderr(output):
            self.assertEqual(policy.run(io.StringIO(json.dumps(case.event)), case.repo, "fake"), 0)
            api.request = lambda *args: (_ for _ in ()).throw(OSError("\n::error::secret"))
            self.assertEqual(policy.run(io.StringIO(json.dumps(case.event)), case.repo, "fake"), 1)
        self.assertNotIn("secret", output.getvalue())
