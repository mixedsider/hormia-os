import copy
from support import (BASE, BOT, CANARY, DISPATCH, HEAD, LABEL, MARKER, USER, Pipeline, Service,
                     history, repo)


class SourceChecks(Pipeline):
    def denied(self):
        self.assertNotEqual(self.stage("identify"), 0)
        self.assertNotIn("VERIFIED_PR", self.env)
        self.assertEqual(self.gh.posts, [])

    def test_receiver_bytes_checked_independently_at_both_commits(self):
        for ref in (HEAD, BASE):
            with self.subTest(ref=ref):
                self.gh = Service()
                self.gh.contents[ref] = b"name: AI review dispatch\n"
                self.denied()
                self.assertTrue(any(path == "contents/" + DISPATCH and q == {"ref": [ref]}
                                    for _, path, q in self.gh.calls))

    def test_run_identity_both_copies_and_registered_workflow(self):
        cases = {"id": 77, "event": "push", "workflow_id": 22, "path": DISPATCH + "x",
                 "head_sha": BASE, "run_attempt": 2, "name": CANARY, "status": "queued",
                 "conclusion": "skipped", "head_repository": {**repo(), "id": 177},
                 "repository": {**repo(), "private": True}, "head_branch": "main",
                 "created_at": "2026-02-02T00:00:00Z", "pull_requests": None}
        for key, value in cases.items():
            for side in ("event", "rest", "both"):
                with self.subTest(key=key, side=side):
                    self.gh = Service()
                    if side != "event":
                        self.gh.run[key] = value
                    if side != "rest":
                        self.gh.event["workflow_run"][key] = value
                    self.denied()
        for item, key, value in (("workflow", "id", 11), ("workflow", "state", "disabled_manually"),
                                 ("workflow", "path", DISPATCH + "x"), ("event", "action", "requested")):
            with self.subTest(item=item, key=key):
                self.gh = Service()
                getattr(self.gh, item)[key] = value
                self.denied()

    def test_job_shape_and_exact_name(self):
        invalid_names = ["+71 opened", "071 opened", "71 ready", "71 edited", "71 synchronize",
                         "71 opened\n", "71 reopened", "0 opened", "71 opened extra"]
        for change in ([{"name": f"hormia-ai-review {part} {BASE}"} for part in invalid_names] +
                       [{"status": "queued"}, {"run_attempt": True}, {"conclusion": "failure"},
                        {"run_id": 43}, {"head_sha": BASE}, {"steps": []}, {"labels": ["self-hosted"]}]):
            with self.subTest(change=change):
                self.gh = Service()
                self.gh.job.update(change)
                self.denied()
        self.gh = Service()
        self.gh.job["steps"][1]["conclusion"] = "skipped"
        self.denied()
        self.gh = Service()
        self.gh.routes["actions/runs/44/attempts/1/jobs"]["total_count"] = 2
        self.denied()

    def test_trusted_environment_and_current_public_main(self):
        for field, value in {"GITHUB_REPOSITORY_ID": "22", "GITHUB_REPOSITORY": "elsewhere/repo",
                             "GITHUB_EVENT_NAME": "push", "GITHUB_RUN_ATTEMPT": "2",
                             "GITHUB_WORKFLOW_SHA": HEAD, "GITHUB_SHA": HEAD,
                             "GITHUB_REF": "refs/pull/71/merge",
                             "GITHUB_WORKFLOW_REF": "fork/repo/workflow@refs/heads/main"}.items():
            old = self.env[field]
            with self.subTest(field=field):
                self.env[field] = value
                self.denied()
                self.env[field] = old
        for change in ({"private": True}, {"visibility": "internal"}, {"default_branch": "next"},
                       {"id": 1}, {"full_name": "other/project"}):
            self.gh = Service()
            self.gh.routes[""].update(change)
            self.denied()
        self.gh = Service()
        self.gh.routes["git/ref/heads/main"]["object"]["sha"] = HEAD
        self.denied()

    def test_current_pull_and_author(self):
        for change in ({"number": True}, {"state": "closed"}, {"draft": True}, {"merged": True},
                       {"body": "Agent: hormia-ai-review"}, {"body": "Agent: one\nAgent: two"},
                       {"body": "```\nAgent: fake\n```"}, {"labels": [LABEL]}, {"id": 998},
                       {"created_at": "2025-12-01T00:00:00Z"}, {"created_at": "2026-01-02T00:00:06Z"}):
            with self.subTest(change=change):
                self.gh = Service()
                self.gh.pr.update(change)
                self.denied()
        for side in ("base", "head"):
            for field, value in (("repo", {**repo(), "id": 100}), ("repo", {**repo(), "private": True}),
                                 ("ref", "another"), ("sha", "7" * 40)):
                with self.subTest(side=side, field=field):
                    self.gh = Service()
                    self.gh.pr[side][field] = value
                    self.denied()

    def test_commit_association_independent_of_run_list(self):
        row = self.gh.pulls[0]
        self.gh.run["pull_requests"] = [row]
        self.gh.event["workflow_run"]["pull_requests"] = [row]
        self.assertEqual(self.stage("identify"), 0)
        self.env.pop("VERIFIED_PR")
        self.gh.pulls.clear()
        self.denied()
        self.gh = Service()
        self.gh.pulls.append({**self.gh.pulls[0], "number": 72, "id": 111})
        self.denied()
        self.gh = Service()
        self.gh.pulls[0]["head"]["sha"] = BASE
        self.denied()
        self.gh = Service()
        self.gh.event["workflow_run"]["pull_requests"] = [{**row, "number": 72}]
        self.denied()

    def test_first_transition_only_and_time_correlation(self):
        for event in ("convert_to_draft", "converted_to_draft", "ready_for_review", "closed",
                      "reopened", "base_ref_changed", "merged", None):
            for ready in (False, True):
                with self.subTest(event=event, ready=ready):
                    self.gh = Service()
                    if ready:
                        self.gh.ready()
                    self.gh.timeline.append(history(event, id=109))
                    self.denied()
        for time in (None, "2026-01-01T02:00:00Z", "2026-01-02T00:00:04Z"):
            self.gh = Service()
            self.gh.ready()
            self.gh.timeline[0]["created_at"] = time
            self.denied()
        self.gh = Service()
        self.gh.ready()
        self.gh.timeline.clear()
        self.denied()

    def test_late_timeline_events_and_bad_pagination_deny(self):
        self.gh.timeline.extend(history("commented", id=i) for i in range(1, 101))
        self.gh.timeline.append(history("closed", id=101))
        self.denied()
        self.assertTrue(any(q.get("page") == ["2"] for _, _, q in self.gh.calls))

        def incomplete(gh, method, path):
            if path.endswith("/timeline"):
                gh.headers["Link"] = '<https://invalid.example/page>; rel="next"'
        self.gh = Service()
        self.gh.hook = incomplete
        self.denied()

    def test_bot_identity_and_prior_labels(self):
        old = MARKER + "\nAgent: hormia-ai-review\nReviewed-SHA: " + BASE
        for user in (USER, {**BOT, "id": 41}, {**BOT, "type": "User"}, {**BOT, "login": "spoof"}):
            self.gh = Service()
            self.gh.comment(user, old)
            self.assertEqual(self.stage("identify"), 0)
            self.env.pop("VERIFIED_PR")
            self.assertEqual(self.gh.comments[0]["body"], old)
        self.gh = Service()
        for _ in range(100):
            self.gh.comment(USER, "ordinary")
        self.gh.comment(copy.copy(BOT), old)
        self.denied()
        for event in ("labeled", "unlabeled"):
            for actor in (USER, BOT):
                self.gh = Service()
                self.gh.timeline.append(history(event, label=LABEL, actor=actor))
                self.denied()
