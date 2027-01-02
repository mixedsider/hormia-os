"""Offline GitHub REST model. The only mutation supported is a PR comment."""
from copy import deepcopy
import json
from pathlib import Path
import sys
import unittest
from urllib.parse import parse_qs, urlsplit

from test_archive import HEAD, DATA, ROW, archive
from test_report import mixed_results, report

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/ci-report"))
import publish

CI, POLICY = 471355989, 471782498
REPO = dict(id=1514833805, full_name="mixedsider/hormia-os", default_branch="main")
LINK = dict(id=654, number=19,
            head=dict(sha=HEAD, ref="feature/example", repo={"id": REPO["id"]}),
            base=dict(sha="a" * 40, ref="main", repo={"id": REPO["id"]}))
BOT = dict(id=41898282, login="github-actions[bot]", type="Bot")
MARK = "<!-- hormia-ci-report:v1 -->"
ISSUE = "https://api.github.com/repos/mixedsider/hormia-os/issues/19"
BAD = "@team [untrusted](https://example.invalid) ::warning:: raw log"
STEPS = ["Run cargo build --locked --workspace", "Run cargo fmt --all -- --check",
         "Run cargo clippy --locked --workspace --all-targets -- -D warnings", "Run tests"]


def comment(body, ident=401, **user):
    return dict(id=ident, user=dict(BOT, **user), body=body, issue_url=ISSUE)


def run(workflow, ident, attempt, name, path):
    return dict(id=ident, workflow_id=workflow, name=name, path=".github/workflows/" + path,
                run_number=20, run_attempt=attempt, status="completed", conclusion="success",
                head_branch=LINK["head"]["ref"], head_sha=HEAD, event="pull_request",
                repository=REPO.copy(), head_repository=REPO.copy(), pull_requests=[deepcopy(LINK)],
                display_title=BAD, html_url=BAD)


class GitHub:
    def __init__(self, trigger=CI):
        self.repo = REPO.copy()
        self.pr = dict(deepcopy(LINK), state="open", title=BAD, body=BAD)
        for side in ("head", "base"):
            self.pr[side]["repo"] = REPO.copy()
        self.runs = {CI: run(CI, 81, 2, "CI", "ci.yml"),
                     POLICY: run(POLICY, 82, 1, "Agent policy", "agent-policy.yml")}
        self.event = dict(action="completed", repository=REPO.copy(),
                          workflow_run=deepcopy(self.runs[trigger]))
        self.lists = {key: [record] for key, record in self.runs.items()}
        self.jobs = {}
        for workflow, record in self.runs.items():
            self.jobs[workflow] = [dict(
                id=record["id"] + 100, name="test" if workflow == CI else "validate",
                status="completed", conclusion="success", html_url=BAD,
                run_id=record["id"], run_attempt=record["run_attempt"], head_sha=HEAD,
                steps=[dict(name=name, number=i, status="completed", conclusion="success")
                       for i, name in enumerate(STEPS + [BAD], 1)])]
        self.zip = archive()
        self.artifacts = [dict(id=91, name="ci-report-81-2", size_in_bytes=len(self.zip),
                               expired=False, archive_download_url=BAD,
                               workflow_run=dict(id=81, head_sha=HEAD, repository_id=REPO["id"],
                                                 head_repository_id=REPO["id"]))]
        self.comments = []
        self.reads, self.writes = [], []

    def get(self, path):
        self.reads.append(path)
        if path == "":
            return deepcopy(self.repo)
        if path == "/pulls/19":
            return deepcopy(self.pr)
        for record in self.runs.values():
            if path == f"/actions/runs/{record['id']}":
                return deepcopy(record)
        for row in self.comments:
            if path == f"/issues/comments/{row['id']}":
                return deepcopy(row)
        raise AssertionError(path)

    def items(self, path, key=None):
        self.reads.append(path)
        if (path, key) == ("/issues/19/comments", None):
            return deepcopy(self.comments)
        if (path, key) == ("/actions/runs/81/artifacts", "artifacts"):
            return deepcopy(self.artifacts)
        for workflow, record in self.runs.items():
            if urlsplit(path).path == f"/actions/workflows/{workflow}/runs":
                assert key == "workflow_runs"
                # Return mixed pages even if filtering was requested.
                query = parse_qs(urlsplit(path).query, strict_parsing=True)
                assert query["event"] == ["pull_request"] and query["head_sha"] == [HEAD]
                return deepcopy(self.lists[workflow])
            if path == f"/actions/runs/{record['id']}/attempts/{record['run_attempt']}/jobs":
                assert key == "jobs"
                return deepcopy(self.jobs[workflow])
        raise AssertionError(path)

    def download(self, ident):
        assert ident == 91
        self.reads.append("download")
        return self.zip

    def write(self, method, path, body):
        self.writes.append((method, path, body))
        if (method, path) == ("POST", "/issues/19/comments"):
            self.comments.append(comment(body))
            return deepcopy(self.comments[-1])
        if (method, path) == ("PATCH", "/issues/comments/401"):
            row, = [row for row in self.comments if row["id"] == 401]
            row["body"] = body
            return deepcopy(row)
        raise AssertionError((method, path))


