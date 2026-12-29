"""Independent fixtures for races and associations at the read-only gate."""

import copy
from concurrent.futures import ThreadPoolExecutor
from threading import Barrier, Lock
from support import HEAD, Pipeline
from reservation import reserve
from source import Review


class AdmissionHardening(Pipeline):
    def test_unrelated_fork_association_does_not_shadow_internal_pr(self):
        fork = copy.deepcopy(self.gh.pulls[0])
        fork.update(id=912, number=73)
        fork["head"]["repo"].update(id=456, full_name="another-owner/hormia-os", fork=True)
        self.gh.pulls.append(fork)
        self.assertEqual(self.stage("identify"), 0)
        self.assertEqual(self.env["VERIFIED_PR"], "71")

    def test_head_change_during_final_main_read_denies_admission(self):
        def change_head(*args):
            gh, method, path = args
            if method == "GET" and path == "git/ref/heads/main":
                self.assertEqual(gh.pr["head"]["sha"], HEAD)
                gh.pr["head"]["sha"] = "7" * 40

        self.gh.hook = change_head
        self.assertNotEqual(self.stage("identify"), 0)
        self.assertNotIn("VERIFIED_PR", self.env)
        self.assertEqual(self.gh.posts, [])


class SingleCommentUpdate(Pipeline):
    def test_final_result_updates_the_same_bot_comment(self):
        self.assertEqual(self.through(), 0)
        comment, = self.gh.comments
        self.assertIn(("PATCH", f'issues/comments/{comment["id"]}', {}), self.gh.calls)
        self.assertIn("PASS", comment["body"])

    def test_lost_update_does_not_create_another_comment_or_add_label(self):
        def lost(*args):
            _, method, _ = args
            if method == "PATCH":
                raise TimeoutError

        self.gh.hook = lost
        self.assertNotEqual(self.through(), 0)
        self.assertNotEqual(self.stage("publish"), 0)
        self.assertEqual(len(self.gh.comments), 1)
        self.assertEqual(len(self.models), 1)
        self.assertEqual(self.gh.pr["labels"], [])


class AttemptIsolation(Pipeline):
    def test_engine_refuses_ambient_github_token(self):
        self.assertEqual(self.through("prepare"), 0)
        self.env["GITHUB_TOKEN"] = "synthetic-forbidden"
        self.assertNotEqual(self.stage("engine"), 0)
        self.assertEqual(self.engines, [])

    def test_simultaneous_create_has_one_receipt(self):
        barrier, lock = Barrier(2, timeout=2), Lock()
        refs, tags = {}, {}

        class AtomicStore:
            def post(self, path, data):
                if path == "git/tags":
                    with lock:
                        tag = ("d" if not tags else "e") * 40
                        tags[tag] = {**data, "sha": tag,
                                     "object": {"type": "commit", "sha": data["object"]}}
                        return tags[tag]
                if path != "git/refs":
                    raise AssertionError(path)
                barrier.wait()
                with lock:
                    if refs:
                        raise ValueError("create conflict")
                    ref = {"ref": data["ref"], "object": {"type": "tag", "sha": data["sha"]}}
                    refs[data["ref"].removeprefix("refs/")] = ref
                    return ref

            def get(self, path):
                if path.startswith("git/ref/"):
                    return refs[path.removeprefix("git/ref/")]
                return tags[path.removeprefix("git/tags/")]

        review = Review(71, 733, 32, 44, "opened", "b" * 40, HEAD, 1, 1, 1)
        store = AtomicStore()

        def contend(run_id):
            try:
                return reserve(store, review, {"GITHUB_RUN_ID": str(run_id)})
            except ValueError:
                return None

        with ThreadPoolExecutor(2) as threads:
            receipts = list(threads.map(contend, (999, 1000)))
        ref, = refs.values()
        self.assertCountEqual(receipts, [None, ref["object"]["sha"]])
