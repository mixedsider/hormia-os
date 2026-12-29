"""Publish only when the active PR and both workflow attempts are unambiguous."""
from dataclasses import dataclass
import os
from pathlib import Path
import sys
from urllib.parse import urlencode

sys.path.insert(0, str(Path(__file__).resolve().parent))
from github_api import API_LIMIT, MAX_PAGES, PAGE_SIZE, REPO, Rest
from report import MAX_ZIP, advisory, decode, number, read_archive, require, sha

REPO_ID = 1514833805
CI, POLICY = 471355989, 471782498
WORKFLOWS = {
    CI: ("CI", ".github/workflows/ci.yml"),
    POLICY: ("Agent policy", ".github/workflows/agent-policy.yml"),
}
MARKER = "<!-- hormia-ci-report:v1 -->"
CONCLUSIONS = {
    "success": "통과", "failure": "실패", "cancelled": "취소", "skipped": "건너뜀",
    "neutral": "중립", "timed_out": "시간 초과", "action_required": "조치 필요",
    "stale": "만료", "startup_failure": "시작 실패",
}
STEPS = {
    "Run cargo build --locked --workspace": "빌드",
    "Run cargo fmt --all -- --check": "포맷",
    "Run cargo clippy --locked --workspace --all-targets -- -D warnings": "Clippy",
    "Run tests": "시험",
}


class NotCurrent(ValueError):
    """A completion should be ignored, e.g. while the companion run is queued."""


def current(condition):
    if not condition:
        raise NotCurrent()


def repository(data):
    require(number(data["id"]) == REPO_ID and data["full_name"] == REPO)


def link(data):
    links = data.get("pull_requests")
    require(type(links) is list and len(links) == 1)
    return links[0]


@dataclass(frozen=True)
class Target:
    number: int
    pr_id: int
    head: str
    branch: str
    source: int
    base: str


def target(pr):
    head, base = pr["head"], pr["base"]
    require(type(head["ref"]) is str and head["ref"] and base["ref"] == "main")
    require(number(base["repo"]["id"]) == REPO_ID)
    return Target(number(pr["number"]), number(pr["id"]), sha(head["sha"]),
                  head["ref"], number(head["repo"]["id"]), sha(base["sha"]))


@dataclass(frozen=True)
class Run:
    id: int
    attempt: int
    sequence: int
    conclusion: str


def identity(record, workflow):
    require(number(record["workflow_id"]) == workflow and record["event"] == "pull_request")
    require((record["name"], record["path"]) == WORKFLOWS[workflow])
    return number(record["id"]), number(record["run_attempt"]), number(record["run_number"])


def checked_run(record, workflow, pr):
    repository(record["repository"])
    require(number(record["head_repository"]["id"]) == pr.source)
    require(record["head_sha"] == pr.head and record["head_branch"] == pr.branch)
    require(target(link(record)) == pr)
    current(record["status"] == "completed")
    require(record["conclusion"] in CONCLUSIONS)
    return Run(*identity(record, workflow), record["conclusion"])


def belongs_to_pr(record, pr):
    # Forks can share both SHA and branch name. A conflicting explicit link
    # to this PR must still block publication.
    branch = record.get("head_branch")
    source = record.get("head_repository")
    source_id = source.get("id") if isinstance(source, dict) else None
    other_source = type(source_id) is int and 0 < source_id < 2**63 and source_id != pr.source
    if other_source or (isinstance(branch, str) and branch and branch != pr.branch):
        links = record.get("pull_requests")
        if isinstance(links, list):
            for ref in links:
                if isinstance(ref, dict):
                    require(ref.get("number") != pr.number and ref.get("id") != pr.pr_id)
        return False

    # For this branch we need an unambiguous association. Check identifiers
    # before parsing target fields that are specific to this PR.
    ref = link(record)
    require(type(ref) is dict)
    if number(ref.get("number")) != pr.number:
        require(ref.get("id") != pr.pr_id)
        return False
    linked = target(ref)
    # Historical runs can predate a base SHA update. checked_run verifies
    # the exact base of the selected run, including on the final refresh.
    require(branch == linked.branch == pr.branch and linked.pr_id == pr.pr_id
            and linked.source == pr.source and linked.head == pr.head)
    return True


def latest(api, workflow, pr, trigger):
    # No status filter: a queued successor must supersede a completed run.
    query = urlencode({"event": "pull_request", "head_sha": pr.head, "branch": pr.branch})
    path = f"/actions/workflows/{workflow}/runs?{query}"
    candidates = {}
    for record in api.items(path, "workflow_runs"):
        if not belongs_to_pr(record, pr):
            continue
        _, _, sequence = identity(record, workflow)
        require(record["head_sha"] == pr.head and sequence not in candidates)
        candidates[sequence] = record
    current(candidates)
    record = candidates[max(candidates)]
    listed = checked_run(record, workflow, pr)
    if trigger["workflow_id"] == workflow:
        current(checked_run(trigger, workflow, pr) == listed)
    live = checked_run(api.get(f"/actions/runs/{listed.id}"), workflow, pr)
    current(live == listed)
    return live


def current_pr(api, linked):
    pr = api.get(f"/pulls/{linked.number}")
    repository(pr["base"]["repo"])
    current(pr["state"] == "open")
    live = target(pr)
    current(live == linked)
    return live