class Publisher(unittest.TestCase):
    def setUp(self):
        self.api = GitHub()

    def send(self, api=None):
        api = api or self.api
        return publish.publish(api, api.event)

    def blocked(self, api):
        with self.assertRaises(ValueError):
            self.send(api)
        self.assertEqual(api.writes, [])

    def test_both_triggers_create_then_noop(self):
        for workflow in [CI, POLICY]:
            api = GitHub(workflow)
            self.assertEqual(self.send(api), "created")
            self.assertIn("/issues/comments/401", api.reads)
            self.assertEqual(self.send(api), "unchanged")
            self.assertEqual(len(api.writes), 1)
            body = api.comments[0]["body"]
            self.assertTrue(body.startswith(MARK + "\n"))
            self.assertIn(HEAD, body)
            self.assertIn("비신뢰", body)
            self.assertIn("cargo_built_binary", body)
            self.assertIn("https://github.com/mixedsider/hormia-os/actions/runs/81/job/181", body)
            self.assertIn("/actions/runs/82/job/182", body)
            for value in ("@", "untrusted", "example.invalid", "::warning", "raw log"):
                self.assertNotIn(value, body)

    def test_jobs_supply_gates_even_without_artifact(self):
        self.api.artifacts.clear()
        job = self.api.jobs[CI][0]
        job["conclusion"] = "failure"
        self.api.runs[CI]["conclusion"] = "failure"
        self.api.event["workflow_run"]["conclusion"] = "failure"
        job["steps"][2]["conclusion"] = "failure"
        job["steps"][3]["conclusion"] = "skipped"
        self.api.jobs[POLICY][0]["conclusion"] = "cancelled"
        self.api.runs[POLICY]["conclusion"] = "cancelled"
        self.send()
        body = self.api.comments[0]["body"]
        for label, result in [("빌드", "통과"), ("포맷", "통과"), ("Clippy", "실패"),
                              ("시험", "건너뜀"), ("정책", "취소")]:
            self.assertIn(f"| {label} | {result} |", body)
        self.assertIn("확인할 수 없습니다", body)
        self.assertNotIn("download", self.api.reads)

    def test_complete_mixed_catalog_fits_one_comment(self):
        results = mixed_results()
        rows = [dict(kind=kind, name=name, status=status)
                for (kind, name), status in results.items()]
        self.api.zip = archive(json.dumps(dict(DATA, tests=rows)).encode())
        self.api.artifacts[0]["size_in_bytes"] = len(self.api.zip)
        self.assertEqual(self.send(), "created")
        self.assertEqual(self.send(), "unchanged")
        self.assertEqual(len(self.api.writes), 1)
        body = self.api.comments[0]["body"]
        self.assertEqual(body.count(report.advisory(results)), 1)
        self.assertLessEqual(len(body.encode()), 60_000)

    def test_untrusted_names_do_not_control_text_or_gates(self):
        data = dict(DATA, tests=[dict(ROW, name="not_a_link", status="failed")])
        self.api.zip = archive(json.dumps(data).encode())
        self.api.artifacts[0]["size_in_bytes"] = len(self.api.zip)
        self.send()
        body = self.api.comments[0]["body"]
        self.assertIn("| 시험 | 통과 |", body)
        self.assertIn("| Rust | 0 | 1 | 0 | 291 | 1 |", body)
        self.assertNotIn("not_a_link", body)

    def test_reject_stale_trigger_attempt_run_or_head(self):
        for field, value in [("run_attempt", 1), ("id", 85), ("head_sha", "d" * 40),
                             ("workflow_id", POLICY), ("event", "push"), ("status", "queued"),
                             ("path", ".github/workflows/other.yml")]:
            with self.subTest(field=field):
                api = GitHub()
                api.event["workflow_run"][field] = value
                self.blocked(api)
        for workflow in (CI, POLICY):
            api = GitHub(workflow)
            api.lists[workflow] = [deepcopy(api.runs[workflow])]
            api.runs[workflow]["run_attempt"] += 1
            self.blocked(api)

    def test_newer_run_pending_or_completed_prevents_old_completion(self):
        for workflow in (CI, POLICY):
            for status in ("queued", "requested", "in_progress", "waiting", "completed"):
                with self.subTest(workflow=workflow, status=status):
                    api = GitHub(workflow)
                    newer = dict(api.runs[workflow], id=97, run_number=21, run_attempt=1,
                                 status=status, conclusion="success" if status == "completed" else None)
                    api.lists[workflow].append(newer)
                    self.blocked(api)
        api = GitHub(POLICY)
        api.lists[CI].append(dict(api.runs[CI], id=97, run_number=21,
                                  status="queued", conclusion=None, pull_requests=[]))
        self.blocked(api)

    def test_requires_both_completed_and_unique(self):
        for workflow in (CI, POLICY):
            for change in ("absent", "in_progress", "duplicate"):
                api = GitHub()
                if change == "absent":
                    api.lists[workflow].clear()
                elif change == "duplicate":
                    api.lists[workflow].append(dict(api.runs[workflow], id=101))
                else:
                    api.runs[workflow].update(status=change, conclusion=None)
                self.blocked(api)

    def test_exact_repository_workflow_pr_and_refs(self):
        edits = [
            ("repo", "id", 123), ("repo", "full_name", "other/hormia-os"),
            ("repo", "default_branch", "other"), ("pr", "state", "closed"),
            ("pr", "number", 20), ("pr", "head.sha", "c" * 40), ("pr", "base.ref", "dev"),
            ("pr", "base.repo.id", 101), ("pr", "head.repo.id", 123),
            ("run", "repository.id", 25), ("run", "workflow_id", CI),
            ("run", "name", "CI"), ("run", "path", ".github/workflows/ci.yml"),
            ("run", "event", "push"), ("run", "head_sha", "c" * 40),
            ("run", "pull_requests", []), ("run", "pull_requests", [LINK, LINK]),
            ("link", "number", 33), ("link", "head.repo.id", 300), ("link", "base.repo.id", 23),
            ("link", "head.ref", "different"), ("link", "head.sha", "c" * 40),
            ("link", "base.ref", "elsewhere"), ("link", "base.sha", "c" * 40),
        ]
        for where, field, value in edits:
            with self.subTest(where=where, field=field):
                api = GitHub()
                record = api.runs[POLICY]
                dest = {"pr": api.pr, "repo": api.repo, "run": record,
                        "link": record["pull_requests"][0]}[where]
                *keys, last = field.split(".")
                for key in keys:
                    dest = dest[key]
                dest[last] = value
                self.blocked(api)


    def test_job_and_artifact_identity(self):
        for field, value in [("run_attempt", 1), ("run_id", 83), ("head_sha", "0" * 40),
                             ("name", "validate"), ("conclusion", BAD), ("id", True)]:
            with self.subTest(field=field):
                api = GitHub()
                api.jobs[CI][0][field] = value
                self.blocked(api)
        for field, value in [("id", 82), ("head_sha", "3" * 40),
                             ("repository_id", 222), ("head_repository_id", 222)]:
            api = GitHub()
            api.artifacts[0]["workflow_run"][field] = value
            self.blocked(api)
        api = GitHub()
        api.artifacts[0]["size_in_bytes"] = 262145
        self.blocked(api)
        self.assertNotIn("download", api.reads)
        api = GitHub()
        api.zip = archive(json.dumps(dict(DATA, run_attempt=1)).encode())
        api.artifacts[0]["size_in_bytes"] = len(api.zip)
        self.blocked(api)

    def test_duplicate_job_step_and_artifact(self):
        for key in ("job", "step", "artifact"):
            api = GitHub()
            rows = {"job": api.jobs[POLICY], "step": api.jobs[CI][0]["steps"],
                    "artifact": api.artifacts}[key]
            rows.append(dict(rows[0], id=501))
            self.blocked(api)

    def test_expired_and_old_attempt_artifacts_are_unavailable(self):
        for change in [dict(expired=True), dict(name="ci-report-81-1")]:
            api = GitHub()
            api.artifacts[0].update(change)
            self.send(api)
            self.assertNotIn("download", api.reads)
            self.assertIn("확인할 수 없습니다", api.comments[0]["body"])

    def test_forged_marker_is_never_edited(self):
        original = [comment(MARK, 501, id=42), comment(MARK, 502, type="User"),
                    comment(MARK, 503, login="someone[bot]"),
                    comment("prefix\n" + MARK, 504), comment(MARK + " extra", 505),
                    comment(" " + MARK, 506)]
        self.api.comments = deepcopy(original)
        self.assertEqual(self.send(), "created")
        self.assertEqual(original, self.api.comments[:-1])
        self.assertEqual(self.api.writes[0][0], "POST")

    def test_comment_capacity_with_real_pagination(self):
        for count, owned, outcome in [(499, False, "created"), (500, False, None),
                                      (500, True, "updated"), (501, False, None),
                                      (501, True, None)]:
            with self.subTest(count=count, owned=owned):
                api = GitHub()
                api.comments = [comment("ordinary", 1000 + i) for i in range(count)]
                if owned:
                    api.comments[0] = comment(MARK + "\nold")
                pages = []
                rest = publish.Rest("fixture")
                items = api.items

                def request(url):
                    query = parse_qs(urlsplit(url).query)
                    self.assertEqual(query["per_page"], ["100"])
                    page = int(query["page"][0])
                    pages.append(page)
                    end = page * 100
                    return api.comments[end - 100:end], end < len(api.comments)

                def paged(path, key=None):
                    if path == "/issues/19/comments":
                        return rest.items(path)
                    return items(path, key)

                rest.request = request
                api.items = paged
                if outcome:
                    self.assertEqual(self.send(api), outcome)
                    self.assertEqual([w[0] for w in api.writes], ["PATCH" if owned else "POST"])
                    self.assertEqual(len(api.comments), 500)
                else:
                    self.blocked(api)
                self.assertEqual(pages[:5], [1, 2, 3, 4, 5])
                self.assertNotIn(6, pages)

    def test_updates_only_owned_marker_and_blocks_duplicates(self):
        self.api.comments = [comment(MARK + "\nold"), comment(BAD, 402)]
        self.assertEqual(self.send(), "updated")
        self.assertEqual(self.api.writes[0][:2], ("PATCH", "/issues/comments/401"))
        self.assertEqual(self.api.comments[1]["body"], BAD)
        self.api.writes.clear()
        self.api.comments.append(comment(MARK + "\nother", 403))
        self.blocked(self.api)
        self.api.comments = [dict(comment(MARK), issue_url=ISSUE + "0")]
        self.blocked(self.api)


    def test_recheck_before_post_and_patch(self):
        for update in [True, False]:
            for race in ["head", "closed", "newer", "attempt", "policy", "comment"]:
                with self.subTest(update=update, race=race):
                    api = GitHub()
                    if update:
                        api.comments.append(comment(MARK))
                    items = api.items

                    def changed(path, key=None):
                        rows = items(path, key)
                        if path == "/issues/19/comments" and api.reads.count(path) == 1:
                            if race == "head":
                                api.pr["head"]["sha"] = "c" * 40
                            if race == "closed":
                                api.pr["state"] = "closed"
                            if race == "newer":
                                api.lists[CI].append(dict(api.runs[CI], id=97, run_number=21,
                                                          status="queued", conclusion=None))
                            if race == "attempt":
                                api.runs[CI]["run_attempt"] += 1
                            if race == "policy":
                                api.runs[POLICY]["run_attempt"] += 1
                            if race == "comment":
                                api.comments.append(comment(MARK, 403))
                        return rows

                    api.items = changed
                    self.blocked(api)

    def test_pr_refresh_follows_final_comment_scan(self):
        api = GitHub()
        items = api.items

        def change_head(path, key=None):
            rows = items(path, key)
            if path == "/issues/19/comments" and api.reads.count(path) == 2:
                api.pr["head"]["sha"] = "d" * 40
            return rows

        api.items = change_head
        self.blocked(api)

    def test_failed_readback_and_concurrent_duplicate_never_retry(self):
        for race in ("body", "bot", "duplicate"):
            with self.subTest(race=race):
                api = GitHub()
                write = api.write

                def changed(*args):
                    response = write(*args)
                    if race == "body":
                        api.comments[0]["body"] = MARK + "\n" + BAD
                    if race == "bot":
                        api.comments[0]["user"]["id"] = 99
                    if race == "duplicate":
                        api.comments.append(comment(MARK, 402))
                    return response

                api.write = changed
                with self.assertRaises(ValueError):
                    self.send(api)
                self.assertEqual(len(api.writes), 1)


    def test_no_advisory_for_unreported_or_skipped_test_step(self):
        for missing in (False, True):
            with self.subTest(missing=missing):
                api = GitHub()
                steps = api.jobs[CI][0]["steps"]
                if missing:
                    steps.pop(3)
                else:
                    steps[3]["conclusion"] = "skipped"
                self.send(api)
                body = api.comments[0]["body"]
                self.assertNotIn("download", api.reads)
                self.assertNotIn("cargo_built_binary", body)
                self.assertIn("확인할 수 없습니다", body)

    def test_inconsistent_event_or_trigger_repository_is_refused(self):
        for change in ("repository", "workflow", "head", "conclusion", "default_branch"):
            with self.subTest(change=change):
                api = GitHub()
                trigger = api.event["workflow_run"]
                if change == "repository":
                    trigger["repository"]["id"] = 456
                elif change == "workflow":
                    api.event["workflow"] = dict(id=POLICY, path=trigger["path"])
                elif change == "head":
                    trigger["head_repository"]["id"] = 456
                elif change == "conclusion":
                    trigger["conclusion"] = "failure"
                else:
                    api.event["repository"]["default_branch"] = "elsewhere"
                self.blocked(api)

    def test_fork_needs_exact_matching_links(self):
        api = GitHub()
        fork = dict(id=111, full_name="other/hormia-os")
        api.pr["head"]["repo"] = fork
        for row in [*api.runs.values(), api.event["workflow_run"]]:
            row["head_repository"] = fork
            row["pull_requests"][0]["head"]["repo"] = dict(id=111)
        api.artifacts[0]["workflow_run"]["head_repository_id"] = 111
        unlinked = deepcopy(api)
        unlinked.runs[CI]["pull_requests"] = []
        self.blocked(unlinked)
        self.assertEqual(self.send(api), "created")

    def test_selected_runs_are_per_pr_not_first_in_list(self):
        sibling = dict(self.api.runs[CI], id=200, run_number=45,
                       pull_requests=[dict(LINK, number=21, id=852)])
        old = dict(deepcopy(self.api.runs[CI]), id=10, run_number=1, run_attempt=8)
        old["pull_requests"][0]["base"]["sha"] = "f" * 40
        self.api.lists[CI] = [sibling, old, self.api.runs[CI]]
        self.assertEqual(self.send(), "created")
        self.assertIn("CI 실행 81", self.api.comments[0]["body"])

    def test_run_queries_encode_the_exact_branch_in_both_snapshots(self):
        branch = "feature/한글+one&status=completed#two"
        self.api.pr["head"]["ref"] = branch
        for record in [*self.api.runs.values(), self.api.event["workflow_run"]]:
            record["head_branch"] = branch
            record["pull_requests"][0]["head"]["ref"] = branch
        self.assertEqual(self.send(), "created")
        paths = [urlsplit(p) for p in self.api.reads if p.startswith("/actions/workflows/")]
        for workflow in (CI, POLICY):
            queries = [p.query for p in paths if p.path == f"/actions/workflows/{workflow}/runs"]
            self.assertEqual(len(queries), 2)
            for query in queries:
                self.assertTrue(query.isascii())
                self.assertEqual(parse_qs(query, strict_parsing=True),
                                 dict(event=["pull_request"], head_sha=[HEAD], branch=[branch]))

    def test_other_pr_with_same_sha_does_not_block_either_workflow(self):
        other = dict(deepcopy(LINK), number=21, id=852)
        other["base"]["ref"] = "release"
        sibling_link = deepcopy(other)
        sibling_link["head"]["ref"] = "feature/else"
        cases = {
            "other PR and branch": dict(head_branch="feature/else", pull_requests=[sibling_link]),
            "other base on same branch": dict(pull_requests=[other]),
            "other branch without PR links": dict(head_branch="feature/else", pull_requests=[]),
            "other branch without payload": dict(head_branch="feature/else", pull_requests=None),
            "same branch in other repo": dict(head_repository={"id": 222}, pull_requests=[]),
            "other PR without target fields": dict(pull_requests=[dict(number=21, id=852)]),
            "other PR before workflow validation": dict(pull_requests=[other], path="else.yml"),
        }
        for workflow in (CI, POLICY):
            for case, fields in cases.items():
                with self.subTest(workflow=workflow, case=case):
                    api = GitHub(workflow)
                    sibling = dict(api.runs[workflow], id=201, run_number=21, **fields)
                    pending = dict(sibling, id=202, run_number=22, status="queued", conclusion=None)
                    api.lists[workflow][:0] = [pending, sibling]
                    self.assertEqual(self.send(api), "created")
                    self.assertEqual(len(api.writes), 1)
                    self.assertNotIn("/actions/runs/201", api.reads)
                    self.assertNotIn("/actions/runs/202", api.reads)
                    self.assertIn("CI 실행 81", api.comments[0]["body"])

    def test_ambiguous_current_branch_or_conflicting_current_pr_blocks(self):
        other = dict(LINK, number=21, id=852)
        cases = {
            "unlinked": dict(pull_requests=[]),
            "missing links": dict(pull_requests=None),
            "multiple PRs": dict(pull_requests=[other, LINK]),
            "invalid number": dict(pull_requests=[dict(LINK, number=True)]),
            "same ID, different number": dict(pull_requests=[dict(LINK, number=21)]),
            "same number, different ID": dict(pull_requests=[dict(LINK, id=852)]),
            "same PR, different branch": dict(head_branch="feature/else"),
            "same PR, different repo": dict(head_repository={"id": 222}),
            "same PR ID, different repo": dict(head_repository={"id": 222},
                                               pull_requests=[dict(LINK, number=21)]),
            "unknown source": dict(head_repository=None, pull_requests=[]),
            "invalid source": dict(head_repository={"id": True}, pull_requests=[]),
            "unknown branch and PR": dict(head_branch=None, pull_requests=[]),
        }
        for case, changes in cases.items():
            with self.subTest(case=case):
                api = GitHub(POLICY)
                api.lists[CI].append(dict(api.runs[CI], id=201, run_number=21, status="queued",
                                          conclusion=None, **changes))
                self.blocked(api)

    def test_current_pr_link_is_checked_even_before_ranking(self):
        for section, field, value in [("base", "ref", "release"), ("head", "ref", "feature/else"),
                                      ("head", "repo", {"id": 42}), ("head", "sha", "c" * 40)]:
            with self.subTest(section=section, field=field):
                api = GitHub()
                conflict = deepcopy(LINK)
                conflict[section][field] = value
                api.lists[POLICY].append(dict(api.runs[POLICY], id=80, run_number=19,
                                              pull_requests=[conflict]))
                self.blocked(api)

    def test_sibling_cannot_hide_a_pending_current_run_before_write(self):
        api = GitHub()
        items = api.items

        def new_runs(path, key=None):
            rows = items(path, key)
            if path == "/issues/19/comments" and api.reads.count(path) == 1:
                pending = dict(api.runs[POLICY], id=202, run_number=21, status="queued", conclusion=None)
                sibling = dict(pending, id=203, run_number=22, head_branch="feature/else", pull_requests=[])
                api.lists[POLICY].extend([sibling, pending])
            return rows

        api.items = new_runs
        self.blocked(api)
