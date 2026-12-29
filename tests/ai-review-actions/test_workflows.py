"""Run without a YAML dependency. Check the narrow declarative workflow surface."""

import re
import unittest
from support import DISPATCH, NAME, RID, ROOT

PIN = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1"
CMD = "python3 -I -B scripts/ai-review-actions/publisher.py "


class Workflows(unittest.TestCase):
    def test_dispatch_only_names_a_single_signal(self):
        text = (ROOT / DISPATCH).read_text()
        self.assertIn("name: " + NAME + "\n", text)
        self.assertIn("on:\n  pull_request:\n    branches: [main]\n"
                      "    types: [opened, ready_for_review]\n\npermissions: {}", text)
        self.assertIn("github.event.pull_request.head.repo.id == github.event.repository.id", text)
        self.assertIn("github.event.pull_request.draft == false", text)
        self.assertIn("    name: hormia-ai-review ${{ github.event.pull_request.number }} "
                      "${{ github.event.action }} ${{ github.event.pull_request.base.sha }}\n", text)
        self.assertTrue(text.endswith("    steps:\n      - name: Signal review\n        run: 'true'\n"))
        self.assertEqual(text.count("runs-on: ubuntu-24.04"), 1)
        self.assertEqual(text.count("${{"), 3)
        for forbidden in ("env:", "uses:", "cache", "checkout", "secrets.", "github.token",
                          "pull_request_target", "workflow_dispatch", "write", "artifact"):
            self.assertNotIn(forbidden, text)

    def test_publisher_permissions_and_data_flow(self):
        workflow = ROOT / ".github/workflows/ai-review.yml"
        self.assertTrue(workflow.is_file(), "Missing trusted publisher")
        text = workflow.read_text()
        self.assertIn(f'on:\n  workflow_run:\n    workflows: ["{NAME}"]\n    types: [completed]', text)
        self.assertIn("permissions: {}", text)
        self.assertIn(f"github.repository_id == '{RID}'", text)
        self.assertIn("vars.AI_REVIEW_ENABLED || 'false'", text)
        self.assertIn("vars.AI_REVIEW_MODEL", text)
        self.assertIn("vars.AI_REVIEW_EFFORT || 'medium'", text)
        self.assertIn("vars.AI_REVIEW_MAX_FINDINGS || '5'", text)
        self.assertEqual(text.count("uses:"), 3)
        self.assertEqual(text.count("secrets."), 1)
        self.assertEqual(text.count(": write"), 2)
        self.assertNotRegex(text, r"pull_request_target|workflow_dispatch|cache|artifact|continue-on-error")
        self.assertNotRegex(text, r"\$\{\{\s*github\.event")
        self.assertNotRegex(text, r"run:.*\$\{\{")
        jobs = re.split(r"^  (\w+):\n", text.split("\njobs:\n")[1], flags=re.M)
        self.assertEqual(jobs[1::2], ["identify", "reserve", "publish"])
        identify, reserve, publish = jobs[2::2]
        for job in (identify, reserve, publish):
            self.assertIn("github.run_attempt == '1'", job)
            self.assertIn("runs-on: ubuntu-24.04", job)
            self.assertIn("uses: " + PIN, job)
            self.assertIn("ref: ${{ github.sha }}", job)
            self.assertIn("persist-credentials: false", job)
            self.assertLess(job.index('test "$(git rev-parse HEAD)" = "$GITHUB_SHA"'), job.index(CMD))
            self.assertIn("actions: read", job)
            self.assertNotIn("issues:", job)
        for job in (identify, reserve):
            self.assertIn("pull-requests: read", job)
        self.assertNotIn(": write", identify)
        self.assertIn("contents: write", reserve)
        self.assertIn("needs.identify.outputs.pr", reserve.split("concurrency:")[1].split("steps:")[0])
        self.assertIn("cancel-in-progress: false", reserve)
        self.assertIn("contents: read", publish)
        self.assertIn("pull-requests: write", publish)
        self.assertIn("needs.reserve.outputs.tag", publish)
        self.assertNotIn("OPENROUTER", identify + reserve)
        self.assertEqual(re.findall(re.escape(CMD) + r"(\w+)", text),
                         ["identify", "reserve", "prepare", "engine", "publish"])
        for step in re.split(r"^      - ", publish, flags=re.M)[1:]:
            if CMD + "engine" in step:
                self.assertIn("OPENROUTER_API_KEY: ${{ secrets.OPENROUTER_API_KEY }}", step)
                self.assertNotIn("GH_TOKEN", step)
            else:
                self.assertNotIn("OPENROUTER", step)
