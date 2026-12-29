"""Bind the original signal to an independently identified, still eligible public PR."""

import base64
import re
from dataclasses import dataclass
from datetime import datetime, timedelta
from pathlib import Path

from github_api import REPO, REPO_ID, number, require, sha
from policy import metadata_lines
from review_protocol import strict_json

ROOT = Path(__file__).resolve().parents[2]
DISPATCH = ".github/workflows/ai-review-dispatch.yml"
NAME = "AI review dispatch"
MARKER = "<!-- hormia-ai-review-v1 -->"
LABEL = "ai-reviewed"
SIGNAL = re.compile(r"hormia-ai-review ([1-9][0-9]{0,9}) (opened|ready_for_review) ([0-9a-f]{40})")


@dataclass(frozen=True)
class Review:
    number: int
    pull_id: int
    workflow: int
    source_run: int
    action: str
    base: str
    head: str
    changed: int
    additions: int
    deletions: int


def context(env):
    require(env["GITHUB_EVENT_NAME"] == "workflow_run" and env["GITHUB_REF"] == "refs/heads/main"
            and env["GITHUB_REPOSITORY_ID"] == str(REPO_ID) and env["GITHUB_REPOSITORY"] == REPO
            and env["GITHUB_WORKFLOW_REF"] == REPO + "/.github/workflows/ai-review.yml@refs/heads/main"
            and env["GITHUB_WORKFLOW_SHA"] == sha(env["GITHUB_SHA"])
            and env["GITHUB_RUN_ATTEMPT"] == "1" and re.fullmatch("[1-9][0-9]{0,18}", env["GITHUB_RUN_ID"]))


def repository(obj):
    require(number(obj["id"]) == REPO_ID and obj["full_name"] == REPO and obj["private"] is False
            and obj.get("visibility", "public") == "public")


