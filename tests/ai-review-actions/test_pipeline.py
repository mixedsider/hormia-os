import json
from support import BASE, BOT, CANARY, HEAD, KEY, MARKER, REF, TAG, Pipeline


class FirstReview(Pipeline):
    def test_opened_with_empty_run_pulls_posts_one_verified_review(self):
        status = self.through()
        self.assertEqual(len(self.models), 1)
        self.assertEqual(status, 0)
        self.assertEqual(self.env["VERIFIED_PR"], "71")
        self.assertEqual(self.env["RESERVATION_SHA"], TAG)
        self.assertEqual(self.gh.ref["ref"], "refs/" + REF)
        self.assertEqual(self.gh.tags[TAG]["object"], {"type": "commit", "sha": BASE})
        for value in ("44", "999", "opened", BASE, HEAD):
            self.assertIn(value, self.gh.tags[TAG]["message"])
        self.assertEqual([path for path, _ in self.gh.posts],
                         ["git/tags", "git/refs", "issues/71/comments", "issues/71/labels"])
        self.assertEqual(self.gh.comments[0]["user"], BOT)
        body = self.gh.comments[0]["body"]
        self.assertTrue(body.startswith(MARKER + "\nAgent: hormia-ai-review\nReviewed-SHA: " + HEAD))
        self.assertIn("PASS", body)
        self.assertNotIn(CANARY, json.dumps(self.models))
        self.assertNotIn(CANARY, body)

    def test_first_ready_uses_config_and_rejects_redelivery(self):
        self.gh.ready()
        self.env.update(AI_REVIEW_MODEL="org/model:free", AI_REVIEW_EFFORT="high",
                        AI_REVIEW_MAX_FINDINGS="2")
        self.assertEqual(self.through(), 0)
        self.assertEqual(self.models[0]["model"], "org/model:free")
        self.assertEqual(self.models[0]["reasoning"]["effort"], "high")
        self.assertIn("At most 2 findings", self.models[0]["messages"][0]["content"])
        self.gh.comments.clear()
        self.gh.pr.update(labels=[], comments=0)
        self.gh.timeline.pop()
        self.env["GITHUB_RUN_ID"] = "1000"
        self.assertNotEqual(self.through(), 0)
        self.assertEqual(len(self.models), 1)

    def test_engine_is_bounded_and_gets_only_approved_inputs(self):
        self.assertEqual(self.through(), 0)
        cmd, data, env, timeout, options = self.engines[0]
        self.assertEqual(timeout, 45)
        self.assertFalse(options.get("shell"))
        self.assertEqual(env, {"AI_REVIEW_ENABLED": "true", "AI_REVIEW_MODEL": "",
                               "AI_REVIEW_MAX_FINDINGS": "5", "AI_REVIEW_EFFORT": "medium",
                               "OPENROUTER_API_KEY": KEY})
        self.assertNotIn(KEY, str(cmd))
        self.assertEqual(self.models[0]["model"], "meta/muse-ember-1.1")
        self.assertEqual(data["base_docs"], [])
        self.assertEqual(data["coverage"], {"complete": True, "total_files": 1})
        self.assertEqual(data["base_sha"], BASE)
        self.assertEqual(data["head_sha"], HEAD)
        self.assertEqual(set(data), {"base_sha", "head_sha", "coverage", "files", "base_docs"})
        self.assertNotIn(CANARY, json.dumps(data))

    def test_disabled_without_accessing_github_or_engine(self):
        self.env.pop("AI_REVIEW_ENABLED")
        self.stage("identify")
        self.assertNotIn("VERIFIED_PR", self.env)
        self.assertEqual(self.gh.calls, [])
        self.assertEqual(self.engines, [])