def snapshot(api, event):
    require(event["action"] == "completed")
    repository(event["repository"])
    require(event["repository"]["default_branch"] == "main")
    trigger = event["workflow_run"]
    workflow = number(trigger["workflow_id"])
    require(workflow in WORKFLOWS and trigger["status"] == "completed")
    if "workflow" in event:
        require(number(event["workflow"]["id"]) == workflow
                and event["workflow"]["path"] == WORKFLOWS[workflow][1])
    repo = api.get("")
    repository(repo)
    require(repo["default_branch"] == "main")
    linked = current_pr(api, target(link(trigger)))
    ci = latest(api, CI, linked, trigger)
    policy = latest(api, POLICY, linked, trigger)
    require(ci.id != policy.id)
    return linked, ci, policy


def result(data):
    require(data["status"] == "completed" and data["conclusion"] in CONCLUSIONS)
    return CONCLUSIONS[data["conclusion"]]


def job(api, pr, run, name):
    path = f"/actions/runs/{run.id}/attempts/{run.attempt}/jobs"
    row, = [j for j in api.items(path, "jobs") if j["name"] == name]
    require(number(row["run_id"]) == run.id and number(row["run_attempt"]) == run.attempt
            and row["head_sha"] == pr.head)
    url = f"https://github.com/{REPO}/actions/runs/{run.id}/job/{number(row['id'])}"
    return row, f"[{name} · 시도 {run.attempt}]({url})"


def gates(api, pr, ci, policy):
    test, test_link = job(api, pr, ci, "test")
    validate, policy_link = job(api, pr, policy, "validate")
    lines = [MARKER, "## CI 시험 보고서", "", f"PR head `{pr.head}`", "",
             "### GitHub 검사 기록",
             f"- CI 실행 {ci.id} · {CONCLUSIONS[ci.conclusion]} · 작업 {test_link} · {result(test)}",
             f"- Agent policy 실행 {policy.id} · {CONCLUSIONS[policy.conclusion]} · 작업 {policy_link}",
             "", "| 검사 | 결과 |", "| --- | --- |"]
    steps = test["steps"]
    require(type(steps) is list)
    ran_tests = False
    for name, title in STEPS.items():
        matches = [step for step in steps if step["name"] == name]
        require(len(matches) <= 1)
        outcome = result(matches[0]) if matches else "확인 불가"
        if name == "Run tests" and matches:
            ran_tests = matches[0]["conclusion"] in ("success", "failure")
        lines.append(f"| {title} | {outcome} |")
    lines.append(f"| 정책 | {result(validate)} |")
    return "\n".join(lines), ran_tests


def artifact(api, pr, run):
    name = f"ci-report-{run.id}-{run.attempt}"
    items = api.items(f"/actions/runs/{run.id}/artifacts", "artifacts")
    matches = [row for row in items if row["name"] == name]
    require(len(matches) <= 1)
    if not matches or matches[0]["expired"] is True:
        return None
    row, = matches
    require(row["expired"] is False and number(row["size_in_bytes"]) <= MAX_ZIP)
    source = row["workflow_run"]
    require(number(source["id"]) == run.id and source["head_sha"] == pr.head
            and number(source["repository_id"]) == REPO_ID
            and number(source["head_repository_id"]) == pr.source)
    raw = api.download(number(row["id"]))
    require(len(raw) == row["size_in_bytes"])
    return read_archive(raw, run.id, run.attempt, pr.head)


def owned(row, pr):
    user = row["user"]
    if (not user or type(user["id"]) is not int or user["id"] != 41898282
            or user["login"] != "github-actions[bot]" or user["type"] != "Bot"
            or row["body"].partition("\n")[0] != MARKER):
        return None
    require(row["issue_url"] == f"https://api.github.com/repos/{REPO}/issues/{pr.number}")
    return number(row["id"]), row["body"]


def existing(api, pr):
    comments = api.items(f"/issues/{pr.number}/comments")
    matches = [match for row in comments if (match := owned(row, pr))]
    require(len(matches) <= 1)
    if matches:
        return matches[0]
    # A new comment must fit in the mandatory post-write scan.
    require(len(comments) < MAX_PAGES * PAGE_SIZE)
    return None


def publish(api, event):
    pr, ci, policy = snapshot(api, event)
    checks, ran_tests = gates(api, pr, ci, policy)
    previous = existing(api, pr)
    results = artifact(api, pr, ci) if ran_tests else None
    body = checks + "\n\n" + advisory(results)
    require("@" not in body and len(body.encode()) <= 60_000)
    if previous and previous[1] == body:
        return "unchanged"
    # Download and comment pagination can take time. Check both runs again
    # and read the live PR head last, immediately before either write.
    require(existing(api, pr) == previous)
    current(snapshot(api, event) == (pr, ci, policy))
    current_pr(api, pr)
    if previous:
        row = api.write("PATCH", f"/issues/comments/{previous[0]}", body)
        require(row["id"] == previous[0])
    else:
        row = api.write("POST", f"/issues/{pr.number}/comments", body)
    ident = number(row["id"])
    require(owned(row, pr) == (ident, body))
    require(owned(api.get(f"/issues/comments/{ident}"), pr) == (ident, body))
    require(existing(api, pr) == (ident, body))
    return "updated" if previous else "created"


def main():
    try:
        with open(os.environ["GITHUB_EVENT_PATH"], "rb") as file:
            raw = file.read(API_LIMIT + 1)
        require(len(raw) <= API_LIMIT)
        print(publish(Rest(os.environ["GH_TOKEN"]), decode(raw)))
    except NotCurrent:
        print("No current completed workflow pair")
    except Exception:
        # Exceptions can contain PR data, response bodies or signed download URLs.
        print("CI report could not be published or verified")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