def timestamp(value):
    require(re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z", value))
    return datetime.strptime(value, "%Y-%m-%dT%H:%M:%SZ")


def run_identity(run, workflow):
    repository(run["repository"])
    repository(run["head_repository"])
    require(number(run["workflow_id"]) == workflow and run["name"] == NAME and run["path"] == DISPATCH
            and run["event"] == "pull_request" and number(run["run_attempt"]) == 1
            and run["status"] == "completed" and run["conclusion"] == "success"
            and isinstance(run["head_branch"], str) and run["head_branch"] not in ("", "main"))
    return (number(run["id"]), run["head_branch"], sha(run["head_sha"]), timestamp(run["created_at"]))


def signal(api, run_id, head, branch, trusted):
    result = api.get(f"actions/runs/{run_id}/attempts/1/jobs?per_page=100")
    require(number(result["total_count"]) == 1 and isinstance(result["jobs"], list))
    job, = result["jobs"]
    require(number(job["id"]) and number(job["run_id"]) == run_id and number(job["run_attempt"]) == 1
            and job["head_sha"] == head and job["head_branch"] == branch and job["workflow_name"] == NAME
            and job["status"] == "completed" and job["conclusion"] == "success"
            and job["labels"] == ["ubuntu-24.04"])
    require([step["name"] for step in job["steps"]] == ["Set up job", "Signal review", "Complete job"])
    for i, step in enumerate(job["steps"], 1):
        require(number(step["number"]) == i and step["status"] == "completed"
                and step["conclusion"] == "success")
    match = SIGNAL.fullmatch(job["name"])
    require(match and match[3] == trusted and head != trusted)
    # A pull_request workflow can be changed on either side of the synthetic merge.
    expected = (ROOT / DISPATCH).read_bytes()
    for commit in (head, trusted):
        file = api.get(f"contents/{DISPATCH}?ref={commit}")
        require(file["type"] == "file" and file["path"] == DISPATCH and file["encoding"] == "base64"
                and number(file["size"]) == len(expected)
                and base64.b64decode(file["content"].replace("\n", ""), validate=True) == expected)
    return int(match[1]), match[2]


def association(row, pr):
    require(number(row["id"]) == pr["id"] and number(row["number"]) == pr["number"])
    for side in ("head", "base"):
        require(number(row[side]["repo"]["id"]) == REPO_ID and row[side]["ref"] == pr[side]["ref"]
                and row[side]["sha"] == pr[side]["sha"])


def bot(user):
    return (number(user["id"]) == 41898282 and user["login"] == "github-actions[bot]"
            and user["type"] == "Bot")


def comments(api, pr, expected):
    seen, markers = set(), []
    for item in api.pages(f'issues/{pr["number"]}/comments'):
        key = number(item["id"])
        require(key not in seen and isinstance(item["body"], str))
        seen.add(key)
        if MARKER in item["body"] and bot(item["user"]):
            markers.append((key, item["body"]))
    require(len(seen) == number(pr["comments"], 0) and markers == ([] if expected is None else [expected]))


def timeline(api, pr, action, started, labeled):
    created = timestamp(pr["created_at"])
    ready, labels = [], []
    for row in api.pages(f'issues/{pr["number"]}/timeline'):
        event = row["event"]
        require(isinstance(event, str) and re.fullmatch("[a-z][a-z_-]*", event)
                and event not in {"convert_to_draft", "converted_to_draft", "closed", "reopened",
                                  "base_ref_changed", "merged", "head_ref_deleted", "head_ref_restored"})
        if event == "ready_for_review":
            require(number(row["id"]) and number(row["actor"]["id"]))
            ready.append(timestamp(row["created_at"]))
        if event in ("labeled", "unlabeled") and row["label"]["name"].lower() == LABEL:
            require(labeled and event == "labeled" and bot(row["actor"]) and number(row["id"]))
            labels.append(timestamp(row["created_at"]))
    require(len(labels) == int(labeled) and (not labels or labels[0] >= started))
    require(len(ready) == int(action == "ready_for_review"))
    eligible = ready[0] if ready else created
    require(created <= eligible <= started <= eligible + timedelta(seconds=120))


def pull_snapshot(pr):
    checks = ("id", "number", "state", "draft", "merged", "created_at", "comments",
              "labels", "body", "changed_files", "additions", "deletions")
    refs = tuple((pr[side]["ref"], pr[side]["sha"], pr[side]["repo"]["id"],
                  pr[side]["repo"]["private"]) for side in ("base", "head"))
    return tuple(pr[key] for key in checks), refs


def verify(api, env, *, comment=None, labeled=False):
    context(env)
    event = strict_json(Path(env["GITHUB_EVENT_PATH"]).read_bytes())
    require(event["action"] == "completed")
    repository(event["repository"])
    current = api.get("")
    repository(current)
    require(event["repository"]["default_branch"] == current["default_branch"] == "main"
            and current["visibility"] == "public")
    registered = api.get("actions/workflows/ai-review-dispatch.yml")
    workflow = number(registered["id"])
    for source in (event["workflow"], registered):
        require(number(source["id"]) == workflow and source["path"] == DISPATCH
                and source["name"] == NAME and source["state"] == "active")
    original = event["workflow_run"]
    identity = run_identity(original, workflow)
    run_id, branch, head, started = identity
    live = api.get(f"actions/runs/{run_id}")
    require(run_identity(live, workflow) == identity)
    base = env["GITHUB_SHA"]
    n, action = signal(api, run_id, head, branch, base)
    pr = api.get(f"pulls/{n}")
    for side in ("head", "base"):
        repository(pr[side]["repo"])
    require(number(pr["number"]) == n and pr["state"] == "open" and pr["draft"] is False
            and pr["merged"] is False and pr["base"]["ref"] == "main" and pr["base"]["sha"] == base
            and pr["head"]["ref"] == branch and pr["head"]["sha"] == head)
    author, = [line for line in metadata_lines(pr["body"]) if line.lower().startswith("agent")]
    require(re.fullmatch(r"Agent: [A-Za-z0-9][A-Za-z0-9._-]*", author)
            and author.lower() not in ("agent: hormia-ai-review", "agent: unassigned"))
    require(isinstance(pr["labels"], list) and
            sum(label["name"].lower() == LABEL for label in pr["labels"]) == int(labeled))
    for run in (original, live):
        require(isinstance(run["pull_requests"], list) and len(run["pull_requests"]) <= 1)
        for row in run["pull_requests"]:
            association(row, pr)
    linked, = [row for row in api.pages(f"commits/{head}/pulls")
               if row["state"] == "open" and row["base"]["ref"] == "main" and row["head"]["ref"] == branch
               and row["head"]["repo"] is not None and row["head"]["repo"]["id"] == REPO_ID]
    association(linked, pr)
    timeline(api, pr, action, started, labeled)
    comments(api, pr, comment)
    ref = api.get("git/ref/heads/main")
    require(ref["ref"] == "refs/heads/main" and ref["object"]["type"] == "commit"
            and ref["object"]["sha"] == base)
    require(run_identity(api.get(f"actions/runs/{run_id}"), workflow) == identity)
    require(pull_snapshot(api.get(f"pulls/{n}")) == pull_snapshot(pr))
    require(number(pr["changed_files"]) < 300)
    return Review(n, number(pr["id"]), workflow, run_id, action, base, head, pr["changed_files"],
                  number(pr["additions"], 0), number(pr["deletions"], 0))
