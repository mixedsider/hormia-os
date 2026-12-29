import subprocess
from support import BASE, CANARY, HEAD, REF, TAG, Pipeline, Service, history


class Reservation(Pipeline):
    def test_one_ref_only_winner_gets_receipt(self):
        self.assertEqual(self.stage("identify"), 0)
        self.assertEqual(self.stage("reserve"), 0)
        self.assertEqual(self.env.pop("RESERVATION_SHA"), TAG)
        self.assertIn(("GET", "git/ref/" + REF, {}), self.gh.calls)
        self.assertIn(("GET", "git/tags/" + TAG, {}), self.gh.calls)
        self.env["GITHUB_RUN_ID"] = "1000"
        self.assertNotEqual(self.stage("reserve"), 0)
        self.assertNotIn("RESERVATION_SHA", self.env)
        self.env["RESERVATION_SHA"] = TAG
        self.assertNotEqual(self.stage("prepare"), 0)
        self.assertEqual(self.engines, [])
        self.assertEqual(self.models, [])

    def test_ambiguous_tag_or_ref_response_never_reaches_engine(self):
        for target in ("git/tags", "git/refs"):
            for code in (200, 302, 403, 422, 500, "lost"):
                def fail(gh, method, path):
                    if method == "POST" and path == target:
                        if code == "lost":
                            raise TimeoutError(CANARY)
                        gh.status = code
                with self.subTest(path=target, code=code):
                    self.gh = Service()
                    self.gh.hook = fail
                    self.expect_stop()
                    self.assertNotIn("RESERVATION_SHA", self.env)
                    self.assertEqual(sum(path == target for path, _ in self.gh.posts), 1)
                    self.assertEqual(self.engines, [])
                    if target == "git/refs":
                        self.assertIsNotNone(self.gh.ref)
                        self.gh.hook = lambda *args: None
                        self.env["GITHUB_RUN_ID"] = "1010"
                        self.expect_stop()

    def test_readback_disagreement_stops_handoff(self):
        for target in ("git/tags/" + TAG, "git/ref/" + REF):
            def alter(gh, method, path):
                if path == target and gh.status == 200:
                    gh.obj["object"]["sha"] = HEAD
            self.gh = Service()
            self.gh.hook = alter
            self.expect_stop()
            self.assertNotIn("RESERVATION_SHA", self.env)
            self.assertIsNotNone(self.gh.ref)

    def test_rerun_cannot_reuse_successful_upstream_output(self):
        self.assertEqual(self.through("prepare"), 0)
        self.env["GITHUB_RUN_ATTEMPT"] = "2"
        for phase in ("identify", "reserve", "prepare", "engine", "publish"):
            self.assertNotEqual(self.stage(phase), 0)
        self.assertEqual(self.engines, [])
        self.assertEqual(self.models, [])
        self.assertEqual(len(self.gh.posts), 2)

    def test_wrong_key_or_changed_eligibility_before_reserve(self):
        self.assertEqual(self.stage("identify"), 0)
        self.env["VERIFIED_PR"] = "72"
        self.assertNotEqual(self.stage("reserve"), 0)
        self.env["VERIFIED_PR"] = "71"
        self.gh.timeline.append(history("reopened"))
        self.assertNotEqual(self.stage("reserve"), 0)
        self.assertEqual(self.gh.posts, [])

    def test_stale_or_replaced_source_at_prepare_or_publish(self):
        changes = [lambda gh: gh.pr["head"].update(sha=BASE),
                   lambda gh: gh.pr["base"].update(sha=HEAD),
                   lambda gh: gh.run.update(run_attempt=2),
                   lambda gh: gh.pr.update(draft=True),
                   lambda gh: gh.routes[""].update(private=True),
                   lambda gh: gh.timeline.append(history("convert_to_draft")),
                   lambda gh: gh.tags[TAG].update(message=CANARY),
                   lambda gh: gh.ref["object"].update(sha=BASE)]
        for phase in ("prepare", "publish"):
            for index, change in enumerate(changes):
                with self.subTest(phase=phase, change=index):
                    case = Pipeline()
                    case.setUp()
                    try:
                        self.assertEqual(case.through("reserve" if phase == "prepare" else "engine"), 0)
                        change(case.gh)
                        self.assertNotEqual(case.stage(phase), 0)
                        self.assertEqual(case.gh.comments, [])
                        self.assertEqual(len(case.models), int(phase == "publish"))
                    finally:
                        case.doCleanups()

    def test_engine_timeout_consumes_reservation_without_retry(self):
        attempts = []

        def timeout(*args, **kwargs):
            attempts.append(kwargs["timeout"])
            raise subprocess.TimeoutExpired(CANARY, 45)

        self.runner = timeout
        self.expect_stop()
        self.env["GITHUB_RUN_ID"] = "1080"
        self.expect_stop()
        self.assertEqual(attempts, [45])
        self.assertIsNotNone(self.gh.ref)

    def test_lost_comment_response_never_reposts(self):
        def lost(gh, method, path):
            if method == "POST" and path.endswith("/comments"):
                raise TimeoutError(CANARY)

        self.gh.hook = lost
        self.assertNotEqual(self.through(), 0)
        self.gh.hook = lambda *args: None
        self.assertNotEqual(self.stage("publish"), 0)
        self.assertEqual(len(self.gh.comments), 1)
        self.assertEqual(len(self.models), 1)
        self.assertEqual(len(self.gh.posts), 3)
